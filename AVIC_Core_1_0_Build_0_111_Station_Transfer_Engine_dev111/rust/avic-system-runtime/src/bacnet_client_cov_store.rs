//! Station-owned WAL for outbound BACnet client COV desired subscriptions.
//! This journal is intentionally separate from the server-side COV delivery journal.
//! It stores only durable intent; transient request IDs, invoke IDs and Worker fences
//! are regenerated after a trusted Worker binding is established.
use crate::bacnet_client_cov::CovDesiredSubscription;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAGIC: &str = "AVIC-BACNET-CLIENT-COV-WAL";
const VERSION: u16 = 1;
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 128 * 1024;
const MAX_RECORDS: u64 = 65_536;

#[derive(Debug)]
pub enum BacnetClientCovStoreError {
    InvalidConfiguration,
    Io(&'static str, std::io::Error),
    LockUnavailable,
    Corrupt,
    StationMismatch,
    UnsupportedVersion(u16),
    LimitExceeded,
    SequenceOverflow,
}
fn ioerr(op: &'static str, error: std::io::Error) -> BacnetClientCovStoreError {
    BacnetClientCovStoreError::Io(op, error)
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    kind: String,
    magic: String,
    version: u16,
    station_id: String,
    checksum: [u8; 32],
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    sequence: u64,
    station_id: String,
    subscriptions: Vec<CovDesiredSubscription>,
    checksum: [u8; 32],
}
fn digest<T: Serialize>(value: &T) -> Result<[u8; 32], BacnetClientCovStoreError> {
    let bytes = serde_json::to_vec(value).map_err(|_| BacnetClientCovStoreError::Corrupt)?;
    Ok(Sha256::digest(bytes).into())
}
fn open_secure(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    options.open(path)
}
#[derive(Debug)]
pub struct BacnetClientCovJournalStore {
    path: PathBuf,
    station_id: String,
    file: File,
    _lock_file: File,
    sequence: u64,
}
impl Drop for BacnetClientCovJournalStore {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
        let _ = FileExt::unlock(&self._lock_file);
    }
}
impl BacnetClientCovJournalStore {
    pub fn open(
        path: impl AsRef<Path>,
        station_id: &str,
    ) -> Result<(Self, Vec<CovDesiredSubscription>), BacnetClientCovStoreError> {
        let path = path.as_ref().to_path_buf();
        if !path.is_absolute()
            || station_id.trim().is_empty()
            || station_id.len() > 128
            || station_id.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(BacnetClientCovStoreError::InvalidConfiguration);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| ioerr("create_parent", error))?;
        }
        let lock_path = path.with_extension("client-cov.lock");
        let lock_file = open_secure(&lock_path).map_err(|error| ioerr("open_lock", error))?;
        FileExt::try_lock_exclusive(&lock_file)
            .map_err(|_| BacnetClientCovStoreError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            lock_file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|error| ioerr("secure_lock", error))?;
        }
        let file = open_secure(&path).map_err(|error| ioerr("open", error))?;
        if !file.metadata().map_err(|error| ioerr("metadata", error))?.is_file() {
            return Err(BacnetClientCovStoreError::InvalidConfiguration);
        }
        FileExt::try_lock_exclusive(&file)
            .map_err(|_| BacnetClientCovStoreError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|error| ioerr("secure_file", error))?;
        }
        let mut store = Self {
            path,
            station_id: station_id.to_owned(),
            file,
            _lock_file: lock_file,
            sequence: 0,
        };
        let recovered = store.recover()?;
        Ok((store, recovered))
    }

    fn recover(&mut self) -> Result<Vec<CovDesiredSubscription>, BacnetClientCovStoreError> {
        let len = self.file.metadata().map_err(|error| ioerr("metadata_recovery", error))?.len();
        if len > MAX_FILE_BYTES {
            return Err(BacnetClientCovStoreError::LimitExceeded);
        }
        let mut bytes = Vec::with_capacity(len as usize);
        self.file.seek(SeekFrom::Start(0)).map_err(|error| ioerr("seek_recovery", error))?;
        self.file.read_to_end(&mut bytes).map_err(|error| ioerr("read_recovery", error))?;
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            let valid = bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |index| index + 1);
            self.file.set_len(valid as u64).map_err(|error| ioerr("truncate_torn_tail", error))?;
            self.file.sync_all().map_err(|error| ioerr("sync_truncation", error))?;
            bytes.truncate(valid);
        }
        if bytes.is_empty() {
            let tuple = ("header", MAGIC, VERSION, self.station_id.as_str());
            let header = Header {
                kind: "header".into(),
                magic: MAGIC.into(),
                version: VERSION,
                station_id: self.station_id.clone(),
                checksum: digest(&tuple)?,
            };
            let mut encoded = serde_json::to_vec(&header).map_err(|_| BacnetClientCovStoreError::Corrupt)?;
            encoded.push(b'\n');
            self.file.write_all(&encoded).map_err(|error| ioerr("write_header", error))?;
            self.file.sync_all().map_err(|error| ioerr("sync_header", error))?;
            #[cfg(unix)]
            {
                let parent = self.path.parent().filter(|value| !value.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                File::open(parent).and_then(|directory| directory.sync_all())
                    .map_err(|error| ioerr("sync_parent", error))?;
            }
            self.file.seek(SeekFrom::End(0)).map_err(|error| ioerr("seek_append", error))?;
            return Ok(Vec::new());
        }
        let mut lines = bytes.split(|byte| *byte == b'\n').filter(|line| !line.is_empty());
        let header_line = lines.next().ok_or(BacnetClientCovStoreError::Corrupt)?;
        let header: Header = serde_json::from_slice(header_line).map_err(|_| BacnetClientCovStoreError::Corrupt)?;
        let header_tuple = (header.kind.as_str(), header.magic.as_str(), header.version, header.station_id.as_str());
        if header.kind != "header" || header.magic != MAGIC || header.version != VERSION
            || digest(&header_tuple)? != header.checksum {
            return Err(BacnetClientCovStoreError::Corrupt);
        }
        if header.station_id != self.station_id {
            return Err(BacnetClientCovStoreError::StationMismatch);
        }
        let mut latest = Vec::new();
        for line in lines {
            if line.len() > MAX_RECORD_BYTES || self.sequence >= MAX_RECORDS {
                return Err(BacnetClientCovStoreError::LimitExceeded);
            }
            let record: Record = serde_json::from_slice(line).map_err(|_| BacnetClientCovStoreError::Corrupt)?;
            let payload = (record.sequence, record.station_id.as_str(), &record.subscriptions);
            if record.sequence != self.sequence + 1 || record.station_id != self.station_id
                || digest(&payload)? != record.checksum || record.subscriptions.len() > 255 {
                return Err(BacnetClientCovStoreError::Corrupt);
            }
            let mut unique = std::collections::BTreeSet::new();
            if record.subscriptions.iter().any(|entry| !unique.insert(&entry.key)) {
                return Err(BacnetClientCovStoreError::Corrupt);
            }
            self.sequence = record.sequence;
            latest = record.subscriptions;
        }
        self.file.seek(SeekFrom::End(0)).map_err(|error| ioerr("seek_append", error))?;
        Ok(latest)
    }

    /// Commit a complete desired-state snapshot before any Worker command is dispatched.
    pub fn persist(&mut self, subscriptions: &[CovDesiredSubscription]) -> Result<(), BacnetClientCovStoreError> {
        if subscriptions.len() > 255 {
            return Err(BacnetClientCovStoreError::LimitExceeded);
        }
        let sequence = self.sequence.checked_add(1).ok_or(BacnetClientCovStoreError::SequenceOverflow)?;
        if sequence > MAX_RECORDS {
            return Err(BacnetClientCovStoreError::LimitExceeded);
        }
        let payload = (sequence, self.station_id.as_str(), subscriptions);
        let record = Record {
            sequence,
            station_id: self.station_id.clone(),
            subscriptions: subscriptions.to_vec(),
            checksum: digest(&payload)?,
        };
        let mut encoded = serde_json::to_vec(&record).map_err(|_| BacnetClientCovStoreError::Corrupt)?;
        if encoded.len() > MAX_RECORD_BYTES {
            return Err(BacnetClientCovStoreError::LimitExceeded);
        }
        encoded.push(b'\n');
        let current = self.file.metadata().map_err(|error| ioerr("metadata_append", error))?.len();
        if current.saturating_add(encoded.len() as u64) > MAX_FILE_BYTES {
            return Err(BacnetClientCovStoreError::LimitExceeded);
        }
        self.file.seek(SeekFrom::End(0)).map_err(|error| ioerr("seek_append", error))?;
        self.file.write_all(&encoded).map_err(|error| ioerr("append", error))?;
        self.file.sync_all().map_err(|error| ioerr("sync_record", error))?;
        self.sequence = sequence;
        Ok(())
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_client_cov::CovKey;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn path(label: &str) -> PathBuf {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("avic-client-cov-{label}-{}-{nonce}.wal", std::process::id()))
    }

    fn intent(unsubscribe_requested: bool) -> CovDesiredSubscription {
        CovDesiredSubscription {
            key: CovKey {
                driver_instance_id: "driver-1".into(),
                device_instance: 1200,
                object_type: 0,
                object_instance: 7,
                process_identifier: 9,
                property_identifier: Some(85),
                array_index: None,
            },
            confirmed: true,
            lifetime_seconds: 300,
            unsubscribe_requested,
        }
    }

    #[test]
    fn client_cov_journal_reopens_latest_desired_state_without_runtime_fences() {
        let path = path("reopen");
        {
            let (mut store, recovered) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
            assert!(recovered.is_empty());
            store.persist(&[intent(false)]).unwrap();
            store.persist(&[intent(true)]).unwrap();
        }
        let (store, recovered) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
        assert_eq!(recovered, vec![intent(true)]);
        drop(store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("client-cov.lock"));
    }

    #[test]
    fn client_cov_journal_truncates_only_a_torn_final_record() {
        let path = path("torn");
        {
            let (mut store, _) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
            store.persist(&[intent(false)]).unwrap();
        }
        OpenOptions::new().append(true).open(&path).unwrap()
            .write_all(br#"{"sequence":2"#).unwrap();
        let (store, recovered) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
        assert_eq!(recovered, vec![intent(false)]);
        drop(store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("client-cov.lock"));
    }

    #[test]
    fn client_cov_journal_rejects_a_different_station() {
        let path = path("station");
        {
            let (mut store, _) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
            store.persist(&[intent(false)]).unwrap();
        }
        assert!(matches!(
            BacnetClientCovJournalStore::open(&path, "station-b"),
            Err(BacnetClientCovStoreError::StationMismatch)
        ));
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("client-cov.lock"));
    }
}

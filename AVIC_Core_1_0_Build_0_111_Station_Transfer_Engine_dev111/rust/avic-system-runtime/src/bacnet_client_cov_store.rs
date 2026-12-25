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
use std::sync::atomic::{AtomicU64, Ordering};

static COMPACTION_NONCE: AtomicU64 = AtomicU64::new(1);

const MAGIC: &str = "AVIC-BACNET-CLIENT-COV-WAL";
const VERSION: u16 = 1;
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 128 * 1024;
const MAX_RECORDS: u64 = 65_536;
const COMPACT_AT_BYTES: u64 = 8 * 1024 * 1024;
const COMPACT_AT_RECORDS: u64 = 4_096;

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
fn encode_record(
    station_id: &str,
    sequence: u64,
    subscriptions: &[CovDesiredSubscription],
) -> Result<Vec<u8>, BacnetClientCovStoreError> {
    let payload = (sequence, station_id, subscriptions);
    let record = Record {
        sequence,
        station_id: station_id.to_owned(),
        subscriptions: subscriptions.to_vec(),
        checksum: digest(&payload)?,
    };
    let mut encoded =
        serde_json::to_vec(&record).map_err(|_| BacnetClientCovStoreError::Corrupt)?;
    if encoded.len() > MAX_RECORD_BYTES {
        return Err(BacnetClientCovStoreError::LimitExceeded);
    }
    encoded.push(b'\n');
    Ok(encoded)
}

fn open_secure(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    options.open(path)
}

fn compaction_temp_path(path: &Path) -> PathBuf {
    let nonce = COMPACTION_NONCE.fetch_add(1, Ordering::Relaxed);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(
        ".{name}.compact-{}-{nonce}.tmp",
        std::process::id()
    ))
}

fn open_compaction_temp(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    options.open(path)
}

fn sync_parent_directory(path: &Path) -> Result<(), BacnetClientCovStoreError> {
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|value| !value.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| ioerr("sync_parent_directory", error))?;
    }
    #[cfg(windows)]
    {
        let _ = path;
    }
    Ok(())
}

fn atomic_replace(source: &Path, destination: &Path) -> Result<(), BacnetClientCovStoreError> {
    #[cfg(unix)]
    {
        fs::rename(source, destination).map_err(|error| ioerr("atomic_replace", error))?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let source_w: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
        let destination_w: Vec<u16> = destination
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let moved = unsafe {
            MoveFileExW(
                source_w.as_ptr(),
                destination_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved == 0 {
            return Err(ioerr("atomic_replace", std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct BacnetClientCovJournalStore {
    path: PathBuf,
    station_id: String,
    file: File,
    _lock_file: File,
    sequence: u64,
    record_count: u64,
    header_record: Vec<u8>,
    last_record: Option<Vec<u8>>,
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
            lock_file
                .set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|error| ioerr("secure_lock", error))?;
        }
        let file = open_secure(&path).map_err(|error| ioerr("open", error))?;
        if !file
            .metadata()
            .map_err(|error| ioerr("metadata", error))?
            .is_file()
        {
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
            record_count: 0,
            header_record: Vec::new(),
            last_record: None,
        };
        let recovered = store.recover()?;
        Ok((store, recovered))
    }

    fn recover(&mut self) -> Result<Vec<CovDesiredSubscription>, BacnetClientCovStoreError> {
        let len = self
            .file
            .metadata()
            .map_err(|error| ioerr("metadata_recovery", error))?
            .len();
        if len > MAX_FILE_BYTES {
            return Err(BacnetClientCovStoreError::LimitExceeded);
        }
        let mut bytes = Vec::with_capacity(len as usize);
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|error| ioerr("seek_recovery", error))?;
        self.file
            .read_to_end(&mut bytes)
            .map_err(|error| ioerr("read_recovery", error))?;
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            let valid = bytes
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |index| index + 1);
            self.file
                .set_len(valid as u64)
                .map_err(|error| ioerr("truncate_torn_tail", error))?;
            self.file
                .sync_all()
                .map_err(|error| ioerr("sync_truncation", error))?;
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
            let mut encoded =
                serde_json::to_vec(&header).map_err(|_| BacnetClientCovStoreError::Corrupt)?;
            encoded.push(b'\n');
            self.file
                .write_all(&encoded)
                .map_err(|error| ioerr("write_header", error))?;
            self.file
                .sync_all()
                .map_err(|error| ioerr("sync_header", error))?;
            self.header_record = encoded;
            #[cfg(unix)]
            {
                let parent = self
                    .path
                    .parent()
                    .filter(|value| !value.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                File::open(parent)
                    .and_then(|directory| directory.sync_all())
                    .map_err(|error| ioerr("sync_parent", error))?;
            }
            self.file
                .seek(SeekFrom::End(0))
                .map_err(|error| ioerr("seek_append", error))?;
            return Ok(Vec::new());
        }
        let mut lines = bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty());
        let header_line = lines.next().ok_or(BacnetClientCovStoreError::Corrupt)?;
        let header: Header =
            serde_json::from_slice(header_line).map_err(|_| BacnetClientCovStoreError::Corrupt)?;
        let header_tuple = (
            header.kind.as_str(),
            header.magic.as_str(),
            header.version,
            header.station_id.as_str(),
        );
        if header.kind != "header"
            || header.magic != MAGIC
            || header.version != VERSION
            || digest(&header_tuple)? != header.checksum
        {
            return Err(BacnetClientCovStoreError::Corrupt);
        }
        if header.station_id != self.station_id {
            return Err(BacnetClientCovStoreError::StationMismatch);
        }
        self.header_record = header_line
            .iter()
            .copied()
            .chain(std::iter::once(b'\n'))
            .collect();
        let mut latest = Vec::new();
        for line in lines {
            if line.len() > MAX_RECORD_BYTES || self.record_count >= MAX_RECORDS {
                return Err(BacnetClientCovStoreError::LimitExceeded);
            }
            let record: Record =
                serde_json::from_slice(line).map_err(|_| BacnetClientCovStoreError::Corrupt)?;
            let payload = (
                record.sequence,
                record.station_id.as_str(),
                &record.subscriptions,
            );
            if record.sequence != self.sequence + 1
                || record.station_id != self.station_id
                || digest(&payload)? != record.checksum
                || record.subscriptions.len() > 255
            {
                return Err(BacnetClientCovStoreError::Corrupt);
            }
            let mut unique = std::collections::BTreeSet::new();
            if record
                .subscriptions
                .iter()
                .any(|entry| !unique.insert(&entry.key))
            {
                return Err(BacnetClientCovStoreError::Corrupt);
            }
            self.sequence = record.sequence;
            self.record_count += 1;
            self.last_record = Some(line.iter().copied().chain(std::iter::once(b'\n')).collect());
            latest = record.subscriptions;
        }
        self.file
            .seek(SeekFrom::End(0))
            .map_err(|error| ioerr("seek_append", error))?;
        Ok(latest)
    }

    /// Commit a complete desired-state snapshot before any Worker command is dispatched.
    pub fn persist(
        &mut self,
        subscriptions: &[CovDesiredSubscription],
    ) -> Result<(), BacnetClientCovStoreError> {
        if subscriptions.len() > 255 {
            return Err(BacnetClientCovStoreError::LimitExceeded);
        }

        let mut sequence = self
            .sequence
            .checked_add(1)
            .ok_or(BacnetClientCovStoreError::SequenceOverflow)?;
        let mut encoded = encode_record(&self.station_id, sequence, subscriptions)?;
        let mut current = self
            .file
            .metadata()
            .map_err(|error| ioerr("metadata_append", error))?
            .len();

        if current.saturating_add(encoded.len() as u64) > MAX_FILE_BYTES
            || self.record_count >= MAX_RECORDS
        {
            self.compact()?;
            // Compaction renumbers the retained snapshot to sequence 1.
            // Rebuild the pending record against the new sequence space.
            sequence = self
                .sequence
                .checked_add(1)
                .ok_or(BacnetClientCovStoreError::SequenceOverflow)?;
            encoded = encode_record(&self.station_id, sequence, subscriptions)?;
            current = self
                .file
                .metadata()
                .map_err(|error| ioerr("metadata_after_compact", error))?
                .len();
        }

        if current.saturating_add(encoded.len() as u64) > MAX_FILE_BYTES {
            return Err(BacnetClientCovStoreError::LimitExceeded);
        }
        self.file
            .seek(SeekFrom::End(0))
            .map_err(|error| ioerr("seek_append", error))?;
        self.file
            .write_all(&encoded)
            .map_err(|error| ioerr("append", error))?;
        self.file
            .sync_all()
            .map_err(|error| ioerr("sync_record", error))?;
        self.sequence = sequence;
        self.record_count += 1;
        self.last_record = Some(encoded);
        let committed_len = self
            .file
            .metadata()
            .map_err(|error| ioerr("metadata_after_append", error))?
            .len();
        if committed_len >= COMPACT_AT_BYTES || self.record_count >= COMPACT_AT_RECORDS {
            self.compact()?;
        }
        Ok(())
    }

    /// Keep only the header and latest checksummed desired-state snapshot.
    /// The stable sidecar lock remains held across replacement.
    pub fn compact(&mut self) -> Result<(), BacnetClientCovStoreError> {
        if self.header_record.is_empty() {
            return Err(BacnetClientCovStoreError::Corrupt);
        }
        let temp_path = compaction_temp_path(&self.path);
        let result = (|| {
            let mut temp = open_compaction_temp(&temp_path)
                .map_err(|error| ioerr("create_compaction_temp", error))?;
            // Lock the replacement inode before publishing it. On Unix the
            // lock moves with the inode; Windows requires releasing it during
            // MoveFileExW while the stable sidecar lock remains held.
            FileExt::try_lock_exclusive(&temp)
                .map_err(|_| BacnetClientCovStoreError::LockUnavailable)?;
            temp.write_all(&self.header_record)
                .map_err(|error| ioerr("write_compaction_header", error))?;
            let compacted_record = if let Some(last_record) = self.last_record.as_ref() {
                let record_bytes = last_record
                    .strip_suffix(b"\n")
                    .ok_or(BacnetClientCovStoreError::Corrupt)?;
                let mut record: Record = serde_json::from_slice(record_bytes)
                    .map_err(|_| BacnetClientCovStoreError::Corrupt)?;
                // Sequence numbers are local to the retained WAL history. Reset
                // the sole retained snapshot to one so recovery can validate it.
                record.sequence = 1;
                let payload = (
                    record.sequence,
                    record.station_id.as_str(),
                    &record.subscriptions,
                );
                record.checksum = digest(&payload)?;
                let mut encoded =
                    serde_json::to_vec(&record).map_err(|_| BacnetClientCovStoreError::Corrupt)?;
                encoded.push(b'\n');
                if encoded.len() > MAX_RECORD_BYTES + 1 {
                    return Err(BacnetClientCovStoreError::LimitExceeded);
                }
                temp.write_all(&encoded)
                    .map_err(|error| ioerr("write_compaction_snapshot", error))?;
                Some(encoded)
            } else {
                None
            };
            temp.sync_all()
                .map_err(|error| ioerr("sync_compaction_temp", error))?;
            #[cfg(unix)]
            {
                FileExt::unlock(&self.file).map_err(|error| ioerr("unlock_old_journal", error))?;
                if let Err(error) = atomic_replace(&temp_path, &self.path) {
                    let _ = FileExt::try_lock_exclusive(&self.file);
                    return Err(error);
                }
                // Keep the replacement inode locked continuously across rename.
                self.file = temp;
            }
            #[cfg(windows)]
            {
                FileExt::unlock(&temp).map_err(|error| ioerr("unlock_compaction_temp", error))?;
                FileExt::unlock(&self.file).map_err(|error| ioerr("unlock_old_journal", error))?;
                // Windows cannot replace a destination while its journal handle
                // remains open. The stable sidecar lock stays held throughout.
                let placeholder = self
                    ._lock_file
                    .try_clone()
                    .map_err(|error| ioerr("clone_lock_placeholder", error))?;
                let old_journal = std::mem::replace(&mut self.file, placeholder);
                drop(old_journal);
                drop(temp);
                if let Err(error) = atomic_replace(&temp_path, &self.path) {
                    let restored = open_secure(&self.path)
                        .map_err(|restore| ioerr("reopen_after_replace_failure", restore))?;
                    FileExt::try_lock_exclusive(&restored)
                        .map_err(|_| BacnetClientCovStoreError::LockUnavailable)?;
                    self.file = restored;
                    return Err(error);
                }
                let replacement = open_secure(&self.path)
                    .map_err(|error| ioerr("reopen_replaced_journal", error))?;
                FileExt::try_lock_exclusive(&replacement)
                    .map_err(|_| BacnetClientCovStoreError::LockUnavailable)?;
                self.file = replacement;
            }
            self.file
                .seek(SeekFrom::End(0))
                .map_err(|error| ioerr("seek_replaced_journal", error))?;
            self.record_count = if compacted_record.is_some() { 1 } else { 0 };
            self.sequence = if compacted_record.is_some() { 1 } else { 0 };
            self.last_record = compacted_record;
            sync_parent_directory(&self.path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_client_cov::CovKey;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn path(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "avic-client-cov-{label}-{}-{nonce}.wal",
            std::process::id()
        ))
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
            cov_increment: None,
            unsubscribe_requested,
        }
    }

    #[derive(Serialize)]
    struct LegacyDesiredSubscription {
        key: CovKey,
        confirmed: bool,
        lifetime_seconds: u32,
        unsubscribe_requested: bool,
    }

    #[derive(Serialize)]
    struct LegacyRecord {
        sequence: u64,
        station_id: String,
        subscriptions: Vec<LegacyDesiredSubscription>,
        checksum: [u8; 32],
    }

    #[test]
    fn client_cov_journal_accepts_legacy_record_with_original_checksum() {
        let path = path("legacy-checksum");
        {
            let (store, recovered) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
            assert!(recovered.is_empty());
            drop(store);
        }
        let current = intent(false);
        let legacy_subscriptions = vec![LegacyDesiredSubscription {
            key: current.key.clone(),
            confirmed: current.confirmed,
            lifetime_seconds: current.lifetime_seconds,
            unsubscribe_requested: current.unsubscribe_requested,
        }];
        let checksum = digest(&(1u64, "station-a", legacy_subscriptions.as_slice())).unwrap();
        let record = LegacyRecord {
            sequence: 1,
            station_id: "station-a".to_owned(),
            subscriptions: legacy_subscriptions,
            checksum,
        };
        let mut encoded = serde_json::to_vec(&record).unwrap();
        encoded.push(b'\n');
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&encoded)
            .unwrap();

        let (store, recovered) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
        assert_eq!(recovered, vec![current]);
        drop(store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("client-cov.lock"));
    }
    #[test]
    fn client_cov_journal_reopens_latest_desired_state_without_runtime_fences() {
        let path = path("reopen");
        {
            let (mut store, recovered) =
                BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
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
    fn client_cov_journal_persists_configured_increment() {
        let path = path("increment");
        let mut configured = intent(false);
        configured.cov_increment =
            Some(crate::bacnet_client_cov::CovIncrement::new(0.125).unwrap());
        {
            let (mut store, recovered) =
                BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
            assert!(recovered.is_empty());
            store.persist(&[configured.clone()]).unwrap();
        }
        let (store, recovered) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
        assert_eq!(recovered, vec![configured]);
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
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(br#"{"sequence":2"#)
            .unwrap();
        let (store, recovered) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
        assert_eq!(recovered, vec![intent(false)]);
        drop(store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("client-cov.lock"));
    }

    #[test]
    fn client_cov_journal_compacts_to_latest_durable_snapshot_and_reopens() {
        let path = path("compact");
        {
            let (mut store, recovered) =
                BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
            assert!(recovered.is_empty());
            for index in 0..(COMPACT_AT_RECORDS + 8) {
                let mut desired = intent(index % 2 == 1);
                desired.lifetime_seconds = 300 + (index % 100) as u32;
                store.persist(&[desired]).unwrap();
            }
            // The threshold compacts at record 4096; the remaining eight
            // appends are expected history. Force a final compaction before
            // asserting the one-snapshot on-disk representation.
            store.compact().unwrap();
            assert_eq!(store.record_count, 1);
            let compacted_len = fs::metadata(&path).unwrap().len();
            assert!(
                compacted_len < 16 * 1024,
                "unexpected compacted size: {compacted_len}"
            );
            assert!(matches!(
                BacnetClientCovJournalStore::open(&path, "station-a"),
                Err(BacnetClientCovStoreError::LockUnavailable)
            ));
        }
        let (store, recovered) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
        let mut expected = intent(true);
        expected.lifetime_seconds = 300 + ((COMPACT_AT_RECORDS + 7) % 100) as u32;
        assert_eq!(recovered, vec![expected]);
        assert_eq!(store.record_count, 1);
        drop(store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("client-cov.lock"));
    }

    #[test]
    fn client_cov_journal_resequences_append_after_pre_append_compaction() {
        let path = path("pre-append-compact");
        {
            let (mut store, recovered) =
                BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
            assert!(recovered.is_empty());
            store.persist(&[intent(false)]).unwrap();
            store.persist(&[intent(true)]).unwrap();

            // Exercise the pre-append safety compaction branch without
            // writing 65k records; the two persisted records remain valid.
            store.record_count = MAX_RECORDS;
            let mut latest = intent(false);
            latest.lifetime_seconds = 777;
            store.persist(&[latest]).unwrap();
        }

        let (store, recovered) = BacnetClientCovJournalStore::open(&path, "station-a").unwrap();
        let mut expected = intent(false);
        expected.lifetime_seconds = 777;
        assert_eq!(recovered, vec![expected]);
        assert_eq!(store.sequence, 2);
        assert_eq!(store.record_count, 2);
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

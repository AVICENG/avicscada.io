//! Durable Station-owned BACnet priority transition snapshots.

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
#[cfg(unix)]
use std::path::Path;

const MAGIC: &str = "AVIC-BACNET-PRIORITY";
const VERSION: u32 = 1;
const MAX_JOURNAL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    kind: String,
    magic: String,
    version: u32,
    station_id: String,
    checksum: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    sequence: u64,
    station_id: String,
    snapshot: Value,
    checksum: String,
}

fn checksum<T: Serialize>(value: &T) -> Result<String, String> {
    let bytes = serde_json::to_vec(value).map_err(|_| "encode")?;
    Ok(Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub struct BacnetPriorityJournalStore {
    path: PathBuf,
    station_id: String,
    file: File,
    sequence: u64,
}

impl BacnetPriorityJournalStore {
    pub fn open(
        path: impl AsRef<Path>,
        station_id: &str,
    ) -> Result<(Self, Option<Value>), String> {
        let path = path.as_ref().to_path_buf();
        if !path.is_absolute() || station_id.trim().is_empty() || station_id.len() > 128 {
            return Err("invalid configuration".into());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|_| "create parent")?;
        }

        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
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

        let file = options.open(&path).map_err(|_| "open")?;
        if !file.metadata().map_err(|_| "metadata")?.is_file() {
            return Err("not a regular file".into());
        }
        FileExt::try_lock_exclusive(&file).map_err(|_| "lock")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|_| "permissions")?;
        }

        let mut store = Self {
            path,
            station_id: station_id.to_owned(),
            file,
            sequence: 0,
        };
        let length = store.file.metadata().map_err(|_| "metadata")?.len();
        if length > MAX_JOURNAL_BYTES {
            return Err("journal too large".into());
        }
        if length == 0 {
            store.append_header()?;
            return Ok((store, None));
        }

        let mut bytes = Vec::with_capacity(length as usize);
        store
            .file
            .seek(SeekFrom::Start(0))
            .map_err(|_| "seek")?;
        store.file.read_to_end(&mut bytes).map_err(|_| "read")?;
        if !bytes.ends_with(b"\n") {
            let valid = bytes
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map(|index| index + 1)
                .unwrap_or(0);
            store
                .file
                .set_len(valid as u64)
                .map_err(|_| "truncate")?;
            store.file.sync_all().map_err(|_| "sync truncate")?;
            bytes.truncate(valid);
        }

        let mut lines = bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty());
        let header: Header = serde_json::from_slice(lines.next().ok_or("missing header")?)
            .map_err(|_| "header decode")?;
        let header_payload = (
            header.kind.as_str(),
            header.magic.as_str(),
            header.version,
            header.station_id.as_str(),
        );
        if header.kind != "header"
            || header.magic != MAGIC
            || header.version != VERSION
            || header.station_id != station_id
            || checksum(&header_payload)? != header.checksum
        {
            return Err("invalid header".into());
        }

        let mut latest = None;
        for line in lines {
            if line.len() > MAX_RECORD_BYTES {
                return Err("record too large".into());
            }
            let record: Record =
                serde_json::from_slice(line).map_err(|_| "record decode")?;
            let payload = (record.sequence, record.station_id.as_str(), &record.snapshot);
            if record.sequence != store.sequence.checked_add(1).ok_or("sequence overflow")?
                || record.station_id != station_id
                || checksum(&payload)? != record.checksum
            {
                return Err("invalid record".into());
            }
            store.sequence = record.sequence;
            latest = Some(record.snapshot);
        }

        store
            .file
            .seek(SeekFrom::End(0))
            .map_err(|_| "seek append")?;
        Ok((store, latest))
    }

    fn append_header(&mut self) -> Result<(), String> {
        let payload = ("header", MAGIC, VERSION, self.station_id.as_str());
        let header = Header {
            kind: "header".into(),
            magic: MAGIC.into(),
            version: VERSION,
            station_id: self.station_id.clone(),
            checksum: checksum(&payload)?,
        };
        let mut bytes = serde_json::to_vec(&header).map_err(|_| "encode header")?;
        bytes.push(b'\n');
        self.file
            .write_all(&bytes)
            .map_err(|_| "write header")?;
        self.file.sync_all().map_err(|_| "sync header")?;
        self.sync_parent()
    }

    pub fn persist(&mut self, snapshot: &Value) -> Result<(), String> {
        let sequence = self.sequence.checked_add(1).ok_or("sequence overflow")?;
        let payload = (sequence, self.station_id.as_str(), snapshot);
        let record = Record {
            sequence,
            station_id: self.station_id.clone(),
            snapshot: snapshot.clone(),
            checksum: checksum(&payload)?,
        };
        let mut bytes = serde_json::to_vec(&record).map_err(|_| "encode record")?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err("record too large".into());
        }
        bytes.push(b'\n');

        let current = self.file.metadata().map_err(|_| "metadata")?.len();
        if current.saturating_add(bytes.len() as u64) > MAX_JOURNAL_BYTES {
            return Err("journal full; compaction required".into());
        }
        self.file
            .seek(SeekFrom::End(0))
            .map_err(|_| "seek append")?;
        self.file
            .write_all(&bytes)
            .map_err(|_| "write record")?;
        self.file.sync_all().map_err(|_| "sync record")?;
        self.sequence = sequence;
        Ok(())
    }

    fn sync_parent(&self) -> Result<(), String> {
        #[cfg(unix)]
        {
            let parent = self
                .path
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            File::open(parent)
                .and_then(|file| file.sync_all())
                .map_err(|_| "sync parent")?;
        }
        Ok(())
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn journal_path(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "avic-bacnet-priority-{label}-{}-{nonce}.wal",
            std::process::id()
        ))
    }

    #[test]
    fn journal_recovers_the_last_fsynced_station_snapshot() {
        let path = journal_path("recover");
        let snapshot = json!({
            "points": {
                "ahu.supply": {
                    "last_write_level": 10,
                    "in_flight": null,
                    "needs_reconciliation": false
                }
            },
            "next_token": 7
        });

        let (mut store, recovered) = BacnetPriorityJournalStore::open(&path, "station-a")
            .expect("create Station journal");
        assert!(recovered.is_none());
        store.persist(&snapshot).expect("append durable snapshot");
        drop(store);

        let (reopened, recovered) =
            BacnetPriorityJournalStore::open(&path, "station-a").expect("recover journal");
        assert_eq!(recovered, Some(snapshot));
        drop(reopened);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn journal_is_bound_to_its_station_identity() {
        let path = journal_path("identity");
        let (store, _) =
            BacnetPriorityJournalStore::open(&path, "station-a").expect("create journal");
        drop(store);

        assert!(BacnetPriorityJournalStore::open(&path, "station-b").is_err());
        let _ = fs::remove_file(path);
    }
}

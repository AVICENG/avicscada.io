//! Durable Station-owned Point publication WAL.
//! Every accepted Point publication is synced before it becomes visible to readers.
use fs2::FileExt;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAGIC: &str = "AVIC-POINT-PUBLICATION-WAL";
const VERSION: u16 = 1;
const MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 256 * 1024;
const MAX_RECORDS: usize = 1_000_000;
const RECOVERY_MEMORY_TAIL: usize = 65_536;
const MAX_ACK_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointPublicationWalPayload<T> {
    pub event_id: u64,
    pub point_id: String,
    pub point: T,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    kind: String,
    magic: String,
    version: u16,
    station_id: String,
    checksum: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record<T> {
    payload: PointPublicationWalPayload<T>,
    checksum: String,
}
#[derive(Serialize)]
struct RecordRef<'a, T> {
    payload: &'a PointPublicationWalPayload<T>,
    checksum: String,
}
#[derive(Debug)]
pub enum PointPublicationStoreError {
    InvalidConfiguration,
    Io(&'static str, io::Error),
    LockUnavailable,
    Corrupt,
    StationMismatch,
    LimitExceeded,
    SequenceMismatch,
    Poisoned,
}
impl std::fmt::Display for PointPublicationStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Point publication WAL: {self:?}")
    }
}
impl std::error::Error for PointPublicationStoreError {}
fn ioerr(op: &'static str, e: io::Error) -> PointPublicationStoreError {
    PointPublicationStoreError::Io(op, e)
}
fn digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 15) as usize] as char);
    }
    out
}
fn checksum<T: Serialize>(value: &T) -> Result<String, PointPublicationStoreError> {
    serde_json::to_vec(value)
        .map(|v| digest(&v))
        .map_err(|_| PointPublicationStoreError::Corrupt)
}
fn open_file(path: &Path) -> Result<File, PointPublicationStoreError> {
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
    options.open(path).map_err(|e| ioerr("open", e))
}
fn sync_parent(path: &Path) -> Result<(), PointPublicationStoreError> {
    #[cfg(unix)]
    {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| ioerr("sync_parent", e))?;
    }
    #[cfg(windows)]
    {
        let _ = path;
    }
    Ok(())
}

#[cfg(windows)]
fn replace_file_atomic(
    source: &Path,
    destination: &Path,
) -> Result<(), PointPublicationStoreError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let result = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        return Err(ioerr("atomic_replace", io::Error::last_os_error()));
    }
    Ok(())
}
#[cfg(windows)]
struct LockedFileReplaceOperations {
    unlock: &'static str,
    relock: &'static str,
    reopen: &'static str,
}

#[cfg(windows)]
fn replace_locked_file(
    current: &mut File,
    sidecar_lock: &File,
    source: &Path,
    destination: &Path,
    poisoned: &mut bool,
    operations: LockedFileReplaceOperations,
) -> Result<(), PointPublicationStoreError> {
    // The sidecar lock remains held across the rename. Drop the destination
    // handle itself so Windows cannot reject replacement because that handle
    // still references the old file.
    FileExt::unlock(current).map_err(|error| ioerr(operations.unlock, error))?;
    let placeholder = sidecar_lock
        .try_clone()
        .map_err(|error| ioerr("sidecar_lock_clone", error))?;
    let previous = std::mem::replace(current, placeholder);
    drop(previous);

    let reopen_and_lock = || -> Result<File, PointPublicationStoreError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(destination)
            .map_err(|error| ioerr(operations.reopen, error))?;
        FileExt::try_lock_exclusive(&file).map_err(|error| ioerr(operations.relock, error))?;
        Ok(file)
    };

    if let Err(replace_error) = replace_file_atomic(source, destination) {
        match reopen_and_lock() {
            Ok(file) => *current = file,
            Err(_) => {
                *poisoned = true;
                let _ = fs::remove_file(source);
                return Err(PointPublicationStoreError::Poisoned);
            }
        }
        let _ = fs::remove_file(source);
        return Err(replace_error);
    }

    match reopen_and_lock() {
        Ok(file) => {
            *current = file;
            Ok(())
        }
        Err(error) => {
            *poisoned = true;
            Err(error)
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AckRecord {
    consumer_id: String,
    event_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active: Option<bool>,
    checksum: String,
}

#[derive(Debug)]
pub struct PointPublicationJournalStore {
    path: PathBuf,
    station_id: String,
    lock_file: File,
    file: File,
    ack_file: File,
    consumer_acks: BTreeMap<String, u64>,
    last_event_id: u64,
    record_count: usize,
    valid_bytes: u64,
    index: Vec<(u64, u64, u32)>,
    poisoned: bool,
}
impl Drop for PointPublicationJournalStore {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
        let _ = FileExt::unlock(&self.ack_file);
        let _ = FileExt::unlock(&self.lock_file);
    }
}
impl PointPublicationJournalStore {
    pub fn open(
        path: impl AsRef<Path>,
        station_id: &str,
    ) -> Result<
        (Self, Vec<PointPublicationWalPayload<serde_json::Value>>),
        PointPublicationStoreError,
    > {
        let path = path.as_ref().to_path_buf();
        if !path.is_absolute()
            || station_id.is_empty()
            || station_id.len() > 128
            || station_id.bytes().any(|b| b.is_ascii_control())
        {
            return Err(PointPublicationStoreError::InvalidConfiguration);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| ioerr("create_parent", e))?;
        }
        // A stable sidecar lock survives atomic WAL replacement during compaction.
        let lock_path = path.with_extension("lock");
        let lock_file = open_file(&lock_path)?;
        FileExt::try_lock_exclusive(&lock_file)
            .map_err(|_| PointPublicationStoreError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            lock_file
                .set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| ioerr("lock_secure", e))?;
        }
        let file = open_file(&path)?;
        if !file.metadata().map_err(|e| ioerr("metadata", e))?.is_file() {
            return Err(PointPublicationStoreError::InvalidConfiguration);
        }
        FileExt::try_lock_exclusive(&file)
            .map_err(|_| PointPublicationStoreError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| ioerr("secure", e))?;
        }
        let ack_path = path.with_extension("acks");
        let ack_file = open_file(&ack_path)?;
        if !ack_file
            .metadata()
            .map_err(|e| ioerr("ack_metadata", e))?
            .is_file()
        {
            return Err(PointPublicationStoreError::InvalidConfiguration);
        }
        FileExt::try_lock_exclusive(&ack_file)
            .map_err(|_| PointPublicationStoreError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ack_file
                .set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| ioerr("ack_secure", e))?;
        }
        let mut store = Self {
            path,
            station_id: station_id.to_owned(),
            lock_file,
            file,
            ack_file,
            consumer_acks: BTreeMap::new(),
            last_event_id: 0,
            record_count: 0,
            valid_bytes: 0,
            index: Vec::new(),
            poisoned: false,
        };
        let recovered = store.recover()?;
        store.recover_acks()?;
        Ok((store, recovered))
    }
    fn recover(
        &mut self,
    ) -> Result<Vec<PointPublicationWalPayload<serde_json::Value>>, PointPublicationStoreError>
    {
        let len = self
            .file
            .metadata()
            .map_err(|e| ioerr("metadata_recovery", e))?
            .len();
        if len > MAX_FILE_BYTES {
            return Err(PointPublicationStoreError::LimitExceeded);
        }
        if len == 0 {
            let tuple = ("header", MAGIC, VERSION, self.station_id.as_str());
            let header = Header {
                kind: "header".into(),
                magic: MAGIC.into(),
                version: VERSION,
                station_id: self.station_id.clone(),
                checksum: checksum(&tuple)?,
            };
            let mut bytes =
                serde_json::to_vec(&header).map_err(|_| PointPublicationStoreError::Corrupt)?;
            bytes.push(b'\n');
            self.file
                .write_all(&bytes)
                .map_err(|e| ioerr("write_header", e))?;
            self.file.sync_all().map_err(|e| ioerr("sync_header", e))?;
            sync_parent(&self.path)?;
            self.valid_bytes = bytes.len() as u64;
            return Ok(Vec::new());
        }
        let mut bytes = Vec::with_capacity(len as usize);
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|e| ioerr("seek_recovery", e))?;
        self.file
            .read_to_end(&mut bytes)
            .map_err(|e| ioerr("read_recovery", e))?;
        if !bytes.ends_with(b"\n") {
            let valid = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
            self.file
                .set_len(valid as u64)
                .map_err(|e| ioerr("truncate_tail", e))?;
            self.file
                .sync_all()
                .map_err(|e| ioerr("sync_truncate", e))?;
            bytes.truncate(valid);
        }
        let mut lines = bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty());
        let line = lines.next().ok_or(PointPublicationStoreError::Corrupt)?;
        let header: Header =
            serde_json::from_slice(line).map_err(|_| PointPublicationStoreError::Corrupt)?;
        let tuple = (
            header.kind.as_str(),
            header.magic.as_str(),
            header.version,
            header.station_id.as_str(),
        );
        if header.kind != "header"
            || header.magic != MAGIC
            || header.version != VERSION
            || checksum(&tuple)? != header.checksum
        {
            return Err(PointPublicationStoreError::Corrupt);
        }
        if header.station_id != self.station_id {
            return Err(PointPublicationStoreError::StationMismatch);
        }
        let mut recovered = std::collections::VecDeque::new();
        let mut offset = line.len() as u64 + 1;
        for line in lines {
            if line.len() > MAX_RECORD_BYTES || self.record_count >= MAX_RECORDS {
                return Err(PointPublicationStoreError::LimitExceeded);
            }
            let record: Record<serde_json::Value> =
                serde_json::from_slice(line).map_err(|_| PointPublicationStoreError::Corrupt)?;
            if record.payload.event_id == 0
                || record.payload.event_id <= self.last_event_id
                || record.payload.point_id.is_empty()
                || checksum(&record.payload)? != record.checksum
            {
                return Err(PointPublicationStoreError::Corrupt);
            }
            self.index
                .push((record.payload.event_id, offset, line.len() as u32));
            self.last_event_id = record.payload.event_id;
            self.record_count += 1;
            recovered.push_back(record.payload);
            if recovered.len() > RECOVERY_MEMORY_TAIL {
                recovered.pop_front();
            }
            offset = offset.saturating_add(line.len() as u64 + 1);
        }
        self.valid_bytes = bytes.len() as u64;
        self.file
            .seek(SeekFrom::End(0))
            .map_err(|e| ioerr("seek_append", e))?;
        Ok(recovered.into_iter().collect())
    }
    fn recover_acks(&mut self) -> Result<(), PointPublicationStoreError> {
        let len = self
            .ack_file
            .metadata()
            .map_err(|e| ioerr("ack_len", e))?
            .len();
        if len > MAX_ACK_FILE_BYTES {
            return Err(PointPublicationStoreError::LimitExceeded);
        }
        let mut bytes = Vec::with_capacity(len as usize);
        self.ack_file
            .seek(SeekFrom::Start(0))
            .map_err(|e| ioerr("ack_seek", e))?;
        self.ack_file
            .read_to_end(&mut bytes)
            .map_err(|e| ioerr("ack_read", e))?;
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            let valid = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
            self.ack_file
                .set_len(valid as u64)
                .map_err(|e| ioerr("ack_truncate", e))?;
            self.ack_file
                .sync_all()
                .map_err(|e| ioerr("ack_sync_truncate", e))?;
            bytes.truncate(valid);
        }
        for line in bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
            let record: AckRecord =
                serde_json::from_slice(line).map_err(|_| PointPublicationStoreError::Corrupt)?;
            if record.consumer_id.is_empty()
                || record.consumer_id.len() > 256
                || record.event_id > self.last_event_id
            {
                return Err(PointPublicationStoreError::Corrupt);
            }
            let active = record.active.unwrap_or(true);
            if let Some(active) = record.active {
                let tuple = (&record.consumer_id, record.event_id, active);
                if checksum(&tuple)? != record.checksum {
                    return Err(PointPublicationStoreError::Corrupt);
                }
            } else {
                // Backward compatibility with ACK records written before
                // consumer lifecycle tombstones were introduced.
                let tuple = (&record.consumer_id, record.event_id);
                if checksum(&tuple)? != record.checksum {
                    return Err(PointPublicationStoreError::Corrupt);
                }
            }
            if let Some(previous) = self.consumer_acks.get(&record.consumer_id) {
                if record.event_id < *previous {
                    return Err(PointPublicationStoreError::Corrupt);
                }
            }
            if active {
                self.consumer_acks
                    .insert(record.consumer_id, record.event_id);
            } else {
                self.consumer_acks.remove(&record.consumer_id);
            }
        }
        self.ack_file
            .seek(SeekFrom::End(0))
            .map_err(|e| ioerr("ack_seek_end", e))?;
        Ok(())
    }

    fn append_ack(
        &mut self,
        consumer_id: &str,
        event_id: u64,
    ) -> Result<(), PointPublicationStoreError> {
        self.append_ack_state(consumer_id, event_id, true)
    }

    fn append_ack_state(
        &mut self,
        consumer_id: &str,
        event_id: u64,
        active: bool,
    ) -> Result<(), PointPublicationStoreError> {
        let tuple = (consumer_id, event_id, active);
        let record = AckRecord {
            consumer_id: consumer_id.to_owned(),
            event_id,
            active: Some(active),
            checksum: checksum(&tuple)?,
        };
        let mut bytes =
            serde_json::to_vec(&record).map_err(|_| PointPublicationStoreError::Corrupt)?;
        bytes.push(b'\n');
        let len = self
            .ack_file
            .metadata()
            .map_err(|e| ioerr("ack_metadata_append", e))?
            .len();
        if len.saturating_add(bytes.len() as u64) > MAX_ACK_FILE_BYTES {
            self.compact_ack_log()?;
        }
        let len = self
            .ack_file
            .metadata()
            .map_err(|e| ioerr("ack_metadata_append", e))?
            .len();
        if len.saturating_add(bytes.len() as u64) > MAX_ACK_FILE_BYTES {
            return Err(PointPublicationStoreError::LimitExceeded);
        }
        self.ack_file
            .seek(SeekFrom::End(0))
            .map_err(|e| ioerr("ack_seek_append", e))?;
        self.ack_file
            .write_all(&bytes)
            .map_err(|e| ioerr("ack_write", e))?;
        self.ack_file.sync_all().map_err(|e| ioerr("ack_sync", e))?;
        if active {
            self.consumer_acks.insert(consumer_id.to_owned(), event_id);
        } else {
            self.consumer_acks.remove(consumer_id);
        }
        if self
            .ack_file
            .metadata()
            .map_err(|e| ioerr("ack_metadata_after_append", e))?
            .len()
            > 4 * 1024 * 1024
        {
            self.compact_ack_log()?;
        }
        Ok(())
    }

    #[cfg(unix)]
    fn compact_ack_log(&mut self) -> Result<(), PointPublicationStoreError> {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| PointPublicationStoreError::InvalidConfiguration)?
            .as_nanos();
        let ack_path = self.path.with_extension("acks");
        let temp_path = self
            .path
            .with_extension(format!("acks-compact-{}-{nonce}", std::process::id()));
        use std::os::unix::fs::OpenOptionsExt;
        let mut temp = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temp_path)
            .map_err(|e| ioerr("ack_compact_create", e))?;
        for (consumer_id, event_id) in &self.consumer_acks {
            let tuple = (consumer_id.as_str(), *event_id, true);
            let record = AckRecord {
                consumer_id: consumer_id.clone(),
                event_id: *event_id,
                active: Some(true),
                checksum: checksum(&tuple)?,
            };
            let mut bytes =
                serde_json::to_vec(&record).map_err(|_| PointPublicationStoreError::Corrupt)?;
            bytes.push(b'\n');
            temp.write_all(&bytes)
                .map_err(|e| ioerr("ack_compact_write", e))?;
        }
        temp.sync_all().map_err(|e| ioerr("ack_compact_sync", e))?;
        fs::rename(&temp_path, &ack_path).map_err(|e| ioerr("ack_compact_rename", e))?;
        sync_parent(&ack_path)?;
        self.ack_file = temp;
        Ok(())
    }

    #[cfg(windows)]
    fn compact_ack_log(&mut self) -> Result<(), PointPublicationStoreError> {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| PointPublicationStoreError::InvalidConfiguration)?
            .as_nanos();
        let ack_path = self.path.with_extension("acks");
        let temp_path = self
            .path
            .with_extension(format!("acks-compact-{}-{nonce}", std::process::id()));
        use std::os::windows::fs::OpenOptionsExt;
        let mut temp = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .custom_flags(0x0020_0000)
            .open(&temp_path)
            .map_err(|e| ioerr("ack_compact_create", e))?;
        for (consumer_id, event_id) in &self.consumer_acks {
            let tuple = (consumer_id.as_str(), *event_id, true);
            let record = AckRecord {
                consumer_id: consumer_id.clone(),
                event_id: *event_id,
                active: Some(true),
                checksum: checksum(&tuple)?,
            };
            let mut bytes =
                serde_json::to_vec(&record).map_err(|_| PointPublicationStoreError::Corrupt)?;
            bytes.push(b'\n');
            temp.write_all(&bytes)
                .map_err(|e| ioerr("ack_compact_write", e))?;
        }
        temp.sync_all().map_err(|e| ioerr("ack_compact_sync", e))?;
        FileExt::try_lock_exclusive(&temp)
            .map_err(|_| PointPublicationStoreError::LockUnavailable)?;
        FileExt::unlock(&temp).map_err(|e| ioerr("ack_compact_temp_unlock", e))?;
        drop(temp);
        replace_locked_file(
            &mut self.ack_file,
            &self.lock_file,
            &temp_path,
            &ack_path,
            &mut self.poisoned,
            LockedFileReplaceOperations {
                unlock: "ack_compact_unlock",
                relock: "ack_compact_relock",
                reopen: "ack_compact_reopen",
            },
        )?;
        Ok(())
    }

    /// Register a stable Station History consumer. Existing durable cursors win;
    /// a new consumer starts at the archive cursor supplied by the API.
    pub fn register_consumer(
        &mut self,
        consumer_id: &str,
        initial_cursor: u64,
    ) -> Result<u64, PointPublicationStoreError> {
        if consumer_id.is_empty()
            || consumer_id.len() > 256
            || consumer_id.bytes().any(|byte| byte.is_ascii_control())
            || initial_cursor > self.last_event_id
        {
            return Err(PointPublicationStoreError::InvalidConfiguration);
        }
        if let Some(cursor) = self.consumer_acks.get(consumer_id) {
            return Ok(*cursor);
        }
        self.append_ack(consumer_id, initial_cursor)?;
        Ok(initial_cursor)
    }

    /// Persist the consumer acknowledgement only after its archive has synced.
    pub fn acknowledge_consumer(
        &mut self,
        consumer_id: &str,
        event_id: u64,
    ) -> Result<(), PointPublicationStoreError> {
        let current = self
            .consumer_acks
            .get(consumer_id)
            .copied()
            .ok_or(PointPublicationStoreError::InvalidConfiguration)?;
        if event_id < current || event_id > self.last_event_id {
            return Err(PointPublicationStoreError::SequenceMismatch);
        }
        if event_id > current {
            self.append_ack(consumer_id, event_id)?;
        }
        Ok(())
    }

    /// Permanently retire a History consumer. The tombstone is durable and
    /// replayed before compaction, so a deleted consumer cannot pin the WAL.
    pub fn unregister_consumer(
        &mut self,
        consumer_id: &str,
    ) -> Result<bool, PointPublicationStoreError> {
        let Some(cursor) = self.consumer_acks.get(consumer_id).copied() else {
            return Ok(false);
        };
        self.append_ack_state(consumer_id, cursor, false)?;
        Ok(true)
    }

    pub fn registered_consumers(&self) -> Vec<(String, u64)> {
        self.consumer_acks
            .iter()
            .map(|(id, cursor)| (id.clone(), *cursor))
            .collect()
    }

    pub fn minimum_consumer_ack(&self) -> Option<u64> {
        self.consumer_acks.values().copied().min()
    }

    /// Atomically discard only the WAL prefix acknowledged by every registered
    /// History consumer. A stable sidecar lock serializes open/compact across rename.
    #[cfg(unix)]
    pub fn compact_acknowledged(&mut self) -> Result<bool, PointPublicationStoreError> {
        let Some(minimum_ack) = self.minimum_consumer_ack() else {
            return Ok(false);
        };
        let acknowledged = self
            .index
            .partition_point(|(event_id, _, _)| *event_id <= minimum_ack);
        // Retain the newest acknowledged record as a sequence checkpoint so
        // recovery can restore last_event_id even when every consumer caught up.
        let prefix = acknowledged.saturating_sub(1);
        if prefix == 0 || (prefix < 4096 && prefix.saturating_mul(2) < self.index.len()) {
            return Ok(false);
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| PointPublicationStoreError::InvalidConfiguration)?
            .as_nanos();
        let temp_path = self
            .path
            .with_extension(format!("compact-{}-{nonce}", std::process::id()));
        use std::os::unix::fs::OpenOptionsExt;
        let mut temp = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temp_path)
            .map_err(|e| ioerr("compact_create", e))?;
        FileExt::try_lock_exclusive(&temp)
            .map_err(|_| PointPublicationStoreError::LockUnavailable)?;
        let tuple = ("header", MAGIC, VERSION, self.station_id.as_str());
        let header = Header {
            kind: "header".into(),
            magic: MAGIC.into(),
            version: VERSION,
            station_id: self.station_id.clone(),
            checksum: checksum(&tuple)?,
        };
        let mut header_bytes =
            serde_json::to_vec(&header).map_err(|_| PointPublicationStoreError::Corrupt)?;
        header_bytes.push(b'\n');
        temp.write_all(&header_bytes)
            .map_err(|e| ioerr("compact_header", e))?;
        let mut new_index = Vec::with_capacity(self.index.len() - prefix);
        let mut new_bytes = header_bytes.len() as u64;
        for (event_id, offset, length) in self.index.iter().copied().skip(prefix) {
            let mut line = vec![0u8; length as usize];
            self.file
                .seek(SeekFrom::Start(offset))
                .map_err(|e| ioerr("compact_seek", e))?;
            self.file
                .read_exact(&mut line)
                .map_err(|e| ioerr("compact_read", e))?;
            let record: Record<serde_json::Value> =
                serde_json::from_slice(&line).map_err(|_| PointPublicationStoreError::Corrupt)?;
            if record.payload.event_id != event_id || checksum(&record.payload)? != record.checksum
            {
                return Err(PointPublicationStoreError::Corrupt);
            }
            temp.write_all(&line)
                .and_then(|_| temp.write_all(b"\n"))
                .map_err(|e| ioerr("compact_record", e))?;
            new_index.push((event_id, new_bytes, length));
            new_bytes = new_bytes.saturating_add(length as u64 + 1);
        }
        temp.sync_all().map_err(|e| ioerr("compact_sync", e))?;
        fs::rename(&temp_path, &self.path).map_err(|e| ioerr("compact_rename", e))?;
        sync_parent(&self.path)?;
        self.file = temp;
        self.index = new_index;
        self.record_count = self.index.len();
        self.valid_bytes = new_bytes;
        Ok(true)
    }

    #[cfg(windows)]
    pub fn compact_acknowledged(&mut self) -> Result<bool, PointPublicationStoreError> {
        let Some(minimum_ack) = self.minimum_consumer_ack() else {
            return Ok(false);
        };
        let acknowledged = self
            .index
            .partition_point(|(event_id, _, _)| *event_id <= minimum_ack);
        let prefix = acknowledged.saturating_sub(1);
        if prefix == 0 || (prefix < 4096 && prefix.saturating_mul(2) < self.index.len()) {
            return Ok(false);
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| PointPublicationStoreError::InvalidConfiguration)?
            .as_nanos();
        let temp_path = self
            .path
            .with_extension(format!("compact-{}-{nonce}", std::process::id()));
        use std::os::windows::fs::OpenOptionsExt;
        let mut temp = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .custom_flags(0x0020_0000)
            .open(&temp_path)
            .map_err(|e| ioerr("compact_create", e))?;
        FileExt::try_lock_exclusive(&temp)
            .map_err(|_| PointPublicationStoreError::LockUnavailable)?;
        let tuple = ("header", MAGIC, VERSION, self.station_id.as_str());
        let header = Header {
            kind: "header".into(),
            magic: MAGIC.into(),
            version: VERSION,
            station_id: self.station_id.clone(),
            checksum: checksum(&tuple)?,
        };
        let mut header_bytes =
            serde_json::to_vec(&header).map_err(|_| PointPublicationStoreError::Corrupt)?;
        header_bytes.push(b'\n');
        temp.write_all(&header_bytes)
            .map_err(|e| ioerr("compact_header", e))?;
        let mut new_index = Vec::with_capacity(self.index.len() - prefix);
        let mut new_bytes = header_bytes.len() as u64;
        for (event_id, offset, length) in self.index.iter().copied().skip(prefix) {
            let mut line = vec![0u8; length as usize];
            self.file
                .seek(SeekFrom::Start(offset))
                .map_err(|e| ioerr("compact_seek", e))?;
            self.file
                .read_exact(&mut line)
                .map_err(|e| ioerr("compact_read", e))?;
            let record: Record<serde_json::Value> =
                serde_json::from_slice(&line).map_err(|_| PointPublicationStoreError::Corrupt)?;
            if record.payload.event_id != event_id || checksum(&record.payload)? != record.checksum
            {
                return Err(PointPublicationStoreError::Corrupt);
            }
            temp.write_all(&line)
                .and_then(|_| temp.write_all(b"\n"))
                .map_err(|e| ioerr("compact_record", e))?;
            new_index.push((event_id, new_bytes, length));
            new_bytes = new_bytes.saturating_add(length as u64 + 1);
        }
        temp.sync_all().map_err(|e| ioerr("compact_sync", e))?;
        FileExt::unlock(&temp).map_err(|e| ioerr("compact_temp_unlock", e))?;
        drop(temp);
        replace_locked_file(
            &mut self.file,
            &self.lock_file,
            &temp_path,
            &self.path,
            &mut self.poisoned,
            LockedFileReplaceOperations {
                unlock: "compact_unlock",
                relock: "compact_relock",
                reopen: "compact_reopen",
            },
        )?;
        self.index = new_index;
        self.record_count = self.index.len();
        self.valid_bytes = new_bytes;
        Ok(true)
    }

    pub fn last_event_id(&self) -> u64 {
        self.last_event_id
    }
    pub fn append<T: Serialize>(
        &mut self,
        payload: &PointPublicationWalPayload<T>,
    ) -> Result<(), PointPublicationStoreError> {
        if self.poisoned {
            return Err(PointPublicationStoreError::Poisoned);
        }
        if payload.event_id <= self.last_event_id || payload.point_id.is_empty() {
            return Err(PointPublicationStoreError::SequenceMismatch);
        }
        if self.record_count >= MAX_RECORDS {
            return Err(PointPublicationStoreError::LimitExceeded);
        }
        let checksum_payload = PointPublicationWalPayload {
            event_id: payload.event_id,
            point_id: payload.point_id.clone(),
            point: serde_json::to_value(&payload.point)
                .map_err(|_| PointPublicationStoreError::Corrupt)?,
        };
        let record = RecordRef {
            payload,
            checksum: checksum(&checksum_payload)?,
        };
        let mut bytes =
            serde_json::to_vec(&record).map_err(|_| PointPublicationStoreError::Corrupt)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(PointPublicationStoreError::LimitExceeded);
        }
        bytes.push(b'\n');
        if self.valid_bytes.saturating_add(bytes.len() as u64) > MAX_FILE_BYTES {
            return Err(PointPublicationStoreError::LimitExceeded);
        }
        let start = self.valid_bytes;
        let write_result = self
            .file
            .seek(SeekFrom::Start(start))
            .and_then(|_| self.file.write_all(&bytes))
            .and_then(|_| self.file.sync_all());
        if let Err(error) = write_result {
            if self
                .file
                .set_len(start)
                .and_then(|_| self.file.sync_all())
                .is_err()
            {
                self.poisoned = true;
            }
            return Err(ioerr("append_sync", error));
        }
        self.index
            .push((payload.event_id, start, (bytes.len() - 1) as u32));
        self.valid_bytes += bytes.len() as u64;
        self.record_count += 1;
        self.last_event_id = payload.event_id;
        Ok(())
    }

    /// Read a bounded page directly from the durable WAL. This lets History
    /// drain events older than the in-memory ring without losing publications.
    pub fn read_after<T: DeserializeOwned + Serialize>(
        &mut self,
        after_event_id: u64,
        limit: usize,
    ) -> Result<Vec<PointPublicationWalPayload<T>>, PointPublicationStoreError> {
        if self.poisoned || limit == 0 || limit > 4096 {
            return Err(PointPublicationStoreError::InvalidConfiguration);
        }
        let entries: Vec<(u64, u64, u32)> = self
            .index
            .iter()
            .copied()
            .filter(|(event_id, _, _)| *event_id > after_event_id)
            .take(limit)
            .collect();
        let mut output = Vec::with_capacity(entries.len());
        for (event_id, offset, length) in entries {
            let mut line = vec![0u8; length as usize];
            self.file
                .seek(SeekFrom::Start(offset))
                .map_err(|e| ioerr("seek_read", e))?;
            self.file
                .read_exact(&mut line)
                .map_err(|e| ioerr("read_record", e))?;
            let record: Record<T> =
                serde_json::from_slice(&line).map_err(|_| PointPublicationStoreError::Corrupt)?;
            if record.payload.event_id != event_id || checksum(&record.payload)? != record.checksum
            {
                return Err(PointPublicationStoreError::Corrupt);
            }
            output.push(record.payload);
        }
        self.file
            .seek(SeekFrom::End(0))
            .map_err(|e| ioerr("restore_append_cursor", e))?;
        Ok(output)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_path(label: &str) -> (PathBuf, PathBuf) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "avic-point-wal-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        (dir.join("point-publications.wal"), dir)
    }

    #[test]
    fn point_publication_wal_recovers_order_and_truncates_torn_tail() {
        let (path, dir) = test_path("recover");
        {
            let (mut store, recovered) =
                PointPublicationJournalStore::open(&path, "station-a").unwrap();
            assert!(recovered.is_empty());
            for (event_id, value) in [(101, 20), (102, 21), (103, 22)] {
                store
                    .append(&PointPublicationWalPayload {
                        event_id,
                        point_id: "zone.temperature".into(),
                        point: json!({"value": value, "quality": "good"}),
                    })
                    .unwrap();
            }
        }
        {
            let mut file = OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(b"{torn").unwrap();
            file.sync_all().unwrap();
        }
        let (mut store, recovered) =
            PointPublicationJournalStore::open(&path, "station-a").unwrap();
        assert_eq!(store.last_event_id(), 103);
        assert_eq!(
            recovered
                .iter()
                .map(|event| event.event_id)
                .collect::<Vec<_>>(),
            vec![101, 102, 103]
        );
        let page: Vec<PointPublicationWalPayload<serde_json::Value>> =
            store.read_after(101, 1).unwrap();
        assert_eq!(
            page.iter().map(|event| event.event_id).collect::<Vec<_>>(),
            vec![102]
        );
        let next: Vec<PointPublicationWalPayload<serde_json::Value>> =
            store.read_after(102, 10).unwrap();
        assert_eq!(
            next.iter().map(|event| event.event_id).collect::<Vec<_>>(),
            vec![103]
        );
        drop(store);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn point_publication_wal_persists_consumer_acks_and_minimum_cursor() {
        let (path, dir) = test_path("consumer-acks");
        {
            let (mut store, _) = PointPublicationJournalStore::open(&path, "station-a").unwrap();
            for event_id in [101, 102, 103] {
                store
                    .append(&PointPublicationWalPayload {
                        event_id,
                        point_id: "zone.temperature".into(),
                        point: json!({"value": event_id}),
                    })
                    .unwrap();
            }
            assert_eq!(store.register_consumer("history-a", 100).unwrap(), 100);
            assert_eq!(store.register_consumer("history-b", 100).unwrap(), 100);
            store.acknowledge_consumer("history-a", 102).unwrap();
            assert_eq!(store.minimum_consumer_ack(), Some(100));
            store.acknowledge_consumer("history-b", 101).unwrap();
            assert_eq!(store.minimum_consumer_ack(), Some(101));
            assert_eq!(store.register_consumer("history-a", 100).unwrap(), 102);
            assert!(store.acknowledge_consumer("history-a", 101).is_err());
        }
        {
            let (mut store, _) = PointPublicationJournalStore::open(&path, "station-a").unwrap();
            assert_eq!(store.minimum_consumer_ack(), Some(101));
            assert_eq!(store.register_consumer("history-a", 100).unwrap(), 102);
            store.acknowledge_consumer("history-b", 103).unwrap();
            assert_eq!(store.minimum_consumer_ack(), Some(102));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn point_publication_wal_recovers_legacy_ack_records_without_lifecycle_field() {
        let (path, dir) = test_path("legacy-ack");
        {
            let (mut store, _) = PointPublicationJournalStore::open(&path, "station-a").unwrap();
            store
                .append(&PointPublicationWalPayload {
                    event_id: 101,
                    point_id: "zone.temperature".into(),
                    point: json!({"value": 21}),
                })
                .unwrap();
        }
        let ack_path = path.with_extension("acks");
        let tuple = ("history-legacy", 101u64);
        let record = json!({
            "consumer_id": "history-legacy",
            "event_id": 101,
            "checksum": checksum(&tuple).unwrap(),
        });
        let mut bytes = serde_json::to_vec(&record).unwrap();
        bytes.push(b'\n');
        std::fs::write(&ack_path, bytes).unwrap();
        let (store, _) = PointPublicationJournalStore::open(&path, "station-a").unwrap();
        assert_eq!(
            store.registered_consumers(),
            vec![("history-legacy".to_owned(), 101)]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn retired_history_consumer_tombstone_survives_restart_and_unpins_wal() {
        let (path, dir) = test_path("retire-consumer");
        {
            let (mut store, _) = PointPublicationJournalStore::open(&path, "station-a").unwrap();
            for event_id in [101, 102, 103] {
                store
                    .append(&PointPublicationWalPayload {
                        event_id,
                        point_id: "zone.temperature".into(),
                        point: json!({"value": event_id}),
                    })
                    .unwrap();
            }
            store.register_consumer("history-a", 100).unwrap();
            store.register_consumer("history-b", 100).unwrap();
            store.acknowledge_consumer("history-a", 103).unwrap();
            assert_eq!(store.minimum_consumer_ack(), Some(100));
            assert!(store.unregister_consumer("history-b").unwrap());
            assert!(!store.unregister_consumer("history-b").unwrap());
            assert_eq!(store.minimum_consumer_ack(), Some(103));
            assert!(store.compact_acknowledged().unwrap());
        }
        {
            let (mut store, recovered) =
                PointPublicationJournalStore::open(&path, "station-a").unwrap();
            assert_eq!(store.minimum_consumer_ack(), Some(103));
            assert_eq!(
                store.registered_consumers(),
                vec![("history-a".to_owned(), 103)]
            );
            assert_eq!(
                recovered
                    .iter()
                    .map(|event| event.event_id)
                    .collect::<Vec<_>>(),
                vec![103]
            );
            assert_eq!(store.register_consumer("history-b", 103).unwrap(), 103);
            assert_eq!(store.minimum_consumer_ack(), Some(103));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn point_publication_wal_compacts_only_fully_acknowledged_prefix() {
        let (path, dir) = test_path("compact");
        {
            let (mut store, _) = PointPublicationJournalStore::open(&path, "station-a").unwrap();
            for event_id in [101, 102, 103] {
                store
                    .append(&PointPublicationWalPayload {
                        event_id,
                        point_id: "zone.temperature".into(),
                        point: json!({"value": event_id}),
                    })
                    .unwrap();
            }
            store.register_consumer("history-a", 100).unwrap();
            store.register_consumer("history-b", 100).unwrap();
            store.acknowledge_consumer("history-a", 103).unwrap();
            assert!(!store.compact_acknowledged().unwrap());
            store.acknowledge_consumer("history-b", 103).unwrap();
            assert!(store.compact_acknowledged().unwrap());
            assert_eq!(store.last_event_id(), 103);
            let pending: Vec<PointPublicationWalPayload<serde_json::Value>> =
                store.read_after(103, 10).unwrap();
            assert!(pending.is_empty());
            store
                .append(&PointPublicationWalPayload {
                    event_id: 104,
                    point_id: "zone.temperature".into(),
                    point: json!({"value": 104}),
                })
                .unwrap();
        }
        {
            let (mut store, recovered) =
                PointPublicationJournalStore::open(&path, "station-a").unwrap();
            assert_eq!(store.last_event_id(), 104);
            assert_eq!(
                recovered
                    .iter()
                    .map(|event| event.event_id)
                    .collect::<Vec<_>>(),
                vec![103, 104]
            );
            let pending: Vec<PointPublicationWalPayload<serde_json::Value>> =
                store.read_after(103, 10).unwrap();
            assert_eq!(
                pending
                    .iter()
                    .map(|event| event.event_id)
                    .collect::<Vec<_>>(),
                vec![104]
            );
            assert_eq!(store.minimum_consumer_ack(), Some(103));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn point_publication_wal_rejects_station_mismatch() {
        let (path, dir) = test_path("identity");
        let (store, _) = PointPublicationJournalStore::open(&path, "station-a").unwrap();
        drop(store);
        assert!(matches!(
            PointPublicationJournalStore::open(&path, "station-b"),
            Err(PointPublicationStoreError::StationMismatch)
        ));
        fs::remove_dir_all(dir).unwrap();
    }
}

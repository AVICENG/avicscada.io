//! Station-owned durable journal for Niagara BACnet DeviceHandler state.
//!
//! Each accepted or denied transition is appended and synced before the Server
//! RPC may return its BACnet response. The journal stores the complete state,
//! audit event and outbox intent in one checksummed record so recovery cannot
//! separate a state transition from its audit or side-effect request.

use avic_engineering_core::bacnet_server_device::{
    BacnetDeviceAuditEvent, BacnetDeviceHandlerState, BacnetDeviceIntent,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAGIC: &str = "AVIC-BACNET-DEVICE-HANDLER-JOURNAL";
const VERSION: u32 = 1;
const MAX_JOURNAL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    magic: String,
    version: u32,
    station_id: String,
    checksum: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordPayload {
    station_id: String,
    state: BacnetDeviceHandlerState,
    audit: BacnetDeviceAuditEvent,
    intent: Option<BacnetDeviceIntent>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    sequence: u64,
    payload: RecordPayload,
    checksum: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetDeviceHandlerStoreError {
    Io { operation: &'static str, kind: io::ErrorKind },
    LockUnavailable,
    NotRegularFile,
    JournalTooLarge,
    RecordTooLarge,
    CorruptRecord,
    UnsupportedVersion,
    StationMismatch,
    GenerationMismatch { expected: u64, received: u64 },
    SequenceExhausted,
    Poisoned,
}

impl std::fmt::Display for BacnetDeviceHandlerStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BACnet DeviceHandler journal error: {self:?}")
    }
}
impl std::error::Error for BacnetDeviceHandlerStoreError {}

fn ioerr(operation: &'static str, error: io::Error) -> BacnetDeviceHandlerStoreError {
    BacnetDeviceHandlerStoreError::Io { operation, kind: error.kind() }
}

fn digest(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn checksum<T: Serialize>(value: &T) -> Result<String, BacnetDeviceHandlerStoreError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
    Ok(digest(&bytes))
}

fn open_file(path: &Path) -> Result<File, BacnetDeviceHandlerStoreError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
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
    options.open(path).map_err(|error| ioerr("open", error))
}

fn sync_parent(path: &Path) -> Result<(), BacnetDeviceHandlerStoreError> {
    #[cfg(unix)]
    {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        File::open(parent).and_then(|file| file.sync_all())
            .map_err(|error| ioerr("sync_parent", error))?;
    }
    #[cfg(windows)]
    let _ = path;
    Ok(())
}

pub struct BacnetDeviceHandlerJournalStore {
    path: PathBuf,
    file: File,
    station_id: String,
    generation: u64,
    sequence: u64,
    state: BacnetDeviceHandlerState,
    poisoned: bool,
}

impl BacnetDeviceHandlerJournalStore {
    pub fn open(
        path: impl AsRef<Path>,
        station_id: &str,
        generation: u64,
    ) -> Result<Self, BacnetDeviceHandlerStoreError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|error| ioerr("create_parent", error))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                    .map_err(|error| ioerr("secure_parent", error))?;
            }
        }
        let file = open_file(&path)?;
        if !file.metadata().map_err(|error| ioerr("metadata", error))?.is_file() {
            return Err(BacnetDeviceHandlerStoreError::NotRegularFile);
        }
        FileExt::try_lock_exclusive(&file)
            .map_err(|_| BacnetDeviceHandlerStoreError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|error| ioerr("secure_file", error))?;
        }

        let mut store = Self {
            path, file, station_id: station_id.to_owned(), generation,
            sequence: 0, state: BacnetDeviceHandlerState::new(generation), poisoned: false,
        };
        let length = store.file.metadata().map_err(|error| ioerr("metadata_locked", error))?.len();
        if length > MAX_JOURNAL_BYTES {
            return Err(BacnetDeviceHandlerStoreError::JournalTooLarge);
        }
        if length == 0 {
            store.append_header()?;
            sync_parent(&store.path)?;
            return Ok(store);
        }

        let mut bytes = Vec::with_capacity(length as usize);
        store.file.seek(SeekFrom::Start(0)).map_err(|error| ioerr("seek_recovery", error))?;
        store.file.read_to_end(&mut bytes).map_err(|error| ioerr("read_recovery", error))?;
        if !bytes.ends_with(b"\n") {
            let valid = bytes.iter().rposition(|byte| *byte == b'\n')
                .map(|index| index + 1).unwrap_or(0);
            store.file.set_len(valid as u64).map_err(|error| ioerr("truncate_torn_tail", error))?;
            store.file.sync_all().map_err(|error| ioerr("sync_torn_tail", error))?;
            bytes.truncate(valid);
        }
        let mut lines = bytes.split(|byte| *byte == b'\n').filter(|line| !line.is_empty());
        let header_line = lines.next().ok_or(BacnetDeviceHandlerStoreError::CorruptRecord)?;
        let header: Header = serde_json::from_slice(header_line)
            .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
        if header.magic != MAGIC || header.station_id != store.station_id
            || checksum(&(header.magic.as_str(), header.version, header.station_id.as_str()))? != header.checksum {
            return Err(BacnetDeviceHandlerStoreError::StationMismatch);
        }
        if header.version != VERSION {
            return Err(BacnetDeviceHandlerStoreError::UnsupportedVersion);
        }
        for line in lines {
            if line.len() > MAX_RECORD_BYTES {
                return Err(BacnetDeviceHandlerStoreError::RecordTooLarge);
            }
            let record: Record = serde_json::from_slice(line)
                .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
            if record.sequence != store.sequence.checked_add(1)
                .ok_or(BacnetDeviceHandlerStoreError::SequenceExhausted)?
                || checksum(&record.payload)? != record.checksum
                || record.payload.station_id != store.station_id
                || record.payload.state.generation != generation
                || record.payload.audit.generation != generation {
                return Err(BacnetDeviceHandlerStoreError::CorruptRecord);
            }
            store.sequence = record.sequence;
            store.state = record.payload.state;
        }
        store.file.seek(SeekFrom::End(0)).map_err(|error| ioerr("seek_append", error))?;
        Ok(store)
    }

    fn append_header(&mut self) -> Result<(), BacnetDeviceHandlerStoreError> {
        let mut header = Header {
            magic: MAGIC.to_owned(), version: VERSION,
            station_id: self.station_id.clone(), checksum: String::new(),
        };
        header.checksum = checksum(&(header.magic.as_str(), header.version, header.station_id.as_str()))?;
        let mut bytes = serde_json::to_vec(&header)
            .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
        bytes.push(b'\n');
        self.file.write_all(&bytes).and_then(|_| self.file.sync_all())
            .map_err(|error| ioerr("write_header", error))
    }

    pub fn state(&self) -> &BacnetDeviceHandlerState {
        &self.state
    }

    pub fn commit(
        &mut self,
        state: &BacnetDeviceHandlerState,
        audit: &BacnetDeviceAuditEvent,
        intent: Option<BacnetDeviceIntent>,
    ) -> Result<(), BacnetDeviceHandlerStoreError> {
        if self.poisoned { return Err(BacnetDeviceHandlerStoreError::Poisoned); }
        if state.generation != self.generation || audit.generation != self.generation {
            return Err(BacnetDeviceHandlerStoreError::GenerationMismatch {
                expected: self.generation,
                received: state.generation.max(audit.generation),
            });
        }
        let payload = RecordPayload {
            station_id: self.station_id.clone(), state: state.clone(),
            audit: audit.clone(), intent,
        };
        let sequence = self.sequence.checked_add(1)
            .ok_or(BacnetDeviceHandlerStoreError::SequenceExhausted)?;
        let mut record = Record { sequence, payload, checksum: String::new() };
        record.checksum = checksum(&record.payload)?;
        let mut bytes = serde_json::to_vec(&record)
            .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(BacnetDeviceHandlerStoreError::RecordTooLarge);
        }
        bytes.push(b'\n');
        let result = self.file.seek(SeekFrom::End(0))
            .and_then(|_| self.file.write_all(&bytes))
            .and_then(|_| self.file.sync_all());
        if let Err(error) = result {
            self.poisoned = true;
            return Err(ioerr("append_sync", error));
        }
        self.sequence = sequence;
        self.state = state.clone();
        Ok(())
    }

    pub fn activate_generation(
        &mut self,
        generation: u64,
        audit: &BacnetDeviceAuditEvent,
    ) -> Result<(), BacnetDeviceHandlerStoreError> {
        if generation <= self.generation {
            return Err(BacnetDeviceHandlerStoreError::GenerationMismatch {
                expected: self.generation.saturating_add(1), received: generation,
            });
        }
        let mut next = self.state.clone();
        next.activate_generation(generation)
            .map_err(|_| BacnetDeviceHandlerStoreError::GenerationMismatch {
                expected: self.generation.saturating_add(1), received: generation,
            })?;
        let payload = RecordPayload {
            station_id: self.station_id.clone(), state: next.clone(),
            audit: audit.clone(), intent: None,
        };
        if audit.generation != generation {
            return Err(BacnetDeviceHandlerStoreError::GenerationMismatch {
                expected: generation, received: audit.generation,
            });
        }
        let sequence = self.sequence.checked_add(1)
            .ok_or(BacnetDeviceHandlerStoreError::SequenceExhausted)?;
        let mut record = Record { sequence, payload, checksum: String::new() };
        record.checksum = checksum(&record.payload)?;
        let mut bytes = serde_json::to_vec(&record)
            .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
        bytes.push(b'\n');
        self.file.seek(SeekFrom::End(0)).and_then(|_| self.file.write_all(&bytes))
            .and_then(|_| self.file.sync_all()).map_err(|error| {
                self.poisoned = true;
                ioerr("generation_sync", error)
            })?;
        self.generation = generation;
        self.sequence = sequence;
        self.state = next;
        Ok(())
    }
}

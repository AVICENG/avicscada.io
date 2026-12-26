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
    settled_intent_sequence: Option<u64>,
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
    Io {
        operation: &'static str,
        kind: io::ErrorKind,
    },
    LockUnavailable,
    NotRegularFile,
    JournalTooLarge,
    RecordTooLarge,
    CorruptRecord,
    UnsupportedVersion,
    StationMismatch,
    GenerationMismatch {
        expected: u64,
        received: u64,
    },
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
    BacnetDeviceHandlerStoreError::Io {
        operation,
        kind: error.kind(),
    }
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
    let bytes =
        serde_json::to_vec(value).map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
    Ok(digest(&bytes))
}

fn open_file(path: &Path) -> Result<File, BacnetDeviceHandlerStoreError> {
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
    options.open(path).map_err(|error| ioerr("open", error))
}

fn sync_parent(path: &Path) -> Result<(), BacnetDeviceHandlerStoreError> {
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        File::open(parent)
            .and_then(|file| file.sync_all())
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
    pending_intents: Vec<(u64, BacnetDeviceIntent)>,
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
                let metadata =
                    fs::symlink_metadata(parent).map_err(|error| ioerr("inspect_parent", error))?;
                if !metadata.is_dir() || metadata.file_type().is_symlink() {
                    return Err(BacnetDeviceHandlerStoreError::Io {
                        operation: "secure_parent",
                        kind: io::ErrorKind::PermissionDenied,
                    });
                }
                if metadata.permissions().mode() & 0o077 != 0 {
                    return Err(BacnetDeviceHandlerStoreError::Io {
                        operation: "secure_parent",
                        kind: io::ErrorKind::PermissionDenied,
                    });
                }
            }
        }
        let file = open_file(&path)?;
        if !file
            .metadata()
            .map_err(|error| ioerr("metadata", error))?
            .is_file()
        {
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
            path,
            file,
            station_id: station_id.to_owned(),
            generation,
            sequence: 0,
            state: BacnetDeviceHandlerState::new(generation),
            pending_intents: Vec::new(),
            poisoned: false,
        };
        let length = store
            .file
            .metadata()
            .map_err(|error| ioerr("metadata_locked", error))?
            .len();
        if length > MAX_JOURNAL_BYTES {
            return Err(BacnetDeviceHandlerStoreError::JournalTooLarge);
        }
        if length == 0 {
            store.append_header()?;
            sync_parent(&store.path)?;
            return Ok(store);
        }

        let mut bytes = Vec::with_capacity(length as usize);
        store
            .file
            .seek(SeekFrom::Start(0))
            .map_err(|error| ioerr("seek_recovery", error))?;
        store
            .file
            .read_to_end(&mut bytes)
            .map_err(|error| ioerr("read_recovery", error))?;
        if !bytes.ends_with(b"\n") {
            let valid = bytes
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map(|index| index + 1)
                .unwrap_or(0);
            store
                .file
                .set_len(valid as u64)
                .map_err(|error| ioerr("truncate_torn_tail", error))?;
            store
                .file
                .sync_all()
                .map_err(|error| ioerr("sync_torn_tail", error))?;
            bytes.truncate(valid);
        }
        let mut lines = bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty());
        let header_line = lines
            .next()
            .ok_or(BacnetDeviceHandlerStoreError::CorruptRecord)?;
        let header: Header = serde_json::from_slice(header_line)
            .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
        if header.magic != MAGIC
            || header.station_id != store.station_id
            || checksum(&(
                header.magic.as_str(),
                header.version,
                header.station_id.as_str(),
            ))? != header.checksum
        {
            return Err(BacnetDeviceHandlerStoreError::StationMismatch);
        }
        if header.version != VERSION {
            return Err(BacnetDeviceHandlerStoreError::UnsupportedVersion);
        }
        let mut recovered_generation = generation;
        let mut recovered_any = false;
        for line in lines {
            if line.len() > MAX_RECORD_BYTES {
                return Err(BacnetDeviceHandlerStoreError::RecordTooLarge);
            }
            let record: Record = serde_json::from_slice(line)
                .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
            if record.sequence
                != store
                    .sequence
                    .checked_add(1)
                    .ok_or(BacnetDeviceHandlerStoreError::SequenceExhausted)?
                || checksum(&record.payload)? != record.checksum
                || record.payload.station_id != store.station_id
                || record.payload.state.generation > generation
                || record.payload.state.generation < recovered_generation && recovered_any
                || record.payload.audit.generation != record.payload.state.generation
            {
                return Err(BacnetDeviceHandlerStoreError::CorruptRecord);
            }
            if recovered_any && record.payload.state.generation > recovered_generation {
                store.pending_intents.clear();
            }
            store.sequence = record.sequence;
            recovered_generation = record.payload.state.generation;
            recovered_any = true;
            store.state = record.payload.state;
            if let Some(intent) = record.payload.intent {
                store.pending_intents.push((record.sequence, intent));
            }
            if let Some(settled) = record.payload.settled_intent_sequence {
                store
                    .pending_intents
                    .retain(|(sequence, _)| *sequence != settled);
            }
        }
        if recovered_any {
            store.generation = recovered_generation;
        }
        store
            .file
            .seek(SeekFrom::End(0))
            .map_err(|error| ioerr("seek_append", error))?;
        Ok(store)
    }

    fn append_header(&mut self) -> Result<(), BacnetDeviceHandlerStoreError> {
        let mut header = Header {
            magic: MAGIC.to_owned(),
            version: VERSION,
            station_id: self.station_id.clone(),
            checksum: String::new(),
        };
        header.checksum = checksum(&(
            header.magic.as_str(),
            header.version,
            header.station_id.as_str(),
        ))?;
        let mut bytes = serde_json::to_vec(&header)
            .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
        bytes.push(b'\n');
        self.file
            .write_all(&bytes)
            .and_then(|_| self.file.sync_all())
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
        if self.poisoned {
            return Err(BacnetDeviceHandlerStoreError::Poisoned);
        }
        if state.generation != self.generation || audit.generation != self.generation {
            return Err(BacnetDeviceHandlerStoreError::GenerationMismatch {
                expected: self.generation,
                received: state.generation.max(audit.generation),
            });
        }
        let payload = RecordPayload {
            station_id: self.station_id.clone(),
            state: state.clone(),
            audit: audit.clone(),
            intent: intent.clone(),
            settled_intent_sequence: None,
        };
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or(BacnetDeviceHandlerStoreError::SequenceExhausted)?;
        let mut record = Record {
            sequence,
            payload,
            checksum: String::new(),
        };
        record.checksum = checksum(&record.payload)?;
        let mut bytes = serde_json::to_vec(&record)
            .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(BacnetDeviceHandlerStoreError::RecordTooLarge);
        }
        bytes.push(b'\n');
        let current_len = self
            .file
            .metadata()
            .map_err(|error| ioerr("metadata_append", error))?
            .len();
        if current_len.saturating_add(bytes.len() as u64) > MAX_JOURNAL_BYTES {
            return Err(BacnetDeviceHandlerStoreError::JournalTooLarge);
        }
        let result = self
            .file
            .seek(SeekFrom::End(0))
            .and_then(|_| self.file.write_all(&bytes))
            .and_then(|_| self.file.sync_all());
        if let Err(error) = result {
            self.poisoned = true;
            return Err(ioerr("append_sync", error));
        }
        self.sequence = sequence;
        self.state = state.clone();
        if let Some(intent) = intent {
            self.pending_intents.push((sequence, intent));
        }
        Ok(())
    }

    pub fn activate_generation(
        &mut self,
        generation: u64,
        audit: &BacnetDeviceAuditEvent,
    ) -> Result<(), BacnetDeviceHandlerStoreError> {
        if generation <= self.generation {
            return Err(BacnetDeviceHandlerStoreError::GenerationMismatch {
                expected: self.generation.saturating_add(1),
                received: generation,
            });
        }
        let mut next = self.state.clone();
        next.activate_generation(generation).map_err(|_| {
            BacnetDeviceHandlerStoreError::GenerationMismatch {
                expected: self.generation.saturating_add(1),
                received: generation,
            }
        })?;
        let payload = RecordPayload {
            station_id: self.station_id.clone(),
            state: next.clone(),
            audit: audit.clone(),
            intent: None,
            settled_intent_sequence: None,
        };
        if audit.generation != generation {
            return Err(BacnetDeviceHandlerStoreError::GenerationMismatch {
                expected: generation,
                received: audit.generation,
            });
        }
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or(BacnetDeviceHandlerStoreError::SequenceExhausted)?;
        let mut record = Record {
            sequence,
            payload,
            checksum: String::new(),
        };
        record.checksum = checksum(&record.payload)?;
        let mut bytes = serde_json::to_vec(&record)
            .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
        bytes.push(b'\n');
        let current_len = self
            .file
            .metadata()
            .map_err(|error| ioerr("metadata_generation", error))?
            .len();
        if current_len.saturating_add(bytes.len() as u64) > MAX_JOURNAL_BYTES {
            return Err(BacnetDeviceHandlerStoreError::JournalTooLarge);
        }
        self.file
            .seek(SeekFrom::End(0))
            .and_then(|_| self.file.write_all(&bytes))
            .and_then(|_| self.file.sync_all())
            .map_err(|error| {
                self.poisoned = true;
                ioerr("generation_sync", error)
            })?;
        self.generation = generation;
        self.sequence = sequence;
        self.state = next;
        self.pending_intents.clear();
        Ok(())
    }

    /// Durable outbox view. Consumers must execute each item idempotently and
    /// call acknowledge_intent only after the external operation is committed.
    pub fn pending_intents(&self) -> &[(u64, BacnetDeviceIntent)] {
        &self.pending_intents
    }

    pub fn acknowledge_intent(
        &mut self,
        intent_sequence: u64,
    ) -> Result<(), BacnetDeviceHandlerStoreError> {
        if self.poisoned {
            return Err(BacnetDeviceHandlerStoreError::Poisoned);
        }
        if !self
            .pending_intents
            .iter()
            .any(|(sequence, _)| *sequence == intent_sequence)
        {
            return Err(BacnetDeviceHandlerStoreError::CorruptRecord);
        }
        let audit = BacnetDeviceAuditEvent {
            generation: self.generation,
            principal_id: "station-runtime".to_owned(),
            peer_id: "local".to_owned(),
            operation: "device_intent_settled".to_owned(),
            outcome: "accepted".to_owned(),
            reason: format!("Durable DeviceHandler intent {intent_sequence} settled"),
        };
        let payload = RecordPayload {
            station_id: self.station_id.clone(),
            state: self.state.clone(),
            audit,
            intent: None,
            settled_intent_sequence: Some(intent_sequence),
        };
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or(BacnetDeviceHandlerStoreError::SequenceExhausted)?;
        let mut record = Record {
            sequence,
            payload,
            checksum: String::new(),
        };
        record.checksum = checksum(&record.payload)?;
        let mut bytes = serde_json::to_vec(&record)
            .map_err(|_| BacnetDeviceHandlerStoreError::CorruptRecord)?;
        bytes.push(b'\n');
        self.file
            .seek(SeekFrom::End(0))
            .and_then(|_| self.file.write_all(&bytes))
            .and_then(|_| self.file.sync_all())
            .map_err(|error| {
                self.poisoned = true;
                ioerr("settle_intent_sync", error)
            })?;
        self.sequence = sequence;
        self.pending_intents
            .retain(|(pending, _)| *pending != intent_sequence);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn journal_path() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let directory = std::env::temp_dir().join(format!(
            "avic-bacnet-device-handler-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir(&directory).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        }
        directory.join("device-handler.journal")
    }

    fn audit(generation: u64, operation: &str) -> BacnetDeviceAuditEvent {
        BacnetDeviceAuditEvent {
            generation,
            principal_id: "operator-test".to_owned(),
            peer_id: "127.0.0.1:47808".to_owned(),
            operation: operation.to_owned(),
            outcome: "accepted".to_owned(),
            reason: "test transition".to_owned(),
        }
    }

    #[test]
    fn transition_and_intent_survive_restart_until_explicit_settlement() {
        let path = journal_path();
        let intent_sequence;
        {
            let mut store =
                BacnetDeviceHandlerJournalStore::open(&path, "station-test", 7).unwrap();
            let mut state = store.state().clone();
            state.pending_restart = Some(
                avic_engineering_core::bacnet_server_device::BacnetReinitializeOperation::WarmStart,
            );
            store
                .commit(
                    &state,
                    &audit(7, "device_warm_restart"),
                    Some(BacnetDeviceIntent::WarmRestart),
                )
                .unwrap();
            intent_sequence = store.pending_intents()[0].0;
        }
        {
            let mut recovered =
                BacnetDeviceHandlerJournalStore::open(&path, "station-test", 7).unwrap();
            assert_eq!(recovered.state().pending_restart,
                Some(avic_engineering_core::bacnet_server_device::BacnetReinitializeOperation::WarmStart));
            assert_eq!(
                recovered.pending_intents(),
                &[(intent_sequence, BacnetDeviceIntent::WarmRestart)]
            );
            recovered.acknowledge_intent(intent_sequence).unwrap();
        }
        {
            let recovered =
                BacnetDeviceHandlerJournalStore::open(&path, "station-test", 7).unwrap();
            assert!(recovered.pending_intents().is_empty());
        }
        if let Some(parent) = path.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn recovery_truncates_only_an_incomplete_final_record() {
        use std::io::Write as _;

        let path = journal_path();
        {
            let mut store =
                BacnetDeviceHandlerJournalStore::open(&path, "station-torn-tail", 3).unwrap();
            let mut state = store.state().clone();
            state.communication =
                avic_engineering_core::bacnet_server_device::BacnetDeviceCommunicationState::Disabled {
                    until_unix_ms: None,
                };
            store
                .commit(&state, &audit(3, "device_communication_disable"), None)
                .unwrap();
        }

        let valid_length = fs::metadata(&path).unwrap().len();
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"{\"sequence\":").unwrap();
        file.sync_all().unwrap();
        drop(file);

        let recovered =
            BacnetDeviceHandlerJournalStore::open(&path, "station-torn-tail", 3).unwrap();
        assert_eq!(
            recovered.state().communication,
            avic_engineering_core::bacnet_server_device::BacnetDeviceCommunicationState::Disabled {
                until_unix_ms: None,
            }
        );
        assert_eq!(fs::metadata(&path).unwrap().len(), valid_length);
        drop(recovered);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn generation_change_is_explicit_and_fences_old_device_handler_state() {
        let path = journal_path();
        {
            let store =
                BacnetDeviceHandlerJournalStore::open(&path, "station-generation", 4).unwrap();
            let mut state = store.state().clone();
            state.communication = avic_engineering_core::bacnet_server_device::
                BacnetDeviceCommunicationState::Disabled { until_unix_ms: None };
            drop(store);
            let mut store =
                BacnetDeviceHandlerJournalStore::open(&path, "station-generation", 4).unwrap();
            store
                .commit(&state, &audit(4, "device_communication_disable"), None)
                .unwrap();
        }
        {
            let mut store =
                BacnetDeviceHandlerJournalStore::open(&path, "station-generation", 5).unwrap();
            assert_eq!(store.state().generation, 4);
            store
                .activate_generation(5, &audit(5, "device_generation_activated"))
                .unwrap();
            assert_eq!(store.state().generation, 5);
            assert_eq!(store.state().communication,
                avic_engineering_core::bacnet_server_device::BacnetDeviceCommunicationState::Enabled);
        }
        {
            let recovered =
                BacnetDeviceHandlerJournalStore::open(&path, "station-generation", 5).unwrap();
            assert_eq!(recovered.state().generation, 5);
            assert_eq!(recovered.state().communication,
                avic_engineering_core::bacnet_server_device::BacnetDeviceCommunicationState::Enabled);
        }
        let _ = fs::remove_file(path);
    }
}

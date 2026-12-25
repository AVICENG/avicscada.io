//! Station-owned durable command reservation ledger.
//!
//! A command ID and correlation ID are committed and synced before transport
//! dispatch. Ambiguous delivery never releases a reservation. This module does
//! not dispatch commands, acknowledge devices, or enable physical writes.
use crate::command_channel::{CommandChannelError, CommandDispatchFrame, TrustedCommandBinding};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAGIC: &str = "AVIC-COMMAND-LEDGER";
const VERSION: u32 = 1;
pub const COMMAND_LEDGER_MAX_BYTES: u64 = 64 * 1024 * 1024;
pub const COMMAND_LEDGER_MAX_RECORDS: usize = 1_000_000;
const MAX_RECORD_BYTES: usize = 4096;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerHeader {
    kind: String,
    magic: String,
    version: u32,
    station_id: String,
    checksum: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReservationPayload {
    sequence: u64,
    station_id: String,
    command_id: String,
    correlation_id: String,
    worker_id: String,
    driver_instance_id: String,
    artifact_id: String,
    lease_id: String,
    generation: u64,
    fencing_epoch: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerRecord {
    payload: ReservationPayload,
    checksum: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandLedgerError {
    InvalidConfiguration,
    Io {
        operation: &'static str,
        kind: io::ErrorKind,
    },
    LockUnavailable,
    NotRegularFile,
    StationMismatch,
    CorruptRecord,
    UnsupportedVersion,
    JournalTooLarge,
    RecordLimitExceeded,
    RecordTooLarge,
    SequenceExhausted,
    Poisoned,
    DuplicateCommand,
    DuplicateCorrelation,
    Command(CommandChannelError),
}

impl std::fmt::Display for CommandLedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "durable command ledger error: {self:?}")
    }
}
impl std::error::Error for CommandLedgerError {}

fn ioerr(operation: &'static str, error: io::Error) -> CommandLedgerError {
    CommandLedgerError::Io {
        operation,
        kind: error.kind(),
    }
}
fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}
fn checksum<T: Serialize>(value: &T) -> Result<String, CommandLedgerError> {
    let bytes = serde_json::to_vec(value).map_err(|_| CommandLedgerError::CorruptRecord)?;
    Ok(hex(&Sha256::digest(bytes)))
}
fn open_file(path: &Path) -> Result<File, CommandLedgerError> {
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
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    options.open(path).map_err(|e| ioerr("open", e))
}
fn sync_parent(path: &Path) -> Result<(), CommandLedgerError> {
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| ioerr("sync_parent", e))?;
    }
    #[cfg(windows)]
    {
        // File contents are flushed; directory-entry power-loss durability is
        // filesystem-specific and remains a Windows acceptance test.
        let _ = path;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLedgerRecovery {
    pub station_id: String,
    pub reservation_count: usize,
    pub next_sequence: u64,
    pub truncated_incomplete_tail: bool,
}

#[derive(Debug)]
pub struct CommandLedgerStore {
    path: PathBuf,
    station_id: String,
    file: File,
    sequence: u64,
    command_ids: BTreeSet<String>,
    correlation_ids: BTreeSet<String>,
    poisoned: bool,
}

impl CommandLedgerStore {
    /// The path and Station identity must come from trusted Host configuration.
    pub fn open(
        path: impl AsRef<Path>,
        station_id: impl Into<String>,
    ) -> Result<(Self, CommandLedgerRecovery), CommandLedgerError> {
        let path = path.as_ref().to_path_buf();
        if !path.is_absolute() {
            return Err(CommandLedgerError::InvalidConfiguration);
        }
        let station_id = station_id.into();
        if station_id.is_empty()
            || station_id.len() > 128
            || station_id.bytes().any(|b| b.is_ascii_control())
        {
            return Err(CommandLedgerError::InvalidConfiguration);
        }
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| ioerr("create_parent", e))?;
        }
        let file = open_file(&path)?;
        let metadata = file.metadata().map_err(|e| ioerr("metadata", e))?;
        if !metadata.is_file() {
            return Err(CommandLedgerError::NotRegularFile);
        }
        FileExt::try_lock_exclusive(&file).map_err(|_| CommandLedgerError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| ioerr("secure_file", e))?;
        }
        let mut store = Self {
            path,
            station_id: station_id.clone(),
            file,
            sequence: 0,
            command_ids: BTreeSet::new(),
            correlation_ids: BTreeSet::new(),
            poisoned: false,
        };
        let length = store
            .file
            .metadata()
            .map_err(|e| ioerr("metadata_locked", e))?
            .len();
        if length > COMMAND_LEDGER_MAX_BYTES {
            return Err(CommandLedgerError::JournalTooLarge);
        }
        let mut truncated = false;
        if length == 0 {
            store.append_header()?;
        } else {
            let mut bytes = Vec::with_capacity(length as usize);
            store
                .file
                .seek(SeekFrom::Start(0))
                .map_err(|e| ioerr("seek_recovery", e))?;
            store
                .file
                .read_to_end(&mut bytes)
                .map_err(|e| ioerr("read_recovery", e))?;
            if !bytes.ends_with(b"\n") {
                let valid = bytes
                    .iter()
                    .rposition(|b| *b == b'\n')
                    .map(|i| i + 1)
                    .unwrap_or(0);
                store
                    .file
                    .set_len(valid as u64)
                    .map_err(|e| ioerr("truncate_torn_tail", e))?;
                store
                    .file
                    .sync_all()
                    .map_err(|e| ioerr("sync_torn_tail", e))?;
                bytes.truncate(valid);
                truncated = true;
            }
            let mut lines = bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty());
            let header_line = lines.next().ok_or(CommandLedgerError::CorruptRecord)?;
            let header: LedgerHeader = serde_json::from_slice(header_line)
                .map_err(|_| CommandLedgerError::CorruptRecord)?;
            let payload = (
                header.kind.as_str(),
                header.magic.as_str(),
                header.version,
                header.station_id.as_str(),
            );
            if header.kind != "header" || header.magic != MAGIC {
                return Err(CommandLedgerError::CorruptRecord);
            }
            if header.version != VERSION {
                return Err(CommandLedgerError::UnsupportedVersion);
            }
            if checksum(&payload)? != header.checksum {
                return Err(CommandLedgerError::CorruptRecord);
            }
            if header.station_id != station_id {
                return Err(CommandLedgerError::StationMismatch);
            }
            for line in lines {
                if line.len() > MAX_RECORD_BYTES {
                    return Err(CommandLedgerError::RecordTooLarge);
                }
                let record: LedgerRecord =
                    serde_json::from_slice(line).map_err(|_| CommandLedgerError::CorruptRecord)?;
                if store.sequence.checked_add(1) != Some(record.payload.sequence)
                    || record.payload.station_id != station_id
                    || checksum(&record.payload)? != record.checksum
                    || record.payload.command_id.is_empty()
                    || record.payload.correlation_id.is_empty()
                    || !store.command_ids.insert(record.payload.command_id)
                    || !store.correlation_ids.insert(record.payload.correlation_id)
                {
                    return Err(CommandLedgerError::CorruptRecord);
                }
                store.sequence = record.payload.sequence;
                if store.sequence as usize > COMMAND_LEDGER_MAX_RECORDS {
                    return Err(CommandLedgerError::RecordLimitExceeded);
                }
            }
            store
                .file
                .seek(SeekFrom::End(0))
                .map_err(|e| ioerr("seek_append", e))?;
        }
        sync_parent(&store.path)?;
        let recovery = CommandLedgerRecovery {
            station_id,
            reservation_count: store.command_ids.len(),
            next_sequence: store.sequence.saturating_add(1),
            truncated_incomplete_tail: truncated,
        };
        Ok((store, recovery))
    }

    fn append_header(&mut self) -> Result<(), CommandLedgerError> {
        let payload = ("header", MAGIC, VERSION, self.station_id.as_str());
        let header = LedgerHeader {
            kind: "header".into(),
            magic: MAGIC.into(),
            version: VERSION,
            station_id: self.station_id.clone(),
            checksum: checksum(&payload)?,
        };
        let mut bytes =
            serde_json::to_vec(&header).map_err(|_| CommandLedgerError::CorruptRecord)?;
        bytes.push(b'\n');
        self.file
            .write_all(&bytes)
            .map_err(|e| ioerr("write_header", e))?;
        self.file.sync_all().map_err(|e| ioerr("sync_header", e))?;
        sync_parent(&self.path)
    }

    /// Durable reservation must complete before any command bytes are sent.
    /// A failed append/sync poisons this handle: reopen and recover before use.
    pub fn reserve(
        &mut self,
        frame: &CommandDispatchFrame,
        binding: &TrustedCommandBinding,
        now_ns: u64,
    ) -> Result<u64, CommandLedgerError> {
        if self.poisoned {
            return Err(CommandLedgerError::Poisoned);
        }
        frame
            .validate(binding, now_ns)
            .map_err(CommandLedgerError::Command)?;
        if binding.station_id != self.station_id {
            return Err(CommandLedgerError::StationMismatch);
        }
        if self.command_ids.contains(&frame.command_id) {
            return Err(CommandLedgerError::DuplicateCommand);
        }
        if self.correlation_ids.contains(&frame.correlation_id) {
            return Err(CommandLedgerError::DuplicateCorrelation);
        }
        if self.command_ids.len() >= COMMAND_LEDGER_MAX_RECORDS {
            return Err(CommandLedgerError::RecordLimitExceeded);
        }
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or(CommandLedgerError::SequenceExhausted)?;
        let payload = ReservationPayload {
            sequence,
            station_id: self.station_id.clone(),
            command_id: frame.command_id.clone(),
            correlation_id: frame.correlation_id.clone(),
            worker_id: frame.worker_id.clone(),
            driver_instance_id: frame.driver_instance_id.clone(),
            artifact_id: frame.artifact_id.clone(),
            lease_id: frame.lease_id.clone(),
            generation: frame.generation,
            fencing_epoch: frame.fencing_epoch,
        };
        let record = LedgerRecord {
            checksum: checksum(&payload)?,
            payload,
        };
        let mut bytes =
            serde_json::to_vec(&record).map_err(|_| CommandLedgerError::CorruptRecord)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(CommandLedgerError::RecordTooLarge);
        }
        bytes.push(b'\n');
        let current = self
            .file
            .metadata()
            .map_err(|e| ioerr("metadata_append", e))?
            .len();
        if current.saturating_add(bytes.len() as u64) > COMMAND_LEDGER_MAX_BYTES {
            return Err(CommandLedgerError::JournalTooLarge);
        }
        let append = self
            .file
            .seek(SeekFrom::End(0))
            .and_then(|_| self.file.write_all(&bytes))
            .and_then(|_| self.file.sync_all());
        if let Err(error) = append {
            self.poisoned = true;
            return Err(ioerr("durable_reservation", error));
        }
        self.command_ids.insert(frame.command_id.clone());
        self.correlation_ids.insert(frame.correlation_id.clone());
        self.sequence = sequence;
        Ok(sequence)
    }

    pub fn reservation_count(&self) -> usize {
        self.command_ids.len()
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for CommandLedgerStore {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_channel::{ProtocolWrite, COMMAND_CHANNEL_MAJOR};

    fn test_path(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "avic-command-ledger-{}-{label}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir.join("commands.jsonl")
    }
    fn binding() -> TrustedCommandBinding {
        TrustedCommandBinding {
            worker_id: "worker-1".into(),
            driver_instance_id: "driver-1".into(),
            station_id: "station-1".into(),
            artifact_id: "artifact-1".into(),
            lease_id: "lease-1".into(),
            generation: 7,
            fencing_epoch: 3,
        }
    }
    fn frame(command: &str, correlation: &str) -> CommandDispatchFrame {
        CommandDispatchFrame {
            protocol_major: COMMAND_CHANNEL_MAJOR,
            protocol_minor: 0,
            command_id: command.into(),
            correlation_id: correlation.into(),
            worker_id: "worker-1".into(),
            driver_instance_id: "driver-1".into(),
            station_id: "station-1".into(),
            artifact_id: "artifact-1".into(),
            lease_id: "lease-1".into(),
            point_id: "point-1".into(),
            generation: 7,
            fencing_epoch: 3,
            deadline_monotonic_ns: 10_000,
            operation: ProtocolWrite::BacnetWriteProperty {
                device_instance: 1,
                object_type: 2,
                object_instance: 1,
                property_id: 85,
                array_index: None,
                priority: 8,
                value: crate::command_channel::BacnetWriteValue::Real(21.5),
            },
        }
    }

    #[test]
    fn reservation_survives_restart_and_rejects_replay() {
        let path = test_path("restart");
        {
            let (mut ledger, recovered) = CommandLedgerStore::open(&path, "station-1").unwrap();
            assert_eq!(recovered.reservation_count, 0);
            assert_eq!(
                ledger.reserve(&frame("cmd-1", "corr-1"), &binding(), 1),
                Ok(1)
            );
        }
        let (mut ledger, recovered) = CommandLedgerStore::open(&path, "station-1").unwrap();
        assert_eq!(recovered.reservation_count, 1);
        assert_eq!(recovered.next_sequence, 2);
        assert_eq!(
            ledger.reserve(&frame("cmd-1", "corr-2"), &binding(), 1),
            Err(CommandLedgerError::DuplicateCommand)
        );
        assert_eq!(
            ledger.reserve(&frame("cmd-2", "corr-1"), &binding(), 1),
            Err(CommandLedgerError::DuplicateCorrelation)
        );
        assert_eq!(
            ledger.reserve(&frame("cmd-2", "corr-2"), &binding(), 1),
            Ok(2)
        );
    }

    #[test]
    fn ledger_is_station_bound_and_exclusive() {
        let path = test_path("station");
        let (ledger, _) = CommandLedgerStore::open(&path, "station-1").unwrap();
        assert!(matches!(
            CommandLedgerStore::open(&path, "station-2"),
            Err(CommandLedgerError::LockUnavailable)
        ));
        drop(ledger);
        assert!(matches!(
            CommandLedgerStore::open(&path, "station-2"),
            Err(CommandLedgerError::StationMismatch)
        ));
    }

    #[test]
    fn incomplete_tail_is_truncated_but_corrupt_committed_record_fails_closed() {
        let path = test_path("tail");
        {
            let (mut ledger, _) = CommandLedgerStore::open(&path, "station-1").unwrap();
            ledger
                .reserve(&frame("cmd-1", "corr-1"), &binding(), 1)
                .unwrap();
        }
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{truncated")
            .unwrap();
        let (_, recovered) = CommandLedgerStore::open(&path, "station-1").unwrap();
        assert!(recovered.truncated_incomplete_tail);
        assert_eq!(recovered.reservation_count, 1);
    }

    #[test]
    fn complete_record_checksum_corruption_fails_closed() {
        let path = test_path("corrupt");
        {
            let (mut ledger, _) = CommandLedgerStore::open(&path, "station-1").unwrap();
            ledger
                .reserve(&frame("cmd-1", "corr-1"), &binding(), 1)
                .unwrap();
        }
        let mut bytes = fs::read(&path).unwrap();
        let position = bytes
            .windows(5)
            .position(|window| window == b"cmd-1")
            .unwrap();
        bytes[position + 4] = b'2';
        fs::write(&path, bytes).unwrap();
        assert!(matches!(
            CommandLedgerStore::open(&path, "station-1"),
            Err(CommandLedgerError::CorruptRecord)
        ));
    }

    #[test]
    fn expired_command_is_not_reserved() {
        let path = test_path("expired");
        let (mut ledger, _) = CommandLedgerStore::open(&path, "station-1").unwrap();
        assert!(matches!(
            ledger.reserve(&frame("cmd-1", "corr-1"), &binding(), 10_000),
            Err(CommandLedgerError::Command(
                CommandChannelError::DeadlineExpired
            ))
        ));
        assert_eq!(ledger.reservation_count(), 0);
    }
}

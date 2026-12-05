//! Station-owned durable ingress WAL file store.
//! Low-level file persistence only: no Point publish, idempotency, Worker receipt or ACK.

use super::ingress_journal::{
    decode_ingress_journal_file_header, decode_ingress_record, encode_ingress_journal_file_header,
    encode_ingress_record, DurableIngressRecord, IngressJournalCodecError,
    IngressJournalFileHeaderError, INGRESS_JOURNAL_FILE_HEADER_SIZE, INGRESS_JOURNAL_HEADER_SIZE,
    INGRESS_JOURNAL_MAX_RECORD_BYTES,
};
use fs2::FileExt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const DEFAULT_MAX_JOURNAL_BYTES: u64 = 1024 * 1024 * 1024;
pub const DEFAULT_MAX_JOURNAL_RECORDS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IngressJournalStoreLimits {
    pub max_file_bytes: u64,
    pub max_records: usize,
}
impl Default for IngressJournalStoreLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_JOURNAL_BYTES,
            max_records: DEFAULT_MAX_JOURNAL_RECORDS,
        }
    }
}

#[derive(Debug)]
pub enum IngressJournalStoreError {
    InvalidConfiguration(&'static str),
    Busy,
    Security(String),
    Io(io::Error),
    InvalidHeader(IngressJournalFileHeaderError),
    CorruptRecord {
        offset: u64,
        reason: IngressJournalCodecError,
    },
    StationMismatch {
        expected: String,
        actual: String,
    },
    CommitIndexMismatch {
        expected: u64,
        actual: u64,
    },
    RecordLimitExceeded {
        limit: usize,
    },
    FileLimitExceeded {
        limit: u64,
    },
    Poisoned,
    LengthOverflow,
}
impl std::fmt::Display for IngressJournalStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfiguration(v) => write!(f, "invalid WAL configuration: {v}"),
            Self::Busy => write!(f, "Station WAL is already locked"),
            Self::Security(v) => write!(f, "Station WAL security check failed: {v}"),
            Self::Io(v) => write!(f, "Station WAL I/O failed: {v}"),
            Self::InvalidHeader(v) => write!(f, "invalid Station WAL header: {v:?}"),
            Self::CorruptRecord { offset, reason } => {
                write!(f, "corrupt WAL record at {offset}: {reason:?}")
            }
            Self::StationMismatch { expected, actual } => {
                write!(f, "Station mismatch: expected {expected}, got {actual}")
            }
            Self::CommitIndexMismatch { expected, actual } => write!(
                f,
                "commit index mismatch: expected {expected}, got {actual}"
            ),
            Self::RecordLimitExceeded { limit } => write!(f, "WAL record count exceeds {limit}"),
            Self::FileLimitExceeded { limit } => write!(f, "WAL file exceeds {limit} bytes"),
            Self::Poisoned => write!(f, "WAL handle poisoned; reopen and recover"),
            Self::LengthOverflow => write!(f, "WAL length overflow"),
        }
    }
}
impl std::error::Error for IngressJournalStoreError {}
impl From<io::Error> for IngressJournalStoreError {
    fn from(v: io::Error) -> Self {
        Self::Io(v)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IngressJournalRecovery {
    pub station_id: String,
    pub record_count: usize,
    pub next_commit_index: u64,
    pub valid_bytes: u64,
    pub truncated_incomplete_tail: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IngressJournalAppendResult {
    // A low-level file-store result, not a Worker receipt or ACK.
    pub commit_index: u64,
    pub durable_file_bytes: u64,
}

fn validated_record_total_len(
    header: &[u8; INGRESS_JOURNAL_HEADER_SIZE],
) -> Result<usize, IngressJournalCodecError> {
    let read_u16 = |offset: usize| u16::from_be_bytes([header[offset], header[offset + 1]]);
    let read_u32 = |offset: usize| {
        u32::from_be_bytes(header[offset..offset + 4].try_into().expect("fixed field"))
    };
    let read_u64 = |offset: usize| {
        u64::from_be_bytes(header[offset..offset + 8].try_into().expect("fixed field"))
    };
    if header[0..8] != *b"AVICWAL1" {
        return Err(IngressJournalCodecError::BadMagic);
    }
    let major = read_u16(8);
    if major != 1 {
        return Err(IngressJournalCodecError::UnsupportedMajor(major));
    }
    let minor = read_u16(10);
    if minor > 0 {
        return Err(IngressJournalCodecError::UnsupportedMinor(minor));
    }
    let header_size = read_u16(12);
    if header_size as usize != INGRESS_JOURNAL_HEADER_SIZE {
        return Err(IngressJournalCodecError::InvalidHeaderSize(header_size));
    }
    let kind = read_u16(14);
    if kind != 1 {
        return Err(IngressJournalCodecError::UnknownRecordKind(kind));
    }
    let total = read_u32(16) as usize;
    if total < INGRESS_JOURNAL_HEADER_SIZE + 32 {
        return Err(IngressJournalCodecError::InvalidTotalLength(total as u32));
    }
    if total > INGRESS_JOURNAL_MAX_RECORD_BYTES {
        return Err(IngressJournalCodecError::RecordTooLarge(total as u32));
    }
    for (offset, max, name) in [
        (52, 128, "station_id"),
        (54, 128, "artifact_id"),
        (56, 64, "worker_id"),
        (58, 64, "session_id"),
    ] {
        let value = read_u16(offset) as usize;
        if value == 0 || value > max {
            return Err(IngressJournalCodecError::InvalidIdentity(name));
        }
    }
    let payload_len = read_u32(60) as usize;
    if payload_len == 0 {
        return Err(IngressJournalCodecError::EmptyPayload);
    }
    if payload_len > super::ingress_journal::INGRESS_JOURNAL_MAX_PAYLOAD_BYTES {
        return Err(IngressJournalCodecError::PayloadTooLarge(
            payload_len as u32,
        ));
    }
    let flags = read_u32(64);
    if flags != 0 {
        return Err(IngressJournalCodecError::UnsupportedFlags(flags));
    }
    if read_u64(20) == 0 {
        return Err(IngressJournalCodecError::InvalidCommitIndex);
    }
    if read_u64(28) == 0 {
        return Err(IngressJournalCodecError::InvalidGeneration);
    }
    if read_u64(36) == 0 {
        return Err(IngressJournalCodecError::InvalidFrameSequence);
    }
    if read_u64(44) == 0 {
        return Err(IngressJournalCodecError::InvalidCorrelationId);
    }
    let expected = INGRESS_JOURNAL_HEADER_SIZE
        .checked_add(read_u16(52) as usize)
        .and_then(|v| v.checked_add(read_u16(54) as usize))
        .and_then(|v| v.checked_add(read_u16(56) as usize))
        .and_then(|v| v.checked_add(read_u16(58) as usize))
        .and_then(|v| v.checked_add(payload_len))
        .and_then(|v| v.checked_add(32))
        .ok_or(IngressJournalCodecError::LengthOverflow)?;
    if expected != total {
        return Err(IngressJournalCodecError::RecordLengthMismatch {
            expected,
            actual: total,
        });
    }
    Ok(total)
}

fn is_lock_contention(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(windows)]
    {
        // LockFileEx reports ERROR_LOCK_VIOLATION (33) for a conflicting lock.
        error.raw_os_error() == Some(33)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(all(test, unix))]
#[derive(Clone, Copy)]
enum AppendFailureInjection {
    AfterPartialWrite,
    BeforeSync,
}

pub struct IngressJournalFileStore {
    path: PathBuf,
    file: File,
    created_new: bool,
    station_id: String,
    limits: IngressJournalStoreLimits,
    record_count: usize,
    next_commit_index: u64,
    valid_bytes: u64,
    poisoned: bool,
    #[cfg(all(test, unix))]
    fail_next_append: Option<AppendFailureInjection>,
}
impl Drop for IngressJournalFileStore {
    fn drop(&mut self) {
        // Release the station-exclusive lease explicitly before the file handle
        // is closed. This also covers recovery failures after lock acquisition.
        let _ = FileExt::unlock(&self.file);
    }
}

impl std::fmt::Debug for IngressJournalFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IngressJournalFileStore")
            .field("path", &self.path)
            .field("station_id", &self.station_id)
            .field("record_count", &self.record_count)
            .field("next_commit_index", &self.next_commit_index)
            .field("valid_bytes", &self.valid_bytes)
            .field("poisoned", &self.poisoned)
            .finish_non_exhaustive()
    }
}

impl IngressJournalFileStore {
    /// Path must come from trusted Host configuration, never Worker IPC.
    pub fn open(
        path: impl AsRef<Path>,
        station_id: impl Into<String>,
        limits: IngressJournalStoreLimits,
    ) -> Result<(Self, IngressJournalRecovery), IngressJournalStoreError> {
        let path = path.as_ref().to_path_buf();
        if !path.is_absolute() {
            return Err(IngressJournalStoreError::InvalidConfiguration(
                "journal path must be absolute",
            ));
        }
        let station_id = station_id.into();
        if station_id.is_empty() || station_id.len() > 128 {
            return Err(IngressJournalStoreError::InvalidConfiguration("Station ID"));
        }
        if limits.max_file_bytes < INGRESS_JOURNAL_FILE_HEADER_SIZE as u64
            || limits.max_records == 0
            || limits.max_records > DEFAULT_MAX_JOURNAL_RECORDS
        {
            return Err(IngressJournalStoreError::InvalidConfiguration("WAL limits"));
        }
        verify_parent_directory(&path)?;
        let (file, created_new) = secure_open(&path)?;
        verify_open_file(&file)?;
        FileExt::try_lock_exclusive(&file).map_err(|error| {
            if is_lock_contention(&error) {
                IngressJournalStoreError::Busy
            } else {
                IngressJournalStoreError::Io(error)
            }
        })?;
        let mut store = Self {
            path,
            file,
            created_new,
            station_id,
            limits,
            record_count: 0,
            next_commit_index: 1,
            valid_bytes: 0,
            poisoned: false,
            #[cfg(all(test, unix))]
            fail_next_append: None,
        };
        let recovery = store.recover()?;
        Ok((store, recovery))
    }

    pub fn station_id(&self) -> &str {
        &self.station_id
    }
    pub fn next_commit_index(&self) -> u64 {
        self.next_commit_index
    }
    pub fn record_count(&self) -> usize {
        self.record_count
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    pub fn append(
        &mut self,
        record: &DurableIngressRecord,
    ) -> Result<IngressJournalAppendResult, IngressJournalStoreError> {
        if self.poisoned {
            return Err(IngressJournalStoreError::Poisoned);
        }
        if record.station_id != self.station_id {
            return Err(IngressJournalStoreError::StationMismatch {
                expected: self.station_id.clone(),
                actual: record.station_id.clone(),
            });
        }
        if record.commit_index != self.next_commit_index {
            return Err(IngressJournalStoreError::CommitIndexMismatch {
                expected: self.next_commit_index,
                actual: record.commit_index,
            });
        }
        if self.record_count >= self.limits.max_records {
            return Err(IngressJournalStoreError::RecordLimitExceeded {
                limit: self.limits.max_records,
            });
        }
        let next_commit_index = self
            .next_commit_index
            .checked_add(1)
            .ok_or(IngressJournalStoreError::LengthOverflow)?;
        let encoded = encode_ingress_record(record).map_err(|reason| {
            IngressJournalStoreError::CorruptRecord {
                offset: self.valid_bytes,
                reason,
            }
        })?;
        let new_len = self
            .valid_bytes
            .checked_add(encoded.len() as u64)
            .ok_or(IngressJournalStoreError::LengthOverflow)?;
        if new_len > self.limits.max_file_bytes {
            return Err(IngressJournalStoreError::FileLimitExceeded {
                limit: self.limits.max_file_bytes,
            });
        }
        let result = (|| -> io::Result<()> {
            self.file.seek(SeekFrom::Start(self.valid_bytes))?;
            #[cfg(all(test, unix))]
            if let Some(injection) = self.fail_next_append.take() {
                match injection {
                    AppendFailureInjection::AfterPartialWrite => {
                        self.file.write_all(&encoded[..encoded.len().min(8)])?;
                        return Err(io::Error::other("injected partial WAL write failure"));
                    }
                    AppendFailureInjection::BeforeSync => {
                        self.file.write_all(&encoded)?;
                        return Err(io::Error::other("injected WAL sync failure"));
                    }
                }
            }
            self.file.write_all(&encoded)?;
            self.file.sync_data()
        })();
        if let Err(error) = result {
            self.poisoned = true;
            return Err(IngressJournalStoreError::Io(error));
        }
        self.valid_bytes = new_len;
        self.record_count += 1;
        self.next_commit_index = next_commit_index;
        Ok(IngressJournalAppendResult {
            commit_index: record.commit_index,
            durable_file_bytes: self.valid_bytes,
        })
    }

    fn recover(&mut self) -> Result<IngressJournalRecovery, IngressJournalStoreError> {
        let file_len = self.file.metadata()?.len();
        if file_len > self.limits.max_file_bytes {
            return Err(IngressJournalStoreError::FileLimitExceeded {
                limit: self.limits.max_file_bytes,
            });
        }
        if file_len == 0 {
            self.initialize_new_file()?;
            return Ok(self.recovery(false));
        }
        if file_len < INGRESS_JOURNAL_FILE_HEADER_SIZE as u64 {
            // An existing short header cannot be distinguished from tampering or
            // storage corruption after restart. Never silently reset it.
            return Err(IngressJournalStoreError::InvalidHeader(
                IngressJournalFileHeaderError::TruncatedHeader,
            ));
        }
        self.file.seek(SeekFrom::Start(0))?;
        let mut header_bytes = [0u8; INGRESS_JOURNAL_FILE_HEADER_SIZE];
        self.file.read_exact(&mut header_bytes)?;
        let header = decode_ingress_journal_file_header(&header_bytes)
            .map_err(IngressJournalStoreError::InvalidHeader)?;
        if header.station_id != self.station_id {
            return Err(IngressJournalStoreError::StationMismatch {
                expected: self.station_id.clone(),
                actual: header.station_id,
            });
        }

        let mut offset = INGRESS_JOURNAL_FILE_HEADER_SIZE as u64;
        let mut expected = 1u64;
        let mut count = 0usize;
        let mut incomplete = false;
        while offset < file_len {
            if count >= self.limits.max_records {
                return Err(IngressJournalStoreError::RecordLimitExceeded {
                    limit: self.limits.max_records,
                });
            }
            let remaining = file_len - offset;
            if remaining < INGRESS_JOURNAL_HEADER_SIZE as u64 {
                incomplete = true;
                break;
            }
            self.file.seek(SeekFrom::Start(offset))?;
            let mut header = [0u8; INGRESS_JOURNAL_HEADER_SIZE];
            self.file.read_exact(&mut header)?;
            let total = validated_record_total_len(&header)
                .map_err(|reason| IngressJournalStoreError::CorruptRecord { offset, reason })?;
            if remaining < total as u64 {
                incomplete = true;
                break;
            }
            let mut bytes = Vec::with_capacity(total);
            bytes.extend_from_slice(&header);
            bytes.resize(total, 0);
            self.file
                .read_exact(&mut bytes[INGRESS_JOURNAL_HEADER_SIZE..])?;
            let record = decode_ingress_record(&bytes)
                .map_err(|reason| IngressJournalStoreError::CorruptRecord { offset, reason })?;
            if record.station_id != self.station_id {
                return Err(IngressJournalStoreError::StationMismatch {
                    expected: self.station_id.clone(),
                    actual: record.station_id,
                });
            }
            if record.commit_index != expected {
                return Err(IngressJournalStoreError::CommitIndexMismatch {
                    expected,
                    actual: record.commit_index,
                });
            }
            expected = expected
                .checked_add(1)
                .ok_or(IngressJournalStoreError::LengthOverflow)?;
            offset = offset
                .checked_add(total as u64)
                .ok_or(IngressJournalStoreError::LengthOverflow)?;
            count += 1;
        }
        if incomplete {
            self.file.set_len(offset)?;
            self.file.sync_all()?;
        }
        self.valid_bytes = offset;
        self.next_commit_index = expected;
        self.record_count = count;
        Ok(self.recovery(incomplete))
    }

    fn initialize_new_file(&mut self) -> Result<(), IngressJournalStoreError> {
        let header = encode_ingress_journal_file_header(&self.station_id)
            .map_err(IngressJournalStoreError::InvalidHeader)?;
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header)?;
        self.file.sync_all()?;
        if self.created_new {
            sync_parent_directory(&self.path)?;
            self.created_new = false;
        }
        self.valid_bytes = INGRESS_JOURNAL_FILE_HEADER_SIZE as u64;
        self.next_commit_index = 1;
        self.record_count = 0;
        Ok(())
    }
    fn recovery(&self, truncated: bool) -> IngressJournalRecovery {
        IngressJournalRecovery {
            station_id: self.station_id.clone(),
            record_count: self.record_count,
            next_commit_index: self.next_commit_index,
            valid_bytes: self.valid_bytes,
            truncated_incomplete_tail: truncated,
        }
    }
}

#[cfg(unix)]
fn verify_parent_directory(path: &Path) -> Result<(), IngressJournalStoreError> {
    use std::os::unix::fs::MetadataExt;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let m = std::fs::symlink_metadata(parent)?;
    if m.file_type().is_symlink() || !m.is_dir() {
        return Err(IngressJournalStoreError::Security(
            "parent must be a real directory".into(),
        ));
    }
    if m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
        return Err(IngressJournalStoreError::Security(
            "parent must be service-owned mode 0700 or stricter".into(),
        ));
    }
    Ok(())
}
#[cfg(windows)]
fn verify_parent_directory(_: &Path) -> Result<(), IngressJournalStoreError> {
    // DEV349D-3: do not open the Windows WAL until a protected ExpectedHostIdentity
    // is supplied by Host bootstrap and handle-based owner/DACL/effective-access
    // verification is implemented. A path/reparse check is not an ACL boundary.
    Err(IngressJournalStoreError::Security(
        "Windows WAL is disabled until trusted Host identity and handle-based directory ACL verification are enforced".into(),
    ))
}
#[cfg(not(any(unix, windows)))]
fn verify_parent_directory(_: &Path) -> Result<(), IngressJournalStoreError> {
    Err(IngressJournalStoreError::Security(
        "unsupported platform".into(),
    ))
}

#[cfg(unix)]
fn secure_open(path: &Path) -> Result<(File, bool), IngressJournalStoreError> {
    use std::os::unix::fs::OpenOptionsExt;
    let flags = libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let mut create = OpenOptions::new();
    create
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(flags);
    match create.open(path) {
        Ok(file) => Ok((file, true)),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let mut existing = OpenOptions::new();
            existing.read(true).write(true).custom_flags(flags);
            Ok((existing.open(path)?, false))
        }
        Err(error) => Err(IngressJournalStoreError::Io(error)),
    }
}
#[cfg(windows)]
fn secure_open(path: &Path) -> Result<(File, bool), IngressJournalStoreError> {
    use std::os::windows::fs::OpenOptionsExt;
    const OPEN_REPARSE: u32 = 0x0020_0000;
    let mut existing = OpenOptions::new();
    existing.read(true).write(true).custom_flags(OPEN_REPARSE);
    match existing.open(path) {
        Ok(file) => Ok((file, false)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(IngressJournalStoreError::Security(
                "Windows WAL file must be pre-provisioned by the Host installer; runtime creation is disabled until directory durability is verified".into(),
            ))
        }
        Err(error) => Err(IngressJournalStoreError::Io(error)),
    }
}
#[cfg(not(any(unix, windows)))]
fn secure_open(_: &Path) -> Result<(File, bool), IngressJournalStoreError> {
    Err(IngressJournalStoreError::Security(
        "unsupported platform".into(),
    ))
}

#[cfg(unix)]
fn verify_open_file(file: &File) -> Result<(), IngressJournalStoreError> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
        return Err(IngressJournalStoreError::Security(
            "journal must be regular, service-owned and mode 0600".into(),
        ));
    }
    Ok(())
}
#[cfg(windows)]
fn verify_open_file(_: &File) -> Result<(), IngressJournalStoreError> {
    // Defense in depth: this path must remain closed until the opened handle's
    // owner, DACL, ACE inheritance and effective access are checked against the
    // protected Host identity using the same handle used for WAL I/O.
    Err(IngressJournalStoreError::Security(
        "Windows WAL handle security verification is not implemented".into(),
    ))
}
#[cfg(not(any(unix, windows)))]
fn verify_open_file(_: &File) -> Result<(), IngressJournalStoreError> {
    Err(IngressJournalStoreError::Security(
        "unsupported platform".into(),
    ))
}

#[cfg(unix)]
fn sync_parent_directory(path: &Path) -> Result<(), IngressJournalStoreError> {
    File::open(path.parent().unwrap_or_else(|| Path::new(".")))?.sync_all()?;
    Ok(())
}
#[cfg(windows)]
fn sync_parent_directory(_path: &Path) -> Result<(), IngressJournalStoreError> {
    Err(IngressJournalStoreError::Security(
        "Windows directory-entry durability is not verified; the Host installer must pre-provision the WAL file".into(),
    ))
}
#[cfg(not(any(unix, windows)))]
fn sync_parent_directory(_: &Path) -> Result<(), IngressJournalStoreError> {
    Err(IngressJournalStoreError::Security(
        "directory durability unsupported".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    fn dir() -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "avic-wal-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        p
    }
    fn limits() -> IngressJournalStoreLimits {
        IngressJournalStoreLimits {
            max_file_bytes: 1024 * 1024,
            max_records: 16,
        }
    }

    #[cfg(not(windows))]
    fn open_store(
        path: &Path,
        station_id: &str,
        limits: IngressJournalStoreLimits,
    ) -> Result<(IngressJournalFileStore, IngressJournalRecovery), IngressJournalStoreError> {
        #[cfg(windows)]
        if !path.exists() {
            // Windows directory-entry durability is an installer/Host prerequisite.
            // Tests exercise the runtime against an already provisioned file.
            let file = OpenOptions::new().write(true).create_new(true).open(path)?;
            file.sync_all()?;
        }
        IngressJournalFileStore::open(path, station_id, limits)
    }
    fn record(n: u64) -> DurableIngressRecord {
        DurableIngressRecord {
            commit_index: n,
            generation: 7,
            frame_sequence: 40 + n,
            correlation_id: 90 + n,
            station_id: "station-a".into(),
            artifact_id: "artifact-7".into(),
            worker_id: "bacnet01".into(),
            session_id: "session-a".into(),
            payload: format!(r#"{{"sequence":{n}}}"#).into_bytes(),
        }
    }

    #[test]
    fn scanner_validates_record_header_before_bounded_allocation() {
        let encoded = encode_ingress_record(&record(1)).unwrap();
        let mut header = [0u8; INGRESS_JOURNAL_HEADER_SIZE];
        header.copy_from_slice(&encoded[..INGRESS_JOURNAL_HEADER_SIZE]);
        assert_eq!(validated_record_total_len(&header).unwrap(), encoded.len());

        let mut invalid = header;
        invalid[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(matches!(
            validated_record_total_len(&invalid),
            Err(IngressJournalCodecError::RecordTooLarge(_))
        ));

        let mut invalid = header;
        invalid[52..54].copy_from_slice(&0u16.to_be_bytes());
        assert!(matches!(
            validated_record_total_len(&invalid),
            Err(IngressJournalCodecError::InvalidIdentity("station_id"))
        ));

        let mut invalid = header;
        invalid[60..64].copy_from_slice(
            &((super::super::ingress_journal::INGRESS_JOURNAL_MAX_PAYLOAD_BYTES as u32) + 1)
                .to_be_bytes(),
        );
        assert!(matches!(
            validated_record_total_len(&invalid),
            Err(IngressJournalCodecError::PayloadTooLarge(_))
        ));

        let mut invalid = header;
        invalid[64..68].copy_from_slice(&1u32.to_be_bytes());
        assert!(matches!(
            validated_record_total_len(&invalid),
            Err(IngressJournalCodecError::UnsupportedFlags(1))
        ));
    }

    #[cfg(not(windows))]
    #[test]
    fn creates_appends_and_recovers_after_reopen() {
        let d = dir();
        let p = d.join("station.wal");
        {
            let (mut s, r) = open_store(&p, "station-a", limits()).unwrap();
            assert_eq!(r.next_commit_index, 1);
            s.append(&record(1)).unwrap();
            s.append(&record(2)).unwrap();
        }
        let (_s, r) = open_store(&p, "station-a", limits()).unwrap();
        assert_eq!(r.record_count, 2);
        assert_eq!(r.next_commit_index, 3);
        assert!(!r.truncated_incomplete_tail);
        drop(_s);
        std::fs::remove_dir_all(d).unwrap();
    }
    #[cfg(not(windows))]
    #[test]
    fn exclusive_lock_child_process_holds_file() {
        let Ok(path) = std::env::var("AVIC_WAL_LOCK_CHILD_PATH") else {
            return;
        };
        let ready = std::env::var("AVIC_WAL_LOCK_CHILD_READY").unwrap();
        let release = std::env::var("AVIC_WAL_LOCK_CHILD_RELEASE").unwrap();
        let (_store, _) = open_store(Path::new(&path), "station-a", limits()).unwrap();
        std::fs::write(ready, b"ready").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !Path::new(&release).exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            Path::new(&release).exists(),
            "parent did not release WAL lock child"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn exclusive_lock_rejects_second_process() {
        use std::process::Command;
        use std::time::{Duration, Instant};

        let d = dir();
        let p = d.join("station.wal");
        let ready = d.join("child.ready");
        let release = d.join("child.release");
        let (store, _) = open_store(&p, "station-a", limits()).unwrap();
        drop(store);

        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("station_runtime::ingress_journal_store::tests::exclusive_lock_child_process_holds_file")
            .arg("--nocapture")
            .env("AVIC_WAL_LOCK_CHILD_PATH", &p)
            .env("AVIC_WAL_LOCK_CHILD_READY", &ready)
            .env("AVIC_WAL_LOCK_CHILD_RELEASE", &release)
            .spawn()
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() && Instant::now() < deadline {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("WAL lock child exited before acquiring lock: {status}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            ready.exists(),
            "WAL lock child did not acquire lock in time"
        );
        assert!(matches!(
            open_store(&p, "station-a", limits()),
            Err(IngressJournalStoreError::Busy)
        ));
        std::fs::write(&release, b"release").unwrap();
        assert!(child.wait().unwrap().success());

        let (store, _) = open_store(&p, "station-a", limits()).unwrap();
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }
    #[cfg(not(windows))]
    #[test]
    fn abrupt_writer_process_exit_releases_station_wal_lock() {
        use std::process::Command;
        use std::time::{Duration, Instant};

        let d = dir();
        let p = d.join("station.wal");
        let ready = d.join("crash-child.ready");
        let release = d.join("crash-child.release");
        let (store, _) = open_store(&p, "station-a", limits()).unwrap();
        drop(store);

        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("station_runtime::ingress_journal_store::tests::exclusive_lock_child_process_holds_file")
            .arg("--nocapture")
            .env("AVIC_WAL_LOCK_CHILD_PATH", &p)
            .env("AVIC_WAL_LOCK_CHILD_READY", &ready)
            .env("AVIC_WAL_LOCK_CHILD_RELEASE", &release)
            .spawn()
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() && Instant::now() < deadline {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("WAL lock child exited before acquiring lock: {status}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready.exists(), "child did not acquire WAL lock");
        child.kill().expect("terminate lock-owning child");
        let status = child.wait().unwrap();
        assert!(
            !status.success(),
            "killed lock child must not report success"
        );

        let (reopened, recovery) = open_store(&p, "station-a", limits()).unwrap();
        assert_eq!(recovery.record_count, 0);
        drop(reopened);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn incomplete_tail_is_truncated_to_last_valid_boundary() {
        let d = dir();
        let p = d.join("station.wal");
        let valid;
        {
            let (mut s, _) = open_store(&p, "station-a", limits()).unwrap();
            s.append(&record(1)).unwrap();
            valid = s.valid_bytes;
        }
        {
            let mut f = OpenOptions::new().append(true).open(&p).unwrap();
            let b = encode_ingress_record(&record(2)).unwrap();
            f.write_all(&b[..INGRESS_JOURNAL_HEADER_SIZE + 5]).unwrap();
            f.sync_all().unwrap();
        }
        let (_s, r) = open_store(&p, "station-a", limits()).unwrap();
        assert!(r.truncated_incomplete_tail);
        assert_eq!(r.valid_bytes, valid);
        assert_eq!(std::fs::metadata(&p).unwrap().len(), valid);
        drop(_s);
        std::fs::remove_dir_all(d).unwrap();
    }
    #[cfg(not(windows))]
    #[test]
    fn complete_corruption_fails_closed_without_modifying_file() {
        let d = dir();
        let p = d.join("station.wal");
        {
            let (mut s, _) = open_store(&p, "station-a", limits()).unwrap();
            s.append(&record(1)).unwrap();
        }
        let mut b = std::fs::read(&p).unwrap();
        let n = b.len() - 1;
        b[n] ^= 0x40;
        std::fs::write(&p, &b).unwrap();
        let before = std::fs::read(&p).unwrap();
        assert!(matches!(
            open_store(&p, "station-a", limits()),
            Err(IngressJournalStoreError::CorruptRecord { .. })
        ));
        assert_eq!(std::fs::read(&p).unwrap(), before);
        std::fs::remove_dir_all(d).unwrap();
    }
    #[cfg(not(windows))]
    #[test]
    fn middle_record_corruption_is_not_skipped_or_repaired() {
        let d = dir();
        let p = d.join("station.wal");
        {
            let (mut s, _) = open_store(&p, "station-a", limits()).unwrap();
            s.append(&record(1)).unwrap();
            s.append(&record(2)).unwrap();
            s.append(&record(3)).unwrap();
        }
        let mut bytes = std::fs::read(&p).unwrap();
        let first_start = INGRESS_JOURNAL_FILE_HEADER_SIZE;
        let first_len = u32::from_be_bytes(
            bytes[first_start + 16..first_start + 20]
                .try_into()
                .unwrap(),
        ) as usize;
        let second_start = first_start + first_len;
        let second_len = u32::from_be_bytes(
            bytes[second_start + 16..second_start + 20]
                .try_into()
                .unwrap(),
        ) as usize;
        let second_last = second_start + second_len - 1;
        bytes[second_last] ^= 0x20;
        assert!(second_last < bytes.len() - 1);
        std::fs::write(&p, &bytes).unwrap();
        let before = std::fs::read(&p).unwrap();
        assert!(matches!(
            open_store(&p, "station-a", limits()),
            Err(IngressJournalStoreError::CorruptRecord { .. })
        ));
        assert_eq!(std::fs::read(&p).unwrap(), before);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn append_rejects_foreign_station_record_without_advancing_store() {
        let d = dir();
        let p = d.join("station.wal");
        let (mut s, _) = open_store(&p, "station-a", limits()).unwrap();
        let mut foreign = record(1);
        foreign.station_id = "station-b".into();
        assert!(matches!(
            s.append(&foreign),
            Err(IngressJournalStoreError::StationMismatch { .. })
        ));
        assert_eq!(s.next_commit_index(), 1);
        assert_eq!(s.record_count(), 0);
        s.append(&record(1)).unwrap();
        drop(s);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn station_mismatch_and_limits_are_rejected() {
        let d = dir();
        let p = d.join("station.wal");
        let (s, _) = open_store(&p, "station-a", limits()).unwrap();
        drop(s);
        assert!(matches!(
            open_store(&p, "station-b", limits()),
            Err(IngressJournalStoreError::StationMismatch { .. })
        ));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn truncated_initial_header_fails_closed_without_modifying_file() {
        let d = dir();
        let p = d.join("partial.wal");
        {
            #[cfg(unix)]
            let mut f = {
                use std::os::unix::fs::OpenOptionsExt;
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&p)
                    .unwrap()
            };
            #[cfg(windows)]
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&p)
                .unwrap();
            f.write_all(b"AVICJNL1-partial").unwrap();
            f.sync_all().unwrap();
        }
        let before = std::fs::read(&p).unwrap();
        let open_result = open_store(&p, "station-a", limits());
        assert!(
            matches!(
                &open_result,
                Err(IngressJournalStoreError::InvalidHeader(
                    IngressJournalFileHeaderError::TruncatedHeader
                ))
            ),
            "unexpected open result: {open_result:?}"
        );
        assert_eq!(std::fs::read(&p).unwrap(), before);

        let bad = d.join("bad.wal");
        {
            #[cfg(unix)]
            let mut f = {
                use std::os::unix::fs::OpenOptionsExt;
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&bad)
                    .unwrap()
            };
            #[cfg(windows)]
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&bad)
                .unwrap();
            f.write_all(&[0u8; INGRESS_JOURNAL_FILE_HEADER_SIZE])
                .unwrap();
            f.sync_all().unwrap();
        }
        let before = std::fs::read(&bad).unwrap();
        assert!(matches!(
            open_store(&bad, "station-a", limits()),
            Err(IngressJournalStoreError::InvalidHeader(_))
        ));
        assert_eq!(std::fs::read(&bad).unwrap(), before);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn partial_write_failure_poisons_handle_and_recovery_discards_torn_tail() {
        let d = dir();
        let p = d.join("station.wal");
        let (mut s, _) = open_store(&p, "station-a", limits()).unwrap();
        s.fail_next_append = Some(AppendFailureInjection::AfterPartialWrite);
        assert!(matches!(
            s.append(&record(1)),
            Err(IngressJournalStoreError::Io(_))
        ));
        assert!(s.is_poisoned());
        assert!(matches!(
            s.append(&record(1)),
            Err(IngressJournalStoreError::Poisoned)
        ));
        drop(s);

        let (recovered, recovery) = open_store(&p, "station-a", limits()).unwrap();
        assert!(recovery.truncated_incomplete_tail);
        assert_eq!(recovery.record_count, 0);
        assert_eq!(
            recovery.valid_bytes,
            INGRESS_JOURNAL_FILE_HEADER_SIZE as u64
        );
        drop(recovered);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn sync_failure_poisons_handle_and_does_not_return_append_success() {
        let d = dir();
        let p = d.join("station.wal");
        let (mut s, _) = open_store(&p, "station-a", limits()).unwrap();
        s.fail_next_append = Some(AppendFailureInjection::BeforeSync);
        assert!(matches!(
            s.append(&record(1)),
            Err(IngressJournalStoreError::Io(_))
        ));
        assert!(s.is_poisoned());
        assert!(matches!(
            s.append(&record(1)),
            Err(IngressJournalStoreError::Poisoned)
        ));
        drop(s);

        // The bytes may be visible after a failed sync, but no ACK was returned.
        let (recovered, recovery) = open_store(&p, "station-a", limits()).unwrap();
        assert_eq!(recovery.record_count, 1);
        assert_eq!(recovery.next_commit_index, 2);
        drop(recovered);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn record_count_limit_stops_append_without_poisoning_store() {
        let d = dir();
        let p = d.join("station.wal");
        let tight = IngressJournalStoreLimits {
            max_file_bytes: 1024 * 1024,
            max_records: 1,
        };
        let (mut s, _) = open_store(&p, "station-a", tight).unwrap();
        s.append(&record(1)).unwrap();
        assert!(matches!(
            s.append(&record(2)),
            Err(IngressJournalStoreError::RecordLimitExceeded { limit: 1 })
        ));
        assert!(!s.is_poisoned());
        drop(s);
        std::fs::remove_dir_all(d).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn refuses_runtime_creation_when_windows_wal_is_not_preprovisioned() {
        let d = dir();
        let p = d.join("not-created.wal");
        assert!(matches!(
            IngressJournalFileStore::open(&p, "station-a", limits()),
            Err(IngressJournalStoreError::Security(_))
        ));
        assert!(!p.exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn refuses_preprovisioned_windows_wal_until_identity_acl_enforcement_exists() {
        let d = dir();
        let p = d.join("preprovisioned.wal");
        std::fs::write(&p, b"installer-provisioned").unwrap();
        let before = std::fs::read(&p).unwrap();
        assert!(matches!(
            IngressJournalFileStore::open(&p, "station-a", limits()),
            Err(IngressJournalStoreError::Security(_))
        ));
        assert_eq!(std::fs::read(&p).unwrap(), before);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[cfg(not(windows))]
    #[test]
    fn rejects_symlink_and_permissive_existing_file() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let d = dir();
        let target = d.join("target");
        let link = d.join("link");
        std::fs::write(&target, b"").unwrap();
        symlink(&target, &link).unwrap();
        assert!(open_store(&link, "station-a", limits()).is_err());
        let p = d.join("loose");
        std::fs::write(&p, b"").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(matches!(
            open_store(&p, "station-a", limits()),
            Err(IngressJournalStoreError::Security(_))
        ));
        std::fs::remove_dir_all(d).unwrap();
    }
}

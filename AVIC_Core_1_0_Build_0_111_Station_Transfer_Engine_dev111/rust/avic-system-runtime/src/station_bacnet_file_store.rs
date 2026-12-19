//! Station-owned durable BACnet FileStore.
//!
//! File bytes, BACnet File descriptor, content revision and the corresponding
//! audit-chain entry are committed as one replacement of a single envelope.
//! The store is local-filesystem only; it uses an OS lock for cross-process
//! compare-and-swap and fsyncs the temporary file before atomic replacement.

use avic_engineering_core::bacnet_server_contract::{
    BacnetObjectId, BacnetServerFileAccessMethod, BacnetServerFileDescriptor,
};
use avic_engineering_core::bacnet_server_file::{
    BacnetFileContentSnapshot, BacnetFileWriteCommit, BacnetFileWritePlan,
};
use avic_engineering_core::bacnet_server_write::BacnetWritePrincipal;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
const STORE_SCHEMA_VERSION: u16 = 1;
const MAX_FILE_ENVELOPE_BYTES: u64 = 2_147_483_648;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationBacnetFileAuditEntry {
    pub sequence: u64,
    pub principal_id: String,
    pub station_id: String,
    pub station_generation: u64,
    pub lease_epoch: u64,
    pub object: BacnetObjectId,
    pub previous_content_revision: u64,
    pub resulting_content_revision: u64,
    pub start_position: u32,
    pub payload_length: usize,
    pub payload_sha256: String,
    pub previous_entry_sha256: String,
    pub entry_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StationBacnetFileEnvelope {
    schema_version: u16,
    descriptor: BacnetServerFileDescriptor,
    snapshot: BacnetFileContentSnapshot,
    audit: Vec<StationBacnetFileAuditEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationBacnetFileStoreError {
    InvalidIdentity,
    NotFound,
    AlreadyExists,
    StaleBinding,
    StaleGeneration,
    StaleContentRevision { expected: u64, actual: u64 },
    InvalidCommit,
    RevisionExhausted,
    CorruptStore(String),
    Io(String),
}

struct StoreLock(File);

impl StoreLock {
    fn acquire(root: &Path) -> Result<Self, StationBacnetFileStoreError> {
        fs::create_dir_all(root).map_err(io_error)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join(".avic-bacnet-file-store.lock"))
            .map_err(io_error)?;
        file.lock_exclusive().map_err(io_error)?;
        Ok(Self(file))
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

#[derive(Clone, Debug)]
pub struct StationBacnetFileStore {
    root: PathBuf,
}

impl StationBacnetFileStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, StationBacnetFileStoreError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(io_error)?;
        if !fs::metadata(&root).map_err(io_error)?.is_dir() {
            return Err(StationBacnetFileStoreError::Io(
                "BACnet FileStore path is not a directory".into(),
            ));
        }
        Ok(Self { root })
    }

    fn key(binding: &avic_engineering_core::bacnet_server_contract::BacnetServerFileBinding) -> String {
        let mut key = String::new();
        for byte in format!("{}\0{}", binding.station_id, binding.file_id).as_bytes() {
            use std::fmt::Write as _;
            let _ = write!(key, "{byte:02x}");
        }
        key
    }

    fn path(&self, binding: &avic_engineering_core::bacnet_server_contract::BacnetServerFileBinding) -> PathBuf {
        self.root.join(format!("{}.json", Self::key(binding)))
    }

    fn read_envelope(
        &self,
        binding: &avic_engineering_core::bacnet_server_contract::BacnetServerFileBinding,
    ) -> Result<StationBacnetFileEnvelope, StationBacnetFileStoreError> {
        let path = self.path(binding);
        let metadata = fs::metadata(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                StationBacnetFileStoreError::NotFound
            } else {
                io_error(error)
            }
        })?;
        if metadata.len() > MAX_FILE_ENVELOPE_BYTES {
            return Err(StationBacnetFileStoreError::CorruptStore(
                "BACnet file envelope exceeds configured bound".into(),
            ));
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        File::open(path)
            .map_err(io_error)?
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        let envelope: StationBacnetFileEnvelope = serde_json::from_slice(&bytes)
            .map_err(|error| StationBacnetFileStoreError::CorruptStore(error.to_string()))?;
        if envelope.schema_version != STORE_SCHEMA_VERSION
            || envelope.snapshot.binding != *binding
            || envelope.descriptor.file != *binding
            || envelope.descriptor.content_revision != envelope.snapshot.content_revision
            || envelope.audit.windows(2).any(|pair| {
                pair[1].sequence != pair[0].sequence.saturating_add(1)
                    || pair[1].previous_entry_sha256 != pair[0].entry_sha256
                    || audit_digest(&pair[0]).ok().as_deref() != Some(pair[0].entry_sha256.as_str())
            })
            || envelope.audit.last().is_some_and(|entry| {
                audit_digest(entry).ok().as_deref() != Some(entry.entry_sha256.as_str())
            })
        {
            return Err(StationBacnetFileStoreError::CorruptStore(
                "BACnet file envelope identity/revision/audit chain mismatch".into(),
            ));
        }
        Ok(envelope)
    }

    /// Provision a file's initial Station-owned bytes and descriptor exactly once.
    pub fn create(
        &self,
        descriptor: BacnetServerFileDescriptor,
        snapshot: BacnetFileContentSnapshot,
    ) -> Result<(), StationBacnetFileStoreError> {
        if descriptor.file != snapshot.binding
            || descriptor.content_revision != snapshot.content_revision
            || descriptor.validate().is_err()
        {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }
        let _lock = StoreLock::acquire(&self.root)?;
        let path = self.path(&snapshot.binding);
        if path.exists() {
            return Err(StationBacnetFileStoreError::AlreadyExists);
        }
        let envelope = StationBacnetFileEnvelope {
            schema_version: STORE_SCHEMA_VERSION,
            descriptor,
            snapshot,
            audit: Vec::new(),
        };
        self.write_envelope(&path, &envelope)
    }

    /// Return the immutable descriptor/content pair under the same store lock.
    pub fn load(
        &self,
        binding: &avic_engineering_core::bacnet_server_contract::BacnetServerFileBinding,
    ) -> Result<BacnetFileWriteCommit, StationBacnetFileStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        let envelope = self.read_envelope(binding)?;
        Ok(BacnetFileWriteCommit {
            descriptor: envelope.descriptor,
            snapshot: envelope.snapshot,
        })
    }

    /// Compare-and-swap the current Station file and atomically persist:
    /// bytes + descriptor + revision + hash-chained audit event.
    ///
    /// The caller must compute the candidate with the engineering-core
    /// commit_write_file transition only after checking the live Authority.
    /// This method independently checks the trusted principal's Station and
    /// generation fence and performs the durable revision CAS.
    pub fn commit_atomic_write(
        &self,
        principal: &BacnetWritePrincipal,
        object: BacnetObjectId,
        expected_content_revision: u64,
        plan: &BacnetFileWritePlan,
        candidate: BacnetFileWriteCommit,
    ) -> Result<BacnetFileWriteCommit, StationBacnetFileStoreError> {
        let binding = match plan {
            BacnetFileWritePlan::Stream { binding, .. }
            | BacnetFileWritePlan::Record { binding, .. } => binding,
        };
        if principal.principal_id.trim().is_empty()
            || principal.station_id.trim().is_empty()
            || principal.lease_epoch == 0
            || principal.expected_station_generation == 0
        {
            return Err(StationBacnetFileStoreError::InvalidIdentity);
        }
        if binding.station_id != principal.station_id {
            return Err(StationBacnetFileStoreError::StaleBinding);
        }
        if binding.generation != principal.expected_station_generation {
            return Err(StationBacnetFileStoreError::StaleGeneration);
        }
        let (start_position, payload) = match plan {
            BacnetFileWritePlan::Stream {
                start_position,
                file_data,
                expected_content_revision: plan_revision,
                ..
            } if *plan_revision == expected_content_revision => (*start_position, file_data.as_slice()),
            _ => return Err(StationBacnetFileStoreError::InvalidCommit),
        };

        let _lock = StoreLock::acquire(&self.root)?;
        let mut current = self.read_envelope(binding)?;
        if current.descriptor.id != object || current.snapshot.binding != *binding {
            return Err(StationBacnetFileStoreError::StaleBinding);
        }
        if current.snapshot.content_revision != expected_content_revision {
            return Err(StationBacnetFileStoreError::StaleContentRevision {
                expected: expected_content_revision,
                actual: current.snapshot.content_revision,
            });
        }
        let next_revision = expected_content_revision
            .checked_add(1)
            .ok_or(StationBacnetFileStoreError::RevisionExhausted)?;
        let current_bytes = current.snapshot.stream_data.as_ref().ok_or(StationBacnetFileStoreError::InvalidCommit)?;
        let start = usize::try_from(start_position).map_err(|_| StationBacnetFileStoreError::InvalidCommit)?;
        if start > current_bytes.len() {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }
        let end = start.checked_add(payload.len()).ok_or(StationBacnetFileStoreError::InvalidCommit)?;
        let mut expected_bytes = current_bytes.clone();
        if end > expected_bytes.len() { expected_bytes.resize(end, 0); }
        expected_bytes[start..end].copy_from_slice(payload);
        if candidate.snapshot.binding != *binding
            || candidate.descriptor.file != *binding
            || candidate.snapshot.content_revision != next_revision
            || candidate.descriptor.content_revision != next_revision
            || candidate.descriptor.id != object
            || candidate.descriptor.validate().is_err()
            || candidate.descriptor.read_only
            || candidate.descriptor.access_method != BacnetServerFileAccessMethod::Stream
            || candidate.snapshot.stream_data.as_ref() != Some(&expected_bytes)
            || u64::try_from(expected_bytes.len()).ok() != Some(candidate.descriptor.file_size)
            || candidate.snapshot.records.is_some()
        {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }

        let previous_hash = current
            .audit
            .last()
            .map(|entry| entry.entry_sha256.clone())
            .unwrap_or_else(|| "0".repeat(64));
        let payload_sha256 = hex_digest(payload);
        let sequence = current.audit.last().map_or(Ok(1), |entry| {
            entry.sequence.checked_add(1).ok_or(StationBacnetFileStoreError::RevisionExhausted)
        })?;
        let mut audit = StationBacnetFileAuditEntry {
            sequence,
            principal_id: principal.principal_id.clone(),
            station_id: principal.station_id.clone(),
            station_generation: principal.expected_station_generation,
            lease_epoch: principal.lease_epoch,
            object,
            previous_content_revision: expected_content_revision,
            resulting_content_revision: next_revision,
            start_position,
            payload_length: payload.len(),
            payload_sha256,
            previous_entry_sha256: previous_hash,
            entry_sha256: String::new(),
        };
        audit.entry_sha256 = audit_digest(&audit)?;
        current.descriptor = candidate.descriptor.clone();
        current.snapshot = candidate.snapshot.clone();
        current.audit.push(audit);

        // One envelope is the transaction boundary: no separate content,
        // descriptor or audit file can become visible independently.
        self.write_envelope(&self.path(binding), &current)?;
        Ok(candidate)
    }

    pub fn audit_history(
        &self,
        binding: &avic_engineering_core::bacnet_server_contract::BacnetServerFileBinding,
    ) -> Result<Vec<StationBacnetFileAuditEntry>, StationBacnetFileStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        Ok(self.read_envelope(binding)?.audit)
    }

    fn write_envelope(
        &self,
        path: &Path,
        envelope: &StationBacnetFileEnvelope,
    ) -> Result<(), StationBacnetFileStoreError> {
        let bytes = serde_json::to_vec(envelope)
            .map_err(|error| StationBacnetFileStoreError::CorruptStore(error.to_string()))?;
        atomic_replace(path, &bytes)
    }
}

fn audit_digest(entry: &StationBacnetFileAuditEntry) -> Result<String, StationBacnetFileStoreError> {
    let mut canonical = entry.clone();
    canonical.entry_sha256.clear();
    let bytes = serde_json::to_vec(&canonical)
        .map_err(|error| StationBacnetFileStoreError::CorruptStore(error.to_string()))?;
    Ok(hex_digest(&bytes))
}

fn hex_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn io_error(error: std::io::Error) -> StationBacnetFileStoreError {
    StationBacnetFileStoreError::Io(error.to_string())
}

fn atomic_replace(target: &Path, bytes: &[u8]) -> Result<(), StationBacnetFileStoreError> {
    let parent = target.parent().ok_or_else(|| {
        StationBacnetFileStoreError::Io("target has no parent directory".into())
    })?;
    let name = target.file_name().ok_or_else(|| {
        StationBacnetFileStoreError::Io("target has no file name".into())
    })?.to_string_lossy();
    let mut allocated = None;
    for _ in 0..32 {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), sequence));
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(file) => { allocated = Some((candidate, file)); break; }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error(error)),
        }
    }
    let (temp_path, mut file) = allocated.ok_or_else(|| {
        StationBacnetFileStoreError::Io("could not allocate transaction temp file".into())
    })?;
    let result = (|| {
        file.write_all(bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        replace_file(&temp_path, target)?;
        sync_directory(parent)?;
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_file(&temp_path); }
    result
}

#[cfg(unix)]
fn replace_file(source: &Path, target: &Path) -> Result<(), StationBacnetFileStoreError> {
    fs::rename(source, target).map_err(io_error)
}

#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> Result<(), StationBacnetFileStoreError> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    #[link(name = "kernel32")]
    extern "system" { fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32; }
    let source_w: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let target_w: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe { MoveFileExW(source_w.as_ptr(), target_w.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) };
    if ok == 0 { Err(io_error(std::io::Error::last_os_error())) } else { Ok(()) }
}

#[cfg(not(any(unix, windows)))]
fn replace_file(_source: &Path, _target: &Path) -> Result<(), StationBacnetFileStoreError> {
    Err(StationBacnetFileStoreError::Io("atomic replacement unsupported on this platform".into()))
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), StationBacnetFileStoreError> {
    File::open(path).and_then(|directory| directory.sync_all()).map_err(io_error)
}

#[cfg(windows)]
fn sync_directory(_path: &Path) -> Result<(), StationBacnetFileStoreError> { Ok(()) }

#[cfg(not(any(unix, windows)))]
fn sync_directory(_path: &Path) -> Result<(), StationBacnetFileStoreError> { Ok(()) }

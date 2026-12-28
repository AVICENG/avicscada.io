//! Station-owned durable BACnet FileStore.
//!
//! File bytes, BACnet File descriptor, content revision and the corresponding
//! audit-chain entry are committed as one replacement of a single envelope.
//! The store is local-filesystem only; it uses an OS lock for cross-process
//! compare-and-swap and fsyncs the temporary file before atomic replacement.

use avic_engineering_core::bacnet_server_contract::{
    BacnetObjectId, BacnetServerFileAccessMethod, BacnetServerFileBinding,
    BacnetServerFileDescriptor, BacnetServerValue,
};
use avic_engineering_core::bacnet_server_file::{
    BacnetFileContentSnapshot, BacnetFileWriteCommit, BacnetFileWritePlan,
};
use avic_engineering_core::bacnet_server_write::{
    BacnetFileDescriptorWriteCommit, BacnetFileWriteAuditEvent, BacnetWritePrincipal,
};
use avic_engineering_core::station_file_resource::MAX_STATION_FILE_CONTENT_BYTES;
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
    Manager(String),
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

    fn key(
        binding: &avic_engineering_core::bacnet_server_contract::BacnetServerFileBinding,
    ) -> String {
        let mut key = String::new();
        for byte in format!(
            "{}\0{}\0{}",
            binding.station_id, binding.generation, binding.file_id
        )
        .as_bytes()
        {
            use std::fmt::Write as _;
            let _ = write!(key, "{byte:02x}");
        }
        key
    }

    fn path(
        &self,
        binding: &avic_engineering_core::bacnet_server_contract::BacnetServerFileBinding,
    ) -> PathBuf {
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
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(io_error)?
            .take(MAX_FILE_ENVELOPE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_FILE_ENVELOPE_BYTES {
            return Err(StationBacnetFileStoreError::CorruptStore(
                "BACnet file envelope exceeds configured bound".into(),
            ));
        }
        let envelope: StationBacnetFileEnvelope = serde_json::from_slice(&bytes)
            .map_err(|error| StationBacnetFileStoreError::CorruptStore(error.to_string()))?;
        if !validate_envelope(&envelope, binding) {
            return Err(StationBacnetFileStoreError::CorruptStore(
                "BACnet file envelope identity/content/audit chain mismatch".into(),
            ));
        }
        Ok(envelope)
    }

    /// Niagara File Export Manager Learn source: enumerate the canonical
    /// Station file namespace in Ord order and project each resource into a
    /// BACnet Learn candidate. No local filesystem path is exposed to BACnet;
    /// identity, generation, MIME type, size and access policy come from the
    /// Station resource store. Modification time remains unknown until the
    /// Station resource schema carries an authoritative timestamp.
    pub fn discover_file_export_candidates(
        &self,
        resources: &avic_engineering_core::station_file_resource::StationFileResourceStore,
        station_id: &str,
        station_generation: u64,
        device: &BacnetServerDevice,
    ) -> Result<
        Vec<avic_engineering_core::bacnet_file_manager::BacnetFileExportCandidate>,
        StationBacnetFileStoreError,
    > {
        let inventory = resources
            .list(station_id, station_generation)
            .map_err(|error| {
                StationBacnetFileStoreError::Manager(format!(
                    "Station file inventory unavailable: {error:?}"
                ))
            })?;
        let metadata = inventory
            .iter()
            .map(avic_engineering_core::bacnet_file_manager::BacnetFileExportMetadata::from_station_resource)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| StationBacnetFileStoreError::Manager(format!(
                "Station file Learn metadata invalid: {error:?}"
            )))?;
        avic_engineering_core::bacnet_file_manager::discover_file_export_candidates(
            device, &metadata,
        )
        .map_err(|error| {
            StationBacnetFileStoreError::Manager(format!(
                "BACnet File Export Manager Learn projection failed: {error:?}"
            ))
        })
    }

    /// Materialize a BACnet stream-file projection from the canonical Station
    /// resource. The resource store remains the Station identity/content authority;
    /// the BACnet envelope adds protocol descriptor state and its audit chain.
    pub fn provision_from_station_resource(
        &self,
        resources: &avic_engineering_core::station_file_resource::StationFileResourceStore,
        descriptor: BacnetServerFileDescriptor,
    ) -> Result<(), StationBacnetFileStoreError> {
        if descriptor.access_method != BacnetServerFileAccessMethod::Stream
            || descriptor.file.station_id.trim().is_empty()
            || descriptor.file.file_id.trim().is_empty()
        {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }
        let resource = resources
            .load(
                &descriptor.file.station_id,
                &descriptor.file.file_id,
                descriptor.file.generation,
            )
            .map_err(|error| {
                StationBacnetFileStoreError::CorruptStore(format!(
                    "canonical Station file load failed: {error:?}"
                ))
            })?;
        if resource.read_only != descriptor.read_only
            || resource.revision != descriptor.content_revision
            || resource.content.len() as u64 != descriptor.file_size
        {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }
        let snapshot = BacnetFileContentSnapshot {
            binding: descriptor.file.clone(),
            content_revision: resource.revision,
            stream_data: Some(resource.content),
            records: None,
        };
        self.create(descriptor, snapshot)
    }

    /// Commit the protocol envelope/audit first, then advance the canonical
    /// Station resource. If the process stops between those durable commits,
    /// replay is idempotent: the already-committed envelope is checked against
    /// the intended bytes and the Station resource is brought forward before
    /// success is returned to the BACnet dispatcher.
    pub fn commit_atomic_write_with_station_resource(
        &self,
        resources: &avic_engineering_core::station_file_resource::StationFileResourceStore,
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
        // Recovery is still a privileged write operation. Validate the
        // trusted principal and generation fence before either idempotent
        // success path below; otherwise a caller could replay a known
        // candidate and bypass the checks in commit_atomic_write().
        if principal.principal_id.trim().is_empty()
            || principal.station_id.trim().is_empty()
            || principal.lease_epoch == 0
            || principal.expected_station_generation == 0
            || binding.station_id != principal.station_id
            || binding.generation != principal.expected_station_generation
        {
            return Err(StationBacnetFileStoreError::InvalidIdentity);
        }
        let plan_revision_matches = matches!(
            plan,
            BacnetFileWritePlan::Stream {
                expected_content_revision: plan_revision,
                ..
            } if *plan_revision == expected_content_revision
        );
        let candidate_bytes = candidate.snapshot.stream_data.as_ref();
        if !plan_revision_matches
            || candidate.snapshot.records.is_some()
            || expected_content_revision.checked_add(1) != Some(candidate.snapshot.content_revision)
            || candidate.snapshot.binding != *binding
            || candidate.descriptor.file != *binding
            || candidate.descriptor.id != object
            || candidate.descriptor.content_revision != candidate.snapshot.content_revision
            || candidate.descriptor.access_method != BacnetServerFileAccessMethod::Stream
            || candidate.descriptor.read_only
            || candidate.descriptor.validate().is_err()
            || candidate_bytes.is_none_or(|bytes| {
                bytes.len() > MAX_STATION_FILE_CONTENT_BYTES
                    || u64::try_from(bytes.len()).ok() != Some(candidate.descriptor.file_size)
            })
        {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }

        let canonical = resources
            .load(&binding.station_id, &binding.file_id, binding.generation)
            .map_err(|error| {
                StationBacnetFileStoreError::CorruptStore(format!(
                    "canonical Station file load failed: {error:?}"
                ))
            })?;
        if canonical.revision == candidate.snapshot.content_revision
            && candidate.snapshot.stream_data.as_ref() == Some(&canonical.content)
        {
            // Recovery after a crash following the Station resource commit.
            let projected = self.load(binding)?;
            if projected.snapshot.content_revision == candidate.snapshot.content_revision
                && projected.snapshot.stream_data == candidate.snapshot.stream_data
                && projected.descriptor == candidate.descriptor
            {
                return Ok(projected);
            }
            return Err(StationBacnetFileStoreError::StaleContentRevision {
                expected: expected_content_revision,
                actual: projected.snapshot.content_revision,
            });
        }
        if canonical.revision != expected_content_revision {
            return Err(StationBacnetFileStoreError::StaleContentRevision {
                expected: expected_content_revision,
                actual: canonical.revision,
            });
        }

        // If the process stopped after the audited FileStore commit but before
        // the canonical Station update, detect that exact candidate and finish
        // the second half instead of attempting a second CAS.
        let committed = match self.load(binding) {
            Ok(projected)
                if projected.snapshot.content_revision == candidate.snapshot.content_revision
                    && projected.snapshot.stream_data == candidate.snapshot.stream_data
                    && projected.descriptor == candidate.descriptor =>
            {
                projected
            }
            Ok(projected) if projected.snapshot.content_revision == expected_content_revision => {
                self.commit_atomic_write(
                    principal,
                    object,
                    expected_content_revision,
                    plan,
                    candidate,
                )?
            }
            Ok(projected) => {
                return Err(StationBacnetFileStoreError::StaleContentRevision {
                    expected: expected_content_revision,
                    actual: projected.snapshot.content_revision,
                });
            }
            Err(error) => return Err(error),
        };
        let bytes = committed
            .snapshot
            .stream_data
            .clone()
            .ok_or(StationBacnetFileStoreError::InvalidCommit)?;
        resources
            .replace_content(
                &binding.station_id,
                &binding.file_id,
                binding.generation,
                expected_content_revision,
                bytes,
            )
            .map_err(|error| {
                StationBacnetFileStoreError::CorruptStore(format!(
                    "canonical Station file commit failed after audited BACnet commit; retry will reconcile: {error:?}"
                ))
            })?;
        Ok(committed)
    }

    /// Provision a file's initial Station-owned bytes and descriptor exactly once.
    pub fn create(
        &self,
        descriptor: BacnetServerFileDescriptor,
        snapshot: BacnetFileContentSnapshot,
    ) -> Result<(), StationBacnetFileStoreError> {
        let content_size_matches = match descriptor.access_method {
            BacnetServerFileAccessMethod::Stream => {
                snapshot
                    .stream_data
                    .as_ref()
                    .and_then(|bytes| u64::try_from(bytes.len()).ok())
                    == Some(descriptor.file_size)
                    && snapshot.records.is_none()
            }
            BacnetServerFileAccessMethod::Record => {
                snapshot.records.as_ref().and_then(|records| {
                    records
                        .iter()
                        .try_fold(0u64, |sum, row| sum.checked_add(row.len() as u64))
                }) == Some(descriptor.file_size)
                    && snapshot.stream_data.is_none()
            }
        };
        if descriptor.file != snapshot.binding
            || descriptor.content_revision != snapshot.content_revision
            || descriptor.validate().is_err()
            || !content_size_matches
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
            } if *plan_revision == expected_content_revision => {
                (*start_position, file_data.as_slice())
            }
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
        let current_bytes = current
            .snapshot
            .stream_data
            .as_ref()
            .ok_or(StationBacnetFileStoreError::InvalidCommit)?;
        let start = usize::try_from(start_position)
            .map_err(|_| StationBacnetFileStoreError::InvalidCommit)?;
        if start > current_bytes.len() {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }
        let end = start
            .checked_add(payload.len())
            .ok_or(StationBacnetFileStoreError::InvalidCommit)?;
        let mut expected_bytes = current_bytes.clone();
        if end > expected_bytes.len() {
            expected_bytes.resize(end, 0);
        }
        expected_bytes[start..end].copy_from_slice(payload);
        if candidate.snapshot.binding != *binding
            || candidate.descriptor.file != *binding
            || candidate.snapshot.content_revision != next_revision
            || candidate.descriptor.content_revision != next_revision
            || candidate.descriptor.id != object
            || candidate.descriptor.validate().is_err()
            || candidate.descriptor.read_only
            || candidate.descriptor.access_method != BacnetServerFileAccessMethod::Stream
            || expected_bytes.len() > MAX_STATION_FILE_CONTENT_BYTES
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
            entry
                .sequence
                .checked_add(1)
                .ok_or(StationBacnetFileStoreError::RevisionExhausted)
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

    /// Commit a Niagara File descriptor WriteProperty together with its
    /// Station content snapshot and audit event. Descriptor-only writes also
    /// advance the envelope revision, so every persisted mutation participates
    /// in the same monotonic CAS/audit chain as AtomicWriteFile.
    pub fn commit_descriptor_write(
        &self,
        principal: &BacnetWritePrincipal,
        object: BacnetObjectId,
        expected_content_revision: u64,
        mut candidate: BacnetFileDescriptorWriteCommit,
        mut event: BacnetFileWriteAuditEvent,
    ) -> Result<BacnetFileDescriptorWriteCommit, StationBacnetFileStoreError> {
        if principal.principal_id.trim().is_empty()
            || principal.station_id.trim().is_empty()
            || principal.lease_epoch == 0
            || principal.expected_station_generation == 0
            || event.principal_id != principal.principal_id
            || event.station_id != principal.station_id
            || event.station_generation != principal.expected_station_generation
            || event.lease_epoch != principal.lease_epoch
            || event.object != object
        {
            return Err(StationBacnetFileStoreError::InvalidIdentity);
        }
        let binding = candidate.snapshot.binding.clone();
        if binding.station_id != principal.station_id {
            return Err(StationBacnetFileStoreError::StaleBinding);
        }
        if binding.generation != principal.expected_station_generation {
            return Err(StationBacnetFileStoreError::StaleGeneration);
        }

        let _lock = StoreLock::acquire(&self.root)?;
        let mut current = self.read_envelope(&binding)?;
        if current.descriptor.id != object
            || current.descriptor.file != binding
            || candidate.descriptor.id != object
            || candidate.descriptor.file != binding
            || candidate.snapshot.binding != binding
        {
            return Err(StationBacnetFileStoreError::StaleBinding);
        }
        if current.snapshot.content_revision != expected_content_revision {
            return Err(StationBacnetFileStoreError::StaleContentRevision {
                expected: expected_content_revision,
                actual: current.snapshot.content_revision,
            });
        }
        let truncates = event.property_id == 42;
        let next_revision = expected_content_revision
            .checked_add(1)
            .ok_or(StationBacnetFileStoreError::RevisionExhausted)?;
        let candidate_revision_valid = candidate.snapshot.content_revision
            == candidate.descriptor.content_revision
            && (candidate.snapshot.content_revision == expected_content_revision
                || (truncates && candidate.snapshot.content_revision == next_revision));
        if !candidate_revision_valid
            || candidate.descriptor.access_method != current.descriptor.access_method
            || candidate.descriptor.read_only != current.descriptor.read_only
            || candidate.descriptor.file_type != current.descriptor.file_type
            || candidate.descriptor.folder_id != current.descriptor.folder_id
        {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }
        let content_unchanged = candidate.snapshot.stream_data == current.snapshot.stream_data
            && candidate.snapshot.records == current.snapshot.records;
        let content_truncated = match current.descriptor.access_method {
            BacnetServerFileAccessMethod::Stream => {
                candidate
                    .snapshot
                    .stream_data
                    .as_ref()
                    .is_some_and(Vec::is_empty)
                    && candidate.snapshot.records.is_none()
            }
            BacnetServerFileAccessMethod::Record => {
                candidate
                    .snapshot
                    .records
                    .as_ref()
                    .is_some_and(Vec::is_empty)
                    && candidate.snapshot.stream_data.is_none()
            }
        };
        let metadata_change_valid = match event.property_id {
            13 => {
                candidate.descriptor.description == current.descriptor.description
                    && candidate.descriptor.object_name == current.descriptor.object_name
                    && candidate.descriptor.file_size == current.descriptor.file_size
                    && candidate.descriptor.modification_date
                        == current.descriptor.modification_date
                    && candidate.descriptor.modification_time
                        == current.descriptor.modification_time
                    && content_unchanged
            }
            28 => {
                candidate.descriptor.archive == current.descriptor.archive
                    && candidate.descriptor.object_name == current.descriptor.object_name
                    && candidate.descriptor.file_size == current.descriptor.file_size
                    && candidate.descriptor.modification_date
                        == current.descriptor.modification_date
                    && candidate.descriptor.modification_time
                        == current.descriptor.modification_time
                    && content_unchanged
            }
            77 => {
                candidate.descriptor.archive == current.descriptor.archive
                    && candidate.descriptor.description == current.descriptor.description
                    && candidate.descriptor.file_size == current.descriptor.file_size
                    && candidate.descriptor.modification_date
                        == current.descriptor.modification_date
                    && candidate.descriptor.modification_time
                        == current.descriptor.modification_time
                    && content_unchanged
            }
            42 => {
                !current.descriptor.read_only
                    && candidate.descriptor.file_size == 0
                    && content_truncated
                    && candidate.descriptor.archive == current.descriptor.archive
                    && candidate.descriptor.description == current.descriptor.description
                    && candidate.descriptor.object_name == current.descriptor.object_name
            }
            _ => false,
        };
        if !metadata_change_valid {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }
        let expected_audit_revision = if truncates {
            next_revision
        } else {
            expected_content_revision
        };
        let audit_values_match = match event.property_id {
            13 => {
                event.previous_value == BacnetServerValue::Boolean(current.descriptor.archive)
                    && event.requested_value
                        == BacnetServerValue::Boolean(candidate.descriptor.archive)
            }
            28 => {
                event.previous_value
                    == BacnetServerValue::Text(current.descriptor.description.clone())
                    && event.requested_value
                        == BacnetServerValue::Text(candidate.descriptor.description.clone())
            }
            77 => {
                event.previous_value
                    == BacnetServerValue::Text(current.descriptor.object_name.clone())
                    && event.requested_value
                        == BacnetServerValue::Text(candidate.descriptor.object_name.clone())
            }
            42 => {
                u32::try_from(current.descriptor.file_size)
                    .ok()
                    .is_some_and(|size| event.previous_value == BacnetServerValue::Unsigned(size))
                    && event.requested_value == BacnetServerValue::Unsigned(0)
            }
            _ => false,
        };
        if event.file_id != binding.file_id
            || event.resulting_content_revision != expected_audit_revision
            || !audit_values_match
        {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }

        candidate.descriptor.content_revision = next_revision;
        candidate.snapshot.content_revision = next_revision;
        event.resulting_content_revision = next_revision;
        candidate
            .descriptor
            .validate()
            .map_err(|_| StationBacnetFileStoreError::InvalidCommit)?;
        let size_matches = match candidate.descriptor.access_method {
            BacnetServerFileAccessMethod::Stream => {
                candidate
                    .snapshot
                    .stream_data
                    .as_ref()
                    .and_then(|bytes| u64::try_from(bytes.len()).ok())
                    == Some(candidate.descriptor.file_size)
                    && candidate.snapshot.records.is_none()
            }
            BacnetServerFileAccessMethod::Record => {
                candidate.snapshot.records.as_ref().and_then(|rows| {
                    rows.iter()
                        .try_fold(0u64, |sum, row| sum.checked_add(row.len() as u64))
                }) == Some(candidate.descriptor.file_size)
                    && candidate.snapshot.stream_data.is_none()
            }
        };
        if !size_matches {
            return Err(StationBacnetFileStoreError::InvalidCommit);
        }

        let payload = serde_json::to_vec(&serde_json::json!({
            "principal_id": event.principal_id,
            "station_id": event.station_id,
            "station_generation": event.station_generation,
            "lease_epoch": event.lease_epoch,
            "object": event.object,
            "file_id": event.file_id,
            "property_id": event.property_id,
            "previous_value": event.previous_value,
            "requested_value": event.requested_value,
            "resulting_content_revision": event.resulting_content_revision,
        }))
        .map_err(|error| StationBacnetFileStoreError::CorruptStore(error.to_string()))?;
        let previous_hash = current
            .audit
            .last()
            .map(|entry| entry.entry_sha256.clone())
            .unwrap_or_else(|| "0".repeat(64));
        let sequence = current.audit.last().map_or(Ok(1), |entry| {
            entry
                .sequence
                .checked_add(1)
                .ok_or(StationBacnetFileStoreError::RevisionExhausted)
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
            start_position: 0,
            payload_length: payload.len(),
            payload_sha256: hex_digest(&payload),
            previous_entry_sha256: previous_hash,
            entry_sha256: String::new(),
        };
        audit.entry_sha256 = audit_digest(&audit)?;
        current.descriptor = candidate.descriptor.clone();
        current.snapshot = candidate.snapshot.clone();
        current.audit.push(audit);
        self.write_envelope(&self.path(&binding), &current)?;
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

fn validate_envelope(
    envelope: &StationBacnetFileEnvelope,
    binding: &BacnetServerFileBinding,
) -> bool {
    if envelope.schema_version != STORE_SCHEMA_VERSION
        || envelope.snapshot.binding != *binding
        || envelope.descriptor.file != *binding
        || envelope.descriptor.content_revision != envelope.snapshot.content_revision
        || envelope.descriptor.validate().is_err()
    {
        return false;
    }

    let content_size_matches = match envelope.descriptor.access_method {
        BacnetServerFileAccessMethod::Stream => {
            envelope
                .snapshot
                .stream_data
                .as_ref()
                .and_then(|bytes| u64::try_from(bytes.len()).ok())
                == Some(envelope.descriptor.file_size)
                && envelope.snapshot.records.is_none()
        }
        BacnetServerFileAccessMethod::Record => {
            envelope.snapshot.records.as_ref().and_then(|records| {
                records.iter().try_fold(0u64, |sum, row| {
                    sum.checked_add(u64::try_from(row.len()).ok()?)
                })
            }) == Some(envelope.descriptor.file_size)
                && envelope.snapshot.stream_data.is_none()
        }
    };
    if !content_size_matches {
        return false;
    }

    let mut previous_hash = "0".repeat(64);
    let mut previous_revision = None;
    for (index, entry) in envelope.audit.iter().enumerate() {
        let expected_sequence = match u64::try_from(index).ok().and_then(|n| n.checked_add(1)) {
            Some(value) => value,
            None => return false,
        };
        let expected_revision = match entry.previous_content_revision.checked_add(1) {
            Some(value) => value,
            None => return false,
        };
        if entry.sequence != expected_sequence
            || entry.previous_entry_sha256 != previous_hash
            || entry.station_id != binding.station_id
            || entry.station_generation != binding.generation
            || entry.object != envelope.descriptor.id
            || entry.principal_id.trim().is_empty()
            || entry.lease_epoch == 0
            || entry.resulting_content_revision != expected_revision
            || previous_revision.is_some_and(|revision| revision != entry.previous_content_revision)
            || entry.payload_sha256.len() != 64
            || !entry
                .payload_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || audit_digest(entry).ok().as_deref() != Some(entry.entry_sha256.as_str())
        {
            return false;
        }
        previous_hash.clone_from(&entry.entry_sha256);
        previous_revision = Some(entry.resulting_content_revision);
    }
    previous_revision.is_none_or(|revision| revision == envelope.snapshot.content_revision)
}

fn audit_digest(
    entry: &StationBacnetFileAuditEntry,
) -> Result<String, StationBacnetFileStoreError> {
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
    let parent = target
        .parent()
        .ok_or_else(|| StationBacnetFileStoreError::Io("target has no parent directory".into()))?;
    let name = target
        .file_name()
        .ok_or_else(|| StationBacnetFileStoreError::Io("target has no file name".into()))?
        .to_string_lossy();
    let mut allocated = None;
    for _ in 0..32 {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), sequence));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                allocated = Some((candidate, file));
                break;
            }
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
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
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
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let source_w: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let target_w: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe {
        MoveFileExW(
            source_w.as_ptr(),
            target_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io_error(std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
fn replace_file(_source: &Path, _target: &Path) -> Result<(), StationBacnetFileStoreError> {
    Err(StationBacnetFileStoreError::Io(
        "atomic replacement unsupported on this platform".into(),
    ))
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), StationBacnetFileStoreError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(io_error)
}

#[cfg(windows)]
fn sync_directory(_path: &Path) -> Result<(), StationBacnetFileStoreError> {
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn sync_directory(_path: &Path) -> Result<(), StationBacnetFileStoreError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use avic_engineering_core::bacnet_server_calendar::{BacnetCalendarDate, BacnetTime};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> (
        BacnetServerFileDescriptor,
        BacnetFileContentSnapshot,
        BacnetObjectId,
        PathBuf,
    ) {
        let binding = BacnetServerFileBinding {
            station_id: "station-atomic".into(),
            file_id: "backup/main".into(),
            generation: 9,
        };
        let object = BacnetObjectId {
            object_type: 10,
            instance: 42,
        };
        let snapshot = BacnetFileContentSnapshot {
            binding: binding.clone(),
            content_revision: 1,
            stream_data: Some(b"abcdef".to_vec()),
            records: None,
        };
        let descriptor = BacnetServerFileDescriptor {
            id: object,
            object_name: "StationBackup".into(),
            description: "Station backup".into(),
            file_type: "application/octet-stream".into(),
            archive: false,
            modification_date: BacnetCalendarDate {
                year: 126,
                month: 12,
                day: 19,
                weekday: 6,
            },
            modification_time: BacnetTime {
                hour: 10,
                minute: 0,
                second: 0,
                hundredths: 0,
            },
            file: binding,
            access_method: BacnetServerFileAccessMethod::Stream,
            read_only: false,
            file_size: 6,
            content_revision: 1,
            folder_id: None,
        };
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "avic-bacnet-filestore-{}-{nonce}",
            std::process::id()
        ));
        (descriptor, snapshot, object, root)
    }

    #[test]
    fn load_rejects_audit_chain_with_a_rewritten_genesis_link() {
        let (descriptor, snapshot, object, root) = fixture();
        let store = StationBacnetFileStore::open(&root).unwrap();
        store.create(descriptor.clone(), snapshot.clone()).unwrap();
        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        let plan = BacnetFileWritePlan::Stream {
            binding: snapshot.binding.clone(),
            start_position: 0,
            file_data: b"Q".to_vec(),
            expected_content_revision: 1,
        };
        let candidate = BacnetFileWriteCommit {
            descriptor: BacnetServerFileDescriptor {
                file_size: 6,
                content_revision: 2,
                ..descriptor
            },
            snapshot: BacnetFileContentSnapshot {
                binding: snapshot.binding.clone(),
                content_revision: 2,
                stream_data: Some(b"Qbcdef".to_vec()),
                records: None,
            },
        };
        store
            .commit_atomic_write(&principal, object, 1, &plan, candidate)
            .unwrap();

        let path = store.path(&snapshot.binding);
        let mut envelope: StationBacnetFileEnvelope =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        envelope.audit[0].previous_entry_sha256 = "f".repeat(64);
        envelope.audit[0].entry_sha256 = audit_digest(&envelope.audit[0]).unwrap();
        fs::write(&path, serde_json::to_vec(&envelope).unwrap()).unwrap();

        assert!(matches!(
            store.load(&snapshot.binding),
            Err(StationBacnetFileStoreError::CorruptStore(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn load_rejects_descriptor_size_that_disagrees_with_persisted_bytes() {
        let (descriptor, snapshot, _, root) = fixture();
        let store = StationBacnetFileStore::open(&root).unwrap();
        store.create(descriptor, snapshot.clone()).unwrap();
        let path = store.path(&snapshot.binding);
        let mut envelope: StationBacnetFileEnvelope =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        envelope.descriptor.file_size += 1;
        fs::write(&path, serde_json::to_vec(&envelope).unwrap()).unwrap();
        assert!(matches!(
            store.load(&snapshot.binding),
            Err(StationBacnetFileStoreError::CorruptStore(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn canonical_station_resource_provisions_and_receives_bacnet_file_writes() {
        let (descriptor, _snapshot, object, root) = fixture();
        let resources_root = root.join("station-resources");
        let resources =
            avic_engineering_core::station_file_resource::StationFileResourceStore::open(
                &resources_root,
            )
            .unwrap();
        let resource = avic_engineering_core::station_file_resource::StationFileResource {
            schema_version:
                avic_engineering_core::station_file_resource::STATION_FILE_RESOURCE_SCHEMA_VERSION,
            station_id: "station-atomic".into(),
            station_generation: 9,
            file_id: "backup/main".into(),
            file_ord: "station:files/backup/main".into(),
            name: "backup.bin".into(),
            mime_type: "application/octet-stream".into(),
            revision: 1,
            read_only: false,
            content: b"abcdef".to_vec(),
        };
        resources.create(&resource).unwrap();

        let store = StationBacnetFileStore::open(&root).unwrap();
        store
            .provision_from_station_resource(&resources, descriptor.clone())
            .unwrap();
        let projected = store.load(&descriptor.file).unwrap();
        assert_eq!(
            projected.snapshot.stream_data.as_deref(),
            Some(&b"abcdef"[..])
        );

        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        let plan = BacnetFileWritePlan::Stream {
            binding: descriptor.file.clone(),
            start_position: 2,
            file_data: b"XYZ".to_vec(),
            expected_content_revision: 1,
        };
        let candidate = BacnetFileWriteCommit {
            descriptor: BacnetServerFileDescriptor {
                file_size: 6,
                content_revision: 2,
                ..descriptor.clone()
            },
            snapshot: BacnetFileContentSnapshot {
                binding: descriptor.file.clone(),
                content_revision: 2,
                stream_data: Some(b"abXYZf".to_vec()),
                records: None,
            },
        };
        store
            .commit_atomic_write_with_station_resource(
                &resources, &principal, object, 1, &plan, candidate,
            )
            .unwrap();
        let canonical = resources.load("station-atomic", "backup/main", 9).unwrap();
        assert_eq!(canonical.revision, 2);
        assert_eq!(canonical.content, b"abXYZf");
        let audit = store.audit_history(&descriptor.file).unwrap();
        assert_eq!(audit.len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn atomic_write_persists_bytes_descriptor_revision_and_audit_together() {
        let (descriptor, snapshot, object, root) = fixture();
        let store = StationBacnetFileStore::open(&root).unwrap();
        store.create(descriptor.clone(), snapshot.clone()).unwrap();
        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        let plan = BacnetFileWritePlan::Stream {
            binding: snapshot.binding.clone(),
            start_position: 2,
            file_data: b"XYZ".to_vec(),
            expected_content_revision: 1,
        };
        let candidate = BacnetFileWriteCommit {
            descriptor: BacnetServerFileDescriptor {
                file_size: 6,
                content_revision: 2,
                ..descriptor
            },
            snapshot: BacnetFileContentSnapshot {
                binding: snapshot.binding.clone(),
                content_revision: 2,
                stream_data: Some(b"abXYZf".to_vec()),
                records: None,
            },
        };
        store
            .commit_atomic_write(&principal, object, 1, &plan, candidate)
            .unwrap();
        let loaded = store.load(&snapshot.binding).unwrap();
        assert_eq!(loaded.snapshot.stream_data.as_deref(), Some(&b"abXYZf"[..]));
        assert_eq!(loaded.descriptor.file_size, 6);
        assert_eq!(loaded.descriptor.content_revision, 2);
        let audit = store.audit_history(&snapshot.binding).unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].previous_content_revision, 1);
        assert_eq!(audit[0].resulting_content_revision, 2);
        assert_eq!(audit[0].principal_id, "engineer-1");
        assert_eq!(audit[0].payload_sha256, hex_digest(b"XYZ"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn descriptor_metadata_write_is_atomic_and_advances_store_revision() {
        let (descriptor, snapshot, object, root) = fixture();
        let store = StationBacnetFileStore::open(&root).unwrap();
        store.create(descriptor.clone(), snapshot.clone()).unwrap();
        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        let mut candidate_descriptor = descriptor.clone();
        candidate_descriptor.archive = true;
        let event = BacnetFileWriteAuditEvent {
            principal_id: principal.principal_id.clone(),
            station_id: principal.station_id.clone(),
            station_generation: principal.expected_station_generation,
            lease_epoch: principal.lease_epoch,
            object,
            file_id: snapshot.binding.file_id.clone(),
            property_id: 13,
            previous_value:
                avic_engineering_core::bacnet_server_contract::BacnetServerValue::Boolean(false),
            requested_value:
                avic_engineering_core::bacnet_server_contract::BacnetServerValue::Boolean(true),
            resulting_content_revision: 1,
        };
        let committed = store
            .commit_descriptor_write(
                &principal,
                object,
                1,
                BacnetFileDescriptorWriteCommit {
                    descriptor: candidate_descriptor,
                    snapshot: snapshot.clone(),
                },
                event,
            )
            .unwrap();
        assert!(committed.descriptor.archive);
        assert_eq!(committed.descriptor.content_revision, 2);
        assert_eq!(committed.snapshot.content_revision, 2);
        assert_eq!(committed.snapshot.stream_data, snapshot.stream_data);
        let audit = store.audit_history(&snapshot.binding).unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].previous_content_revision, 1);
        assert_eq!(audit[0].resulting_content_revision, 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn descriptor_write_rejects_audit_values_that_do_not_match_candidate() {
        let (descriptor, snapshot, object, root) = fixture();
        let store = StationBacnetFileStore::open(&root).unwrap();
        store.create(descriptor.clone(), snapshot.clone()).unwrap();
        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        let mut candidate_descriptor = descriptor.clone();
        candidate_descriptor.archive = true;
        let event = BacnetFileWriteAuditEvent {
            principal_id: principal.principal_id.clone(),
            station_id: principal.station_id.clone(),
            station_generation: principal.expected_station_generation,
            lease_epoch: principal.lease_epoch,
            object,
            file_id: snapshot.binding.file_id.clone(),
            property_id: 13,
            previous_value: BacnetServerValue::Boolean(false),
            requested_value: BacnetServerValue::Boolean(false),
            resulting_content_revision: 1,
        };
        assert!(matches!(
            store.commit_descriptor_write(
                &principal,
                object,
                1,
                BacnetFileDescriptorWriteCommit {
                    descriptor: candidate_descriptor,
                    snapshot: snapshot.clone(),
                },
                event,
            ),
            Err(StationBacnetFileStoreError::InvalidCommit)
        ));
        let loaded = store.load(&snapshot.binding).unwrap();
        assert!(!loaded.descriptor.archive);
        assert_eq!(loaded.snapshot, snapshot);
        assert!(store.audit_history(&snapshot.binding).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn file_size_zero_descriptor_write_truncates_bytes_in_same_transaction() {
        let (descriptor, snapshot, object, root) = fixture();
        let store = StationBacnetFileStore::open(&root).unwrap();
        store.create(descriptor.clone(), snapshot.clone()).unwrap();
        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        let mut candidate_descriptor = descriptor;
        candidate_descriptor.file_size = 0;
        candidate_descriptor.content_revision = 2;
        let event = BacnetFileWriteAuditEvent {
            principal_id: principal.principal_id.clone(),
            station_id: principal.station_id.clone(),
            station_generation: principal.expected_station_generation,
            lease_epoch: principal.lease_epoch,
            object,
            file_id: snapshot.binding.file_id.clone(),
            property_id: 42,
            previous_value:
                avic_engineering_core::bacnet_server_contract::BacnetServerValue::Unsigned(6),
            requested_value:
                avic_engineering_core::bacnet_server_contract::BacnetServerValue::Unsigned(0),
            resulting_content_revision: 2,
        };
        let committed = store
            .commit_descriptor_write(
                &principal,
                object,
                1,
                BacnetFileDescriptorWriteCommit {
                    descriptor: candidate_descriptor,
                    snapshot: BacnetFileContentSnapshot {
                        binding: snapshot.binding.clone(),
                        content_revision: 2,
                        stream_data: Some(Vec::new()),
                        records: None,
                    },
                },
                event,
            )
            .unwrap();
        assert_eq!(committed.descriptor.file_size, 0);
        assert_eq!(committed.snapshot.stream_data.as_deref(), Some(&[][..]));
        assert_eq!(committed.descriptor.content_revision, 2);
        assert_eq!(store.audit_history(&snapshot.binding).unwrap().len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn atomic_write_store_rejects_content_beyond_canonical_station_limit() {
        let (descriptor, snapshot, object, root) = fixture();
        let store = StationBacnetFileStore::open(&root).unwrap();
        store.create(descriptor.clone(), snapshot.clone()).unwrap();
        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        let oversized = vec![0u8; MAX_STATION_FILE_CONTENT_BYTES + 1];
        let plan = BacnetFileWritePlan::Stream {
            binding: snapshot.binding.clone(),
            start_position: 0,
            file_data: oversized.clone(),
            expected_content_revision: 1,
        };
        let candidate = BacnetFileWriteCommit {
            descriptor: BacnetServerFileDescriptor {
                file_size: oversized.len() as u64,
                content_revision: 2,
                ..descriptor
            },
            snapshot: BacnetFileContentSnapshot {
                binding: snapshot.binding.clone(),
                content_revision: 2,
                stream_data: Some(oversized),
                records: None,
            },
        };
        assert_eq!(
            store.commit_atomic_write(&principal, object, 1, &plan, candidate),
            Err(StationBacnetFileStoreError::InvalidCommit)
        );
        let unchanged = store.load(&snapshot.binding).unwrap();
        assert_eq!(unchanged.snapshot, snapshot);
        assert!(store.audit_history(&snapshot.binding).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn atomic_write_rejects_stale_revision_without_changing_file_or_audit() {
        let (descriptor, snapshot, object, root) = fixture();
        let store = StationBacnetFileStore::open(&root).unwrap();
        store.create(descriptor.clone(), snapshot.clone()).unwrap();
        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        let plan = BacnetFileWritePlan::Stream {
            binding: snapshot.binding.clone(),
            start_position: 0,
            file_data: b"Q".to_vec(),
            expected_content_revision: 0,
        };
        let candidate = BacnetFileWriteCommit {
            descriptor,
            snapshot: snapshot.clone(),
        };
        assert!(matches!(
            store.commit_atomic_write(&principal, object, 0, &plan, candidate),
            Err(StationBacnetFileStoreError::StaleContentRevision { .. })
        ));
        let loaded = store.load(&snapshot.binding).unwrap();
        assert_eq!(loaded.snapshot.stream_data, snapshot.stream_data);
        assert_eq!(loaded.snapshot.content_revision, 1);
        assert!(store.audit_history(&snapshot.binding).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn atomic_write_rejects_generation_mismatch_before_commit() {
        let (descriptor, snapshot, object, root) = fixture();
        let store = StationBacnetFileStore::open(&root).unwrap();
        store.create(descriptor.clone(), snapshot.clone()).unwrap();
        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 8,
            lease_epoch: 17,
        };
        let plan = BacnetFileWritePlan::Stream {
            binding: snapshot.binding.clone(),
            start_position: 0,
            file_data: b"Q".to_vec(),
            expected_content_revision: 1,
        };
        assert!(matches!(
            store.commit_atomic_write(
                &principal,
                object,
                1,
                &plan,
                BacnetFileWriteCommit {
                    descriptor,
                    snapshot: snapshot.clone(),
                }
            ),
            Err(StationBacnetFileStoreError::StaleGeneration)
        ));
        assert_eq!(
            store
                .load(&snapshot.binding)
                .unwrap()
                .snapshot
                .content_revision,
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn atomic_write_retry_reconciles_station_resource_after_interrupted_projection_commit() {
        let (descriptor, _snapshot, object, root) = fixture();
        let resources_root = root.join("station-resources");
        let resources =
            avic_engineering_core::station_file_resource::StationFileResourceStore::open(
                &resources_root,
            )
            .unwrap();
        let resource = avic_engineering_core::station_file_resource::StationFileResource {
            schema_version:
                avic_engineering_core::station_file_resource::STATION_FILE_RESOURCE_SCHEMA_VERSION,
            station_id: "station-atomic".into(),
            station_generation: 9,
            file_id: "backup/main".into(),
            file_ord: "station:files/backup/main".into(),
            name: "backup.bin".into(),
            mime_type: "application/octet-stream".into(),
            revision: 1,
            read_only: false,
            content: b"abcdef".to_vec(),
        };
        resources.create(&resource).unwrap();

        let store = StationBacnetFileStore::open(&root).unwrap();
        store
            .provision_from_station_resource(&resources, descriptor.clone())
            .unwrap();
        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        let plan = BacnetFileWritePlan::Stream {
            binding: descriptor.file.clone(),
            start_position: 2,
            file_data: b"XYZ".to_vec(),
            expected_content_revision: 1,
        };
        let candidate = BacnetFileWriteCommit {
            descriptor: BacnetServerFileDescriptor {
                file_size: 6,
                content_revision: 2,
                ..descriptor.clone()
            },
            snapshot: BacnetFileContentSnapshot {
                binding: descriptor.file.clone(),
                content_revision: 2,
                stream_data: Some(b"abXYZf".to_vec()),
                records: None,
            },
        };

        // Simulate process interruption after the atomic BACnet envelope
        // (including its audit entry) was committed, but before the canonical
        // Station resource projection was advanced.
        store
            .commit_atomic_write(&principal, object, 1, &plan, candidate.clone())
            .unwrap();
        let canonical_before_retry = resources.load("station-atomic", "backup/main", 9).unwrap();
        assert_eq!(canonical_before_retry.revision, 1);
        assert_eq!(canonical_before_retry.content, b"abcdef");

        let recovered = store
            .commit_atomic_write_with_station_resource(
                &resources, &principal, object, 1, &plan, candidate,
            )
            .unwrap();

        let canonical_after_retry = resources.load("station-atomic", "backup/main", 9).unwrap();
        assert_eq!(canonical_after_retry.revision, 2);
        assert_eq!(canonical_after_retry.content, b"abXYZf");
        assert_eq!(recovered.snapshot.content_revision, 2);
        assert_eq!(
            recovered.snapshot.stream_data.as_deref(),
            Some(&b"abXYZf"[..])
        );
        assert_eq!(store.audit_history(&descriptor.file).unwrap().len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn atomic_write_retry_is_idempotent_after_station_resource_commit() {
        let (descriptor, _snapshot, object, root) = fixture();
        let resources_root = root.join("station-resources");
        let resources =
            avic_engineering_core::station_file_resource::StationFileResourceStore::open(
                &resources_root,
            )
            .unwrap();
        let resource = avic_engineering_core::station_file_resource::StationFileResource {
            schema_version:
                avic_engineering_core::station_file_resource::STATION_FILE_RESOURCE_SCHEMA_VERSION,
            station_id: "station-atomic".into(),
            station_generation: 9,
            file_id: "backup/main".into(),
            file_ord: "station:files/backup/main".into(),
            name: "backup.bin".into(),
            mime_type: "application/octet-stream".into(),
            revision: 1,
            read_only: false,
            content: b"abcdef".to_vec(),
        };
        resources.create(&resource).unwrap();

        let store = StationBacnetFileStore::open(&root).unwrap();
        store
            .provision_from_station_resource(&resources, descriptor.clone())
            .unwrap();
        let principal = BacnetWritePrincipal {
            principal_id: "engineer-1".into(),
            station_id: "station-atomic".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        let plan = BacnetFileWritePlan::Stream {
            binding: descriptor.file.clone(),
            start_position: 2,
            file_data: b"XYZ".to_vec(),
            expected_content_revision: 1,
        };
        let candidate = BacnetFileWriteCommit {
            descriptor: BacnetServerFileDescriptor {
                file_size: 6,
                content_revision: 2,
                ..descriptor.clone()
            },
            snapshot: BacnetFileContentSnapshot {
                binding: descriptor.file.clone(),
                content_revision: 2,
                stream_data: Some(b"abXYZf".to_vec()),
                records: None,
            },
        };

        // Simulate interruption after both durable stores advanced but before
        // the BACnet dispatcher received the successful result.
        store
            .commit_atomic_write(&principal, object, 1, &plan, candidate.clone())
            .unwrap();
        resources
            .replace_content("station-atomic", "backup/main", 9, 1, b"abXYZf".to_vec())
            .unwrap();

        let unauthorized = BacnetWritePrincipal {
            principal_id: "replayed-untrusted-caller".into(),
            station_id: "another-station".into(),
            expected_station_generation: 9,
            lease_epoch: 17,
        };
        assert_eq!(
            store.commit_atomic_write_with_station_resource(
                &resources,
                &unauthorized,
                object,
                1,
                &plan,
                candidate.clone(),
            ),
            Err(StationBacnetFileStoreError::InvalidIdentity)
        );

        let retried = store
            .commit_atomic_write_with_station_resource(
                &resources, &principal, object, 1, &plan, candidate,
            )
            .unwrap();
        let canonical = resources.load("station-atomic", "backup/main", 9).unwrap();
        assert_eq!(canonical.revision, 2);
        assert_eq!(canonical.content, b"abXYZf");
        assert_eq!(retried.snapshot.content_revision, 2);
        assert_eq!(
            retried.snapshot.stream_data.as_deref(),
            Some(&b"abXYZf"[..])
        );
        assert_eq!(store.audit_history(&descriptor.file).unwrap().len(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}

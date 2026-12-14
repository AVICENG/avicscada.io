//! Durable, cross-process Project Store.
//!
//! Each committed revision is an immutable, versioned project document.
//! The current document is replaced atomically only after the revision
//! snapshot has been flushed. An OS file lock serializes writers/readers
//! across processes. This is a local-filesystem store; network filesystem
//! locking/durability semantics are not claimed.
use crate::project_model::{
    decode_project_document, encode_project_document, validate_project_write, ProjectModelError,
    ProjectWritePrecondition, SystemProject, MAX_PROJECT_DOCUMENT_BYTES,
};
use crate::station_model::{
    decode_station_document, encode_station_document, validate_station_write, DiscoveryObservation,
    StationDomainDocument, StationModelError, StationWritePrecondition, MAX_STATION_DOCUMENT_BYTES,
};
use crate::BlockTypeRegistry;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DurableRevisionRecord {
    pub project_id: String,
    pub revision: u64,
    pub parent_revision: Option<u64>,
    pub actor: String,
    pub document_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationRevisionRecord {
    pub project_id: String,
    pub application_id: String,
    pub revision: u64,
    pub parent_revision: Option<u64>,
    pub application_revision: u64,
    pub actor: String,
    pub document_bytes: usize,
}

/// A single-lock, revision-consistent read snapshot for Engineering Tree queries.
#[derive(Clone, Debug)]
pub struct ProjectStationSnapshot {
    pub project: SystemProject,
    pub station_documents: Vec<StationDomainDocument>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DurableProjectStoreError {
    AlreadyExists(String),
    NotFound(String),
    InvalidActor,
    InvalidProject(ProjectModelError),
    Conflict(ProjectModelError),
    InvalidStation(StationModelError),
    StationConflict(StationModelError),
    RevisionExhausted,
    Io(String),
    CorruptStore(String),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RevisionEnvelope {
    schema_version: u16,
    record: DurableRevisionRecord,
    document: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StationRevisionEnvelope {
    schema_version: u16,
    record: StationRevisionRecord,
    document: Vec<u8>,
}

struct StoreLock(File);

impl StoreLock {
    fn acquire(root: &Path) -> Result<Self, DurableProjectStoreError> {
        fs::create_dir_all(root).map_err(io_error)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join(".avic-project-store.lock"))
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
pub struct DurableProjectStore {
    root: PathBuf,
}

impl DurableProjectStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, DurableProjectStoreError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(io_error)?;
        let metadata = fs::metadata(&root).map_err(io_error)?;
        if !metadata.is_dir() {
            return Err(DurableProjectStoreError::Io(
                "project store path is not a directory".into(),
            ));
        }
        Ok(Self { root })
    }

    fn project_key(project_id: &str) -> String {
        let mut key = String::with_capacity(project_id.len() * 2);
        for byte in project_id.as_bytes() {
            use std::fmt::Write as _;
            let _ = write!(key, "{byte:02x}");
        }
        key
    }

    fn current_path(&self, project_id: &str) -> PathBuf {
        self.root
            .join(format!("{}.current.json", Self::project_key(project_id)))
    }

    fn station_current_path(&self, project_id: &str, application_id: &str) -> PathBuf {
        self.root.join(format!(
            "{}.{}.station.current.json",
            Self::project_key(project_id),
            Self::project_key(application_id)
        ))
    }

    fn station_revision_path(
        &self,
        project_id: &str,
        application_id: &str,
        revision: u64,
    ) -> PathBuf {
        self.root.join(format!(
            "{}.{}.station.rev-{revision}.json",
            Self::project_key(project_id),
            Self::project_key(application_id)
        ))
    }

    fn revision_path(&self, project_id: &str, revision: u64) -> PathBuf {
        self.root.join(format!(
            "{}.rev-{revision}.json",
            Self::project_key(project_id)
        ))
    }

    fn read_current(
        &self,
        project_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<SystemProject, DurableProjectStoreError> {
        let mut bytes = Vec::new();
        File::open(self.current_path(project_id))
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    DurableProjectStoreError::NotFound(project_id.to_owned())
                } else {
                    io_error(error)
                }
            })?
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        let project = decode_project_document(&bytes, registry)
            .map_err(DurableProjectStoreError::InvalidProject)?;
        if project.id != project_id {
            return Err(DurableProjectStoreError::CorruptStore(
                "current document project identity mismatch".into(),
            ));
        }
        Ok(project)
    }

    fn read_station_current(
        &self,
        project_id: &str,
        application_id: &str,
    ) -> Result<StationDomainDocument, DurableProjectStoreError> {
        let path = self.station_current_path(project_id, application_id);
        let metadata = fs::metadata(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                DurableProjectStoreError::NotFound(format!("{project_id}/{application_id}"))
            } else {
                io_error(error)
            }
        })?;
        if metadata.len() > MAX_STATION_DOCUMENT_BYTES as u64 {
            return Err(DurableProjectStoreError::CorruptStore(
                "Station document exceeds size limit".into(),
            ));
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        File::open(path)
            .map_err(io_error)?
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        let document =
            decode_station_document(&bytes).map_err(DurableProjectStoreError::InvalidStation)?;
        if document.project_id != project_id || document.application_id != application_id {
            return Err(DurableProjectStoreError::CorruptStore(
                "Station resource identity mismatch".into(),
            ));
        }
        Ok(document)
    }

    fn write_station_revision(
        &self,
        record: StationRevisionRecord,
        document: Vec<u8>,
    ) -> Result<(), DurableProjectStoreError> {
        let envelope = StationRevisionEnvelope {
            schema_version: 1,
            record,
            document,
        };
        let bytes = serde_json::to_vec(&envelope)
            .map_err(|error| DurableProjectStoreError::CorruptStore(error.to_string()))?;
        atomic_replace(
            &self.station_revision_path(
                &envelope.record.project_id,
                &envelope.record.application_id,
                envelope.record.revision,
            ),
            &bytes,
        )
    }

    fn write_revision(
        &self,
        record: DurableRevisionRecord,
        document: Vec<u8>,
    ) -> Result<(), DurableProjectStoreError> {
        let envelope = RevisionEnvelope {
            schema_version: 1,
            record,
            document,
        };
        let bytes = serde_json::to_vec(&envelope)
            .map_err(|error| DurableProjectStoreError::CorruptStore(error.to_string()))?;
        atomic_replace(
            &self.revision_path(&envelope.record.project_id, envelope.record.revision),
            &bytes,
        )
    }

    pub fn create(
        &self,
        project: SystemProject,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<DurableRevisionRecord, DurableProjectStoreError> {
        if actor.trim().is_empty() {
            return Err(DurableProjectStoreError::InvalidActor);
        }
        let document = encode_project_document(&project, registry)
            .map_err(DurableProjectStoreError::InvalidProject)?;
        let _lock = StoreLock::acquire(&self.root)?;
        let current = self.current_path(&project.id);
        if current.exists() {
            return Err(DurableProjectStoreError::AlreadyExists(project.id));
        }
        let record = DurableRevisionRecord {
            project_id: project.id.clone(),
            revision: project.revision,
            parent_revision: None,
            actor: actor.to_owned(),
            document_bytes: document.len(),
        };
        self.write_revision(record.clone(), document.clone())?;
        atomic_replace(&current, &document)?;
        Ok(record)
    }

    pub fn load(
        &self,
        project_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<SystemProject, DurableProjectStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        self.read_current(project_id, registry)
    }

    /// Load Project and all existing Station resources under one Store lock.
    ///
    /// The returned documents therefore belong to one consistent configuration
    /// snapshot. Missing Station resources remain absent; stale or unreadable
    /// resources fail closed instead of being silently omitted.
    pub fn load_project_station_snapshot(
        &self,
        project_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<ProjectStationSnapshot, DurableProjectStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        let project = self.read_current(project_id, registry)?;
        let mut station_documents = Vec::new();

        for application in &project.applications {
            let path = self.station_current_path(project_id, &application.id);
            match fs::metadata(&path) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error(error)),
            }

            let document = self.read_station_current(project_id, &application.id)?;
            if document.application_revision != application.revision {
                return Err(DurableProjectStoreError::StationConflict(
                    StationModelError::RevisionConflict {
                        expected: document.application_revision,
                        actual: application.revision,
                    },
                ));
            }
            station_documents.push(document);
        }

        Ok(ProjectStationSnapshot {
            project,
            station_documents,
        })
    }

    pub fn save(
        &self,
        proposed: SystemProject,
        precondition: &ProjectWritePrecondition,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<DurableRevisionRecord, DurableProjectStoreError> {
        if actor.trim().is_empty() {
            return Err(DurableProjectStoreError::InvalidActor);
        }
        let document = encode_project_document(&proposed, registry)
            .map_err(DurableProjectStoreError::InvalidProject)?;
        if document.len() > MAX_PROJECT_DOCUMENT_BYTES {
            return Err(DurableProjectStoreError::InvalidProject(
                ProjectModelError::DocumentTooLarge,
            ));
        }
        let _lock = StoreLock::acquire(&self.root)?;
        let current = self.read_current(&precondition.project_id, registry)?;
        validate_project_write(&current, &proposed, precondition, registry)
            .map_err(DurableProjectStoreError::Conflict)?;
        let record = DurableRevisionRecord {
            project_id: proposed.id.clone(),
            revision: proposed.revision,
            parent_revision: Some(current.revision),
            actor: actor.to_owned(),
            document_bytes: document.len(),
        };
        // Snapshot first. If current replacement fails, the extra snapshot is
        // an uncommitted orphan and is excluded from history (revision > current).
        self.write_revision(record.clone(), document.clone())?;
        atomic_replace(&self.current_path(&proposed.id), &document)?;
        Ok(record)
    }

    /// Create a Station configuration resource under the same cross-process
    /// lock as Project writes. The resource is bound to the current Application
    /// revision and is never mixed with runtime telemetry.
    pub fn create_station_domain(
        &self,
        document: StationDomainDocument,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<StationRevisionRecord, DurableProjectStoreError> {
        if actor.trim().is_empty() {
            return Err(DurableProjectStoreError::InvalidActor);
        }
        let bytes =
            encode_station_document(&document).map_err(DurableProjectStoreError::InvalidStation)?;
        let _lock = StoreLock::acquire(&self.root)?;
        let project = self.read_current(&document.project_id, registry)?;
        let application = project
            .applications
            .iter()
            .find(|application| application.id == document.application_id)
            .ok_or_else(|| {
                DurableProjectStoreError::NotFound(format!(
                    "{}/{}",
                    document.project_id, document.application_id
                ))
            })?;
        if application.revision != document.application_revision {
            return Err(DurableProjectStoreError::StationConflict(
                StationModelError::RevisionConflict {
                    expected: document.application_revision,
                    actual: application.revision,
                },
            ));
        }
        let current_path =
            self.station_current_path(&document.project_id, &document.application_id);
        if current_path.exists() {
            return Err(DurableProjectStoreError::AlreadyExists(format!(
                "{}/{}",
                document.project_id, document.application_id
            )));
        }
        let revision_path = self.station_revision_path(
            &document.project_id,
            &document.application_id,
            document.revision,
        );
        if revision_path.exists() {
            return Err(DurableProjectStoreError::AlreadyExists(
                revision_path.display().to_string(),
            ));
        }
        let record = StationRevisionRecord {
            project_id: document.project_id.clone(),
            application_id: document.application_id.clone(),
            revision: document.revision,
            parent_revision: None,
            application_revision: document.application_revision,
            actor: actor.to_owned(),
            document_bytes: bytes.len(),
        };
        self.write_station_revision(record.clone(), bytes.clone())?;
        atomic_replace(&current_path, &bytes)?;
        Ok(record)
    }

    /// Load the current Station resource. A stale Application binding is
    /// reported explicitly; callers must not silently treat it as current.
    pub fn load_station_domain(
        &self,
        project_id: &str,
        application_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<StationDomainDocument, DurableProjectStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        let project = self.read_current(project_id, registry)?;
        let application = project
            .applications
            .iter()
            .find(|application| application.id == application_id)
            .ok_or_else(|| {
                DurableProjectStoreError::NotFound(format!("{project_id}/{application_id}"))
            })?;
        let document = self.read_station_current(project_id, application_id)?;
        if application.revision != document.application_revision {
            return Err(DurableProjectStoreError::StationConflict(
                StationModelError::RevisionConflict {
                    expected: document.application_revision,
                    actual: application.revision,
                },
            ));
        }
        Ok(document)
    }

    /// Compare-and-swap a Station resource against both its own revisions and
    /// the Application revision. Project and Station writes share one OS lock.
    pub fn save_station_domain(
        &self,
        proposed: StationDomainDocument,
        precondition: &StationWritePrecondition,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<StationRevisionRecord, DurableProjectStoreError> {
        if actor.trim().is_empty() {
            return Err(DurableProjectStoreError::InvalidActor);
        }
        let bytes =
            encode_station_document(&proposed).map_err(DurableProjectStoreError::InvalidStation)?;
        if bytes.len() > MAX_STATION_DOCUMENT_BYTES {
            return Err(DurableProjectStoreError::InvalidStation(
                StationModelError::DocumentTooLarge,
            ));
        }
        let _lock = StoreLock::acquire(&self.root)?;
        let project = self.read_current(&precondition.project_id, registry)?;
        let application = project
            .applications
            .iter()
            .find(|application| application.id == precondition.application_id)
            .ok_or_else(|| {
                DurableProjectStoreError::NotFound(format!(
                    "{}/{}",
                    precondition.project_id, precondition.application_id
                ))
            })?;
        if application.revision != precondition.expected_application_revision
            || proposed.application_revision != application.revision
        {
            return Err(DurableProjectStoreError::StationConflict(
                StationModelError::RevisionConflict {
                    expected: precondition.expected_application_revision,
                    actual: application.revision,
                },
            ));
        }
        let current =
            self.read_station_current(&precondition.project_id, &precondition.application_id)?;
        validate_station_write(&current, &proposed, &precondition.station_id, precondition)
            .map_err(DurableProjectStoreError::StationConflict)?;
        let revision_path = self.station_revision_path(
            &proposed.project_id,
            &proposed.application_id,
            proposed.revision,
        );
        if revision_path.exists() {
            return Err(DurableProjectStoreError::AlreadyExists(
                revision_path.display().to_string(),
            ));
        }
        let record = StationRevisionRecord {
            project_id: proposed.project_id.clone(),
            application_id: proposed.application_id.clone(),
            revision: proposed.revision,
            parent_revision: Some(current.revision),
            application_revision: proposed.application_revision,
            actor: actor.to_owned(),
            document_bytes: bytes.len(),
        };
        self.write_station_revision(record.clone(), bytes.clone())?;
        atomic_replace(
            &self.station_current_path(&proposed.project_id, &proposed.application_id),
            &bytes,
        )?;
        Ok(record)
    }

    /// Append trusted, already-parsed Worker observations to the canonical
    /// Station Discovery Inbox. This is a persistence operation only: callers
    /// must authorize and audit the discovery result before invoking it.
    /// Repeated observations for the same driver/address update the pending
    /// record instead of creating duplicate inbox rows.
    pub fn append_discovery_observations(
        &self,
        project_id: &str,
        application_id: &str,
        station_id: &str,
        observations: &[DiscoveryObservation],
        precondition: &StationWritePrecondition,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<StationRevisionRecord, DurableProjectStoreError> {
        if actor.trim().is_empty() {
            return Err(DurableProjectStoreError::InvalidActor);
        }
        if observations.is_empty() {
            return Err(DurableProjectStoreError::InvalidStation(
                StationModelError::InvalidDiscoveryObservation("empty-batch".into()),
            ));
        }
        if precondition.project_id != project_id
            || precondition.application_id != application_id
            || precondition.station_id != station_id
        {
            return Err(DurableProjectStoreError::StationConflict(
                StationModelError::IdentityChanged,
            ));
        }

        let mut proposed = self.load_station_domain(project_id, application_id, registry)?;
        let station = proposed
            .stations
            .iter_mut()
            .find(|station| station.id == station_id)
            .ok_or_else(|| DurableProjectStoreError::NotFound(station_id.to_owned()))?;
        let station_driver_ids: std::collections::BTreeSet<&str> = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter().map(|driver| driver.id.as_str()))
            .collect();
        let mut changed = false;

        for incoming in observations {
            if !station_driver_ids.contains(incoming.source_driver_id.as_str()) {
                return Err(DurableProjectStoreError::InvalidStation(
                    StationModelError::UnknownDiscoveryDriver(incoming.source_driver_id.clone()),
                ));
            }

            if let Some(by_id) = proposed
                .discovery_inbox
                .iter()
                .find(|current| current.id == incoming.id)
            {
                if by_id != incoming {
                    return Err(DurableProjectStoreError::InvalidStation(
                        StationModelError::DuplicateId(incoming.id.clone()),
                    ));
                }
                continue;
            }

            if let Some(existing) = proposed.discovery_inbox.iter_mut().find(|current| {
                current.source_driver_id == incoming.source_driver_id
                    && current.protocol_address == incoming.protocol_address
            }) {
                if incoming.observed_at_unix_ms > existing.observed_at_unix_ms {
                    existing.observed_at_unix_ms = incoming.observed_at_unix_ms;
                    changed = true;
                }
                if incoming.confidence_basis_points > existing.confidence_basis_points {
                    existing.confidence_basis_points = incoming.confidence_basis_points;
                    changed = true;
                }
                for evidence in &incoming.identity_evidence {
                    if let Some(prior) = existing
                        .identity_evidence
                        .iter()
                        .find(|prior| prior.id == evidence.id)
                    {
                        if prior != evidence {
                            return Err(DurableProjectStoreError::InvalidStation(
                                StationModelError::InvalidDiscoveryObservation(
                                    incoming.id.clone(),
                                ),
                            ));
                        }
                    } else {
                        existing.identity_evidence.push(evidence.clone());
                        changed = true;
                    }
                }
            } else {
                proposed.discovery_inbox.push(incoming.clone());
                changed = true;
            }
        }

        if !changed {
            return self
                .station_history(project_id, application_id, registry)?
                .into_iter()
                .last()
                .ok_or_else(|| {
                    DurableProjectStoreError::NotFound(format!(
                        "{project_id}/{application_id}/history"
                    ))
                });
        }

        proposed.revision = proposed.revision.checked_add(1).ok_or_else(|| {
            DurableProjectStoreError::InvalidStation(StationModelError::InvalidDocumentRevision)
        })?;
        station.revision = station.revision.checked_add(1).ok_or_else(|| {
            DurableProjectStoreError::InvalidStation(StationModelError::InvalidRevision(
                station_id.to_owned(),
            ))
        })?;
        self.save_station_domain(proposed, precondition, actor, registry)
    }

    /// Return immutable Station history up to the current committed revision.
    pub fn station_history(
        &self,
        project_id: &str,
        application_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<Vec<StationRevisionRecord>, DurableProjectStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        let project = self.read_current(project_id, registry)?;
        let application = project
            .applications
            .iter()
            .find(|application| application.id == application_id)
            .ok_or_else(|| {
                DurableProjectStoreError::NotFound(format!("{project_id}/{application_id}"))
            })?;
        let current = self.read_station_current(project_id, application_id)?;
        if application.revision != current.application_revision {
            return Err(DurableProjectStoreError::StationConflict(
                StationModelError::RevisionConflict {
                    expected: current.application_revision,
                    actual: application.revision,
                },
            ));
        }
        let prefix = format!(
            "{}.{}.station.rev-",
            Self::project_key(project_id),
            Self::project_key(application_id)
        );
        let mut records = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(&prefix) || !name.ends_with(".json") {
                continue;
            }
            let middle = &name[prefix.len()..name.len() - 5];
            let Ok(revision) = middle.parse::<u64>() else {
                continue;
            };
            if revision > current.revision {
                continue;
            }
            let envelope = read_station_envelope(&entry.path())?;
            if envelope.schema_version != 1
                || envelope.record.project_id != project_id
                || envelope.record.application_id != application_id
                || envelope.record.revision != revision
            {
                return Err(DurableProjectStoreError::CorruptStore(name));
            }
            let snapshot = decode_station_document(&envelope.document)
                .map_err(DurableProjectStoreError::InvalidStation)?;
            if snapshot.project_id != project_id
                || snapshot.application_id != application_id
                || snapshot.revision != revision
            {
                return Err(DurableProjectStoreError::CorruptStore(name));
            }
            records.push(envelope.record);
        }
        records.sort_by_key(|record| record.revision);
        Ok(records)
    }

    pub fn history(
        &self,
        project_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<Vec<DurableRevisionRecord>, DurableProjectStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        let current = self.read_current(project_id, registry)?;
        let prefix = format!("{}.rev-", Self::project_key(project_id));
        let mut records = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(&prefix) || !name.ends_with(".json") {
                continue;
            }
            let middle = &name[prefix.len()..name.len() - 5];
            let Ok(revision) = middle.parse::<u64>() else {
                continue;
            };
            if revision > current.revision {
                continue;
            }
            let envelope = read_envelope(&entry.path())?;
            if envelope.schema_version != 1
                || envelope.record.project_id != project_id
                || envelope.record.revision != revision
            {
                return Err(DurableProjectStoreError::CorruptStore(name));
            }
            let snapshot = decode_project_document(&envelope.document, registry)
                .map_err(DurableProjectStoreError::InvalidProject)?;
            if snapshot.id != project_id || snapshot.revision != revision {
                return Err(DurableProjectStoreError::CorruptStore(name));
            }
            records.push(envelope.record);
        }
        records.sort_by_key(|record| record.revision);
        Ok(records)
    }

    pub fn restore(
        &self,
        project_id: &str,
        target_revision: u64,
        expected_current_revision: u64,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<DurableRevisionRecord, DurableProjectStoreError> {
        if actor.trim().is_empty() {
            return Err(DurableProjectStoreError::InvalidActor);
        }
        let _lock = StoreLock::acquire(&self.root)?;
        let current = self.read_current(project_id, registry)?;
        if current.revision != expected_current_revision {
            return Err(DurableProjectStoreError::Conflict(
                ProjectModelError::StaleProjectRevision {
                    expected: expected_current_revision,
                    actual: current.revision,
                },
            ));
        }
        let envelope = read_envelope(&self.revision_path(project_id, target_revision))?;
        if envelope.schema_version != 1
            || envelope.record.project_id != project_id
            || envelope.record.revision != target_revision
        {
            return Err(DurableProjectStoreError::CorruptStore(
                "revision identity mismatch".into(),
            ));
        }
        let mut restored = decode_project_document(&envelope.document, registry)
            .map_err(DurableProjectStoreError::InvalidProject)?;
        if restored.id != project_id || restored.revision != target_revision {
            return Err(DurableProjectStoreError::CorruptStore(
                "revision document identity mismatch".into(),
            ));
        }
        let next = current
            .revision
            .checked_add(1)
            .ok_or(DurableProjectStoreError::RevisionExhausted)?;
        restored.revision = next;
        for app in &mut restored.applications {
            app.revision = current
                .applications
                .iter()
                .find(|current_app| current_app.id == app.id)
                .map(|current_app| current_app.revision)
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(DurableProjectStoreError::RevisionExhausted)?;
        }
        let document = encode_project_document(&restored, registry)
            .map_err(DurableProjectStoreError::InvalidProject)?;
        let record = DurableRevisionRecord {
            project_id: project_id.to_owned(),
            revision: next,
            parent_revision: Some(current.revision),
            actor: actor.to_owned(),
            document_bytes: document.len(),
        };
        self.write_revision(record.clone(), document.clone())?;
        atomic_replace(&self.current_path(project_id), &document)?;
        Ok(record)
    }

    pub fn export(
        &self,
        project_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<Vec<u8>, DurableProjectStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        let project = self.read_current(project_id, registry)?;
        encode_project_document(&project, registry)
            .map_err(DurableProjectStoreError::InvalidProject)
    }

    pub fn import(
        &self,
        bytes: &[u8],
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<DurableRevisionRecord, DurableProjectStoreError> {
        let project = decode_project_document(bytes, registry)
            .map_err(DurableProjectStoreError::InvalidProject)?;
        self.create(project, actor, registry)
    }
}

fn read_envelope(path: &Path) -> Result<RevisionEnvelope, DurableProjectStoreError> {
    let metadata = fs::metadata(path).map_err(io_error)?;
    let max_envelope_bytes = (MAX_PROJECT_DOCUMENT_BYTES as u64) * 8 + 1_048_576;
    if metadata.len() > max_envelope_bytes {
        return Err(DurableProjectStoreError::CorruptStore(
            "revision envelope exceeds size limit".into(),
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)
        .map_err(io_error)?
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| DurableProjectStoreError::CorruptStore(error.to_string()))
}

fn read_station_envelope(path: &Path) -> Result<StationRevisionEnvelope, DurableProjectStoreError> {
    let metadata = fs::metadata(path).map_err(io_error)?;
    let max_envelope_bytes = (MAX_STATION_DOCUMENT_BYTES as u64) + 1_048_576;
    if metadata.len() > max_envelope_bytes {
        return Err(DurableProjectStoreError::CorruptStore(
            "Station revision envelope exceeds size limit".into(),
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)
        .map_err(io_error)?
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| DurableProjectStoreError::CorruptStore(error.to_string()))
}

fn io_error(error: std::io::Error) -> DurableProjectStoreError {
    DurableProjectStoreError::Io(error.to_string())
}

fn atomic_replace(target: &Path, bytes: &[u8]) -> Result<(), DurableProjectStoreError> {
    let parent = target.parent().ok_or_else(|| {
        DurableProjectStoreError::Io("target path has no parent directory".into())
    })?;
    let file_name = target
        .file_name()
        .ok_or_else(|| DurableProjectStoreError::Io("target path has no file name".into()))?
        .to_string_lossy();
    let mut temp_path = None;
    let mut temp_file = None;
    for _ in 0..32 {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".{file_name}.{}.{}.tmp",
            std::process::id(),
            sequence
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                temp_path = Some(candidate);
                temp_file = Some(file);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error(error)),
        }
    }
    let temp_path = temp_path.ok_or_else(|| {
        DurableProjectStoreError::Io("could not allocate unique temporary file".into())
    })?;
    let result = (|| {
        let mut file = temp_file.expect("temporary file allocated");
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
fn replace_file(source: &Path, target: &Path) -> Result<(), DurableProjectStoreError> {
    fs::rename(source, target).map_err(io_error)
}

#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> Result<(), DurableProjectStoreError> {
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
fn replace_file(_source: &Path, _target: &Path) -> Result<(), DurableProjectStoreError> {
    Err(DurableProjectStoreError::Io(
        "atomic replace is unsupported on this platform".into(),
    ))
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), DurableProjectStoreError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(io_error)
}

#[cfg(windows)]
fn sync_directory(_path: &Path) -> Result<(), DurableProjectStoreError> {
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn sync_directory(_path: &Path) -> Result<(), DurableProjectStoreError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        project_model::{Application, ApplicationKind, ExecutionTarget},
        standard_logic_block_registry,
        station_model::{
            DeviceOrigin, DiscoveryObservation, DriverInstance, DriverManifest, Network,
            NetworkKind, ProtocolId, Station, StationDomainDocument, StationWritePrecondition,
            TransportBinding, TransportKind, STATION_MODEL_SCHEMA_VERSION,
        },
        FbdGraph,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> (BlockTypeRegistry, SystemProject, PathBuf) {
        let registry = standard_logic_block_registry().unwrap();
        let project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 1,
            applications: vec![Application {
                id: "scada-app".into(),
                name: "SCADA".into(),
                kind: ApplicationKind::Scada,
                target: ExecutionTarget::ScadaHost {
                    host_id: "host-a".into(),
                },
                revision: 1,
                graph: FbdGraph::default(),
                pages: vec![],
            }],
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        // Windows clock resolution can return the same timestamp to parallel
        // tests. Add a process-local sequence so each fixture owns its root.
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "avic-project-store-{}-{unique}-{sequence}",
            std::process::id()
        ));
        (registry, project, root)
    }

    fn station_fixture(project_id: &str, application_id: &str) -> StationDomainDocument {
        StationDomainDocument {
            schema_version: STATION_MODEL_SCHEMA_VERSION,
            project_id: project_id.into(),
            application_id: application_id.into(),
            application_revision: 1,
            revision: 1,
            driver_catalog: vec![DriverManifest {
                id: "modbus-tcp".into(),
                version: 1,
                protocol: ProtocolId("modbus".into()),
                supported_transports: vec![TransportKind::Ip],
            }],
            stations: vec![Station {
                id: "station-a".into(),
                name: "Main Station".into(),
                revision: 1,
                networks: vec![Network {
                    id: "network-a".into(),
                    name: "Modbus Network".into(),
                    revision: 1,
                    kind: NetworkKind::Ip,
                    drivers: vec![DriverInstance {
                        id: "driver-a".into(),
                        name: "Modbus TCP".into(),
                        revision: 1,
                        manifest_id: "modbus-tcp".into(),
                        manifest_version: 1,
                        transport: TransportBinding::Ip {
                            host: "192.0.2.10".into(),
                            port: 502,
                        },
                        devices: vec![],
                    }],
                }],
                points: vec![],
            }],
            discovery_inbox: vec![],
        }
    }

    #[test]
    fn modbus_discovery_observations_are_persisted_and_deduplicated_in_station_inbox() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store.create(project, "engineer-a", &registry).unwrap();
        let station = station_fixture("site-a", "scada-app");
        store
            .create_station_domain(station, "engineer-a", &registry)
            .unwrap();

        let observation = DiscoveryObservation {
            id: "observation-1".into(),
            source_driver_id: "driver-a".into(),
            protocol: ProtocolId("modbus".into()),
            protocol_address: "192.0.2.10:502/unit/7".into(),
            origin: DeviceOrigin::Unknown,
            observed_at_unix_ms: 1_800_000_000_000,
            confidence_basis_points: 5_000,
            identity_evidence: vec![],
        };
        store
            .append_discovery_observations(
                "site-a",
                "scada-app",
                "station-a",
                std::slice::from_ref(&observation),
                &StationWritePrecondition {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                    expected_application_revision: 1,
                    expected_document_revision: 1,
                    expected_station_revision: 1,
                },
                "engineer-a",
                &registry,
            )
            .unwrap();

        let mut repeated = observation;
        repeated.id = "observation-2".into();
        repeated.observed_at_unix_ms += 1_000;
        store
            .append_discovery_observations(
                "site-a",
                "scada-app",
                "station-a",
                std::slice::from_ref(&repeated),
                &StationWritePrecondition {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                    expected_application_revision: 1,
                    expected_document_revision: 2,
                    expected_station_revision: 2,
                },
                "engineer-a",
                &registry,
            )
            .unwrap();

        let loaded = store
            .load_station_domain("site-a", "scada-app", &registry)
            .unwrap();
        assert_eq!(loaded.discovery_inbox.len(), 1);
        assert_eq!(loaded.discovery_inbox[0].id, "observation-1");
        assert_eq!(
            loaded.discovery_inbox[0].observed_at_unix_ms,
            repeated.observed_at_unix_ms
        );
        assert_eq!(loaded.revision, 3);
        assert_eq!(loaded.stations[0].revision, 3);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn station_resource_persists_with_history_and_reopen() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store.create(project, "engineer-a", &registry).unwrap();
        let station = station_fixture("site-a", "scada-app");
        store
            .create_station_domain(station.clone(), "engineer-a", &registry)
            .unwrap();
        assert_eq!(
            store
                .load_station_domain("site-a", "scada-app", &registry)
                .unwrap(),
            station
        );

        let mut next = station.clone();
        next.revision = 2;
        next.stations[0].revision = 2;
        next.stations[0].name = "Renamed Station".into();
        store
            .save_station_domain(
                next,
                &StationWritePrecondition {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                    expected_application_revision: 1,
                    expected_document_revision: 1,
                    expected_station_revision: 1,
                },
                "engineer-a",
                &registry,
            )
            .unwrap();
        assert_eq!(
            store
                .station_history("site-a", "scada-app", &registry)
                .unwrap()
                .len(),
            2
        );
        drop(store);

        let reopened = DurableProjectStore::open(&root).unwrap();
        assert_eq!(
            reopened
                .load_station_domain("site-a", "scada-app", &registry)
                .unwrap()
                .stations[0]
                .name,
            "Renamed Station"
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn project_station_snapshot_reads_existing_resources_under_one_store_contract() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store.create(project, "engineer-a", &registry).unwrap();
        let station = station_fixture("site-a", "scada-app");
        store
            .create_station_domain(station.clone(), "engineer-a", &registry)
            .unwrap();

        let snapshot = store
            .load_project_station_snapshot("site-a", &registry)
            .unwrap();
        assert_eq!(snapshot.project.id, "site-a");
        assert_eq!(snapshot.station_documents, vec![station]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_station_snapshot_does_not_synthesize_missing_station_resources() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store.create(project, "engineer-a", &registry).unwrap();

        let snapshot = store
            .load_project_station_snapshot("site-a", &registry)
            .unwrap();
        assert!(snapshot.station_documents.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_station_snapshot_rejects_stale_application_binding() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store
            .create(project.clone(), "engineer-a", &registry)
            .unwrap();
        store
            .create_station_domain(
                station_fixture("site-a", "scada-app"),
                "engineer-a",
                &registry,
            )
            .unwrap();

        let mut changed = project;
        changed.revision = 2;
        changed.applications[0].revision = 2;
        store
            .save(
                changed,
                &ProjectWritePrecondition {
                    project_id: "site-a".into(),
                    expected_project_revision: 1,
                    application: Some(crate::project_model::ApplicationWritePrecondition {
                        application_id: "scada-app".into(),
                        expected_revision: 1,
                    }),
                },
                "engineer-a",
                &registry,
            )
            .unwrap();

        assert!(matches!(
            store.load_project_station_snapshot("site-a", &registry),
            Err(DurableProjectStoreError::StationConflict(
                StationModelError::RevisionConflict {
                    expected: 1,
                    actual: 2,
                }
            ))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_station_writers_allow_only_one_commit_per_revision() {
        use std::sync::{Arc, Barrier};
        use std::thread;

        let (registry, project, root) = fixture();
        let first = DurableProjectStore::open(&root).unwrap();
        let second = DurableProjectStore::open(&root).unwrap();
        first.create(project, "engineer-a", &registry).unwrap();
        let initial = station_fixture("site-a", "scada-app");
        first
            .create_station_domain(initial.clone(), "engineer-a", &registry)
            .unwrap();

        let mut candidate_a = initial.clone();
        candidate_a.revision = 2;
        candidate_a.stations[0].revision = 2;
        candidate_a.stations[0].name = "Writer A".into();
        let mut candidate_b = candidate_a.clone();
        candidate_b.stations[0].name = "Writer B".into();

        let barrier = Arc::new(Barrier::new(2));
        let spawn = |store: DurableProjectStore,
                     candidate: StationDomainDocument,
                     actor: &'static str,
                     barrier: Arc<Barrier>| {
            let registry = registry.clone();
            thread::spawn(move || {
                barrier.wait();
                store.save_station_domain(
                    candidate,
                    &StationWritePrecondition {
                        project_id: "site-a".into(),
                        application_id: "scada-app".into(),
                        station_id: "station-a".into(),
                        expected_application_revision: 1,
                        expected_document_revision: 1,
                        expected_station_revision: 1,
                    },
                    actor,
                    &registry,
                )
            })
        };
        let a = spawn(first, candidate_a, "engineer-a", barrier.clone());
        let b = spawn(second, candidate_b, "engineer-b", barrier);
        let outcomes = [a.join().unwrap(), b.join().unwrap()];
        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|result| matches!(
                    result.as_ref(),
                    Err(DurableProjectStoreError::StationConflict(_))
                ))
                .count(),
            1
        );
        let reopened = DurableProjectStore::open(&root).unwrap();
        assert_eq!(
            reopened
                .station_history("site-a", "scada-app", &registry)
                .unwrap()
                .len(),
            2
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn station_resource_rejects_stale_application_revision() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store
            .create(project.clone(), "engineer-a", &registry)
            .unwrap();
        store
            .create_station_domain(
                station_fixture("site-a", "scada-app"),
                "engineer-a",
                &registry,
            )
            .unwrap();

        let mut changed_project = project;
        changed_project.revision = 2;
        changed_project.applications[0].revision = 2;
        changed_project.applications[0].name = "SCADA updated".into();
        store
            .save(
                changed_project,
                &ProjectWritePrecondition {
                    project_id: "site-a".into(),
                    expected_project_revision: 1,
                    application: None,
                },
                "engineer-a",
                &registry,
            )
            .unwrap();

        assert!(matches!(
            store.load_station_domain("site-a", "scada-app", &registry),
            Err(DurableProjectStoreError::StationConflict(
                StationModelError::RevisionConflict { .. }
            ))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn durable_store_survives_reopen_and_preserves_revision_history() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store
            .create(project.clone(), "engineer-a", &registry)
            .unwrap();
        let mut next = project;
        next.revision = 2;
        next.applications[0].revision = 2;
        next.applications[0].name = "SCADA changed".into();
        store
            .save(
                next,
                &ProjectWritePrecondition {
                    project_id: "site-a".into(),
                    expected_project_revision: 1,
                    application: None,
                },
                "engineer-a",
                &registry,
            )
            .unwrap();
        drop(store);
        let reopened = DurableProjectStore::open(&root).unwrap();
        assert_eq!(reopened.load("site-a", &registry).unwrap().revision, 2);
        assert_eq!(reopened.history("site-a", &registry).unwrap().len(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn durable_store_rejects_stale_writer_across_reopened_handles() {
        let (registry, project, root) = fixture();
        let first = DurableProjectStore::open(&root).unwrap();
        let second = DurableProjectStore::open(&root).unwrap();
        first
            .create(project.clone(), "engineer-a", &registry)
            .unwrap();
        let mut next = project.clone();
        next.revision = 2;
        next.applications[0].revision = 2;
        first
            .save(
                next.clone(),
                &ProjectWritePrecondition {
                    project_id: "site-a".into(),
                    expected_project_revision: 1,
                    application: None,
                },
                "engineer-a",
                &registry,
            )
            .unwrap();
        let stale = second.save(
            next,
            &ProjectWritePrecondition {
                project_id: "site-a".into(),
                expected_project_revision: 1,
                application: None,
            },
            "engineer-b",
            &registry,
        );
        assert!(matches!(
            stale,
            Err(DurableProjectStoreError::Conflict(
                ProjectModelError::StaleProjectRevision { .. }
            ))
        ));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn concurrent_handles_allow_only_one_writer_for_a_revision() {
        use std::sync::{Arc, Barrier};
        use std::thread;
        let (registry, project, root) = fixture();
        let first = DurableProjectStore::open(&root).unwrap();
        let second = DurableProjectStore::open(&root).unwrap();
        first
            .create(project.clone(), "engineer-a", &registry)
            .unwrap();
        let mut candidate_a = project.clone();
        candidate_a.revision = 2;
        candidate_a.applications[0].revision = 2;
        candidate_a.applications[0].name = "Writer A".into();
        let mut candidate_b = candidate_a.clone();
        candidate_b.applications[0].name = "Writer B".into();
        let barrier = Arc::new(Barrier::new(2));
        let spawn = |store: DurableProjectStore,
                     candidate: SystemProject,
                     actor: &'static str,
                     barrier: Arc<Barrier>| {
            let registry = registry.clone();
            thread::spawn(move || {
                barrier.wait();
                store.save(
                    candidate,
                    &ProjectWritePrecondition {
                        project_id: "site-a".into(),
                        expected_project_revision: 1,
                        application: None,
                    },
                    actor,
                    &registry,
                )
            })
        };
        let a = spawn(first, candidate_a, "engineer-a", barrier.clone());
        let b = spawn(second, candidate_b, "engineer-b", barrier);
        let outcomes = [a.join().unwrap(), b.join().unwrap()];
        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|result| matches!(
                    result.as_ref(),
                    Err(DurableProjectStoreError::Conflict(_))
                ))
                .count(),
            1
        );
        let reopened = DurableProjectStore::open(&root).unwrap();
        assert_eq!(reopened.load("site-a", &registry).unwrap().revision, 2);
        assert_eq!(reopened.history("site-a", &registry).unwrap().len(), 2);
        fs::remove_dir_all(root).unwrap();
    }
}

//! Durable FBD-to-Point binding sidecar, serialized by the Project Store lock.
//!
//! This resource stores references only. Canonical Point data remains in the
//! Station document; runtime values and quality never enter this file.
use crate::point_binding_contract::{
    validate_point_binding, PointBindingConsumer, PointBindingPrecondition, PointBindingRequest,
};
use crate::project_model::decode_project_document;
use crate::station_model::decode_station_document;
use crate::BlockTypeRegistry;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const SCHEMA_VERSION: u16 = 1;
const MAX_BINDING_DOCUMENT_BYTES: usize = 4 * 1024 * 1024;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FbdPointBinding {
    pub binding_id: String,
    pub point_id: String,
    pub point_revision: u64,
    pub block_id: String,
    pub port_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationBindingDocument {
    pub schema_version: u16,
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub revision: u64,
    pub project_revision: u64,
    pub application_revision: u64,
    pub station_document_revision: u64,
    pub station_revision: u64,
    pub bindings: Vec<FbdPointBinding>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationBindingRevisionRecord {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub revision: u64,
    pub parent_revision: Option<u64>,
    pub actor: String,
    pub document_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointBindingStoreError {
    InvalidActor,
    InvalidIdentity,
    NotFound(String),
    AlreadyExists(String),
    Conflict { expected: u64, actual: u64 },
    StaleProject { expected: u64, actual: u64 },
    StaleApplication { expected: u64, actual: u64 },
    StaleStationDocument { expected: u64, actual: u64 },
    StaleStation { expected: u64, actual: u64 },
    InvalidBinding(String),
    DuplicateBindingId(String),
    DuplicateConsumer { block_id: String, port_id: String },
    CorruptStore(String),
    Io(String),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BindingEnvelope {
    schema_version: u16,
    record: StationBindingRevisionRecord,
    document: Vec<u8>,
}

struct SharedStoreLock(File);

impl SharedStoreLock {
    fn acquire(root: &Path) -> Result<Self, PointBindingStoreError> {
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
impl Drop for SharedStoreLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

/// Uses the exact lock file and project/station resource naming convention of
/// DurableProjectStore. All reads and writes in this type are performed while
/// holding that cross-process lock.
#[derive(Clone, Debug)]
pub struct DurablePointBindingStore {
    root: PathBuf,
}

impl DurablePointBindingStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, PointBindingStoreError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(io_error)?;
        if !fs::metadata(&root).map_err(io_error)?.is_dir() {
            return Err(PointBindingStoreError::Io(
                "store path is not a directory".into(),
            ));
        }
        Ok(Self { root })
    }

    fn key(value: &str) -> String {
        let mut out = String::with_capacity(value.len() * 2);
        for byte in value.as_bytes() {
            use std::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
        }
        out
    }

    fn project_current(&self, project_id: &str) -> PathBuf {
        self.root
            .join(format!("{}.current.json", Self::key(project_id)))
    }
    fn station_current(&self, project_id: &str, application_id: &str) -> PathBuf {
        self.root.join(format!(
            "{}.{}.station.current.json",
            Self::key(project_id),
            Self::key(application_id)
        ))
    }
    fn binding_current(&self, project_id: &str, application_id: &str, station_id: &str) -> PathBuf {
        self.root.join(format!(
            "{}.{}.{}.bindings.current.json",
            Self::key(project_id),
            Self::key(application_id),
            Self::key(station_id)
        ))
    }
    fn binding_revision(
        &self,
        project_id: &str,
        application_id: &str,
        station_id: &str,
        revision: u64,
    ) -> PathBuf {
        self.root.join(format!(
            "{}.{}.{}.bindings.rev-{revision}.json",
            Self::key(project_id),
            Self::key(application_id),
            Self::key(station_id)
        ))
    }

    fn load_snapshot(
        &self,
        project_id: &str,
        application_id: &str,
        station_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<
        (
            crate::project_model::SystemProject,
            crate::station_model::StationDomainDocument,
        ),
        PointBindingStoreError,
    > {
        let project_bytes = read_limited(&self.project_current(project_id), 16 * 1024 * 1024)?;
        let project = decode_project_document(&project_bytes, registry)
            .map_err(|e| PointBindingStoreError::CorruptStore(format!("invalid Project: {e:?}")))?;
        if project.id != project_id {
            return Err(PointBindingStoreError::CorruptStore(
                "Project identity mismatch".into(),
            ));
        }
        let app = project
            .applications
            .iter()
            .find(|a| a.id == application_id)
            .ok_or_else(|| {
                PointBindingStoreError::NotFound(format!("{project_id}/{application_id}"))
            })?;
        let station_bytes = read_limited(
            &self.station_current(project_id, application_id),
            32 * 1024 * 1024,
        )?;
        let station = decode_station_document(&station_bytes)
            .map_err(|e| PointBindingStoreError::CorruptStore(format!("invalid Station: {e:?}")))?;
        if station.project_id != project_id || station.application_id != application_id {
            return Err(PointBindingStoreError::CorruptStore(
                "Station identity mismatch".into(),
            ));
        }
        if station.application_revision != app.revision {
            return Err(PointBindingStoreError::StaleApplication {
                expected: station.application_revision,
                actual: app.revision,
            });
        }
        if !station.stations.iter().any(|s| s.id == station_id) {
            return Err(PointBindingStoreError::NotFound(format!(
                "{project_id}/{application_id}/{station_id}"
            )));
        }
        Ok((project, station))
    }

    pub fn load(
        &self,
        project_id: &str,
        application_id: &str,
        station_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<StationBindingDocument, PointBindingStoreError> {
        let _lock = SharedStoreLock::acquire(&self.root)?;
        let (project, station) =
            self.load_snapshot(project_id, application_id, station_id, registry)?;
        let bytes = read_limited(
            &self.binding_current(project_id, application_id, station_id),
            MAX_BINDING_DOCUMENT_BYTES,
        )?;
        let document: StationBindingDocument = serde_json::from_slice(&bytes)
            .map_err(|e| PointBindingStoreError::CorruptStore(e.to_string()))?;
        validate_document(&document, &project, &station, station_id, registry)?;
        Ok(document)
    }

    /// Create the first binding snapshot (revision 1). Existing data is never overwritten.
    pub fn create(
        &self,
        proposed: StationBindingDocument,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<StationBindingRevisionRecord, PointBindingStoreError> {
        if actor.trim().is_empty() {
            return Err(PointBindingStoreError::InvalidActor);
        }
        let _lock = SharedStoreLock::acquire(&self.root)?;
        let current_path = self.binding_current(
            &proposed.project_id,
            &proposed.application_id,
            &proposed.station_id,
        );
        if current_path.exists() {
            return Err(PointBindingStoreError::AlreadyExists(
                current_path.display().to_string(),
            ));
        }
        let (project, station) = self.load_snapshot(
            &proposed.project_id,
            &proposed.application_id,
            &proposed.station_id,
            registry,
        )?;
        if proposed.revision != 1 {
            return Err(PointBindingStoreError::Conflict {
                expected: 1,
                actual: proposed.revision,
            });
        }
        validate_document(
            &proposed,
            &project,
            &station,
            &proposed.station_id,
            registry,
        )?;
        self.commit(proposed, None, actor)
    }

    /// CAS save. Exactly one writer can advance a revision while sharing the
    /// same OS lock as Project and Station writes.
    pub fn save(
        &self,
        proposed: StationBindingDocument,
        expected_revision: u64,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<StationBindingRevisionRecord, PointBindingStoreError> {
        if actor.trim().is_empty() {
            return Err(PointBindingStoreError::InvalidActor);
        }
        let _lock = SharedStoreLock::acquire(&self.root)?;
        let current_path = self.binding_current(
            &proposed.project_id,
            &proposed.application_id,
            &proposed.station_id,
        );
        let current_bytes = read_limited(&current_path, MAX_BINDING_DOCUMENT_BYTES)?;
        let current: StationBindingDocument = serde_json::from_slice(&current_bytes)
            .map_err(|e| PointBindingStoreError::CorruptStore(e.to_string()))?;
        if current.revision != expected_revision {
            return Err(PointBindingStoreError::Conflict {
                expected: expected_revision,
                actual: current.revision,
            });
        }
        let next = current.revision.checked_add(1).ok_or_else(|| {
            PointBindingStoreError::CorruptStore("binding revision exhausted".into())
        })?;
        if proposed.revision != next {
            return Err(PointBindingStoreError::Conflict {
                expected: next,
                actual: proposed.revision,
            });
        }
        let (project, station) = self.load_snapshot(
            &proposed.project_id,
            &proposed.application_id,
            &proposed.station_id,
            registry,
        )?;
        validate_document(
            &proposed,
            &project,
            &station,
            &proposed.station_id,
            registry,
        )?;
        self.commit(proposed, Some(current.revision), actor)
    }

    fn commit(
        &self,
        proposed: StationBindingDocument,
        parent_revision: Option<u64>,
        actor: &str,
    ) -> Result<StationBindingRevisionRecord, PointBindingStoreError> {
        let bytes = serde_json::to_vec(&proposed)
            .map_err(|e| PointBindingStoreError::CorruptStore(e.to_string()))?;
        if bytes.len() > MAX_BINDING_DOCUMENT_BYTES {
            return Err(PointBindingStoreError::CorruptStore(
                "binding document exceeds size limit".into(),
            ));
        }
        let record = StationBindingRevisionRecord {
            project_id: proposed.project_id.clone(),
            application_id: proposed.application_id.clone(),
            station_id: proposed.station_id.clone(),
            revision: proposed.revision,
            parent_revision,
            actor: actor.to_owned(),
            document_bytes: bytes.len(),
        };
        let envelope = BindingEnvelope {
            schema_version: SCHEMA_VERSION,
            record: record.clone(),
            document: bytes.clone(),
        };
        let envelope_bytes = serde_json::to_vec(&envelope)
            .map_err(|e| PointBindingStoreError::CorruptStore(e.to_string()))?;
        let revision_path = self.binding_revision(
            &proposed.project_id,
            &proposed.application_id,
            &proposed.station_id,
            proposed.revision,
        );
        if revision_path.exists() {
            return Err(PointBindingStoreError::AlreadyExists(
                revision_path.display().to_string(),
            ));
        }
        atomic_replace(&revision_path, &envelope_bytes)?;
        atomic_replace(
            &self.binding_current(
                &proposed.project_id,
                &proposed.application_id,
                &proposed.station_id,
            ),
            &bytes,
        )?;
        Ok(record)
    }

    /// Return immutable binding history even when the current Project/Station
    /// has advanced and the current binding document is now stale. History is
    /// an audit/recovery record, not a claim that old references are executable.
    pub fn history(
        &self,
        project_id: &str,
        application_id: &str,
        station_id: &str,
        _registry: &BlockTypeRegistry,
    ) -> Result<Vec<StationBindingRevisionRecord>, PointBindingStoreError> {
        let _lock = SharedStoreLock::acquire(&self.root)?;
        let current_bytes = read_limited(
            &self.binding_current(project_id, application_id, station_id),
            MAX_BINDING_DOCUMENT_BYTES,
        )?;
        let current: StationBindingDocument = serde_json::from_slice(&current_bytes)
            .map_err(|e| PointBindingStoreError::CorruptStore(e.to_string()))?;
        if current.schema_version != SCHEMA_VERSION
            || current.project_id != project_id
            || current.application_id != application_id
            || current.station_id != station_id
            || current.revision == 0
        {
            return Err(PointBindingStoreError::CorruptStore(
                "current binding document identity/revision mismatch".into(),
            ));
        }

        let prefix = format!(
            "{}.{}.{}.bindings.rev-",
            Self::key(project_id),
            Self::key(application_id),
            Self::key(station_id)
        );
        let mut records = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(&prefix) || !name.ends_with(".json") {
                continue;
            }
            let rev_text = &name[prefix.len()..name.len() - 5];
            let Ok(revision) = rev_text.parse::<u64>() else {
                continue;
            };
            if revision > current.revision {
                continue;
            }

            let bytes = read_limited(&entry.path(), MAX_BINDING_DOCUMENT_BYTES + 1024 * 1024)?;
            let envelope: BindingEnvelope = serde_json::from_slice(&bytes)
                .map_err(|e| PointBindingStoreError::CorruptStore(e.to_string()))?;
            let expected_parent = if revision == 1 {
                None
            } else {
                revision.checked_sub(1)
            };
            if envelope.schema_version != SCHEMA_VERSION
                || envelope.record.project_id != project_id
                || envelope.record.application_id != application_id
                || envelope.record.station_id != station_id
                || envelope.record.revision != revision
                || envelope.record.parent_revision != expected_parent
                || envelope.record.actor.trim().is_empty()
                || envelope.record.document_bytes != envelope.document.len()
                || envelope.document.len() > MAX_BINDING_DOCUMENT_BYTES
            {
                return Err(PointBindingStoreError::CorruptStore(name));
            }

            let snapshot: StationBindingDocument = serde_json::from_slice(&envelope.document)
                .map_err(|e| PointBindingStoreError::CorruptStore(e.to_string()))?;
            if snapshot.schema_version != SCHEMA_VERSION
                || snapshot.project_id != project_id
                || snapshot.application_id != application_id
                || snapshot.station_id != station_id
                || snapshot.revision != revision
            {
                return Err(PointBindingStoreError::CorruptStore(name));
            }
            if revision == current.revision && snapshot != current {
                return Err(PointBindingStoreError::CorruptStore(
                    "current binding document differs from its immutable revision".into(),
                ));
            }
            records.push(envelope.record);
        }
        records.sort_by_key(|record| record.revision);
        if records.len() as u64 != current.revision
            || records
                .iter()
                .enumerate()
                .any(|(index, record)| record.revision != index as u64 + 1)
        {
            return Err(PointBindingStoreError::CorruptStore(
                "binding revision history is incomplete".into(),
            ));
        }
        Ok(records)
    }
}

fn validate_document(
    document: &StationBindingDocument,
    project: &crate::project_model::SystemProject,
    station: &crate::station_model::StationDomainDocument,
    station_id: &str,
    registry: &BlockTypeRegistry,
) -> Result<(), PointBindingStoreError> {
    if document.schema_version != SCHEMA_VERSION
        || document.project_id != project.id
        || document.application_id != station.application_id
        || document.station_id != station_id
        || document.project_revision != project.revision
    {
        return Err(PointBindingStoreError::InvalidIdentity);
    }
    let app = project
        .applications
        .iter()
        .find(|a| a.id == document.application_id)
        .ok_or_else(|| PointBindingStoreError::NotFound(document.application_id.clone()))?;
    if document.application_revision != app.revision {
        return Err(PointBindingStoreError::StaleApplication {
            expected: document.application_revision,
            actual: app.revision,
        });
    }
    if document.station_document_revision != station.revision {
        return Err(PointBindingStoreError::StaleStationDocument {
            expected: document.station_document_revision,
            actual: station.revision,
        });
    }
    let station_model = station
        .stations
        .iter()
        .find(|s| s.id == station_id)
        .ok_or_else(|| PointBindingStoreError::NotFound(station_id.to_owned()))?;
    if document.station_revision != station_model.revision {
        return Err(PointBindingStoreError::StaleStation {
            expected: document.station_revision,
            actual: station_model.revision,
        });
    }
    let mut ids = BTreeSet::new();
    let mut consumers = BTreeSet::new();
    for binding in &document.bindings {
        if binding.binding_id.trim().is_empty()
            || binding.point_id.trim().is_empty()
            || binding.block_id.trim().is_empty()
            || binding.port_id.trim().is_empty()
        {
            return Err(PointBindingStoreError::InvalidBinding(
                binding.binding_id.clone(),
            ));
        }
        if !ids.insert(binding.binding_id.as_str()) {
            return Err(PointBindingStoreError::DuplicateBindingId(
                binding.binding_id.clone(),
            ));
        }
        if !consumers.insert((binding.block_id.as_str(), binding.port_id.as_str())) {
            return Err(PointBindingStoreError::DuplicateConsumer {
                block_id: binding.block_id.clone(),
                port_id: binding.port_id.clone(),
            });
        }
        let request = PointBindingRequest {
            project_id: document.project_id.clone(),
            application_id: document.application_id.clone(),
            station_id: document.station_id.clone(),
            point_id: binding.point_id.clone(),
            precondition: PointBindingPrecondition {
                project_revision: document.project_revision,
                application_revision: document.application_revision,
                station_document_revision: document.station_document_revision,
                station_revision: document.station_revision,
                point_revision: binding.point_revision,
            },
            consumer: PointBindingConsumer::FbdInput {
                application_id: document.application_id.clone(),
                block_id: binding.block_id.clone(),
                port_id: binding.port_id.clone(),
            },
        };
        validate_point_binding(project, station, registry, &request).map_err(|error| {
            PointBindingStoreError::InvalidBinding(format!("{}: {error:?}", binding.binding_id))
        })?;
    }
    Ok(())
}

fn read_limited(path: &Path, max: usize) -> Result<Vec<u8>, PointBindingStoreError> {
    let metadata = fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            PointBindingStoreError::NotFound(path.display().to_string())
        } else {
            io_error(e)
        }
    })?;
    if metadata.len() > max as u64 {
        return Err(PointBindingStoreError::CorruptStore(
            "document exceeds size limit".into(),
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len().min(max as u64) as usize);
    File::open(path)
        .map_err(io_error)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() > max {
        return Err(PointBindingStoreError::CorruptStore(
            "document exceeds size limit".into(),
        ));
    }
    Ok(bytes)
}
fn io_error(error: std::io::Error) -> PointBindingStoreError {
    PointBindingStoreError::Io(error.to_string())
}

fn atomic_replace(target: &Path, bytes: &[u8]) -> Result<(), PointBindingStoreError> {
    let parent = target
        .parent()
        .ok_or_else(|| PointBindingStoreError::Io("target has no parent".into()))?;
    let name = target
        .file_name()
        .ok_or_else(|| PointBindingStoreError::Io("target has no filename".into()))?
        .to_string_lossy();
    let mut temp = None;
    let mut file = None;
    for _ in 0..32 {
        let seq = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), seq));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(handle) => {
                temp = Some(candidate);
                file = Some(handle);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io_error(e)),
        }
    }
    let temp =
        temp.ok_or_else(|| PointBindingStoreError::Io("temporary file allocation failed".into()))?;
    let result = (|| {
        let mut handle = file.expect("allocated temporary file");
        handle.write_all(bytes).map_err(io_error)?;
        handle.sync_all().map_err(io_error)?;
        drop(handle);
        replace_file(&temp, target)?;
        sync_directory(parent)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
#[cfg(unix)]
fn replace_file(source: &Path, target: &Path) -> Result<(), PointBindingStoreError> {
    fs::rename(source, target).map_err(io_error)
}
#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> Result<(), PointBindingStoreError> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let from: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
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
fn replace_file(_source: &Path, _target: &Path) -> Result<(), PointBindingStoreError> {
    Err(PointBindingStoreError::Io(
        "atomic replace unsupported".into(),
    ))
}
#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), PointBindingStoreError> {
    File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(io_error)
}
#[cfg(windows)]
fn sync_directory(_path: &Path) -> Result<(), PointBindingStoreError> {
    Ok(())
}
#[cfg(not(any(unix, windows)))]
fn sync_directory(_path: &Path) -> Result<(), PointBindingStoreError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::durable_project_store::DurableProjectStore;
    use crate::project_model::{Application, ApplicationKind, ExecutionTarget};
    use crate::station_model::{Station, StationDomainDocument, STATION_MODEL_SCHEMA_VERSION};
    use crate::{
        standard_logic_block_registry, BlockTypeDescriptor, FbdGraph, GraphBlock, InputCardinality,
        PortDescriptor, PortDirection, PortType, ScalarType, Unit,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> (BlockTypeRegistry, PathBuf) {
        let mut registry = standard_logic_block_registry().unwrap();
        registry
            .register(BlockTypeDescriptor {
                type_id: "avic.test.point_sink".into(),
                version: 1,
                stateful: false,
                ports: vec![PortDescriptor {
                    id: "IN".into(),
                    direction: PortDirection::Input,
                    value_type: PortType {
                        scalar: ScalarType::F64,
                        unit: Unit::Celsius,
                    },
                    cardinality: Some(InputCardinality::RequiredSingle),
                }],
            })
            .unwrap();
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(1);
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "avic-point-bindings-{}-{unique}-{sequence}",
            std::process::id()
        ));
        let project = crate::project_model::SystemProject {
            id: "p".into(),
            name: "Project".into(),
            revision: 1,
            applications: vec![Application {
                id: "a".into(),
                name: "App".into(),
                kind: ApplicationKind::Scada,
                target: ExecutionTarget::ScadaHost {
                    host_id: "host".into(),
                },
                revision: 1,
                graph: FbdGraph {
                    blocks: vec![GraphBlock {
                        id: "sink".into(),
                        type_id: "avic.test.point_sink".into(),
                        type_version: 1,
                    }],
                    connections: vec![],
                },
                pages: vec![crate::project_model::FbdPage {
                    id: "page".into(),
                    label: "Page".into(),
                    order: 0,
                    block_ids: vec!["sink".into()],
                }],
            }],
        };
        let station = StationDomainDocument {
            schema_version: STATION_MODEL_SCHEMA_VERSION,
            project_id: "p".into(),
            application_id: "a".into(),
            application_revision: 1,
            revision: 1,
            driver_catalog: vec![],
            stations: vec![Station {
                id: "s".into(),
                name: "Station".into(),
                revision: 1,
                networks: vec![],
                points: vec![crate::station_model::Point {
                    id: "space.temp".into(),
                    name: "Space Temperature".into(),
                    revision: 1,
                    value_type: crate::station_model::PointValueType {
                        scalar: crate::station_model::ScalarType::F64,
                        dimension: crate::station_model::UnitDimension::Temperature,
                        unit_code: "degC".into(),
                    },
                    direction: crate::station_model::PointDirection::Input,
                    access: crate::station_model::PointAccess::ReadOnly,
                    owner: crate::station_model::PointOwner::Virtual,
                    quality_semantics: crate::station_model::QualitySemantics::NotProvidedBySource,
                    bacnet_proxy: None,
                }],
                interlocks: vec![],
                bacnet_schedules: vec![],
                bacnet_calendars: vec![],
                bacnet_notification_classes: vec![],
                bacnet_event_enrollments: vec![],
                bacnet_trend_logs: vec![],
            }],
            discovery_inbox: vec![],
        };
        let base = DurableProjectStore::open(&root).unwrap();
        base.create(project, "test", &registry).unwrap();
        base.create_station_domain(station, "test", &registry)
            .unwrap();
        (registry, root)
    }

    fn empty_document() -> StationBindingDocument {
        StationBindingDocument {
            schema_version: SCHEMA_VERSION,
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            revision: 1,
            project_revision: 1,
            application_revision: 1,
            station_document_revision: 1,
            station_revision: 1,
            bindings: vec![],
        }
    }

    #[test]
    fn empty_binding_resource_round_trips_after_reopen() {
        let (registry, root) = fixture();
        let store = DurablePointBindingStore::open(&root).unwrap();
        store.create(empty_document(), "test", &registry).unwrap();
        drop(store);
        let reopened = DurablePointBindingStore::open(&root).unwrap();
        assert_eq!(
            reopened.load("p", "a", "s", &registry).unwrap(),
            empty_document()
        );
        assert_eq!(reopened.history("p", "a", "s", &registry).unwrap().len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn real_station_point_binding_round_trips_against_registered_fbd_input() {
        let (registry, root) = fixture();
        let store = DurablePointBindingStore::open(&root).unwrap();
        let mut document = empty_document();
        document.bindings.push(FbdPointBinding {
            binding_id: "bind-space-temp".into(),
            point_id: "space.temp".into(),
            point_revision: 1,
            block_id: "sink".into(),
            port_id: "IN".into(),
        });
        store
            .create(document.clone(), "engineer", &registry)
            .unwrap();
        assert_eq!(store.load("p", "a", "s", &registry).unwrap(), document);
        assert_eq!(store.history("p", "a", "s", &registry).unwrap().len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_project_revision_is_rejected() {
        let (registry, root) = fixture();
        let store = DurablePointBindingStore::open(&root).unwrap();
        let mut document = empty_document();
        document.project_revision = 0;
        assert!(matches!(
            store.create(document, "test", &registry),
            Err(PointBindingStoreError::InvalidIdentity)
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn duplicate_consumer_is_rejected() {
        let (registry, root) = fixture();
        let store = DurablePointBindingStore::open(&root).unwrap();
        let mut document = empty_document();
        document.bindings = vec![
            FbdPointBinding {
                binding_id: "b1".into(),
                point_id: "space.temp".into(),
                point_revision: 1,
                block_id: "sink".into(),
                port_id: "IN".into(),
            },
            FbdPointBinding {
                binding_id: "b2".into(),
                point_id: "space.temp".into(),
                point_revision: 1,
                block_id: "sink".into(),
                port_id: "IN".into(),
            },
        ];
        assert!(matches!(
            store.create(document, "test", &registry),
            Err(PointBindingStoreError::DuplicateConsumer { .. })
        ));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn history_remains_readable_after_station_revision_advances() {
        let (registry, root) = fixture();
        let bindings = DurablePointBindingStore::open(&root).unwrap();
        bindings
            .create(empty_document(), "engineer", &registry)
            .unwrap();

        let project_store = DurableProjectStore::open(&root).unwrap();
        let mut station = project_store
            .load_station_domain("p", "a", &registry)
            .unwrap();
        station.revision = 2;
        station.stations[0].revision = 2;
        project_store
            .save_station_domain(
                station,
                &crate::station_model::StationWritePrecondition {
                    project_id: "p".into(),
                    application_id: "a".into(),
                    station_id: "s".into(),
                    expected_application_revision: 1,
                    expected_document_revision: 1,
                    expected_station_revision: 1,
                },
                "engineer",
                &registry,
            )
            .unwrap();

        // Current bindings are stale and must not be loaded as executable config,
        // but immutable history must remain available for audit/recovery.
        assert!(matches!(
            bindings.load("p", "a", "s", &registry),
            Err(PointBindingStoreError::StaleStationDocument { .. })
        ));
        let history = bindings.history("p", "a", "s", &registry).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].revision, 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_compare_and_swap_has_exactly_one_winner() {
        let (registry, root) = fixture();
        let store = DurablePointBindingStore::open(&root).unwrap();
        store
            .create(empty_document(), "bootstrap", &registry)
            .unwrap();

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for actor in ["engineer-a", "engineer-b"] {
            let store = store.clone();
            let registry = registry.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                let mut proposed = empty_document();
                proposed.revision = 2;
                barrier.wait();
                store.save(proposed, 1, actor, &registry)
            }));
        }
        let outcomes: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|result| matches!(result, Err(PointBindingStoreError::Conflict { .. })))
                .count(),
            1
        );
        let history = store.history("p", "a", "s", &registry).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[1].parent_revision, Some(1));
        fs::remove_dir_all(root).unwrap();
    }
}

//! Authoritative typed Project + Station + FBD Binding snapshot store.
//!
//! This is the first integrated consumer of TransactionManifestStore. The
//! aggregate is validated before commit and published as one manifest pointer.
//! Legacy DurableProjectStore files remain readable during staged migration;
//! they are not silently mixed with this store's committed generation.
use crate::point_binding_store::{FbdPointBinding, StationBindingDocument};
use crate::point_dependency_index::{
    compile_station_application, PointDependencyIndex, PointDependencyIndexError,
    StationFbdCompileError,
};
use crate::project_model::{decode_project_document, encode_project_document, SystemProject};
use crate::station_model::{
    decode_station_document, encode_station_document, DiscoveryObservation, StationDomainDocument,
};
use crate::transaction_manifest::{
    ResourceSnapshot, TransactionManifest, TransactionManifestStore, TransactionStoreError,
};
use crate::BlockTypeRegistry;
use avic_security_core::niagara_security_document::NiagaraSecurityDocument;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const SNAPSHOT_SCHEMA_VERSION: u16 = 1;
const PROJECT_RESOURCE: &str = "project";
const NIAGARA_SECURITY_RESOURCE: &str = "security.niagara";
const MAX_BINDINGS: usize = 100_000;
const MAX_DISCOVERY_INBOX_OBSERVATIONS: usize = 10_000;
static DISCOVERY_TRANSACTION_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineeringSnapshotMetadata {
    pub schema_version: u16,
    pub actor: String,
}

#[derive(Clone, Debug)]
pub struct EngineeringConfigurationSnapshot {
    pub project: SystemProject,
    pub stations: Vec<StationDomainDocument>,
    pub bindings: Vec<StationBindingDocument>,
}

/// One immutable engineering generation and its optional Niagara security policy.
pub type CurrentEngineeringSecuritySnapshot = Option<(
    String,
    EngineeringConfigurationSnapshot,
    String,
    Option<NiagaraSecurityDocument>,
)>;

/// FBD compilation result derived from one immutable committed snapshot.
/// The generation and revisions travel with the IR so a future Artifact builder
/// can reject stale/mixed Station outputs before Stage/Activate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledStationApplication {
    pub snapshot_generation: String,
    pub project_id: String,
    pub project_revision: u64,
    pub application_id: String,
    pub application_revision: u64,
    pub station_id: String,
    pub station_revision: u64,
    pub station_document_revision: u64,
    pub binding_document_revision: u64,
    pub bindings: Vec<FbdPointBinding>,
    pub ir: crate::FbdIr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineeringSnapshotStoreError {
    InvalidActor,
    InvalidSnapshot(String),
    Project(String),
    Station(String),
    Dependency(PointDependencyIndexError),
    Compilation(StationFbdCompileError),
    Transaction(TransactionStoreError),
    MissingResource(String),
    CorruptSnapshot(String),
    SecurityDocument(String),
}

#[derive(Clone, Debug)]
pub struct TransactionalEngineeringStore {
    inner: TransactionManifestStore,
}

impl TransactionalEngineeringStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, EngineeringSnapshotStoreError> {
        let inner = TransactionManifestStore::open(root)
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        Ok(Self { inner })
    }

    /// Validate and publish the complete engineering configuration as one
    /// immutable generation. expected_parent=None is valid only for first commit.
    pub fn commit(
        &self,
        transaction_id: &str,
        expected_parent: Option<&str>,
        snapshot: &EngineeringConfigurationSnapshot,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::InvalidActor);
        }
        let mut resources = encode_snapshot(snapshot, actor, registry)?;
        // Ordinary engineering edits must preserve the security document. It
        // is a resource in the same manifest, never a sidecar file.
        if let Some(current) = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
        {
            if let Some(security) = current.resources.get(NIAGARA_SECURITY_RESOURCE) {
                resources.push(security.clone());
            }
        }
        self.inner
            .commit(transaction_id, expected_parent, resources)
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        self.inner
            .load_transaction(transaction_id)
            .map_err(EngineeringSnapshotStoreError::Transaction)
    }

    /// Commit Project, Stations, Bindings and Niagara security as one
    /// immutable generation. A failed validation or CAS publishes nothing.
    pub fn commit_with_security_document(
        &self,
        transaction_id: &str,
        expected_parent: Option<&str>,
        snapshot: &EngineeringConfigurationSnapshot,
        security: &NiagaraSecurityDocument,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::InvalidActor);
        }
        let security_bytes = security.encode().map_err(|error| {
            EngineeringSnapshotStoreError::SecurityDocument(format!("{error:?}"))
        })?;
        let mut resources = encode_snapshot(snapshot, actor, registry)?;
        resources.push(ResourceSnapshot {
            resource_id: NIAGARA_SECURITY_RESOURCE.into(),
            revision: u64::from(security.schema_version),
            bytes: security_bytes,
        });
        self.inner
            .commit(transaction_id, expected_parent, resources)
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        self.inner
            .load_transaction(transaction_id)
            .map_err(EngineeringSnapshotStoreError::Transaction)
    }

    /// Return the validated security document from the exact committed
    /// manifest generation. None means this project predates security-resource
    /// adoption; callers must not infer allow permissions from that absence.
    pub fn load_current_security_document(
        &self,
    ) -> Result<Option<NiagaraSecurityDocument>, EngineeringSnapshotStoreError> {
        let Some(manifest) = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
        else {
            return Ok(None);
        };
        let Some(resource) = manifest.resources.get(NIAGARA_SECURITY_RESOURCE) else {
            return Ok(None);
        };
        if resource.revision
            != u64::from(
                avic_security_core::niagara_security_document::NIAGARA_SECURITY_SCHEMA_VERSION,
            )
        {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "Niagara security resource revision mismatch".into(),
            ));
        }
        NiagaraSecurityDocument::decode(&resource.bytes)
            .map(Some)
            .map_err(|error| EngineeringSnapshotStoreError::SecurityDocument(format!("{error:?}")))
    }

    /// Load engineering configuration and its security document from one
    /// immutable manifest generation, preventing tree authorization from
    /// racing a concurrent security-policy commit.
    pub fn load_current_with_security_document(
        &self,
        registry: &BlockTypeRegistry,
    ) -> Result<CurrentEngineeringSecuritySnapshot, EngineeringSnapshotStoreError> {
        let Some(manifest) = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
        else {
            return Ok(None);
        };
        let snapshot = decode_snapshot(&manifest, registry)?;
        let metadata = manifest
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let meta: EngineeringSnapshotMetadata = serde_json::from_slice(&metadata.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if meta.schema_version != SNAPSHOT_SCHEMA_VERSION || meta.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "invalid snapshot metadata".into(),
            ));
        }
        let security = match manifest.resources.get(NIAGARA_SECURITY_RESOURCE) {
            Some(resource) => {
                if resource.revision != u64::from(
                    avic_security_core::niagara_security_document::NIAGARA_SECURITY_SCHEMA_VERSION,
                ) {
                    return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                        "Niagara security resource revision mismatch".into(),
                    ));
                }
                Some(
                    NiagaraSecurityDocument::decode(&resource.bytes).map_err(|error| {
                        EngineeringSnapshotStoreError::SecurityDocument(format!("{error:?}"))
                    })?,
                )
            }
            None => None,
        };
        Ok(Some((
            manifest.transaction_id,
            snapshot,
            meta.actor,
            security,
        )))
    }

    /// One-time import of a caller-supplied, already-consistent legacy snapshot.
    ///
    /// The caller MUST quiesce legacy Project/Station/Binding writers while
    /// reading the source snapshot and keep them quiesced until this commit
    /// succeeds and the application has switched readers. This function does
    /// not itself lock the legacy stores or infer a consistent snapshot from
    /// independently-read current files. A parent=None CAS ensures that it
    /// cannot overwrite an existing manifest generation.
    pub fn import_legacy_snapshot(
        &self,
        transaction_id: &str,
        snapshot: &EngineeringConfigurationSnapshot,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
            .is_some()
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "legacy import is allowed only before the first committed generation".into(),
            ));
        }
        self.commit(transaction_id, None, snapshot, actor, registry)
    }

    pub fn load_current(
        &self,
        registry: &BlockTypeRegistry,
    ) -> Result<
        Option<(String, EngineeringConfigurationSnapshot, String)>,
        EngineeringSnapshotStoreError,
    > {
        let Some(manifest) = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
        else {
            return Ok(None);
        };
        let snapshot = decode_snapshot(&manifest, registry)?;
        let metadata = manifest
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let meta: EngineeringSnapshotMetadata = serde_json::from_slice(&metadata.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if meta.schema_version != SNAPSHOT_SCHEMA_VERSION || meta.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "invalid snapshot metadata".into(),
            ));
        }
        Ok(Some((manifest.transaction_id, snapshot, meta.actor)))
    }

    /// Compile every Station execution context from exactly one committed
    /// Project + Station + Binding generation. This is a compiler boundary,
    /// not yet a signed Station Artifact or a Deployment Stage operation.
    pub fn compile_current_station_applications(
        &self,
        registry: &BlockTypeRegistry,
    ) -> Result<Option<Vec<CompiledStationApplication>>, EngineeringSnapshotStoreError> {
        let Some((generation, snapshot, _actor)) = self.load_current(registry)? else {
            return Ok(None);
        };
        let mut compiled = Vec::new();
        for station_document in &snapshot.stations {
            for station in &station_document.stations {
                let bindings = snapshot
                    .bindings
                    .iter()
                    .filter(|binding| {
                        binding.project_id == snapshot.project.id
                            && binding.application_id == station_document.application_id
                            && binding.station_id == station.id
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                let ir = compile_station_application(
                    &snapshot.project,
                    station_document,
                    &station.id,
                    &bindings,
                    registry,
                )
                .map_err(EngineeringSnapshotStoreError::Compilation)?;
                compiled.push(CompiledStationApplication {
                    snapshot_generation: generation.clone(),
                    project_id: snapshot.project.id.clone(),
                    project_revision: snapshot.project.revision,
                    application_id: station_document.application_id.clone(),
                    application_revision: station_document.application_revision,
                    station_id: station.id.clone(),
                    station_revision: station.revision,
                    station_document_revision: station_document.revision,
                    binding_document_revision: bindings
                        .first()
                        .map_or(0, |binding| binding.revision),
                    bindings: bindings
                        .iter()
                        .flat_map(|binding| binding.bindings.iter().cloned())
                        .collect(),
                    ir,
                });
            }
        }
        compiled.sort_by(|left, right| {
            (&left.application_id, &left.station_id)
                .cmp(&(&right.application_id, &right.station_id))
        });
        Ok(Some(compiled))
    }

    /// Append validated protocol observations to one Station Inbox and publish
    /// them as a new immutable configuration generation. Duplicate observation
    /// IDs are idempotent. The expected-parent commit is the concurrency fence:
    /// if another engineering writer commits first, this operation fails closed
    /// and the caller must reload and reconcile rather than overwrite that edit.
    pub fn append_discovery_observations(
        &self,
        project_id: &str,
        application_id: &str,
        station_id: &str,
        observations: &[DiscoveryObservation],
        registry: &BlockTypeRegistry,
    ) -> Result<String, EngineeringSnapshotStoreError> {
        if observations.is_empty() {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Discovery Inbox append requires at least one observation".into(),
            ));
        }
        if observations.len() > MAX_DISCOVERY_INBOX_OBSERVATIONS {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Discovery Inbox batch exceeds its bounded limit".into(),
            ));
        }
        let (parent, mut snapshot, _previous_actor) =
            self.load_current(registry)?.ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Discovery Inbox requires an existing committed configuration".into(),
                )
            })?;
        let document = snapshot
            .stations
            .iter_mut()
            .find(|document| {
                document.project_id == project_id && document.application_id == application_id
            })
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Discovery Inbox Station document does not exist".into(),
                )
            })?;
        let station = document
            .stations
            .iter()
            .find(|station| station.id == station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Discovery Inbox Station does not exist".into(),
                )
            })?;
        // Never allow a caller to attach observations to an unrelated or
        // merely syntactically valid DriverInstance ID. The source must be a
        // configured driver in this exact Station and its protocol must match
        // the Station's versioned driver manifest.
        for observation in observations {
            let driver = station
                .networks
                .iter()
                .flat_map(|network| network.drivers.iter())
                .find(|driver| driver.id == observation.source_driver_id)
                .ok_or_else(|| {
                    EngineeringSnapshotStoreError::InvalidSnapshot(
                        "Discovery observation source DriverInstance does not belong to Station"
                            .into(),
                    )
                })?;
            let manifest = document
                .driver_catalog
                .iter()
                .find(|manifest| {
                    manifest.id == driver.manifest_id && manifest.version == driver.manifest_version
                })
                .ok_or_else(|| {
                    EngineeringSnapshotStoreError::InvalidSnapshot(
                        "Discovery observation source DriverInstance manifest is missing".into(),
                    )
                })?;
            if manifest.protocol != observation.protocol {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Discovery observation protocol does not match source DriverInstance".into(),
                ));
            }
        }
        let mut inserted = 0usize;
        for observation in observations {
            if let Some(existing) = document
                .discovery_inbox
                .iter()
                .find(|existing| existing.id == observation.id)
            {
                if existing != observation {
                    return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                        "Discovery observation ID was reused with different evidence".into(),
                    ));
                }
                continue;
            }
            document.discovery_inbox.push(observation.clone());
            inserted += 1;
        }
        if inserted == 0 {
            return Ok(parent);
        }
        if document.discovery_inbox.len() > MAX_DISCOVERY_INBOX_OBSERVATIONS {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Discovery Inbox capacity reached; explicit retention is required".into(),
            ));
        }
        document.revision = document.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station document revision overflow".into(),
            )
        })?;
        let station_document_revision = document.revision;
        for binding in snapshot.bindings.iter_mut().filter(|binding| {
            binding.project_id == project_id
                && binding.application_id == application_id
                && binding.station_id == station_id
        }) {
            binding.station_document_revision = station_document_revision;
            binding.revision = binding.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station binding revision overflow".into(),
                )
            })?;
        }
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "system clock is before Unix epoch".into(),
                )
            })?
            .as_millis();
        let sequence = DISCOVERY_TRANSACTION_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let process_id = std::process::id();
        let transaction_id = format!("discovery-{now_ms}-{process_id}-{sequence}");
        let manifest = self.commit(
            &transaction_id,
            Some(&parent),
            &snapshot,
            "runtime-discovery-ingest",
            registry,
        )?;
        Ok(manifest.transaction_id)
    }

    /// Resolve the Application from the canonical Project + Station snapshot.
    /// Host WorkerScope intentionally carries Project/Station/Driver identity,
    /// not an API-supplied Application ID; this prevents the caller from
    /// selecting a different Application when persisting validated evidence.
    pub fn append_discovery_observations_for_station(
        &self,
        project_id: &str,
        station_id: &str,
        observations: &[DiscoveryObservation],
        registry: &BlockTypeRegistry,
    ) -> Result<String, EngineeringSnapshotStoreError> {
        let (_, snapshot, _) = self.load_current(registry)?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "Discovery Inbox requires an existing committed configuration".into(),
            )
        })?;
        let mut application_id: Option<String> = None;
        for document in snapshot
            .stations
            .iter()
            .filter(|document| document.project_id == project_id)
        {
            if document
                .stations
                .iter()
                .any(|station| station.id == station_id)
                && application_id
                    .replace(document.application_id.clone())
                    .is_some()
            {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station ID is ambiguous within Project".into(),
                ));
            }
        }
        let application_id = application_id.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "Discovery Inbox Station does not exist".into(),
            )
        })?;
        self.append_discovery_observations(
            project_id,
            &application_id,
            station_id,
            observations,
            registry,
        )
    }

    pub fn verify(&self) -> Result<(), EngineeringSnapshotStoreError> {
        self.inner
            .verify()
            .map(|_| ())
            .map_err(EngineeringSnapshotStoreError::Transaction)
    }
}

fn encode_snapshot(
    snapshot: &EngineeringConfigurationSnapshot,
    actor: &str,
    registry: &BlockTypeRegistry,
) -> Result<Vec<ResourceSnapshot>, EngineeringSnapshotStoreError> {
    let project_bytes = encode_project_document(&snapshot.project, registry)
        .map_err(|error| EngineeringSnapshotStoreError::Project(format!("{error:?}")))?;
    let mut resources = vec![
        ResourceSnapshot {
            resource_id: PROJECT_RESOURCE.into(),
            revision: snapshot.project.revision,
            bytes: project_bytes,
        },
        ResourceSnapshot {
            resource_id: "metadata".into(),
            revision: SNAPSHOT_SCHEMA_VERSION as u64,
            bytes: serde_json::to_vec(&EngineeringSnapshotMetadata {
                schema_version: SNAPSHOT_SCHEMA_VERSION,
                actor: actor.to_owned(),
            })
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?,
        },
    ];

    let mut station_keys = BTreeSet::new();
    let mut station_by_key = BTreeMap::new();
    for station_document in &snapshot.stations {
        if station_document.project_id != snapshot.project.id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station belongs to a different Project".into(),
            ));
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|app| app.id == station_document.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                    "Station application {} does not exist",
                    station_document.application_id
                ))
            })?;
        if application.revision != station_document.application_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                "Station {} has stale Application revision",
                station_document.application_id
            )));
        }
        let bytes = encode_station_document(station_document)
            .map_err(|error| EngineeringSnapshotStoreError::Station(format!("{error:?}")))?;
        let key = station_resource_id(
            &station_document.project_id,
            &station_document.application_id,
        );
        if !station_keys.insert(key.clone()) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "duplicate Station document for Application".into(),
            ));
        }
        station_by_key.insert(key.clone(), station_document);
        resources.push(ResourceSnapshot {
            resource_id: key,
            revision: station_document.revision,
            bytes,
        });
    }

    if snapshot.bindings.len() > MAX_BINDINGS {
        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
            "too many binding documents".into(),
        ));
    }
    let mut binding_keys = BTreeSet::new();
    let mut bindings_by_station: BTreeMap<String, Vec<StationBindingDocument>> = BTreeMap::new();
    for binding in &snapshot.bindings {
        let key = binding_resource_id(
            &binding.project_id,
            &binding.application_id,
            &binding.station_id,
        );
        if !binding_keys.insert(key.clone()) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "duplicate binding document for Station".into(),
            ));
        }
        let station_document = station_by_key
            .get(&station_resource_id(
                &binding.project_id,
                &binding.application_id,
            ))
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "binding has no matching Station document".into(),
                )
            })?;
        if !station_document
            .stations
            .iter()
            .any(|station| station.id == binding.station_id)
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "binding references a Station id that does not exist".into(),
            ));
        }
        let bytes = serde_json::to_vec(binding)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        resources.push(ResourceSnapshot {
            resource_id: key,
            revision: binding.revision,
            bytes,
        });
        bindings_by_station
            .entry(binding_resource_id(
                &binding.project_id,
                &binding.application_id,
                &binding.station_id,
            ))
            .or_default()
            .push(binding.clone());
    }

    // Rebuild reverse dependencies from the exact documents that will be
    // committed. This is the gate that prevents publishing stale references.
    for (_application_key, station_document) in station_by_key {
        let mut station_ids = BTreeSet::new();
        for station in &station_document.stations {
            if !station_ids.insert(station.id.as_str()) {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                    "duplicate Station id {}",
                    station.id
                )));
            }
            let station_key = binding_resource_id(
                &station_document.project_id,
                &station_document.application_id,
                &station.id,
            );
            let station_bindings = bindings_by_station
                .get(&station_key)
                .cloned()
                .unwrap_or_default();
            PointDependencyIndex::build(
                &snapshot.project,
                station_document,
                &station.id,
                &station_bindings,
                registry,
            )
            .map_err(EngineeringSnapshotStoreError::Dependency)?;
        }
    }

    Ok(resources)
}

fn decode_snapshot(
    manifest: &TransactionManifest,
    registry: &BlockTypeRegistry,
) -> Result<EngineeringConfigurationSnapshot, EngineeringSnapshotStoreError> {
    let project_resource = manifest
        .resources
        .get(PROJECT_RESOURCE)
        .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource(PROJECT_RESOURCE.into()))?;
    let project = decode_project_document(&project_resource.bytes, registry)
        .map_err(|error| EngineeringSnapshotStoreError::Project(format!("{error:?}")))?;
    if project.revision != project_resource.revision {
        return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
            "Project resource revision does not match document".into(),
        ));
    }

    if let Some(security) = manifest.resources.get(NIAGARA_SECURITY_RESOURCE) {
        if security.revision
            != u64::from(
                avic_security_core::niagara_security_document::NIAGARA_SECURITY_SCHEMA_VERSION,
            )
        {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "Niagara security resource revision mismatch".into(),
            ));
        }
        NiagaraSecurityDocument::decode(&security.bytes).map_err(|error| {
            EngineeringSnapshotStoreError::SecurityDocument(format!("{error:?}"))
        })?;
    }

    let mut stations = Vec::new();
    let mut bindings = Vec::new();
    for (key, resource) in &manifest.resources {
        if key.starts_with("station.") {
            let station = decode_station_document(&resource.bytes)
                .map_err(|error| EngineeringSnapshotStoreError::Station(format!("{error:?}")))?;
            if station.revision != resource.revision
                || key != &station_resource_id(&station.project_id, &station.application_id)
            {
                return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                    "Station resource identity/revision mismatch".into(),
                ));
            }
            stations.push(station);
        } else if key.starts_with("binding.") {
            let binding: StationBindingDocument =
                serde_json::from_slice(&resource.bytes).map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })?;
            if binding.revision != resource.revision
                || key
                    != &binding_resource_id(
                        &binding.project_id,
                        &binding.application_id,
                        &binding.station_id,
                    )
            {
                return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                    "Binding resource identity/revision mismatch".into(),
                ));
            }
            bindings.push(binding);
        }
    }
    let snapshot = EngineeringConfigurationSnapshot {
        project,
        stations,
        bindings,
    };
    // Decode is not a trusted fast path: run the same full validation on read.
    encode_snapshot(&snapshot, "store-read-validation", registry)?;
    Ok(snapshot)
}

fn station_resource_id(project_id: &str, application_id: &str) -> String {
    format!("station.{}.{}", hex_id(project_id), hex_id(application_id))
}
fn binding_resource_id(project_id: &str, application_id: &str, station_id: &str) -> String {
    format!(
        "binding.{}.{}.{}",
        hex_id(project_id),
        hex_id(application_id),
        hex_id(station_id)
    )
}
fn hex_id(value: &str) -> String {
    let mut result = String::with_capacity(value.len() * 2);
    for byte in value.as_bytes() {
        use std::fmt::Write as _;
        let _ = write!(result, "{byte:02x}");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point_binding_store::FbdPointBinding;
    use crate::project_model::{Application, ApplicationKind, ExecutionTarget};
    use crate::station_model::{
        Point, PointAccess, PointDirection, PointOwner, PointValueType, QualitySemantics,
        ScalarType as StationScalar, Station, UnitDimension, STATION_MODEL_SCHEMA_VERSION,
    };
    use crate::{
        standard_logic_block_registry, BlockTypeDescriptor, FbdGraph, GraphBlock, InputCardinality,
        PortDescriptor, PortDirection, PortType, ScalarType, Unit,
    };
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> (EngineeringConfigurationSnapshot, BlockTypeRegistry) {
        let mut registry = standard_logic_block_registry().unwrap();
        registry
            .register(BlockTypeDescriptor {
                type_id: "avic.test.point_sink".into(),
                version: 1,
                stateful: false,
                ports: vec![
                    PortDescriptor {
                        id: "IN".into(),
                        direction: PortDirection::Input,
                        value_type: PortType {
                            scalar: ScalarType::F64,
                            unit: Unit::Celsius,
                        },
                        cardinality: Some(InputCardinality::RequiredSingle),
                    },
                    PortDescriptor {
                        id: "OUT".into(),
                        direction: PortDirection::Output,
                        value_type: PortType {
                            scalar: ScalarType::F64,
                            unit: Unit::Celsius,
                        },
                        cardinality: None,
                    },
                ],
            })
            .unwrap();
        let project = SystemProject {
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
        let point = Point {
            id: "space.temp".into(),
            name: "Space Temperature".into(),
            revision: 1,
            value_type: PointValueType {
                scalar: StationScalar::F64,
                dimension: UnitDimension::Temperature,
                unit_code: "degC".into(),
            },
            direction: PointDirection::Input,
            access: PointAccess::ReadOnly,
            owner: PointOwner::Virtual,
            quality_semantics: QualitySemantics::NotProvidedBySource,
        };
        let derived = Point {
            id: "calc.temp".into(),
            name: "Calculated Temperature".into(),
            revision: 1,
            value_type: PointValueType {
                scalar: StationScalar::F64,
                dimension: UnitDimension::Temperature,
                unit_code: "degC".into(),
            },
            direction: PointDirection::Output,
            access: PointAccess::ReadOnly,
            owner: PointOwner::FbdDerived {
                application_id: "a".into(),
                block_id: "sink".into(),
                port_id: "OUT".into(),
            },
            quality_semantics: QualitySemantics::NotProvidedBySource,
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
                points: vec![point, derived],
            }],
            discovery_inbox: vec![],
        };
        let binding = StationBindingDocument {
            schema_version: 1,
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            revision: 1,
            project_revision: 1,
            application_revision: 1,
            station_document_revision: 1,
            station_revision: 1,
            bindings: vec![FbdPointBinding {
                binding_id: "b1".into(),
                point_id: "space.temp".into(),
                point_revision: 1,
                block_id: "sink".into(),
                port_id: "IN".into(),
            }],
        };
        (
            EngineeringConfigurationSnapshot {
                project,
                stations: vec![station],
                bindings: vec![binding],
            },
            registry,
        )
    }

    fn root() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "avic-engineering-snapshot-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn commits_and_reopens_project_station_and_binding_as_one_generation() {
        let root = root();
        let (snapshot, registry) = fixture();
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        let committed = store
            .commit("generation-1", None, &snapshot, "test-engineer", &registry)
            .unwrap();
        assert_eq!(committed.transaction_id, "generation-1");
        let reopened = TransactionalEngineeringStore::open(&root).unwrap();
        let (id, loaded, actor) = reopened.load_current(&registry).unwrap().unwrap();
        assert_eq!(id, "generation-1");
        assert_eq!(actor, "test-engineer");
        assert_eq!(loaded.project.revision, 1);
        assert_eq!(loaded.stations.len(), 1);
        assert_eq!(loaded.bindings.len(), 1);
        assert_eq!(loaded.bindings[0].bindings[0].point_id, "space.temp");
        fs::remove_dir_all(root).unwrap();
    }

    fn security_fixture() -> NiagaraSecurityDocument {
        use avic_security_core::niagara_permissions::{
            CategoryDefinition, NiagaraPermissionAction, NiagaraPermissionLevel, NiagaraRoleGrant,
        };
        use avic_security_core::object_slot_security::ObjectSecurityDescriptor;
        use std::collections::BTreeMap;

        NiagaraSecurityDocument {
            schema_version:
                avic_security_core::niagara_security_document::NIAGARA_SECURITY_SCHEMA_VERSION,
            categories: vec![CategoryDefinition {
                id: "components".into(),
                parent_id: None,
            }],
            role_grants: vec![NiagaraRoleGrant {
                role_id: "operator".into(),
                category_id: "components".into(),
                level: NiagaraPermissionLevel::Operator,
                action: NiagaraPermissionAction::Read,
            }],
            objects: vec![ObjectSecurityDescriptor {
                object_id: "project/p/application/a/station/s".into(),
                category_ids: vec!["components".into()],
                slot_levels: BTreeMap::from([("name".into(), NiagaraPermissionLevel::Operator)]),
            }],
        }
    }

    #[test]
    fn niagara_security_is_committed_atomically_and_preserved_by_engineering_edits() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        let security = security_fixture();
        let store = TransactionalEngineeringStore::open(&root).unwrap();

        let first = store
            .commit_with_security_document(
                "generation-security-1",
                None,
                &snapshot,
                &security,
                "security-admin",
                &registry,
            )
            .unwrap();
        assert!(first.resources.contains_key(NIAGARA_SECURITY_RESOURCE));
        assert_eq!(
            store.load_current_security_document().unwrap(),
            Some(security.clone())
        );

        snapshot.project.name = "Renamed Project".into();
        snapshot.project.revision = 2;
        snapshot.project.applications[0].revision = 2;
        snapshot.stations[0].application_revision = 2;
        snapshot.bindings[0].project_revision = 2;
        snapshot.bindings[0].application_revision = 2;
        snapshot.bindings[0].revision = 2;
        let second = store
            .commit(
                "generation-security-2",
                Some("generation-security-1"),
                &snapshot,
                "engineer",
                &registry,
            )
            .unwrap();
        assert!(second.resources.contains_key(NIAGARA_SECURITY_RESOURCE));
        assert_eq!(
            store.load_current_security_document().unwrap(),
            Some(security)
        );
        let (_, loaded, _) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(loaded.project.name, "Renamed Project");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovery_inbox_commit_is_durable_idempotent_and_keeps_bindings_current() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        snapshot.stations[0]
            .driver_catalog
            .push(crate::station_model::DriverManifest {
                id: "bacnet-manifest".into(),
                version: 1,
                protocol: crate::station_model::ProtocolId("bacnet".into()),
                supported_transports: vec![crate::station_model::TransportKind::Ip],
            });
        snapshot.stations[0].stations[0]
            .networks
            .push(crate::station_model::Network {
                id: "network-a".into(),
                name: "BACnet/IP".into(),
                revision: 1,
                kind: crate::station_model::NetworkKind::Ip,
                configuration: None,
                drivers: vec![crate::station_model::DriverInstance {
                    id: "driver-a".into(),
                    name: "BACnet Driver".into(),
                    revision: 1,
                    manifest_id: "bacnet-manifest".into(),
                    manifest_version: 1,
                    transport: crate::station_model::TransportBinding::Ip {
                        host: "127.0.0.1".into(),
                        port: 47808,
                    },
                    protocol_configuration: Some(
                        crate::driver_protocol_config::DriverProtocolConfiguration::Unconfigured {
                            protocol_id: "bacnet".into(),
                            transport: crate::station_model::TransportKind::Ip,
                        },
                    ),
                    devices: vec![],
                }],
            });
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "test-engineer", &registry)
            .unwrap();
        let observation = crate::station_model::DiscoveryObservation {
            id: "bacnet-obs-2002".into(),
            source_driver_id: "driver-a".into(),
            protocol: crate::station_model::ProtocolId("bacnet".into()),
            protocol_address: "device:2002".into(),
            observed_at_unix_ms: 1_800_000_000_000,
            confidence_basis_points: 10_000,
            identity_evidence: vec![crate::station_model::IdentityEvidence {
                id: "vendor-obs-2002".into(),
                field: crate::station_model::IdentityField::VendorIdentifier,
                value: "123".into(),
                source: "bacnet-i-am".into(),
            }],
        };
        let mut unknown_source = observation.clone();
        unknown_source.id = "bacnet-obs-unknown-source".into();
        unknown_source.source_driver_id = "unregistered-driver".into();
        assert!(matches!(
            store.append_discovery_observations("p", "a", "s", &[unknown_source], &registry,),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(_))
        ));
        let mut mismatched_protocol = observation.clone();
        mismatched_protocol.id = "bacnet-obs-wrong-protocol".into();
        mismatched_protocol.protocol = crate::station_model::ProtocolId("modbus-tcp".into());
        assert!(matches!(
            store.append_discovery_observations("p", "a", "s", &[mismatched_protocol], &registry,),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(_))
        ));
        let generation = store
            .append_discovery_observations(
                "p",
                "a",
                "s",
                std::slice::from_ref(&observation),
                &registry,
            )
            .unwrap();
        let station_scoped_retry = store
            .append_discovery_observations_for_station(
                "p",
                "s",
                std::slice::from_ref(&observation),
                &registry,
            )
            .unwrap();
        assert_eq!(station_scoped_retry, generation);
        assert_ne!(generation, "generation-1");
        let (_, committed, actor) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(actor, "runtime-discovery-ingest");
        assert_eq!(
            committed.stations[0].discovery_inbox,
            vec![observation.clone()]
        );
        assert!(committed.stations[0].stations[0].networks[0].drivers[0]
            .devices
            .is_empty());
        assert_eq!(committed.stations[0].revision, 2);
        assert_eq!(committed.bindings[0].station_document_revision, 2);
        assert_eq!(committed.bindings[0].revision, 2);
        let repeated = store
            .append_discovery_observations(
                "p",
                "a",
                "s",
                std::slice::from_ref(&observation),
                &registry,
            )
            .unwrap();
        assert_eq!(repeated, generation);
        let mut conflicting = observation;
        conflicting.confidence_basis_points = 9_000;
        assert!(matches!(
            store.append_discovery_observations("p", "a", "s", &[conflicting], &registry),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(_))
        ));
        let (_, reopened, _) = TransactionalEngineeringStore::open(&root)
            .unwrap()
            .load_current(&registry)
            .unwrap()
            .unwrap();
        assert_eq!(reopened.stations[0].discovery_inbox.len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_or_stale_binding_prevents_any_generation_from_being_published() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        snapshot.bindings[0].bindings[0].point_revision = 99;
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        assert!(matches!(
            store.commit("generation-1", None, &snapshot, "test-engineer", &registry),
            Err(EngineeringSnapshotStoreError::Dependency(_))
        ));
        assert!(store.load_current(&registry).unwrap().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn binding_for_unknown_station_is_rejected_before_commit() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        snapshot.bindings[0].station_id = "missing-station".into();
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        assert!(matches!(
            store.commit("generation-1", None, &snapshot, "test-engineer", &registry),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(_))
        ));
        assert!(store.load_current(&registry).unwrap().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn compiles_all_station_contexts_from_one_pinned_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        let mut second_station = snapshot.stations[0].stations[0].clone();
        second_station.id = "s2".into();
        second_station.name = "Second Station".into();
        snapshot.stations[0].stations.push(second_station);
        let mut second_binding = snapshot.bindings[0].clone();
        second_binding.station_id = "s2".into();
        second_binding.bindings[0].binding_id = "b2".into();
        snapshot.bindings.push(second_binding);

        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "test-engineer", &registry)
            .unwrap();
        let compiled = store
            .compile_current_station_applications(&registry)
            .unwrap()
            .unwrap();
        assert_eq!(compiled.len(), 2);
        assert!(compiled
            .iter()
            .all(|item| item.snapshot_generation == "generation-1"));
        assert_eq!(
            compiled
                .iter()
                .map(|item| item.station_id.as_str())
                .collect::<Vec<_>>(),
            vec!["s", "s2"]
        );
        assert!(compiled
            .iter()
            .all(|item| item.ir.combinational_order == vec!["sink".to_owned()]));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn same_application_input_can_be_bound_independently_per_station() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        let mut second_station = snapshot.stations[0].stations[0].clone();
        second_station.id = "s2".into();
        second_station.name = "Second Station".into();
        snapshot.stations[0].stations.push(second_station);

        let mut second_binding = snapshot.bindings[0].clone();
        second_binding.station_id = "s2".into();
        second_binding.bindings[0].binding_id = "b2".into();
        second_binding.bindings[0].point_id = "space.temp".into();
        snapshot.bindings.push(second_binding);

        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "test-engineer", &registry)
            .unwrap();

        let (_, committed, _) = store.load_current(&registry).unwrap().unwrap();
        let first_bindings = committed
            .bindings
            .iter()
            .filter(|binding| binding.station_id == "s")
            .cloned()
            .collect::<Vec<_>>();
        let second_bindings = committed
            .bindings
            .iter()
            .filter(|binding| binding.station_id == "s2")
            .cloned()
            .collect::<Vec<_>>();
        assert!(crate::point_dependency_index::compile_station_application(
            &committed.project,
            &committed.stations[0],
            "s",
            &first_bindings,
            &registry,
        )
        .is_ok());
        assert!(crate::point_dependency_index::compile_station_application(
            &committed.project,
            &committed.stations[0],
            "s2",
            &second_bindings,
            &registry,
        )
        .is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_import_is_one_time_and_never_overwrites_a_committed_generation() {
        let root = root();
        let (snapshot, registry) = fixture();
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        let imported = store
            .import_legacy_snapshot(
                "legacy-import-1",
                &snapshot,
                "migration-operator",
                &registry,
            )
            .unwrap();
        assert_eq!(imported.transaction_id, "legacy-import-1");
        let rejected = store.import_legacy_snapshot(
            "legacy-import-2",
            &snapshot,
            "migration-operator",
            &registry,
        );
        assert!(matches!(
            rejected,
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(_))
        ));
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "legacy-import-1"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_parent_cannot_overwrite_committed_engineering_generation() {
        let root = root();
        let (snapshot, registry) = fixture();
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer-a", &registry)
            .unwrap();
        assert!(matches!(
            store.commit("generation-2", None, &snapshot, "engineer-b", &registry),
            Err(EngineeringSnapshotStoreError::Transaction(
                TransactionStoreError::Conflict { .. }
            ))
        ));
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-1"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

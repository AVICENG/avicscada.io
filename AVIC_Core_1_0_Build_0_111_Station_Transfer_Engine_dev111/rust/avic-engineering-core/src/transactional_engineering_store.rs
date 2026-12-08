//! Authoritative typed Project + Station + FBD Binding snapshot store.
//!
//! This is the first integrated consumer of TransactionManifestStore. The
//! aggregate is validated before commit and published as one manifest pointer.
//! Legacy DurableProjectStore files remain readable during staged migration;
//! they are not silently mixed with this store's committed generation.
use crate::point_binding_store::StationBindingDocument;
use crate::point_dependency_index::{PointDependencyIndex, PointDependencyIndexError};
use crate::project_model::{decode_project_document, encode_project_document, SystemProject};
use crate::station_model::{decode_station_document, encode_station_document, StationDomainDocument};
use crate::transaction_manifest::{
    ResourceSnapshot, TransactionManifest, TransactionManifestStore, TransactionStoreError,
};
use crate::BlockTypeRegistry;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const SNAPSHOT_SCHEMA_VERSION: u16 = 1;
const PROJECT_RESOURCE: &str = "project";
const MAX_BINDINGS: usize = 100_000;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineeringSnapshotStoreError {
    InvalidActor,
    InvalidSnapshot(String),
    Project(String),
    Station(String),
    Dependency(PointDependencyIndexError),
    Transaction(TransactionStoreError),
    MissingResource(String),
    CorruptSnapshot(String),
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
        let resources = encode_snapshot(snapshot, actor, registry)?;
        let pointer = self.inner
            .commit(transaction_id, expected_parent, resources)
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        self.inner.load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
            .filter(|manifest| manifest.transaction_id == pointer.transaction_id)
            .ok_or_else(|| EngineeringSnapshotStoreError::CorruptSnapshot(
                "commit pointer did not resolve to the just-published generation".into()
            ))
    }

    pub fn load_current(
        &self,
        registry: &BlockTypeRegistry,
    ) -> Result<Option<(String, EngineeringConfigurationSnapshot, String)>, EngineeringSnapshotStoreError> {
        let Some(manifest) = self.inner.load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)? else {
            return Ok(None);
        };
        let snapshot = decode_snapshot(&manifest, registry)?;
        let metadata = manifest.resources.get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let meta: EngineeringSnapshotMetadata = serde_json::from_slice(&metadata.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if meta.schema_version != SNAPSHOT_SCHEMA_VERSION || meta.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "invalid snapshot metadata".into()
            ));
        }
        Ok(Some((manifest.transaction_id, snapshot, meta.actor)))
    }

    pub fn verify(&self) -> Result<(), EngineeringSnapshotStoreError> {
        self.inner.verify()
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
        ResourceSnapshot { resource_id: PROJECT_RESOURCE.into(), revision: snapshot.project.revision, bytes: project_bytes },
        ResourceSnapshot {
            resource_id: "metadata".into(),
            revision: SNAPSHOT_SCHEMA_VERSION as u64,
            bytes: serde_json::to_vec(&EngineeringSnapshotMetadata {
                schema_version: SNAPSHOT_SCHEMA_VERSION,
                actor: actor.to_owned(),
            }).map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?,
        },
    ];

    let mut station_keys = BTreeSet::new();
    let mut station_by_key = BTreeMap::new();
    for station_document in &snapshot.stations {
        if station_document.project_id != snapshot.project.id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station belongs to a different Project".into()
            ));
        }
        let application = snapshot.project.applications.iter()
            .find(|app| app.id == station_document.application_id)
            .ok_or_else(|| EngineeringSnapshotStoreError::InvalidSnapshot(
                format!("Station application {} does not exist", station_document.application_id)
            ))?;
        if application.revision != station_document.application_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                format!("Station {} has stale Application revision", station_document.application_id)
            ));
        }
        let bytes = encode_station_document(station_document)
            .map_err(|error| EngineeringSnapshotStoreError::Station(format!("{error:?}")))?;
        let key = station_resource_id(&station_document.project_id, &station_document.application_id);
        if !station_keys.insert(key.clone()) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "duplicate Station document for Application".into()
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
            "too many binding documents".into()
        ));
    }
    let mut binding_keys = BTreeSet::new();
    let mut bindings_by_station: BTreeMap<String, Vec<StationBindingDocument>> = BTreeMap::new();
    for binding in &snapshot.bindings {
        let key = binding_resource_id(&binding.project_id, &binding.application_id, &binding.station_id);
        if !binding_keys.insert(key.clone()) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "duplicate binding document for Station".into()
            ));
        }
        if !station_by_key.contains_key(&station_resource_id(&binding.project_id, &binding.application_id)) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "binding has no matching Station document".into()
            ));
        }
        let bytes = serde_json::to_vec(binding)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        resources.push(ResourceSnapshot {
            resource_id: key,
            revision: binding.revision,
            bytes,
        });
        bindings_by_station.entry(binding_resource_id(&binding.project_id, &binding.application_id, &binding.station_id))
            .or_default().push(binding.clone());
    }

    // Rebuild reverse dependencies from the exact documents that will be
    // committed. This is the gate that prevents publishing stale references.
    for (key, station_document) in station_by_key {
        let station_bindings = bindings_by_station.get(&key).cloned().unwrap_or_default();
        let mut station_ids = BTreeSet::new();
        for station in &station_document.stations {
            if !station_ids.insert(station.id.as_str()) {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    format!("duplicate Station id {}", station.id)
                ));
            }
            PointDependencyIndex::build(
                &snapshot.project,
                station_document,
                &station.id,
                &station_bindings,
                registry,
            ).map_err(EngineeringSnapshotStoreError::Dependency)?;
        }
    }

    Ok(resources)
}

fn decode_snapshot(
    manifest: &TransactionManifest,
    registry: &BlockTypeRegistry,
) -> Result<EngineeringConfigurationSnapshot, EngineeringSnapshotStoreError> {
    let project_resource = manifest.resources.get(PROJECT_RESOURCE)
        .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource(PROJECT_RESOURCE.into()))?;
    let project = decode_project_document(&project_resource.bytes, registry)
        .map_err(|error| EngineeringSnapshotStoreError::Project(format!("{error:?}")))?;
    if project.revision != project_resource.revision {
        return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
            "Project resource revision does not match document".into()
        ));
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
                    "Station resource identity/revision mismatch".into()
                ));
            }
            stations.push(station);
        } else if key.starts_with("binding.") {
            let binding: StationBindingDocument = serde_json::from_slice(&resource.bytes)
                .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
            if binding.revision != resource.revision
                || key != &binding_resource_id(&binding.project_id, &binding.application_id, &binding.station_id)
            {
                return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                    "Binding resource identity/revision mismatch".into()
                ));
            }
            bindings.push(binding);
        }
    }
    let snapshot = EngineeringConfigurationSnapshot { project, stations, bindings };
    // Decode is not a trusted fast path: run the same full validation on read.
    encode_snapshot(&snapshot, "store-read-validation", registry)?;
    Ok(snapshot)
}

fn station_resource_id(project_id: &str, application_id: &str) -> String {
    format!("station.{}.{}", hex_id(project_id), hex_id(application_id))
}
fn binding_resource_id(project_id: &str, application_id: &str, station_id: &str) -> String {
    format!("binding.{}.{}.{}", hex_id(project_id), hex_id(application_id), hex_id(station_id))
}
fn hex_id(value: &str) -> String {
    let mut result = String::with_capacity(value.len() * 2);
    for byte in value.as_bytes() {
        use std::fmt::Write as _;
        let _ = write!(result, "{byte:02x}");
    }
    result
}

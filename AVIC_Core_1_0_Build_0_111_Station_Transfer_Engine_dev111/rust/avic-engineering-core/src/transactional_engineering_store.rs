//! Authoritative typed Project + Station + FBD Binding snapshot store.
//!
//! This is the first integrated consumer of TransactionManifestStore. The
//! aggregate is validated before commit and published as one manifest pointer.
//! Legacy DurableProjectStore files remain readable during staged migration;
//! they are not silently mixed with this store's committed generation.
use crate::bacnet_point_binding_contract::BacnetPointBinding;
use crate::modbus_mapping_contract::{
    ModbusMappingContract, ModbusPointMapping, MODBUS_MAPPING_SCHEMA_VERSION,
};
use crate::modbus_profile_contract::ModbusDriverProfileDocument;
use crate::point_binding_store::{FbdPointBinding, StationBindingDocument};
use crate::point_dependency_index::{
    compile_station_application, PointDependencyIndex, PointDependencyIndexError,
    StationFbdCompileError,
};
use crate::project_model::{decode_project_document, encode_project_document, SystemProject};
use crate::snmp_profile_contract::SnmpDriverProfileDocument;
use crate::station_model::{
    bacnet_device_instance_from_protocol_address, decode_station_document, encode_station_document,
    validate_station_write, BacnetProxyExt, BacnetSchedule, Device, DiscoveryObservation, Point,
    PointAccess, PointDirection, PointOwner, PointValueType, QualitySemantics,
    StationDomainDocument, StationWritePrecondition,
};
use crate::station_service_model::{validate_station_services, StationServicesDocument};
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
const MAX_MODBUS_PROFILES: usize = 100_000;
const MAX_SNMP_PROFILES: usize = 100_000;
const MAX_STATION_SERVICES: usize = 100_000;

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
    /// Typed Modbus profile resources, committed in the same generation as
    /// Station/Points and FBD bindings.
    pub modbus_profiles: Vec<ModbusDriverProfileDocument>,
    /// Typed SNMP profiles, atomically committed with their Station and Driver.
    pub snmp_profiles: Vec<SnmpDriverProfileDocument>,
    /// Station-scoped History and Schedule configuration resources, committed
    /// atomically with the Station and its other engineering resources.
    pub station_services: Vec<StationServicesDocument>,
}

/// Revision-fenced Station History/Schedule update request.
#[derive(Clone, Debug)]
pub struct StationServicesWrite {
    pub transaction_id: String,
    pub expected_generation: String,
    pub project_id: String,
    pub application_id: String,
    pub expected_service_revision: Option<u64>,
    pub services: StationServicesDocument,
    pub actor: String,
}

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
    ServiceRevisionConflict {
        expected: Option<u64>,
        actual: Option<u64>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalPointCandidate {
    pub id: String,
    pub name: String,
    pub value_type: PointValueType,
    /// Protocol-native object/register/property reference, never a live value.
    pub source_binding: String,
    pub quality_semantics: QualitySemantics,
    /// Present only for BACnet candidates; copied into the canonical Point ProxyExt.
    pub bacnet_proxy: Option<BacnetProxyExt>,
}

fn same_bacnet_point_identity(left: &BacnetProxyExt, right: &BacnetProxyExt) -> bool {
    left.device_instance == right.device_instance
        && left.object_type == right.object_type
        && left.object_instance == right.object_instance
        && left.property_id == right.property_id
        && left.array_index == right.array_index
}

fn physical_candidate_binding_matches_protocol(
    protocol: &str,
    candidate: &PhysicalPointCandidate,
) -> bool {
    match (protocol, candidate.bacnet_proxy.as_ref()) {
        ("bacnet", Some(proxy)) if proxy.is_valid() => {
            let expected = match proxy.array_index {
                Some(index) => format!(
                    "bacnet://device/{}/object/{}:{}/property/{}/array/{}",
                    proxy.device_instance,
                    proxy.object_type,
                    proxy.object_instance,
                    proxy.property_id,
                    index
                ),
                None => format!(
                    "bacnet://device/{}/object/{}:{}/property/{}",
                    proxy.device_instance,
                    proxy.object_type,
                    proxy.object_instance,
                    proxy.property_id
                ),
            };
            candidate.source_binding == expected
        }
        ("bacnet", _) => false,
        (_, None) => true,
        (_, Some(_)) => false,
    }
}

/// Explicit import of one fully-read BACnet Schedule candidate into the
/// canonical Station configuration. Discovery alone never creates this record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetScheduleAcceptance {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub driver_id: String,
    pub device_id: String,
    pub expected_generation: String,
    pub expected_application_revision: u64,
    pub expected_document_revision: u64,
    pub expected_station_revision: u64,
    pub schedule: BacnetSchedule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalPointAcceptanceBatch {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub network_id: String,
    pub driver_id: String,
    pub device_id: String,
    /// Exact address from the persisted Device; prevents accepting a scan
    /// result that was observed at a different endpoint.
    pub device_protocol_address: String,
    pub protocol: String,
    pub expected_generation: String,
    pub expected_application_revision: u64,
    pub expected_document_revision: u64,
    pub expected_station_revision: u64,
    pub points: Vec<PhysicalPointCandidate>,
}

/// Explicitly promote one persisted discovery observation into a configured
/// Device. Identity remains unverified unless a separate evidence-verification
/// command establishes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredDeviceAcceptance {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub network_id: String,
    pub driver_id: String,
    pub observation_id: String,
    pub device_id: String,
    pub device_name: String,
    pub expected_generation: String,
    pub expected_application_revision: u64,
    pub expected_document_revision: u64,
    pub expected_station_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryInboxBatch {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub driver_id: String,
    pub protocol: String,
    pub expected_generation: String,
    pub expected_application_revision: u64,
    pub expected_document_revision: u64,
    pub expected_station_revision: u64,
    pub observations: Vec<DiscoveryObservation>,
}

#[derive(Clone, Debug)]
pub struct TransactionalEngineeringStore {
    inner: TransactionManifestStore,
    root: PathBuf,
}

impl TransactionalEngineeringStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, EngineeringSnapshotStoreError> {
        let root = root.into();
        let inner = TransactionManifestStore::open(root.clone())
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        Ok(Self { inner, root })
    }

    /// Open the Web Application store under the same root and project lock.
    /// Page documents therefore share the station/project lock domain.
    pub fn web_application_store(
        &self,
    ) -> Result<
        crate::web_application_store::DurableWebApplicationStore,
        crate::web_application_store::WebApplicationStoreError,
    > {
        crate::web_application_store::DurableWebApplicationStore::open(self.root.clone())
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
        self.inner
            .commit(transaction_id, expected_parent, resources)
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        self.inner
            .load_transaction(transaction_id)
            .map_err(EngineeringSnapshotStoreError::Transaction)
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

    /// Create or update one Station's History/Schedule configuration inside
    /// the authoritative Project/Station transaction generation. The expected
    /// generation and service revision form a two-level compare-and-swap.
    pub fn save_station_services(
        &self,
        write: StationServicesWrite,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if write.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::InvalidActor);
        }
        let (generation, mut snapshot, _) = self.load_current(registry)?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "cannot save Station services before the first engineering generation".into(),
            )
        })?;
        if generation != write.expected_generation
            || snapshot.project.id != write.project_id
            || write.services.project_id != write.project_id
            || write.services.application_id != write.application_id
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station services generation or Project/Application scope conflict".into(),
            ));
        }
        let station_document = snapshot
            .stations
            .iter()
            .find(|document| {
                document.project_id == write.project_id
                    && document.application_id == write.application_id
            })
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station services have no matching Station document".into(),
                )
            })?;
        validate_station_services(station_document, &write.services).map_err(|error| {
            EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                "invalid Station History/Schedule configuration: {error:?}"
            ))
        })?;

        let existing_index = snapshot.station_services.iter().position(|existing| {
            existing.project_id == write.project_id
                && existing.application_id == write.application_id
                && existing.station_id == write.services.station_id
        });
        let actual_revision = existing_index.map(|index| snapshot.station_services[index].revision);
        if actual_revision != write.expected_service_revision {
            return Err(EngineeringSnapshotStoreError::ServiceRevisionConflict {
                expected: write.expected_service_revision,
                actual: actual_revision,
            });
        }
        let expected_next_revision =
            actual_revision.unwrap_or(0).checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station services revision exhausted".into(),
                )
            })?;
        if write.services.revision != expected_next_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                "Station services revision must advance to {expected_next_revision}"
            )));
        }
        match existing_index {
            Some(index) => snapshot.station_services[index] = write.services,
            None => snapshot.station_services.push(write.services),
        }
        self.commit(
            &write.transaction_id,
            Some(&generation),
            &snapshot,
            &write.actor,
            registry,
        )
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

    /// Persist raw discovery observations in the Station inbox as one
    /// revision-fenced generation. This does not create configured Devices or
    /// Points: a separate authorized Match/Add command must do that.
    pub fn record_discovery_observations(
        &self,
        transaction_id: &str,
        batch: &DiscoveryInboxBatch,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty()
            || transaction_id.trim().is_empty()
            || batch.observations.is_empty()
            || batch.observations.len() > 10_000
            || batch.protocol.trim().is_empty()
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid discovery inbox batch".into(),
            ));
        }
        let (generation, mut snapshot, _) = self.load_current(registry)?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "no committed engineering generation".into(),
            )
        })?;
        if generation != batch.expected_generation || snapshot.project.id != batch.project_id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "discovery generation or project scope conflict".into(),
            ));
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == batch.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("application not found".into())
            })?;
        if application.revision != batch.expected_application_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "application revision conflict".into(),
            ));
        }
        let document = snapshot
            .stations
            .iter_mut()
            .find(|item| item.application_id == batch.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("station document not found".into())
            })?;
        if document.project_id != batch.project_id
            || document.revision != batch.expected_document_revision
            || document.application_revision != batch.expected_application_revision
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "station document scope or revision conflict".into(),
            ));
        }
        let original_document = document.clone();
        let station = document
            .stations
            .iter_mut()
            .find(|item| item.id == batch.station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("station not found".into())
            })?;
        if station.revision != batch.expected_station_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "station revision conflict".into(),
            ));
        }
        let driver = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .find(|driver| driver.id == batch.driver_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "discovery driver does not belong to station".into(),
                )
            })?;
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("driver manifest not found".into())
            })?;
        if manifest.protocol.0 != batch.protocol {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "discovery protocol does not match driver manifest".into(),
            ));
        }

        let mut candidate_ids = BTreeSet::new();
        for observation in &batch.observations {
            if observation.source_driver_id != batch.driver_id
                || observation.protocol.0 != batch.protocol
                || !candidate_ids.insert(observation.id.as_str())
            {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "discovery observation has wrong source/protocol or duplicate identity".into(),
                ));
            }

            if let Some(existing) = document
                .discovery_inbox
                .iter()
                .find(|existing| existing.id == observation.id)
            {
                if existing != observation {
                    return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                        "discovery observation identity conflicts with existing inbox entry".into(),
                    ));
                }
                continue;
            }

            if let Some(existing) = document.discovery_inbox.iter_mut().find(|existing| {
                existing.source_driver_id == observation.source_driver_id
                    && existing.protocol == observation.protocol
                    && existing.protocol_address == observation.protocol_address
            }) {
                if existing.origin != observation.origin {
                    return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                        "discovery observation origin conflicts with existing inbox entry".into(),
                    ));
                }
                if observation.observed_at_unix_ms >= existing.observed_at_unix_ms {
                    existing.observed_at_unix_ms = observation.observed_at_unix_ms;
                    existing.confidence_basis_points = observation.confidence_basis_points;
                }
                for evidence in &observation.identity_evidence {
                    if let Some(prior) = existing
                        .identity_evidence
                        .iter()
                        .find(|prior| prior.id == evidence.id)
                    {
                        if prior != evidence {
                            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                                "discovery identity evidence conflicts with existing entry".into(),
                            ));
                        }
                    } else {
                        existing.identity_evidence.push(evidence.clone());
                    }
                }
            } else {
                document.discovery_inbox.push(observation.clone());
            }
        }
        let expected_station_revision = station.revision;
        station.revision = station.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("station revision overflow".into())
        })?;
        let expected_document_revision = document.revision;
        document.revision = document.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "station document revision overflow".into(),
            )
        })?;
        let committed_station_revision = station.revision;
        let committed_document_revision = document.revision;
        for binding in snapshot.bindings.iter_mut().filter(|binding| {
            binding.project_id == batch.project_id
                && binding.application_id == batch.application_id
                && binding.station_id == batch.station_id
        }) {
            binding.revision = binding.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "station binding document revision overflow".into(),
                )
            })?;
            binding.station_document_revision = committed_document_revision;
            binding.station_revision = committed_station_revision;
        }
        validate_station_write(
            &original_document,
            document,
            &batch.station_id,
            &StationWritePrecondition {
                project_id: batch.project_id.clone(),
                application_id: batch.application_id.clone(),
                station_id: batch.station_id.clone(),
                expected_application_revision: batch.expected_application_revision,
                expected_document_revision,
                expected_station_revision,
            },
        )
        .map_err(|error| EngineeringSnapshotStoreError::Station(format!("{error:?}")))?;
        self.commit(
            transaction_id,
            Some(&generation),
            &snapshot,
            actor,
            registry,
        )
    }

    /// Promote one Discovery Inbox observation into a configured Device.
    /// The caller must enforce authentication, station.configure and audit.
    /// This operation revalidates every scope/revision, checks that the
    /// observation belongs to the selected driver, rejects duplicate device
    /// addresses, and atomically removes the inbox candidate while adding a
    /// Device with unknown (unverified) identity.
    pub fn accept_discovered_device(
        &self,
        transaction_id: &str,
        request: &DiscoveredDeviceAcceptance,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty()
            || transaction_id.trim().is_empty()
            || request.device_id.trim().is_empty()
            || request.device_name.trim().is_empty()
            || request.observation_id.trim().is_empty()
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid discovered device acceptance".into(),
            ));
        }
        let (generation, mut snapshot, _) = self.load_current(registry)?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "no committed engineering generation".into(),
            )
        })?;
        if generation != request.expected_generation || snapshot.project.id != request.project_id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "discovery acceptance generation or project scope conflict".into(),
            ));
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == request.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("application not found".into())
            })?;
        if application.revision != request.expected_application_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "application revision conflict".into(),
            ));
        }
        let document = snapshot
            .stations
            .iter_mut()
            .find(|item| item.application_id == request.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("station document not found".into())
            })?;
        if document.project_id != request.project_id
            || document.revision != request.expected_document_revision
            || document.application_revision != request.expected_application_revision
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "station document scope or revision conflict".into(),
            ));
        }
        let original_document = document.clone();
        let observation_index = document
            .discovery_inbox
            .iter()
            .position(|item| {
                item.id == request.observation_id && item.source_driver_id == request.driver_id
            })
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "discovery observation not found for selected driver".into(),
                )
            })?;
        let observation = document.discovery_inbox[observation_index].clone();
        let station = document
            .stations
            .iter_mut()
            .find(|item| item.id == request.station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("station not found".into())
            })?;
        if station.revision != request.expected_station_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "station revision conflict".into(),
            ));
        }
        let network = station
            .networks
            .iter_mut()
            .find(|item| item.id == request.network_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("network not found".into())
            })?;
        let driver = network
            .drivers
            .iter_mut()
            .find(|item| item.id == request.driver_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "selected driver does not belong to selected network".into(),
                )
            })?;
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("driver manifest not found".into())
            })?;
        if manifest.protocol != observation.protocol {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "observation protocol does not match selected driver manifest".into(),
            ));
        }
        let observed_hardware_address = observation
            .identity_evidence
            .iter()
            .find(|evidence| evidence.field == crate::station_model::IdentityField::HardwareAddress)
            .map(|evidence| evidence.value.as_str());
        let duplicate_hardware_address = observed_hardware_address.is_some_and(|address| {
            driver.devices.iter().any(|device| {
                device.protocol_address.rsplit("/mac/").next() == Some(address)
                    || device.verified_identity.as_ref().is_some_and(|identity| {
                        identity.evidence.iter().any(|evidence| {
                            evidence.field == crate::station_model::IdentityField::HardwareAddress
                                && evidence.value == address
                        })
                    })
            })
        });
        let observed_bacnet_instance = observation
            .identity_evidence
            .iter()
            .find(|evidence| {
                evidence.field == crate::station_model::IdentityField::ObjectIdentifier
            })
            .and_then(|evidence| evidence.value.strip_prefix("device:"));
        let duplicate_bacnet_object_id = observed_bacnet_instance.is_some_and(|instance| {
            driver.devices.iter().any(|device| {
                device.protocol_address.rsplit("/device-instance/").next() == Some(instance)
                    || device.verified_identity.as_ref().is_some_and(|identity| {
                        identity.evidence.iter().any(|evidence| {
                            evidence.field == crate::station_model::IdentityField::ObjectIdentifier
                                && evidence.value.strip_prefix("device:") == Some(instance)
                        })
                    })
            })
        });
        if driver.devices.iter().any(|item| {
            item.id == request.device_id || item.protocol_address == observation.protocol_address
        }) || duplicate_hardware_address
            || duplicate_bacnet_object_id
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "device identity, BACnet object identifier, KNX hardware address or protocol address already configured".into(),
            ));
        }
        driver.devices.push(Device {
            id: request.device_id.clone(),
            name: request.device_name.clone(),
            revision: 1,
            protocol_address: observation.protocol_address.clone(),
            origin: observation.origin,
            verified_identity: None,
        });
        driver.revision = driver.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("driver revision overflow".into())
        })?;
        let committed_driver_revision = driver.revision;
        network.revision = network.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("network revision overflow".into())
        })?;
        document.discovery_inbox.remove(observation_index);
        station.revision = station.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("station revision overflow".into())
        })?;
        let expected_station_revision = request.expected_station_revision;
        let expected_document_revision = document.revision;
        document.revision = document.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "station document revision overflow".into(),
            )
        })?;
        let committed_station_revision = station.revision;
        let committed_document_revision = document.revision;
        for binding in snapshot.bindings.iter_mut().filter(|binding| {
            binding.project_id == request.project_id
                && binding.application_id == request.application_id
                && binding.station_id == request.station_id
        }) {
            binding.revision = binding.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "station binding revision overflow".into(),
                )
            })?;
            binding.station_document_revision = committed_document_revision;
            binding.station_revision = committed_station_revision;
        }
        validate_station_write(
            &original_document,
            document,
            &request.station_id,
            &StationWritePrecondition {
                project_id: request.project_id.clone(),
                application_id: request.application_id.clone(),
                station_id: request.station_id.clone(),
                expected_application_revision: request.expected_application_revision,
                expected_document_revision,
                expected_station_revision,
            },
        )
        .map_err(|error| EngineeringSnapshotStoreError::Station(format!("{error:?}")))?;
        for profile in snapshot.modbus_profiles.iter_mut().filter(|profile| {
            profile.project_id == request.project_id
                && profile.application_id == request.application_id
                && profile.station_id == request.station_id
                && profile.driver_id == request.driver_id
        }) {
            profile.driver_revision = committed_driver_revision;
            profile.revision = profile.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Modbus profile revision overflow".into(),
                )
            })?;
        }
        for profile in snapshot.snmp_profiles.iter_mut().filter(|profile| {
            profile.project_id == request.project_id
                && profile.application_id == request.application_id
                && profile.station_id == request.station_id
                && profile.driver_id == request.driver_id
        }) {
            profile.driver_revision = committed_driver_revision;
            profile.revision = profile.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "SNMP profile revision overflow".into(),
                )
            })?;
        }
        self.commit(
            transaction_id,
            Some(&generation),
            &snapshot,
            actor,
            registry,
        )
    }

    /// Accept read-only physical inputs into the canonical Station model.
    ///
    /// This is the persistence primitive behind an authorized Engineering
    /// command. The HTTP/command boundary must authenticate the actor and
    /// enforce station.configure scope before calling it. The method itself
    /// rechecks the persisted generation, revisions, network/driver/device
    /// ownership and protocol identity, then publishes one immutable CAS
    /// generation. Runtime telemetry is never accepted or persisted here.
    pub fn accept_physical_input_points(
        &self,
        transaction_id: &str,
        batch: &PhysicalPointAcceptanceBatch,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty()
            || transaction_id.trim().is_empty()
            || batch.points.is_empty()
            || batch.points.len() > 10_000
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid physical point acceptance batch".into(),
            ));
        }
        let (generation, mut snapshot, _) = self.load_current(registry)?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "no committed engineering generation".into(),
            )
        })?;
        if generation != batch.expected_generation {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "engineering generation conflict".into(),
            ));
        }
        if snapshot.project.id != batch.project_id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "project scope mismatch".into(),
            ));
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == batch.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("application not found".into())
            })?;
        if application.revision != batch.expected_application_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "application revision conflict".into(),
            ));
        }
        let document = snapshot
            .stations
            .iter_mut()
            .find(|item| item.application_id == batch.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("station document not found".into())
            })?;
        if document.project_id != batch.project_id
            || document.revision != batch.expected_document_revision
            || document.application_revision != batch.expected_application_revision
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "station document scope or revision conflict".into(),
            ));
        }
        let original_document = document.clone();
        let station = document
            .stations
            .iter_mut()
            .find(|item| item.id == batch.station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("station not found".into())
            })?;
        if station.revision != batch.expected_station_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "station revision conflict".into(),
            ));
        }
        let network = station
            .networks
            .iter()
            .find(|item| item.id == batch.network_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("network not found".into())
            })?;
        let driver = network
            .drivers
            .iter()
            .find(|item| item.id == batch.driver_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "driver does not belong to network".into(),
                )
            })?;
        let device = driver
            .devices
            .iter()
            .find(|item| item.id == batch.device_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "device does not belong to driver".into(),
                )
            })?;
        if device.protocol_address != batch.device_protocol_address {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "device protocol address mismatch".into(),
            ));
        }
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("driver manifest not found".into())
            })?;
        if manifest.protocol.0 != batch.protocol {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "protocol does not match installed driver manifest".into(),
            ));
        }

        let mut candidate_ids = BTreeSet::new();
        let mut candidate_bindings = BTreeSet::new();
        for candidate in &batch.points {
            if candidate.id.trim().is_empty()
                || candidate.name.trim().is_empty()
                || candidate.source_binding.trim().is_empty()
                || !candidate_ids.insert(candidate.id.clone())
                || !candidate_bindings.insert(candidate.source_binding.clone())
                || station.points.iter().any(|point| {
                    point.id == candidate.id
                        || candidate
                            .bacnet_proxy
                            .as_ref()
                            .is_some_and(|candidate_proxy| {
                                point.bacnet_proxy.as_ref().is_some_and(|existing_proxy| {
                                    same_bacnet_point_identity(existing_proxy, candidate_proxy)
                                })
                            })
                })
                || !physical_candidate_binding_matches_protocol(&batch.protocol, candidate)
            {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "invalid or duplicate physical point identity/binding".into(),
                ));
            }
        }
        for candidate in &batch.points {
            let point = Point {
                id: candidate.id.clone(),
                name: candidate.name.clone(),
                revision: 1,
                value_type: candidate.value_type.clone(),
                direction: PointDirection::Input,
                access: PointAccess::ReadOnly,
                owner: PointOwner::Physical {
                    network_id: batch.network_id.clone(),
                    driver_id: batch.driver_id.clone(),
                    device_id: batch.device_id.clone(),
                    source_binding: candidate.source_binding.clone(),
                },
                quality_semantics: candidate.quality_semantics,
                bacnet_proxy: candidate.bacnet_proxy.clone(),
            };
            if batch.protocol.eq_ignore_ascii_case("bacnet") {
                let binding =
                    BacnetPointBinding::decode(&candidate.source_binding).map_err(|error| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                            "invalid BACnet point binding: {error:?}"
                        ))
                    })?;
                binding
                    .validate_for_point(
                        &point,
                        &batch.network_id,
                        &batch.driver_id,
                        &batch.device_id,
                    )
                    .map_err(|error| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                            "BACnet point binding does not match Station Point: {error:?}"
                        ))
                    })?;
            } else if batch.protocol.eq_ignore_ascii_case("modbus") {
                let mapping = ModbusPointMapping::decode_source_binding(&candidate.source_binding)
                    .map_err(|error| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                            "invalid Modbus point mapping: {error:?}"
                        ))
                    })?;
                if mapping.point_id != point.id {
                    return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                        "Modbus mapping point id does not match candidate Point".into(),
                    ));
                }
                ModbusMappingContract {
                    schema_version: MODBUS_MAPPING_SCHEMA_VERSION,
                    mappings: vec![mapping],
                }
                .validate_against_station(std::slice::from_ref(&point), &batch.driver_id)
                .map_err(|error| {
                    EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                        "Modbus mapping does not match Station Point: {error:?}"
                    ))
                })?;
            }
            station.points.push(point);
        }
        let expected_station_revision = station.revision;
        station.revision = station.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("station revision overflow".into())
        })?;
        let expected_document_revision = document.revision;
        document.revision = document.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "station document revision overflow".into(),
            )
        })?;
        let committed_station_revision = station.revision;
        let committed_document_revision = document.revision;
        for binding in snapshot.bindings.iter_mut().filter(|binding| {
            binding.project_id == batch.project_id
                && binding.application_id == batch.application_id
                && binding.station_id == batch.station_id
        }) {
            binding.revision = binding.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "station binding document revision overflow".into(),
                )
            })?;
            binding.station_document_revision = committed_document_revision;
            binding.station_revision = committed_station_revision;
        }
        validate_station_write(
            &original_document,
            document,
            &batch.station_id,
            &StationWritePrecondition {
                project_id: batch.project_id.clone(),
                application_id: batch.application_id.clone(),
                station_id: batch.station_id.clone(),
                expected_application_revision: batch.expected_application_revision,
                expected_document_revision,
                expected_station_revision,
            },
        )
        .map_err(|error| EngineeringSnapshotStoreError::Station(format!("{error:?}")))?;
        self.commit(
            transaction_id,
            Some(&generation),
            &snapshot,
            actor,
            registry,
        )
    }

    pub fn accept_bacnet_schedule(
        &self,
        transaction_id: &str,
        request: &BacnetScheduleAcceptance,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty() || transaction_id.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid BACnet Schedule import actor or transaction".into(),
            ));
        }
        let (generation, mut snapshot, _) = self.load_current(registry)?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "no committed engineering generation".into(),
            )
        })?;
        if generation != request.expected_generation || snapshot.project.id != request.project_id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule import generation or project scope conflict".into(),
            ));
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == request.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule import application not found".into(),
                )
            })?;
        if application.revision != request.expected_application_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule import application revision conflict".into(),
            ));
        }
        let document = snapshot
            .stations
            .iter_mut()
            .find(|item| item.application_id == request.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule import Station document not found".into(),
                )
            })?;
        if document.project_id != request.project_id
            || document.revision != request.expected_document_revision
            || document.application_revision != request.expected_application_revision
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule import Station document scope or revision conflict".into(),
            ));
        }
        let original_document = document.clone();
        let station = document
            .stations
            .iter_mut()
            .find(|item| item.id == request.station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule import Station not found".into(),
                )
            })?;
        if station.revision != request.expected_station_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule import Station revision conflict".into(),
            ));
        }
        let driver = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .find(|driver| driver.id == request.driver_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule import driver does not belong to Station".into(),
                )
            })?;
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule import driver manifest not found".into(),
                )
            })?;
        if manifest.protocol.0 != "bacnet" {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule import requires a BACnet driver".into(),
            ));
        }
        let schedule = &request.schedule;
        if schedule.driver_id != request.driver_id || schedule.device_id != request.device_id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule source driver/device does not match import target".into(),
            ));
        }
        let device = driver
            .devices
            .iter()
            .find(|device| device.id == request.device_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule source Device does not belong to selected driver".into(),
                )
            })?;
        if bacnet_device_instance_from_protocol_address(&device.protocol_address)
            != Some(schedule.device_instance)
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule Device Instance does not match configured Device identity".into(),
            ));
        }
        if station.bacnet_schedules.iter().any(|existing| {
            existing.id == schedule.id
                || (existing.device_instance == schedule.device_instance
                    && existing.object_instance == schedule.object_instance)
        }) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule already exists in Station; explicit replace is not supported".into(),
            ));
        }
        station.bacnet_schedules.push(schedule.clone());
        let expected_station_revision = station.revision;
        station.revision = station.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("Station revision overflow".into())
        })?;
        let expected_document_revision = document.revision;
        document.revision = document.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station document revision overflow".into(),
            )
        })?;
        let committed_station_revision = station.revision;
        let committed_document_revision = document.revision;
        for binding in snapshot.bindings.iter_mut().filter(|binding| {
            binding.project_id == request.project_id
                && binding.application_id == request.application_id
                && binding.station_id == request.station_id
        }) {
            binding.revision = binding.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station binding document revision overflow".into(),
                )
            })?;
            binding.station_document_revision = committed_document_revision;
            binding.station_revision = committed_station_revision;
        }
        validate_station_write(
            &original_document,
            document,
            &request.station_id,
            &StationWritePrecondition {
                project_id: request.project_id.clone(),
                application_id: request.application_id.clone(),
                station_id: request.station_id.clone(),
                expected_application_revision: request.expected_application_revision,
                expected_document_revision,
                expected_station_revision,
            },
        )
        .map_err(|error| EngineeringSnapshotStoreError::Station(format!("{error:?}")))?;
        self.commit(
            transaction_id,
            Some(&generation),
            &snapshot,
            actor,
            registry,
        )
    }

    /// Promote one Discovery Inbox observation into a configured Device.
    /// The caller must enforce authentication, station.configure and audit.
    /// This operation revalidates every scope/revision, checks that the
    /// observation belongs to the selected driver, rejects duplicate device
    /// addresses, and atomically removes the inbox candidate while adding a
    /// Device with unknown (unverified) identity.
    pub fn accept_discovered_device(
        &self,
        transaction_id: &str,
        request: &DiscoveredDeviceAcceptance,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty()
            || transaction_id.trim().is_empty()
            || request.device_id.trim().is_empty()
            || request.device_name.trim().is_empty()
            || request.observation_id.trim().is_empty()
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid discovered device acceptance".into(),
            ));
        }
        let (generation, mut snapshot, _) = self.load_current(registry)?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "no committed engineering generation".into(),
            )
        })?;
        if generation != request.expected_generation || snapshot.project.id != request.project_id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "discovery acceptance generation or project scope conflict".into(),
            ));
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == request.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("application not found".into())
            })?;
        if application.revision != request.expected_application_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "application revision conflict".into(),
            ));
        }
        let document = snapshot
            .stations
            .iter_mut()
            .find(|item| item.application_id == request.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("station document not found".into())
            })?;
        if document.project_id != request.project_id
            || document.revision != request.expected_document_revision
            || document.application_revision != request.expected_application_revision
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "station document scope or revision conflict".into(),
            ));
        }
        let original_document = document.clone();
        let observation_index = document
            .discovery_inbox
            .iter()
            .position(|item| {
                item.id == request.observation_id && item.source_driver_id == request.driver_id
            })
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "discovery observation not found for selected driver".into(),
                )
            })?;
        let observation = document.discovery_inbox[observation_index].clone();
        let station = document
            .stations
            .iter_mut()
            .find(|item| item.id == request.station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("station not found".into())
            })?;
        if station.revision != request.expected_station_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "station revision conflict".into(),
            ));
        }
        let network = station
            .networks
            .iter_mut()
            .find(|item| item.id == request.network_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("network not found".into())
            })?;
        let driver = network
            .drivers
            .iter_mut()
            .find(|item| item.id == request.driver_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "selected driver does not belong to selected network".into(),
                )
            })?;
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("driver manifest not found".into())
            })?;
        if manifest.protocol != observation.protocol {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "observation protocol does not match selected driver manifest".into(),
            ));
        }
        if driver.devices.iter().any(|item| {
            item.id == request.device_id || item.protocol_address == observation.protocol_address
        }) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "device identity or protocol address already configured".into(),
            ));
        }
        driver.devices.push(Device {
            id: request.device_id.clone(),
            name: request.device_name.clone(),
            revision: 1,
            protocol_address: observation.protocol_address.clone(),
            port_id: observation.port_id.clone(),
            origin: observation.origin,
            verified_identity: None,
        });
        driver.revision = driver.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("driver revision overflow".into())
        })?;
        network.revision = network.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("network revision overflow".into())
        })?;
        document.discovery_inbox.remove(observation_index);
        station.revision = station.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("station revision overflow".into())
        })?;
        let expected_station_revision = request.expected_station_revision;
        let expected_document_revision = document.revision;
        document.revision = document.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "station document revision overflow".into(),
            )
        })?;
        let committed_station_revision = station.revision;
        let committed_document_revision = document.revision;
        for binding in snapshot.bindings.iter_mut().filter(|binding| {
            binding.project_id == request.project_id
                && binding.application_id == request.application_id
                && binding.station_id == request.station_id
        }) {
            binding.revision = binding.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "station binding revision overflow".into(),
                )
            })?;
            binding.station_document_revision = committed_document_revision;
            binding.station_revision = committed_station_revision;
        }
        validate_station_write(
            &original_document,
            document,
            &request.station_id,
            &StationWritePrecondition {
                project_id: request.project_id.clone(),
                application_id: request.application_id.clone(),
                station_id: request.station_id.clone(),
                expected_application_revision: request.expected_application_revision,
                expected_document_revision,
                expected_station_revision,
            },
        )
        .map_err(|error| EngineeringSnapshotStoreError::Station(format!("{error:?}")))?;
        self.commit(
            transaction_id,
            Some(&generation),
            &snapshot,
            actor,
            registry,
        )
    }

    /// Accept read-only physical inputs into the canonical Station model.
    ///
    /// This is the persistence primitive behind an authorized Engineering
    /// command. The HTTP/command boundary must authenticate the actor and
    /// enforce station.configure scope before calling it. The method itself
    /// rechecks the persisted generation, revisions, network/driver/device
    /// ownership and protocol identity, then publishes one immutable CAS
    /// generation. Runtime telemetry is never accepted or persisted here.
    pub fn accept_physical_input_points(
        &self,
        transaction_id: &str,
        batch: &PhysicalPointAcceptanceBatch,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty()
            || transaction_id.trim().is_empty()
            || batch.points.is_empty()
            || batch.points.len() > 10_000
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid physical point acceptance batch".into(),
            ));
        }
        let (generation, mut snapshot, _) = self.load_current(registry)?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "no committed engineering generation".into(),
            )
        })?;
        if generation != batch.expected_generation {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "engineering generation conflict".into(),
            ));
        }
        if snapshot.project.id != batch.project_id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "project scope mismatch".into(),
            ));
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == batch.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("application not found".into())
            })?;
        if application.revision != batch.expected_application_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "application revision conflict".into(),
            ));
        }
        let document = snapshot
            .stations
            .iter_mut()
            .find(|item| item.application_id == batch.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("station document not found".into())
            })?;
        if document.project_id != batch.project_id
            || document.revision != batch.expected_document_revision
            || document.application_revision != batch.expected_application_revision
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "station document scope or revision conflict".into(),
            ));
        }
        let original_document = document.clone();
        let station = document
            .stations
            .iter_mut()
            .find(|item| item.id == batch.station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("station not found".into())
            })?;
        if station.revision != batch.expected_station_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "station revision conflict".into(),
            ));
        }
        let network = station
            .networks
            .iter()
            .find(|item| item.id == batch.network_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("network not found".into())
            })?;
        let driver = network
            .drivers
            .iter()
            .find(|item| item.id == batch.driver_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "driver does not belong to network".into(),
                )
            })?;
        let device = driver
            .devices
            .iter()
            .find(|item| item.id == batch.device_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "device does not belong to driver".into(),
                )
            })?;
        if device.protocol_address != batch.device_protocol_address {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "device protocol address mismatch".into(),
            ));
        }
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot("driver manifest not found".into())
            })?;
        if manifest.protocol.0 != batch.protocol {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "protocol does not match installed driver manifest".into(),
            ));
        }

        let mut candidate_ids = BTreeSet::new();
        let mut candidate_bindings = BTreeSet::new();
        for candidate in &batch.points {
            if candidate.id.trim().is_empty()
                || candidate.name.trim().is_empty()
                || candidate.source_binding.trim().is_empty()
                || !candidate_ids.insert(candidate.id.clone())
                || !candidate_bindings.insert(candidate.source_binding.clone())
                || station.points.iter().any(|point| {
                    point.id == candidate.id
                        || candidate
                            .bacnet_proxy
                            .as_ref()
                            .is_some_and(|candidate_proxy| {
                                point.bacnet_proxy.as_ref().is_some_and(|existing_proxy| {
                                    same_bacnet_point_identity(existing_proxy, candidate_proxy)
                                })
                            })
                })
                || !physical_candidate_binding_matches_protocol(&batch.protocol, candidate)
            {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "invalid or duplicate physical point identity/binding".into(),
                ));
            }
        }
        for candidate in &batch.points {
            station.points.push(Point {
                id: candidate.id.clone(),
                name: candidate.name.clone(),
                revision: 1,
                value_type: candidate.value_type.clone(),
                direction: PointDirection::Input,
                access: PointAccess::ReadOnly,
                owner: PointOwner::Physical {
                    network_id: batch.network_id.clone(),
                    driver_id: batch.driver_id.clone(),
                    device_id: batch.device_id.clone(),
                    source_binding: candidate.source_binding.clone(),
                },
                quality_semantics: candidate.quality_semantics,
                bacnet_proxy: candidate.bacnet_proxy.clone(),
            });
        }
        let expected_station_revision = station.revision;
        station.revision = station.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("station revision overflow".into())
        })?;
        let expected_document_revision = document.revision;
        document.revision = document.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "station document revision overflow".into(),
            )
        })?;
        let committed_station_revision = station.revision;
        let committed_document_revision = document.revision;
        for binding in snapshot.bindings.iter_mut().filter(|binding| {
            binding.project_id == batch.project_id
                && binding.application_id == batch.application_id
                && binding.station_id == batch.station_id
        }) {
            binding.revision = binding.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "station binding document revision overflow".into(),
                )
            })?;
            binding.station_document_revision = committed_document_revision;
            binding.station_revision = committed_station_revision;
        }
        validate_station_write(
            &original_document,
            document,
            &batch.station_id,
            &StationWritePrecondition {
                project_id: batch.project_id.clone(),
                application_id: batch.application_id.clone(),
                station_id: batch.station_id.clone(),
                expected_application_revision: batch.expected_application_revision,
                expected_document_revision,
                expected_station_revision,
            },
        )
        .map_err(|error| EngineeringSnapshotStoreError::Station(format!("{error:?}")))?;
        self.commit(
            transaction_id,
            Some(&generation),
            &snapshot,
            actor,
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

    if snapshot.modbus_profiles.len() > MAX_MODBUS_PROFILES {
        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
            "too many Modbus driver profiles".into(),
        ));
    }
    let mut modbus_profile_keys = BTreeSet::new();
    for profile in &snapshot.modbus_profiles {
        if profile.project_id != snapshot.project.id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Modbus profile belongs to a different Project".into(),
            ));
        }
        let station_document = station_by_key
            .get(&station_resource_id(
                &profile.project_id,
                &profile.application_id,
            ))
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Modbus profile has no matching Station document".into(),
                )
            })?;
        profile
            .validate_against(station_document, &profile.station_id)
            .map_err(|error| {
                EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                    "invalid Modbus profile {}: {error:?}",
                    profile.driver_id
                ))
            })?;
        let key = modbus_profile_resource_id(
            &profile.project_id,
            &profile.application_id,
            &profile.station_id,
            &profile.driver_id,
        );
        if !modbus_profile_keys.insert(key.clone()) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "duplicate Modbus profile for Driver".into(),
            ));
        }
        let bytes = serde_json::to_vec(profile)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        resources.push(ResourceSnapshot {
            resource_id: key,
            revision: profile.revision,
            bytes,
        });
    }

    if snapshot.station_services.len() > MAX_STATION_SERVICES {
        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
            "too many Station History/Schedule service documents".into(),
        ));
    }
    let mut station_service_keys = BTreeSet::new();
    for services in &snapshot.station_services {
        let station_key = station_resource_id(&services.project_id, &services.application_id);
        let station_document = station_by_key.get(&station_key).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station services have no matching Station document".into(),
            )
        })?;
        validate_station_services(station_document, services).map_err(|error| {
            EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                "invalid Station History/Schedule configuration: {error:?}"
            ))
        })?;
        let key = station_services_resource_id(
            &services.project_id,
            &services.application_id,
            &services.station_id,
        );
        if !station_service_keys.insert(key.clone()) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "duplicate Station services resource".into(),
            ));
        }
        let bytes = serde_json::to_vec(services)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        resources.push(ResourceSnapshot {
            resource_id: key,
            revision: services.revision,
            bytes,
        });
    }

    if snapshot.snmp_profiles.len() > MAX_SNMP_PROFILES {
        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
            "too many SNMP driver profiles".into(),
        ));
    }
    let mut snmp_profile_keys = BTreeSet::new();
    for profile in &snapshot.snmp_profiles {
        if profile.project_id != snapshot.project.id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "SNMP profile belongs to a different Project".into(),
            ));
        }
        let station_document = station_by_key
            .get(&station_resource_id(
                &profile.project_id,
                &profile.application_id,
            ))
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "SNMP profile has no matching Station document".into(),
                )
            })?;
        profile
            .validate_against(station_document, &profile.station_id)
            .map_err(|error| {
                EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                    "invalid SNMP profile {}: {error:?}",
                    profile.driver_id
                ))
            })?;
        let key = snmp_profile_resource_id(
            &profile.project_id,
            &profile.application_id,
            &profile.station_id,
            &profile.driver_id,
        );
        if !snmp_profile_keys.insert(key.clone()) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "duplicate SNMP profile for Driver".into(),
            ));
        }
        let bytes = serde_json::to_vec(profile)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        resources.push(ResourceSnapshot {
            resource_id: key,
            revision: profile.revision,
            bytes,
        });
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

    let mut stations = Vec::new();
    let mut bindings = Vec::new();
    let mut modbus_profiles = Vec::new();
    let mut snmp_profiles = Vec::new();
    let mut station_services = Vec::new();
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
        } else if key.starts_with("modbus-profile.") {
            let profile: ModbusDriverProfileDocument = serde_json::from_slice(&resource.bytes)
                .map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })?;
            if profile.revision != resource.revision
                || key
                    != &modbus_profile_resource_id(
                        &profile.project_id,
                        &profile.application_id,
                        &profile.station_id,
                        &profile.driver_id,
                    )
            {
                return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                    "Modbus profile resource identity/revision mismatch".into(),
                ));
            }
            modbus_profiles.push(profile);
        } else if key.starts_with("station-services.") {
            let services: StationServicesDocument = serde_json::from_slice(&resource.bytes)
                .map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })?;
            if services.revision != resource.revision
                || key
                    != &station_services_resource_id(
                        &services.project_id,
                        &services.application_id,
                        &services.station_id,
                    )
            {
                return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                    "Station services resource identity/revision mismatch".into(),
                ));
            }
            station_services.push(services);
        } else if key.starts_with("snmp-profile.") {
            let profile: SnmpDriverProfileDocument = serde_json::from_slice(&resource.bytes)
                .map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })?;
            if profile.revision != resource.revision
                || key
                    != &snmp_profile_resource_id(
                        &profile.project_id,
                        &profile.application_id,
                        &profile.station_id,
                        &profile.driver_id,
                    )
            {
                return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                    "SNMP profile resource identity/revision mismatch".into(),
                ));
            }
            snmp_profiles.push(profile);
        }
    }
    let snapshot = EngineeringConfigurationSnapshot {
        project,
        stations,
        bindings,
        modbus_profiles,
        snmp_profiles,
        station_services,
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
fn station_services_resource_id(
    project_id: &str,
    application_id: &str,
    station_id: &str,
) -> String {
    format!(
        "station-services.{}.{}.{}",
        hex_id(project_id),
        hex_id(application_id),
        hex_id(station_id)
    )
}
fn modbus_profile_resource_id(
    project_id: &str,
    application_id: &str,
    station_id: &str,
    driver_id: &str,
) -> String {
    format!(
        "modbus-profile.{}.{}.{}.{}",
        hex_id(project_id),
        hex_id(application_id),
        hex_id(station_id),
        hex_id(driver_id)
    )
}
fn snmp_profile_resource_id(
    project_id: &str,
    application_id: &str,
    station_id: &str,
    driver_id: &str,
) -> String {
    format!(
        "snmp-profile.{}.{}.{}.{}",
        hex_id(project_id),
        hex_id(application_id),
        hex_id(station_id),
        hex_id(driver_id)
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
    use crate::modbus_mapping_contract::RegisterSpace;
    use crate::modbus_profile_contract::{
        ModbusDriverProfile, ModbusDriverProfileDocument, ModbusRegisterRange,
        MODBUS_PROFILE_SCHEMA_VERSION,
    };
    use crate::point_binding_store::FbdPointBinding;
    use crate::project_model::{Application, ApplicationKind, ExecutionTarget};
    use crate::station_model::{
        Device, DriverInstance, DriverManifest, Network, NetworkKind, Point, PointAccess,
        PointDirection, PointOwner, PointValueType, ProtocolId, QualitySemantics,
        ScalarType as StationScalar, Station, TransportBinding, TransportKind, UnitDimension,
        STATION_MODEL_SCHEMA_VERSION,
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
            bacnet_proxy: None,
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
                bacnet_schedules: vec![],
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
                modbus_profiles: vec![],
                snmp_profiles: vec![],
                station_services: vec![],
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

    fn add_modbus_device(snapshot: &mut EngineeringConfigurationSnapshot) {
        let document = &mut snapshot.stations[0];
        document.driver_catalog.push(DriverManifest {
            id: "modbus-tcp".into(),
            version: 1,
            protocol: ProtocolId("modbus".into()),
            supported_transports: vec![TransportKind::Ip],
        });
        let station = &mut document.stations[0];
        station.networks.push(Network {
            id: "network-1".into(),
            name: "Modbus LAN".into(),
            revision: 1,
            kind: NetworkKind::Ip,
            drivers: vec![DriverInstance {
                id: "driver-1".into(),
                name: "Modbus TCP".into(),
                revision: 1,
                manifest_id: "modbus-tcp".into(),
                manifest_version: 1,
                transport: TransportBinding::Ip {
                    host: "127.0.0.1".into(),
                    port: 5020,
                },
                devices: vec![Device {
                    id: "device-1".into(),
                    name: "Simulator".into(),
                    revision: 1,
                    protocol_address: "127.0.0.1:5020/unit/1".into(),
                    origin: crate::station_model::DeviceOrigin::Unknown,
                    verified_identity: None,
                }],
            }],
        });
    }

    fn add_snmp_device(snapshot: &mut EngineeringConfigurationSnapshot) {
        add_modbus_device(snapshot);
        snapshot.stations[0].driver_catalog[0].protocol = ProtocolId("snmp".into());
        snapshot.stations[0].driver_catalog[0].id = "snmp-agent".into();
        snapshot.stations[0].stations[0].networks[0].drivers[0].manifest_id = "snmp-agent".into();
        snapshot.stations[0].stations[0].networks[0].drivers[0].name = "SNMP".into();
    }

    fn add_knx_device(snapshot: &mut EngineeringConfigurationSnapshot) {
        add_modbus_device(snapshot);
        snapshot.stations[0].driver_catalog[0].protocol = ProtocolId("knx".into());
        snapshot.stations[0].driver_catalog[0].id = "knxnet-ip".into();
        let driver = &mut snapshot.stations[0].stations[0].networks[0].drivers[0];
        driver.manifest_id = "knxnet-ip".into();
        driver.name = "KNXnet/IP".into();
        driver.devices[0].protocol_address =
            "192.0.2.10:3671/individual-address/0x1101/mac/aabbccddeeff".into();
    }

    fn add_bacnet_device(snapshot: &mut EngineeringConfigurationSnapshot) {
        add_modbus_device(snapshot);
        snapshot.stations[0].driver_catalog[0].protocol = ProtocolId("bacnet".into());
        snapshot.stations[0].driver_catalog[0].id = "bacnet-ip".into();
        let driver = &mut snapshot.stations[0].stations[0].networks[0].drivers[0];
        driver.manifest_id = "bacnet-ip".into();
        driver.name = "BACnet/IP".into();
        driver.devices[0].protocol_address = "192.0.2.10:47808/device-instance/1234".into();
    }

    fn modbus_acceptance(generation: &str) -> PhysicalPointAcceptanceBatch {
        PhysicalPointAcceptanceBatch {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            network_id: "network-1".into(),
            driver_id: "driver-1".into(),
            device_id: "device-1".into(),
            device_protocol_address: "127.0.0.1:5020/unit/1".into(),
            protocol: "modbus".into(),
            expected_generation: generation.into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
            points: vec![PhysicalPointCandidate {
                id: "modbus.holding.40001".into(),
                name: "Supply Air Temperature".into(),
                value_type: PointValueType {
                    scalar: StationScalar::F64,
                    dimension: UnitDimension::Temperature,
                    unit_code: "degC".into(),
                },
                source_binding: ModbusPointMapping {
                    point_id: "modbus.holding.40001".into(),
                    physical: crate::modbus_mapping_contract::PhysicalAddress {
                        unit_id: 1,
                        space: crate::modbus_mapping_contract::RegisterSpace::HoldingRegister,
                        pdu_address: 0,
                    },
                    value_type: crate::modbus_mapping_contract::ModbusValueType::F64,
                    byte_word_order: crate::modbus_mapping_contract::ByteWordOrder::BigEndian,
                    bit_slice: None,
                    scale: 1.0,
                    offset: 0.0,
                    poll_rate: crate::modbus_mapping_contract::PollRate::Normal,
                }
                .encode_source_binding()
                .unwrap(),
                quality_semantics: QualitySemantics::ReportedBySource,
                bacnet_proxy: None,
            }],
        }
    }

    #[test]
    fn accepts_physical_input_points_as_one_revision_fenced_station_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_modbus_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();

        let committed = store
            .accept_physical_input_points(
                "generation-2",
                &modbus_acceptance("generation-1"),
                "engineer",
                &registry,
            )
            .unwrap();
        assert_eq!(committed.transaction_id, "generation-2");

        let (generation, loaded, actor) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-2");
        assert_eq!(actor, "engineer");
        let document = &loaded.stations[0];
        let station = &document.stations[0];
        assert_eq!(document.revision, 2);
        assert_eq!(station.revision, 2);
        assert_eq!(loaded.bindings[0].revision, 2);
        assert_eq!(loaded.bindings[0].station_document_revision, 2);
        assert_eq!(loaded.bindings[0].station_revision, 2);
        let point = station
            .points
            .iter()
            .find(|point| point.id == "modbus.holding.40001")
            .unwrap();
        assert_eq!(point.direction, PointDirection::Input);
        assert_eq!(point.access, PointAccess::ReadOnly);
        let PointOwner::Physical {
            network_id,
            driver_id,
            device_id,
            source_binding,
        } = &point.owner
        else {
            panic!("accepted Modbus point must retain a physical owner");
        };
        assert_eq!(network_id, "network-1");
        assert_eq!(driver_id, "driver-1");
        assert_eq!(device_id, "device-1");
        let mapping = ModbusPointMapping::decode_source_binding(source_binding).unwrap();
        assert_eq!(mapping.point_id, point.id);
        assert_eq!(mapping.physical.pdu_address, 0);

        let tree = crate::engineering_tree_service::EngineeringTreeReadService::new_transactional(
            store.clone(),
            registry.clone(),
        );
        let page = tree
            .children(
                "p",
                &crate::tree_api::TreeQuery {
                    parent_id:
                        "application/a/station/s/networks/network/network-1/driver/driver-1/device/device-1/points"
                            .into(),
                    offset: 0,
                    limit: crate::tree_api::DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert!(page.nodes.iter().any(|node| {
            node.kind == crate::tree_api::TreeNodeKind::Point
                && node.node_id == "point/a/s/modbus.holding.40001"
                && node.display_name == "Supply Air Temperature"
        }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn physical_point_acceptance_rejects_wrong_device_address_and_stale_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_modbus_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();

        let mut wrong_address = modbus_acceptance("generation-1");
        wrong_address.device_protocol_address = "127.0.0.2:5020/unit/1".into();
        assert!(store
            .accept_physical_input_points("generation-2", &wrong_address, "engineer", &registry)
            .is_err());
        let stale_generation = modbus_acceptance("not-current");
        assert!(store
            .accept_physical_input_points("generation-2", &stale_generation, "engineer", &registry)
            .is_err());
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-1"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn records_discovery_candidates_in_station_inbox_without_creating_devices() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_modbus_device(&mut snapshot);
        let original_device_count = snapshot.stations[0].stations[0].networks[0].drivers[0]
            .devices
            .len();
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();
        let batch = DiscoveryInboxBatch {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            protocol: "modbus".into(),
            expected_generation: "generation-1".into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
            observations: vec![DiscoveryObservation {
                id: "scan-device-1".into(),
                source_driver_id: "driver-1".into(),
                protocol: ProtocolId("modbus".into()),
                protocol_address: "127.0.0.1:5020/unit/1".into(),
                origin: crate::station_model::DeviceOrigin::Unknown,
                observed_at_unix_ms: 1_800_000_000_000,
                confidence_basis_points: 10_000,
                identity_evidence: vec![],
            }],
        };
        store
            .record_discovery_observations("generation-2", &batch, "engineer", &registry)
            .unwrap();

        let repeated_observation = DiscoveryObservation {
            id: "scan-device-2".into(),
            source_driver_id: "driver-1".into(),
            protocol: ProtocolId("modbus".into()),
            protocol_address: "127.0.0.1:5020/unit/1".into(),
            origin: crate::station_model::DeviceOrigin::Unknown,
            observed_at_unix_ms: 1_800_000_001_000,
            confidence_basis_points: 9_500,
            identity_evidence: vec![],
        };
        let repeated_batch = DiscoveryInboxBatch {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            protocol: "modbus".into(),
            expected_generation: "generation-2".into(),
            expected_application_revision: 1,
            expected_document_revision: 2,
            expected_station_revision: 2,
            observations: vec![repeated_observation.clone()],
        };
        store
            .record_discovery_observations("generation-3", &repeated_batch, "engineer", &registry)
            .unwrap();

        let (generation, loaded, _) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-3");
        assert_eq!(loaded.stations[0].discovery_inbox.len(), 1);
        assert_eq!(loaded.stations[0].discovery_inbox[0].id, "scan-device-1");
        assert_eq!(
            loaded.stations[0].discovery_inbox[0].observed_at_unix_ms,
            repeated_observation.observed_at_unix_ms
        );
        assert_eq!(
            loaded.stations[0].stations[0].networks[0].drivers[0]
                .devices
                .len(),
            original_device_count
        );

        let tree = crate::engineering_tree_service::EngineeringTreeReadService::new_transactional(
            store.clone(),
            registry.clone(),
        );
        let inbox = tree
            .children(
                "p",
                &crate::tree_api::TreeQuery {
                    parent_id: "application/a/station/s/discovery-inbox".into(),
                    offset: 0,
                    limit: crate::tree_api::DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert!(inbox.nodes.iter().any(|node| {
            node.kind == crate::tree_api::TreeNodeKind::DiscoveryObservation
                && node.display_name == "modbus · 127.0.0.1:5020/unit/1"
        }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn match_add_promotes_only_selected_discovery_candidate_and_keeps_identity_unverified() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_modbus_device(&mut snapshot);
        snapshot.modbus_profiles.push(ModbusDriverProfileDocument {
            schema_version: MODBUS_PROFILE_SCHEMA_VERSION,
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            driver_revision: 1,
            revision: 1,
            profile: ModbusDriverProfile::TcpDevice,
        });
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();

        let observation = DiscoveryObservation {
            id: "scan-device-1".into(),
            source_driver_id: "driver-1".into(),
            protocol: ProtocolId("modbus".into()),
            protocol_address: "127.0.0.1:5020/unit/7".into(),
            origin: crate::station_model::DeviceOrigin::Simulator,
            observed_at_unix_ms: 1_800_000_000_000,
            confidence_basis_points: 9_500,
            identity_evidence: vec![],
        };
        let inbox = DiscoveryInboxBatch {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            protocol: "modbus".into(),
            expected_generation: "generation-1".into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
            observations: vec![observation],
        };
        store
            .record_discovery_observations("generation-2", &inbox, "engineer", &registry)
            .unwrap();

        let acceptance = DiscoveredDeviceAcceptance {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            network_id: "network-1".into(),
            driver_id: "driver-1".into(),
            observation_id: "scan-device-1".into(),
            device_id: "modbus-device-7".into(),
            device_name: "Modbus Simulator Unit 7".into(),
            expected_generation: "generation-2".into(),
            expected_application_revision: 1,
            expected_document_revision: 2,
            expected_station_revision: 2,
        };
        store
            .accept_discovered_device("generation-3", &acceptance, "engineer", &registry)
            .unwrap();

        let (generation, loaded, actor) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-3");
        assert_eq!(actor, "engineer");
        assert!(loaded.stations[0].discovery_inbox.is_empty());
        let document = &loaded.stations[0];
        let station = &document.stations[0];
        assert_eq!(document.revision, 3);
        assert_eq!(station.revision, 3);
        let device = &station.networks[0].drivers[0].devices[1];
        assert_eq!(device.id, "modbus-device-7");
        assert_eq!(device.protocol_address, "127.0.0.1:5020/unit/7");
        assert_eq!(device.origin, crate::station_model::DeviceOrigin::Simulator);
        assert_eq!(device.verified_identity, None);
        assert_eq!(station.networks[0].revision, 2);
        assert_eq!(station.networks[0].drivers[0].revision, 2);
        assert_eq!(loaded.modbus_profiles.len(), 1);
        assert_eq!(loaded.modbus_profiles[0].driver_revision, 2);
        assert_eq!(loaded.modbus_profiles[0].revision, 2);

        let tree = crate::engineering_tree_service::EngineeringTreeReadService::new_transactional(
            store.clone(),
            registry.clone(),
        );
        let page = tree
            .children(
                "p",
                &crate::tree_api::TreeQuery {
                    parent_id: "application/a/station/s/networks/network/network-1/driver/driver-1"
                        .into(),
                    offset: 0,
                    limit: crate::tree_api::DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert!(page
            .nodes
            .iter()
            .any(|node| node.kind == crate::tree_api::TreeNodeKind::Device
                && node.node_id.ends_with("/device/modbus-device-7")
                && node.display_name == "Modbus Simulator Unit 7"
                && node.device_origin == Some(crate::station_model::DeviceOrigin::Simulator)));
        let station_children = tree
            .children(
                "p",
                &crate::tree_api::TreeQuery {
                    parent_id: "application/a/station/s".into(),
                    offset: 0,
                    limit: crate::tree_api::DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert!(!station_children
            .nodes
            .iter()
            .any(|node| node.kind == crate::tree_api::TreeNodeKind::DiscoveryInboxFolder));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn match_add_rejects_wrong_driver_or_stale_revisions_without_mutation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_modbus_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();
        let inbox = DiscoveryInboxBatch {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            protocol: "modbus".into(),
            expected_generation: "generation-1".into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
            observations: vec![DiscoveryObservation {
                id: "scan-device-1".into(),
                source_driver_id: "driver-1".into(),
                protocol: ProtocolId("modbus".into()),
                protocol_address: "127.0.0.1:5020/unit/7".into(),
                origin: crate::station_model::DeviceOrigin::Unknown,
                observed_at_unix_ms: 1_800_000_000_000,
                confidence_basis_points: 9_500,
                identity_evidence: vec![],
            }],
        };
        store
            .record_discovery_observations("generation-2", &inbox, "engineer", &registry)
            .unwrap();
        let mut acceptance = DiscoveredDeviceAcceptance {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            network_id: "network-1".into(),
            driver_id: "wrong-driver".into(),
            observation_id: "scan-device-1".into(),
            device_id: "device-new".into(),
            device_name: "New Device".into(),
            expected_generation: "generation-2".into(),
            expected_application_revision: 1,
            expected_document_revision: 2,
            expected_station_revision: 2,
        };
        assert!(store
            .accept_discovered_device("generation-3", &acceptance, "engineer", &registry)
            .is_err());
        acceptance.driver_id = "driver-1".into();
        acceptance.expected_station_revision = 1;
        assert!(store
            .accept_discovered_device("generation-3", &acceptance, "engineer", &registry)
            .is_err());
        let (generation, loaded, _) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-2");
        assert!(loaded.stations[0]
            .discovery_inbox
            .iter()
            .any(|item| item.id == "scan-device-1"));
        assert_eq!(
            loaded.stations[0].stations[0].networks[0].drivers[0]
                .devices
                .len(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bacnet_acceptance_rejects_existing_device_by_object_id_like_niagara_learn() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_bacnet_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();
        let batch = DiscoveryInboxBatch {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            protocol: "bacnet".into(),
            expected_generation: "generation-1".into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
            observations: vec![DiscoveryObservation {
                id: "bacnet-observation-1".into(),
                source_driver_id: "driver-1".into(),
                protocol: ProtocolId("bacnet".into()),
                protocol_address: "192.0.2.99:47808/device-instance/1234".into(),
                origin: crate::station_model::DeviceOrigin::Unknown,
                observed_at_unix_ms: 1_800_000_000_000,
                confidence_basis_points: 9_000,
                identity_evidence: vec![crate::station_model::IdentityEvidence {
                    id: "bacnet.object_identifier".into(),
                    field: crate::station_model::IdentityField::ObjectIdentifier,
                    value: "device:1234".into(),
                    source: "bacnet.i_am".into(),
                }],
            }],
        };
        store
            .record_discovery_observations("generation-2", &batch, "engineer", &registry)
            .unwrap();
        let acceptance = DiscoveredDeviceAcceptance {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            network_id: "network-1".into(),
            driver_id: "driver-1".into(),
            observation_id: "bacnet-observation-1".into(),
            device_id: "bacnet-new".into(),
            device_name: "New BACnet Device".into(),
            expected_generation: "generation-2".into(),
            expected_application_revision: 1,
            expected_document_revision: 2,
            expected_station_revision: 2,
        };
        assert!(store
            .accept_discovered_device("generation-3", &acceptance, "engineer", &registry)
            .is_err());
        let (_, loaded, _) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(loaded.stations[0].discovery_inbox.len(), 1);
        assert_eq!(
            loaded.stations[0].stations[0].networks[0].drivers[0]
                .devices
                .len(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn knx_acceptance_rejects_existing_device_by_mac_like_niagara_learn() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_knx_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();
        let batch = DiscoveryInboxBatch {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            protocol: "knx".into(),
            expected_generation: "generation-1".into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
            observations: vec![DiscoveryObservation {
                id: "knx-observation-1".into(),
                source_driver_id: "driver-1".into(),
                protocol: ProtocolId("knx".into()),
                protocol_address: "192.0.2.99:3671/individual-address/0x1102/mac/aabbccddeeff"
                    .into(),
                origin: crate::station_model::DeviceOrigin::Unknown,
                observed_at_unix_ms: 1_800_000_000_000,
                confidence_basis_points: 9_000,
                identity_evidence: vec![crate::station_model::IdentityEvidence {
                    id: "knx.mac_address".into(),
                    field: crate::station_model::IdentityField::HardwareAddress,
                    value: "aabbccddeeff".into(),
                    source: "knxnetip.device_info_dib".into(),
                }],
            }],
        };
        store
            .record_discovery_observations("generation-2", &batch, "engineer", &registry)
            .unwrap();
        let acceptance = DiscoveredDeviceAcceptance {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            network_id: "network-1".into(),
            driver_id: "driver-1".into(),
            observation_id: "knx-observation-1".into(),
            device_id: "knx-new".into(),
            device_name: "New KNX Device".into(),
            expected_generation: "generation-2".into(),
            expected_application_revision: 1,
            expected_document_revision: 2,
            expected_station_revision: 2,
        };
        assert!(store
            .accept_discovered_device("generation-3", &acceptance, "engineer", &registry)
            .is_err());
        let (_, loaded, _) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(loaded.stations[0].discovery_inbox.len(), 1);
        assert_eq!(
            loaded.stations[0].stations[0].networks[0].drivers[0]
                .devices
                .len(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovery_inbox_rejects_wrong_driver_protocol_and_stale_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_modbus_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();
        let observation = DiscoveryObservation {
            id: "scan-device-1".into(),
            source_driver_id: "driver-1".into(),
            protocol: ProtocolId("modbus".into()),
            protocol_address: "127.0.0.1:5020/unit/1".into(),
            origin: crate::station_model::DeviceOrigin::Unknown,
            observed_at_unix_ms: 1_800_000_000_000,
            confidence_basis_points: 10_000,
            identity_evidence: vec![],
        };
        let make_batch = |driver_id: &str, protocol: &str, generation: &str| DiscoveryInboxBatch {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: driver_id.into(),
            protocol: protocol.into(),
            expected_generation: generation.into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
            observations: vec![observation.clone()],
        };
        assert!(store
            .record_discovery_observations(
                "generation-2",
                &make_batch("missing-driver", "modbus", "generation-1"),
                "engineer",
                &registry,
            )
            .is_err());
        assert!(store
            .record_discovery_observations(
                "generation-2",
                &make_batch("driver-1", "bacnet", "generation-1"),
                "engineer",
                &registry,
            )
            .is_err());
        assert!(store
            .record_discovery_observations(
                "generation-2",
                &make_batch("driver-1", "modbus", "stale-generation"),
                "engineer",
                &registry,
            )
            .is_err());
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-1"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commits_and_reopens_modbus_driver_profile_in_same_transaction_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_modbus_device(&mut snapshot);
        snapshot.modbus_profiles.push(ModbusDriverProfileDocument {
            schema_version: MODBUS_PROFILE_SCHEMA_VERSION,
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            driver_revision: 1,
            revision: 1,
            profile: ModbusDriverProfile::Server {
                register_ranges: vec![ModbusRegisterRange {
                    id: "holding-main".into(),
                    name: "Holding registers".into(),
                    unit_id: 1,
                    space: RegisterSpace::HoldingRegister,
                    start_address: 0,
                    count: 10,
                    point_ids: vec!["space.temp".into()],
                }],
            },
        });

        let store = TransactionalEngineeringStore::open(&root).unwrap();
        let committed = store
            .commit("generation-1", None, &snapshot, "test-engineer", &registry)
            .unwrap();
        assert_eq!(committed.transaction_id, "generation-1");

        let reopened = TransactionalEngineeringStore::open(&root).unwrap();
        let (generation, loaded, _) = reopened.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-1");
        assert_eq!(loaded.modbus_profiles.len(), 1);
        assert_eq!(loaded.modbus_profiles[0], snapshot.modbus_profiles[0]);
        assert!(committed
            .resources
            .keys()
            .any(|key| key.starts_with("modbus-profile.")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_modbus_profile_blocks_entire_transaction_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_modbus_device(&mut snapshot);
        snapshot.modbus_profiles.push(ModbusDriverProfileDocument {
            schema_version: MODBUS_PROFILE_SCHEMA_VERSION,
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            driver_revision: 99,
            revision: 1,
            profile: ModbusDriverProfile::Server {
                register_ranges: vec![ModbusRegisterRange {
                    id: "holding-main".into(),
                    name: "Holding registers".into(),
                    unit_id: 1,
                    space: RegisterSpace::HoldingRegister,
                    start_address: 0,
                    count: 10,
                    point_ids: vec!["space.temp".into()],
                }],
            },
        });
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        assert!(matches!(
            store.commit("generation-1", None, &snapshot, "test-engineer", &registry),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(_))
        ));
        assert!(store.load_current(&registry).unwrap().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commits_and_reopens_snmp_driver_profile_in_same_transaction_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_snmp_device(&mut snapshot);
        snapshot.snmp_profiles.push(SnmpDriverProfileDocument {
            schema_version: crate::snmp_profile_contract::SNMP_PROFILE_SCHEMA_VERSION,
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            driver_revision: 1,
            revision: 1,
            targets: vec![],
            point_bindings: vec![],
            tables: vec![],
            trap: crate::snmp_profile_contract::SnmpTrapProfile {
                enabled: false,
                listen_address: "0.0.0.0".into(),
                listen_port: 162,
                source_device_ids: vec![],
            },
            export: crate::snmp_profile_contract::SnmpExportProfile {
                enabled: false,
                export_table_ids: vec![],
            },
        });

        let store = TransactionalEngineeringStore::open(&root).unwrap();
        let committed = store
            .commit("generation-1", None, &snapshot, "test-engineer", &registry)
            .unwrap();
        assert_eq!(committed.transaction_id, "generation-1");

        let reopened = TransactionalEngineeringStore::open(&root).unwrap();
        let (generation, loaded, _) = reopened.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-1");
        assert_eq!(loaded.snmp_profiles, snapshot.snmp_profiles);
        assert!(committed
            .resources
            .keys()
            .any(|key| key.starts_with("snmp-profile.")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_snmp_profile_blocks_entire_transaction_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_snmp_device(&mut snapshot);
        snapshot.snmp_profiles.push(SnmpDriverProfileDocument {
            schema_version: crate::snmp_profile_contract::SNMP_PROFILE_SCHEMA_VERSION,
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "driver-1".into(),
            driver_revision: 99,
            revision: 1,
            targets: vec![],
            point_bindings: vec![],
            tables: vec![],
            trap: crate::snmp_profile_contract::SnmpTrapProfile {
                enabled: false,
                listen_address: "0.0.0.0".into(),
                listen_port: 162,
                source_device_ids: vec![],
            },
            export: crate::snmp_profile_contract::SnmpExportProfile {
                enabled: false,
                export_table_ids: vec![],
            },
        });
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        assert!(matches!(
            store.commit("generation-1", None, &snapshot, "test-engineer", &registry),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(_))
        ));
        assert!(store.load_current(&registry).unwrap().is_none());
        fs::remove_dir_all(root).unwrap();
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
    fn sample_station_services(revision: u64) -> StationServicesDocument {
        StationServicesDocument {
            schema_version: crate::station_service_model::STATION_SERVICES_SCHEMA_VERSION,
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            revision,
            histories: vec![crate::station_service_model::HistoryConfig {
                id: "history-space-temp".into(),
                name: "Space Temperature History".into(),
                revision: 1,
                source_point_id: "space.temp".into(),
                enabled: true,
                sampling: crate::station_service_model::HistorySampling::Periodic {
                    interval_ms: 60_000,
                },
                retention: crate::station_service_model::HistoryRetention::MaxAge {
                    seconds: 2_592_000,
                },
            }],
            schedules: vec![crate::station_service_model::ScheduleConfig {
                id: "schedule-occupied".into(),
                name: "Occupancy Schedule".into(),
                revision: 1,
                timezone: "Europe/Amsterdam".into(),
                enabled: true,
                target_point_ids: vec!["occupied".into()],
                weekly_periods: vec![crate::station_service_model::WeeklyPeriod {
                    days: vec![0, 1, 2, 3, 4],
                    start_minute: 480,
                    end_minute: 1080,
                    value: crate::station_service_model::ScheduleValue::Bool(true),
                }],
            }],
        }
    }

    fn add_schedule_target(snapshot: &mut EngineeringConfigurationSnapshot) {
        snapshot.stations[0].stations[0].points.push(Point {
            id: "occupied".into(),
            name: "Occupied".into(),
            revision: 1,
            value_type: PointValueType {
                scalar: StationScalar::Bool,
                dimension: UnitDimension::Dimensionless,
                unit_code: "none".into(),
            },
            direction: PointDirection::Bidirectional,
            access: PointAccess::ReadWrite,
            owner: PointOwner::Virtual,
            quality_semantics: QualitySemantics::NotProvidedBySource,
        });
    }

    #[test]
    fn station_history_schedule_commit_reopen_and_revision_cas_share_station_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_schedule_target(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        let initial = store
            .commit("generation-1", None, &snapshot, "test-engineer", &registry)
            .unwrap();
        assert_eq!(initial.transaction_id, "generation-1");

        let first = sample_station_services(1);
        let committed = store
            .save_station_services(
                StationServicesWrite {
                    transaction_id: "generation-2".into(),
                    expected_generation: "generation-1".into(),
                    project_id: "p".into(),
                    application_id: "a".into(),
                    expected_service_revision: None,
                    services: first.clone(),
                    actor: "test-engineer".into(),
                },
                &registry,
            )
            .unwrap();
        assert_eq!(committed.transaction_id, "generation-2");
        assert!(committed
            .resources
            .contains_key(&station_services_resource_id("p", "a", "s")));

        let reopened = TransactionalEngineeringStore::open(&root).unwrap();
        let (generation, loaded, _) = reopened.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-2");
        assert_eq!(loaded.station_services, vec![first]);

        let mut second = sample_station_services(2);
        second.histories[0].enabled = false;
        reopened
            .save_station_services(
                StationServicesWrite {
                    transaction_id: "generation-3".into(),
                    expected_generation: "generation-2".into(),
                    project_id: "p".into(),
                    application_id: "a".into(),
                    expected_service_revision: Some(1),
                    services: second.clone(),
                    actor: "test-engineer".into(),
                },
                &registry,
            )
            .unwrap();
        let (generation, loaded, _) = reopened.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-3");
        assert_eq!(loaded.station_services, vec![second]);

        assert!(matches!(
            reopened.save_station_services(
                StationServicesWrite {
                    transaction_id: "generation-4".into(),
                    expected_generation: "generation-2".into(),
                    project_id: "p".into(),
                    application_id: "a".into(),
                    expected_service_revision: Some(1),
                    services: sample_station_services(2),
                    actor: "test-engineer".into(),
                },
                &registry,
            ),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(_))
        ));
        assert_eq!(
            reopened.load_current(&registry).unwrap().unwrap().0,
            "generation-3"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_station_history_reference_blocks_entire_manifest_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_schedule_target(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "test-engineer", &registry)
            .unwrap();
        let mut invalid = sample_station_services(1);
        invalid.histories[0].source_point_id = "point-from-another-station".into();
        assert!(matches!(
            store.save_station_services(
                StationServicesWrite {
                    transaction_id: "generation-2".into(),
                    expected_generation: "generation-1".into(),
                    project_id: "p".into(),
                    application_id: "a".into(),
                    expected_service_revision: None,
                    services: invalid,
                    actor: "test-engineer".into(),
                },
                &registry,
            ),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(_))
        ));
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-1"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

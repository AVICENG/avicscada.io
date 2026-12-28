//! Authoritative typed Project + Station + FBD Binding snapshot store.
//!
//! This is the first integrated consumer of TransactionManifestStore. The
//! aggregate is validated before commit and published as one manifest pointer.
//! Legacy DurableProjectStore files remain readable during staged migration;
//! they are not silently mixed with this store's committed generation.
use crate::bacnet_event_processor::BacnetEventProcessor;
use crate::bacnet_schedule_manager::NiagaraScheduleManagerState;
use crate::bacnet_server_contract::{
    BacnetExportObjectType as ExportObjectType, BacnetObjectId, BacnetPriority, BacnetServerDevice,
    BacnetServerValue,
};
use crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleAuditEvent;
use crate::bacnet_server_resources::BacnetScheduleDataType as ScheduleDataType;
use crate::bacnet_server_schedule::ScheduleExceptionDate as ExceptionDate;
use crate::bacnet_server_write::BacnetWriteAuditEvent;
use crate::point_binding_store::{FbdPointBinding, StationBindingDocument};
use crate::point_dependency_index::{
    compile_station_application, PointDependencyIndex, PointDependencyIndexError,
    StationFbdCompileError,
};
use crate::project_model::{decode_project_document, encode_project_document, SystemProject};
use crate::station_history_manager::{
    StationHistoryDescriptor, StationHistoryManager, STATION_HISTORY_SCHEMA_VERSION,
};
use crate::station_model::{
    bacnet_device_instance_from_protocol_address, decode_station_document, encode_station_document,
    validate_station_write, BacnetCalendar, BacnetCalendarOrigin, BacnetProxyExt, BacnetSchedule,
    BacnetScheduleOrigin, BacnetScheduleValueKind, Device, DiscoveryObservation, Point,
    PointAccess, PointDirection, PointOwner, PointValueType, QualitySemantics,
    StationDomainDocument, StationWritePrecondition,
};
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
const MAX_DISCOVERY_INBOX_OBSERVATIONS: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineeringSnapshotMetadata {
    pub schema_version: u16,
    pub actor: String,
    /// Monotonic fencing generation for Station-facing runtime principals.
    /// Missing on pre-fencing snapshots; the next successful commit advances it to 1.
    #[serde(default)]
    pub station_generation: u64,
}

/// Station-scoped durable wrapper for Niagara's Schedule Manager state.
/// The manager itself contains multiple schedules/jobs; this envelope binds
/// the complete catalog to one Station generation and manifest resource.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StationScheduleManagerSnapshot {
    schema_version: u16,
    station_id: String,
    generation: u64,
    manager: NiagaraScheduleManagerState,
}

const STATION_SCHEDULE_MANAGER_SCHEMA_VERSION: u16 = 1;

/// Durable Station-owned Niagara Alarm/Event Processor state. The BACnet
/// address is intentionally absent: acknowledgement dispatch resolves it
/// from the live trusted device registry immediately before Worker submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StationBacnetEventProcessorSnapshot {
    schema_version: u16,
    station_id: String,
    generation: u64,
    processor: BacnetEventProcessor,
}

const STATION_BACNET_EVENT_PROCESSOR_SCHEMA_VERSION: u16 = 1;

impl StationBacnetEventProcessorSnapshot {
    fn validate(&self) -> Result<(), EngineeringSnapshotStoreError> {
        if self.schema_version != STATION_BACNET_EVENT_PROCESSOR_SCHEMA_VERSION
            || self.station_id.trim().is_empty()
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid Station BACnet Event Processor identity or schema".into(),
            ));
        }
        self.processor.validate().map_err(|error| {
            EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                "Station BACnet Event Processor validation failed: {error:?}"
            ))
        })
    }
}

impl StationScheduleManagerSnapshot {
    fn validate(&self) -> Result<(), EngineeringSnapshotStoreError> {
        if self.schema_version != STATION_SCHEDULE_MANAGER_SCHEMA_VERSION
            || self.station_id.trim().is_empty()
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid Station Schedule Manager identity, generation, or schema".into(),
            ));
        }
        self.manager.validate().map_err(|error| {
            EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                "Station Schedule Manager validation failed: {error:?}"
            ))
        })?;
        if self
            .manager
            .jobs
            .values()
            .any(|job| job.station_id != self.station_id || job.generation > self.generation)
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station Schedule Manager contains a job from another Station or a future generation".into(),
            ));
        }
        Ok(())
    }
}

/// Durable terminal audit record for one incoming BACnet Server WriteProperty.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerWriteAuditRecord {
    pub request_id: String,
    pub principal_id: String,
    pub station_id: String,
    pub station_generation: u64,
    pub lease_epoch: u64,
    pub peer_id: String,
    pub point_id: String,
    pub object: BacnetObjectId,
    pub property_id: u32,
    pub priority: u8,
    pub requested_value: BacnetServerValue,
    pub previous_value: BacnetServerValue,
    pub resulting_value: BacnetServerValue,
    pub resulting_revision: u64,
    pub outcome: String,
}

#[derive(Clone, Debug)]
pub struct EngineeringConfigurationSnapshot {
    pub project: SystemProject,
    pub stations: Vec<StationDomainDocument>,
    pub bindings: Vec<StationBindingDocument>,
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
    /// Canonical Station configuration captured from the same committed snapshot.
    /// It is copied into the signed artifact; command admission must never infer
    /// point access or BACnet ProxyExt bindings from Worker discovery data.
    pub station: crate::station_model::Station,
    pub driver_catalog: Vec<crate::station_model::DriverManifest>,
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
    StationGenerationConflict { expected: u64, actual: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalPointCandidate {
    pub id: String,
    pub name: String,
    pub value_type: PointValueType,
    /// Protocol-native object/register/property reference, never a live value.
    pub source_binding: String,
    pub quality_semantics: QualitySemantics,
    /// Read/write authority is set only by a protocol-specific, live capability check.
    pub access: PointAccess,
    /// True only when the exact BACnet Present_Value Priority_Array probe succeeded.
    /// Required independently of the requested PointAccess at the canonical store boundary.
    pub bacnet_priority_array_verified: bool,
    /// Present only for BACnet candidates; copied into the canonical Point ProxyExt.
    pub bacnet_proxy: Option<BacnetProxyExt>,
}

/// Keep BACnet's protocol address and its typed ProxyExt inseparable.
/// Non-BACnet physical point acceptance cannot smuggle in a BACnet binding.
/// Niagara PointLearn.isExisting() identity is Object ID + Property ID + Array Index.
/// Write priority is a command policy, not part of the physical point identity.
fn same_bacnet_point_identity(left: &BacnetProxyExt, right: &BacnetProxyExt) -> bool {
    left.device_instance == right.device_instance
        && left.object_type == right.object_type
        && left.object_instance == right.object_instance
        && left.property_id == right.property_id
        && left.array_index == right.array_index
}

/// The canonical Station store repeats the BACnet WritablePoint gate.
/// API discovery is not a trust boundary: only commandable scalar Present_Value
/// bindings with a value type understood by the BACnet command worker may be
/// persisted as ReadWrite. ReadOnly candidates remain importable.
fn physical_candidate_access_matches_protocol(
    protocol: &str,
    candidate: &PhysicalPointCandidate,
) -> bool {
    match (protocol, candidate.bacnet_proxy.as_ref(), candidate.access) {
        ("bacnet", Some(_), PointAccess::ReadOnly) => true,
        ("bacnet", Some(proxy), PointAccess::ReadWrite) => {
            candidate.bacnet_priority_array_verified
                && proxy.property_id == 85
                && proxy.array_index.is_none()
                && match proxy.object_type {
                    1 | 2 => matches!(
                        candidate.value_type.scalar,
                        crate::station_model::ScalarType::F32
                            | crate::station_model::ScalarType::F64
                    ),
                    4 | 5 => candidate.value_type.scalar == crate::station_model::ScalarType::Bool,
                    14 | 19 => matches!(
                        candidate.value_type.scalar,
                        crate::station_model::ScalarType::I32
                            | crate::station_model::ScalarType::U32
                    ),
                    _ => false,
                }
        }
        // BACnet WriteOnly is not produced by Niagara WritablePoint import;
        // do not allow callers to bypass the explicit ReadWrite contract.
        ("bacnet", Some(_), PointAccess::WriteOnly) => false,
        ("bacnet", None, _) => false,
        (_, None, _) => !candidate.bacnet_priority_array_verified,
        (_, Some(_), _) => false,
    }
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

/// Revision-fenced deletion of a Station-owned BACnet Schedule or Calendar.
/// The object is addressed by its configured Device and protocol Object Identifier,
/// never by a peer-controlled component path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetScheduleCalendarDeletion {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub driver_id: String,
    pub device_id: String,
    pub device_instance: u32,
    pub object_type: u16,
    pub object_instance: u32,
    pub expected_generation: String,
    pub expected_application_revision: u64,
    pub expected_document_revision: u64,
    pub expected_station_revision: u64,
}

/// Niagara Schedule.referenceList is a separate dependency surface from
/// ExceptionSchedule calendar periods. Walk only the decoded reference-list
/// value and match the typed BACnet ObjectIdentifier pair; never match an
/// instance number without its object type.
fn bacnet_reference_list_contains_object(
    value: &serde_json::Value,
    object_type: u16,
    object_instance: u32,
) -> bool {
    match value {
        serde_json::Value::Array(items) => items
            .iter()
            .any(|item| bacnet_reference_list_contains_object(item, object_type, object_instance)),
        serde_json::Value::Object(fields) => {
            let is_target = fields
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                == Some(u64::from(object_type))
                && fields.get("instance").and_then(serde_json::Value::as_u64)
                    == Some(u64::from(object_instance));
            is_target
                || fields.values().any(|item| {
                    bacnet_reference_list_contains_object(item, object_type, object_instance)
                })
        }
        _ => false,
    }
}

/// Validate every Calendar ObjectIdentifier carried by Niagara Schedule
/// referenceList. Other object types remain legal and are not reinterpreted.
fn bacnet_reference_list_calendar_references_resolve(
    value: &serde_json::Value,
    driver_id: &str,
    device_id: &str,
    calendars: &BTreeSet<(String, String, u32)>,
) -> bool {
    match value {
        serde_json::Value::Array(items) => items.iter().all(|item| {
            bacnet_reference_list_calendar_references_resolve(item, driver_id, device_id, calendars)
        }),
        serde_json::Value::Object(fields) => {
            let object_type = fields
                .get("object_type")
                .and_then(serde_json::Value::as_u64);
            let instance = fields.get("instance").and_then(serde_json::Value::as_u64);
            if object_type == Some(6) {
                let Some(instance) = instance.and_then(|value| u32::try_from(value).ok()) else {
                    return false;
                };
                if instance > 4_194_302
                    || !calendars.contains(&(driver_id.to_owned(), device_id.to_owned(), instance))
                {
                    return false;
                }
            }
            fields.values().all(|item| {
                bacnet_reference_list_calendar_references_resolve(
                    item, driver_id, device_id, calendars,
                )
            })
        }
        _ => true,
    }
}

/// One atomic Schedule/Calendar Learn promotion. Calendar references are
/// validated against the union of existing and incoming Calendars before any
/// Station revision is advanced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetScheduleCalendarAcceptanceBatch {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub driver_id: String,
    pub device_id: String,
    pub expected_generation: String,
    pub expected_application_revision: u64,
    pub expected_document_revision: u64,
    pub expected_station_revision: u64,
    pub calendars: Vec<BacnetCalendar>,
    pub schedules: Vec<BacnetSchedule>,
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
}

impl TransactionalEngineeringStore {
    /// Trusted root shared with Station-owned runtime stores; callers must keep
    /// protocol data in dedicated subdirectories, never in the manifest namespace.
    pub fn root_dir(&self) -> &std::path::Path {
        self.inner.root_dir()
    }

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
        let current = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        let current_generation = current
            .as_ref()
            .map(|manifest| {
                let resource = manifest.resources.get("metadata").ok_or_else(|| {
                    EngineeringSnapshotStoreError::MissingResource("metadata".into())
                })?;
                let metadata: EngineeringSnapshotMetadata = serde_json::from_slice(&resource.bytes)
                    .map_err(|error| {
                        EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                    })?;
                if metadata.schema_version != SNAPSHOT_SCHEMA_VERSION
                    || metadata.actor.trim().is_empty()
                {
                    return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                        "invalid snapshot metadata".into(),
                    ));
                }
                Ok(metadata.station_generation)
            })
            .transpose()?
            .unwrap_or(0);
        let station_generation = current_generation.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("Station generation exhausted".into())
        })?;
        let resources = encode_snapshot(snapshot, actor, registry, station_generation)?;
        self.inner
            .commit(transaction_id, expected_parent, resources)
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        self.inner
            .load_transaction(transaction_id)
            .map_err(EngineeringSnapshotStoreError::Transaction)
    }

    /// Commit only if the caller's numeric Station generation is still current.
    ///
    /// The manifest transaction ID is captured with the generation and passed as
    /// the manifest CAS parent. If another writer publishes after the check, the
    /// underlying parent compare-and-swap rejects this commit; the numeric fence
    /// therefore cannot be bypassed by a concurrent engineering transaction.
    pub fn commit_with_expected_station_generation(
        &self,
        transaction_id: &str,
        expected_station_generation: u64,
        snapshot: &EngineeringConfigurationSnapshot,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        let current = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        let (actual_generation, expected_parent) = match current {
            Some(manifest) => {
                let resource = manifest.resources.get("metadata").ok_or_else(|| {
                    EngineeringSnapshotStoreError::MissingResource("metadata".into())
                })?;
                let metadata: EngineeringSnapshotMetadata = serde_json::from_slice(&resource.bytes)
                    .map_err(|error| {
                        EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                    })?;
                if metadata.schema_version != SNAPSHOT_SCHEMA_VERSION
                    || metadata.actor.trim().is_empty()
                {
                    return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                        "invalid snapshot metadata".into(),
                    ));
                }
                (metadata.station_generation, Some(manifest.transaction_id))
            }
            None => (0, None),
        };
        if actual_generation != expected_station_generation {
            return Err(EngineeringSnapshotStoreError::StationGenerationConflict {
                expected: expected_station_generation,
                actual: actual_generation,
            });
        }
        self.commit(
            transaction_id,
            expected_parent.as_deref(),
            snapshot,
            actor,
            registry,
        )
    }

    /// Atomically publish the BACnet Server object projection and its lifecycle
    /// audit event alongside the canonical engineering snapshot. The dispatcher
    /// must call this before returning CreateObject/DeleteObject ComplexACK.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_bacnet_server_lifecycle(
        &self,
        transaction_id: &str,
        expected_station_generation: u64,
        station_id: &str,
        candidate: &BacnetServerDevice,
        event: &BacnetObjectLifecycleAuditEvent,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty()
            || station_id.trim().is_empty()
            || event.station_id != station_id
            || event.station_generation != expected_station_generation
            || event.principal_id.trim().is_empty()
            || event.principal_id != actor
            || event.peer_id.trim().is_empty()
            || event.lease_epoch == 0
            || event.reason.trim().is_empty()
            || event.outcome != "accepted"
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid BACnet Server lifecycle audit context".into(),
            ));
        }
        candidate.validate().map_err(|error| {
            EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                "invalid BACnet Server candidate: {error:?}"
            ))
        })?;
        let object_is_present = candidate.object_list().contains(&event.object);
        let operation_matches_candidate = match event.operation {
            crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create => {
                object_is_present
            }
            crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Delete => {
                !object_is_present
            }
        };
        if !operation_matches_candidate {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet lifecycle operation does not match candidate Object_List".into(),
            ));
        }
        let current = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server lifecycle requires an existing Station generation".into(),
                )
            })?;
        let metadata_resource = current
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let metadata: EngineeringSnapshotMetadata =
            serde_json::from_slice(&metadata_resource.bytes).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
        if metadata.station_generation != expected_station_generation {
            return Err(EngineeringSnapshotStoreError::StationGenerationConflict {
                expected: expected_station_generation,
                actual: metadata.station_generation,
            });
        }
        let mut snapshot = decode_snapshot(&current, registry)?;
        // Enforce a real transition against the last committed projection,
        // not merely a self-consistent candidate supplied by the dispatcher.
        // This prevents stale in-memory dispatchers from replaying creates,
        // deleting objects that were already absent, or overwriting newer state.
        let projection_id = format!("bacnet-server.{}", hex_id(station_id));
        let previous_projection = current
            .resources
            .get(&projection_id)
            .map(|resource| {
                serde_json::from_slice::<BacnetServerDevice>(&resource.bytes).map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })
            })
            .transpose()?;
        if let Some(previous) = &previous_projection {
            previous.validate().map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(format!(
                    "invalid committed BACnet Server projection: {error:?}"
                ))
            })?;
            if previous.device_instance != candidate.device_instance {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server Device instance cannot change during object lifecycle".into(),
                ));
            }
        }
        let was_present = previous_projection
            .as_ref()
            .is_some_and(|previous| previous.object_list().contains(&event.object));
        let is_present = candidate.object_list().contains(&event.object);
        let transition_is_valid = match event.operation {
            crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create => {
                !was_present && is_present
            }
            crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Delete => {
                was_present && !is_present
            }
        };
        if !transition_is_valid {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet lifecycle request does not match the committed-to-candidate Object_List transition".into(),
            ));
        }
        // Resolve exactly one owning Station document first. Driver manifests
        // are document-scoped; mixing the selected Station with another
        // document's catalog could accidentally authorize a foreign Device.
        let mut owning_documents = snapshot.stations.iter().filter(|document| {
            document
                .stations
                .iter()
                .any(|station| station.id == station_id)
        });
        let document = owning_documents.next().ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server lifecycle Station does not exist".into(),
            )
        })?;
        if owning_documents.next().is_some() {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server lifecycle Station identity is ambiguous".into(),
            ));
        }
        let station = document
            .stations
            .iter()
            .find(|station| station.id == station_id)
            .expect("owning document was resolved from this Station");
        let bacnet_driver_ids: BTreeSet<&str> = document
            .driver_catalog
            .iter()
            .filter(|manifest| manifest.protocol.0 == "bacnet")
            .map(|manifest| manifest.id.as_str())
            .collect();
        let matching_devices = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .filter(|driver| bacnet_driver_ids.contains(driver.manifest_id.as_str()))
            .flat_map(|driver| driver.devices.iter())
            .filter(|device| {
                bacnet_device_instance_from_protocol_address(&device.protocol_address)
                    == Some(candidate.device_instance)
            })
            .count();
        if matching_devices != 1 {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server Device instance must resolve to one configured BACnet Device".into(),
            ));
        }
        let (server_driver_id, server_device_id) = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .filter(|driver| bacnet_driver_ids.contains(driver.manifest_id.as_str()))
            .flat_map(|driver| driver.devices.iter().map(move |device| (driver, device)))
            .find(|(_, device)| {
                bacnet_device_instance_from_protocol_address(&device.protocol_address)
                    == Some(candidate.device_instance)
            })
            .map(|(driver, device)| (driver.id.clone(), device.id.clone()))
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server Device disappeared while resolving Station ownership".into(),
                )
            })?;
        // Calendar and Schedule Creator descriptors are Station components in
        // Niagara's model. Mirror their typed state into the canonical Station
        // collections in this same transaction; the server projection alone
        // is not an engineering object.
        let previous_calendar = previous_projection.as_ref().and_then(|previous| {
            previous
                .calendars
                .descriptors
                .get(&format!("6:{}", event.object.instance))
        });
        let next_calendar = candidate
            .calendars
            .descriptors
            .get(&format!("6:{}", event.object.instance));
        if event.object.object_type == 6 {
            match event.operation {
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create => {
                    let descriptor = next_calendar.ok_or_else(|| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Calendar Create has no typed Calendar Creator descriptor".into(),
                        )
                    })?;
                    if descriptor.component.station_id != station_id
                        || descriptor.component.generation != expected_station_generation
                    {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Calendar component binding Station or generation is stale".into(),
                        ));
                    }
                    let entries = descriptor
                        .date_list
                        .iter()
                        .map(|entry| {
                            let value = match entry {
                                crate::bacnet_server_calendar::BacnetCalendarEntry::Date {
                                    date,
                                } => {
                                    serde_json::json!({"kind":"date","value":date})
                                }
                                crate::bacnet_server_calendar::BacnetCalendarEntry::DateRange {
                                    start,
                                    end,
                                } => {
                                    serde_json::json!({
                                        "kind": "date_range",
                                        "value": {"start": start, "end": end}
                                    })
                                }
                                crate::bacnet_server_calendar::BacnetCalendarEntry::WeekNDay {
                                    month,
                                    week,
                                    weekday,
                                } => {
                                    serde_json::json!({
                                        "kind": "week_n_day",
                                        "value": {
                                            "month": month,
                                            "week_of_month": week,
                                            "day_of_week": weekday
                                        }
                                    })
                                }
                            };
                            serde_json::json!({"value_type":"calendar_entry","value":value})
                        })
                        .collect();
                    let station = snapshot
                        .stations
                        .iter_mut()
                        .find(|document| document.stations.iter().any(|item| item.id == station_id))
                        .and_then(|document| {
                            document
                                .stations
                                .iter_mut()
                                .find(|item| item.id == station_id)
                        })
                        .ok_or_else(|| {
                            EngineeringSnapshotStoreError::InvalidSnapshot(
                                "Calendar owner Station disappeared during projection".into(),
                            )
                        })?;
                    if station.bacnet_calendars.iter().any(|item| {
                        item.id == descriptor.component.component_id
                            || (item.device_instance == candidate.device_instance
                                && item.object_instance == event.object.instance)
                    }) {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Calendar already exists in canonical Station model".into(),
                        ));
                    }
                    station.bacnet_calendars.push(BacnetCalendar {
                        id: descriptor.component.component_id.clone(),
                        origin: BacnetCalendarOrigin::StationExport,
                        name: descriptor.object_name.clone(),
                        revision: descriptor.revision,
                        driver_id: server_driver_id.clone(),
                        device_id: server_device_id.clone(),
                        device_instance: candidate.device_instance,
                        object_instance: event.object.instance,
                        description: Some(descriptor.description.clone()),
                        entries,
                    });
                }
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Delete => {
                    let descriptor = previous_calendar.ok_or_else(|| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Calendar Delete has no committed Calendar Creator descriptor".into(),
                        )
                    })?;
                    let station = snapshot
                        .stations
                        .iter_mut()
                        .find(|document| document.stations.iter().any(|item| item.id == station_id))
                        .and_then(|document| {
                            document
                                .stations
                                .iter_mut()
                                .find(|item| item.id == station_id)
                        })
                        .ok_or_else(|| {
                            EngineeringSnapshotStoreError::InvalidSnapshot(
                                "Calendar owner Station disappeared during deletion".into(),
                            )
                        })?;
                    let before = station.bacnet_calendars.len();
                    station.bacnet_calendars.retain(|item| {
                        item.id != descriptor.component.component_id
                            && !(item.device_instance == candidate.device_instance
                                && item.object_instance == event.object.instance)
                    });
                    if station.bacnet_calendars.len() == before {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Calendar Creator component is missing from canonical Station model"
                                .into(),
                        ));
                    }
                    let remaining_calendar_identities: BTreeSet<(String, String, u32)> = station
                        .bacnet_calendars
                        .iter()
                        .map(|calendar| {
                            (
                                calendar.driver_id.clone(),
                                calendar.device_id.clone(),
                                calendar.object_instance,
                            )
                        })
                        .collect();
                    let schedule_still_references_calendar =
                        station.bacnet_schedules.iter().any(|schedule| {
                            schedule.reference_list.as_ref().is_some_and(|references| {
                                !bacnet_reference_list_calendar_references_resolve(
                                    references,
                                    &schedule.driver_id,
                                    &schedule.device_id,
                                    &remaining_calendar_identities,
                                )
                            }) || schedule.exception_events.iter().any(|event| {
                                !bacnet_reference_list_calendar_references_resolve(
                                    event,
                                    &schedule.driver_id,
                                    &schedule.device_id,
                                    &remaining_calendar_identities,
                                )
                            })
                        });
                    if schedule_still_references_calendar {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Calendar is still referenced by a Station Schedule".into(),
                        ));
                    }
                }
            }
        }
        let previous_schedule = previous_projection.as_ref().and_then(|previous| {
            previous
                .schedule_exports
                .descriptors
                .get(&event.object.instance)
        });
        let next_schedule = candidate
            .schedule_exports
            .descriptors
            .get(&event.object.instance);
        if event.object.object_type == 17 {
            match event.operation {
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create => {
                    let descriptor = next_schedule.ok_or_else(|| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Schedule Create has no typed Schedule Creator descriptor".into(),
                        )
                    })?;
                    if descriptor.source_mode
                        != crate::bacnet_server_resources::BacnetScheduleSourceMode::StationSchedule
                        || descriptor.binding.station_id != station_id
                        || descriptor.binding.generation != expected_station_generation
                    {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Schedule export must bind the current local Station generation".into(),
                        ));
                    }
                    let program = descriptor.program.as_ref();
                    let wire_program = descriptor.wire_program.as_ref();
                    if let Some(wire) = wire_program {
                        if wire.exception_schedule.len() > 512
                            || wire
                                .list_of_object_property_references
                                .iter()
                                .any(|reference| {
                                    if reference.property_id != 85
                                        || reference.array_index.is_some()
                                    {
                                        return true;
                                    }
                                    !candidate.export_table.objects.values().any(|exported| {
                                        if exported.id.object_type != reference.object_type
                                            || exported.id.instance != reference.object_instance
                                        {
                                            return false;
                                        }
                                        match descriptor.data_type {
                                            ScheduleDataType::Boolean => matches!(
                                                exported.object_type,
                                                ExportObjectType::BinaryOutput
                                                    | ExportObjectType::BinaryValue
                                            ),
                                            ScheduleDataType::Unsigned => matches!(
                                                exported.object_type,
                                                ExportObjectType::MultiStateOutput
                                                    | ExportObjectType::MultiStateValue
                                                    | ExportObjectType::PositiveIntegerValue
                                            ),
                                            ScheduleDataType::Enumerated => matches!(
                                                exported.object_type,
                                                ExportObjectType::MultiStateOutput
                                                    | ExportObjectType::MultiStateValue
                                            ),
                                            ScheduleDataType::Signed => matches!(
                                                exported.object_type,
                                                ExportObjectType::IntegerValue
                                            ),
                                            ScheduleDataType::Real => matches!(
                                                exported.object_type,
                                                ExportObjectType::AnalogOutput
                                                    | ExportObjectType::AnalogValue
                                            ),
                                            ScheduleDataType::String => matches!(
                                                exported.object_type,
                                                ExportObjectType::CharacterStringValue
                                            ),
                                            ScheduleDataType::Null => false,
                                        }
                                    })
                                })
                        {
                            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                                "Schedule wire target reference does not resolve to a compatible exported Present_Value".into(),
                            ));
                        }
                    }
                    if program.is_some_and(|program| {
                        program
                            .list_of_object_property_references
                            .iter()
                            .any(|reference| {
                                if reference.property_id != 85 || reference.array_index.is_some() {
                                    return true;
                                }
                                !candidate.export_table.objects.values().any(|exported| {
                                    if exported.id.object_type != reference.object_type
                                        || exported.id.instance != reference.object_instance
                                    {
                                        return false;
                                    }
                                    match descriptor.data_type {
                                        ScheduleDataType::Boolean => {
                                            matches!(
                                                exported.object_type,
                                                ExportObjectType::BinaryOutput
                                                    | ExportObjectType::BinaryValue
                                            )
                                        }
                                        ScheduleDataType::Unsigned => {
                                            matches!(
                                                exported.object_type,
                                                ExportObjectType::MultiStateOutput
                                                    | ExportObjectType::MultiStateValue
                                                    | ExportObjectType::PositiveIntegerValue
                                            )
                                        }
                                        ScheduleDataType::Signed => {
                                            matches!(
                                                exported.object_type,
                                                ExportObjectType::IntegerValue
                                            )
                                        }
                                        ScheduleDataType::Real => {
                                            matches!(
                                                exported.object_type,
                                                ExportObjectType::AnalogOutput
                                                    | ExportObjectType::AnalogValue
                                            )
                                        }
                                        ScheduleDataType::Enumerated => {
                                            matches!(
                                                exported.object_type,
                                                ExportObjectType::MultiStateOutput
                                                    | ExportObjectType::MultiStateValue
                                            )
                                        }
                                        ScheduleDataType::String => matches!(
                                            exported.object_type,
                                            ExportObjectType::CharacterStringValue
                                        ),
                                        ScheduleDataType::Null => false,
                                    }
                                })
                            })
                    }) {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Schedule target reference does not resolve to an exported object"
                                .into(),
                        ));
                    }
                    if program.is_some_and(|program| program.exception_schedule.len() > 512) {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Schedule exception count exceeds the Station model limit".into(),
                        ));
                    }
                    let protocol_revision = candidate.protocol_revision;
                    let value_kind = match descriptor.data_type {
                        ScheduleDataType::Boolean => BacnetScheduleValueKind::Boolean,
                        ScheduleDataType::Unsigned
                        | ScheduleDataType::Signed
                        | ScheduleDataType::Real => BacnetScheduleValueKind::Numeric,
                        ScheduleDataType::Enumerated => BacnetScheduleValueKind::Enumerated,
                        ScheduleDataType::String => BacnetScheduleValueKind::String,
                        ScheduleDataType::Null => BacnetScheduleValueKind::Unknown,
                    };
                    let schedule_default = wire_program
                        .map(|wire| {
                            let (value_type, value) = match &wire.schedule_default {
                                crate::bacnet_server_schedule::ScheduleValue::Null => {
                                    ("null", serde_json::Value::Null)
                                }
                                crate::bacnet_server_schedule::ScheduleValue::Boolean(value) => {
                                    ("boolean", serde_json::json!(value))
                                }
                                crate::bacnet_server_schedule::ScheduleValue::Unsigned(value) => {
                                    ("unsigned", serde_json::json!(value))
                                }
                                crate::bacnet_server_schedule::ScheduleValue::Signed(value) => {
                                    ("signed", serde_json::json!(value))
                                }
                                crate::bacnet_server_schedule::ScheduleValue::Real(value) => {
                                    ("real", serde_json::json!(value))
                                }
                                crate::bacnet_server_schedule::ScheduleValue::Enumerated(value) => {
                                    ("enumerated", serde_json::json!(value))
                                }
                                crate::bacnet_server_schedule::ScheduleValue::String(value) => {
                                    ("string", serde_json::json!(value))
                                }
                            };
                            serde_json::json!({"value_type": value_type, "value": value})
                        })
                        .or_else(|| {
                            program.map(|program| {
                                let (value_type, value) = match &program.schedule_default {
                                    crate::bacnet_server_schedule::ScheduleValue::Null => {
                                        ("null", serde_json::Value::Null)
                                    }
                                    crate::bacnet_server_schedule::ScheduleValue::Boolean(
                                        value,
                                    ) => ("boolean", serde_json::json!(value)),
                                    crate::bacnet_server_schedule::ScheduleValue::Unsigned(
                                        value,
                                    ) => ("unsigned", serde_json::json!(value)),
                                    crate::bacnet_server_schedule::ScheduleValue::Signed(value) => {
                                        ("signed", serde_json::json!(value))
                                    }
                                    crate::bacnet_server_schedule::ScheduleValue::Real(value) => {
                                        ("real", serde_json::json!(value))
                                    }
                                    crate::bacnet_server_schedule::ScheduleValue::Enumerated(
                                        value,
                                    ) => ("enumerated", serde_json::json!(value)),
                                    crate::bacnet_server_schedule::ScheduleValue::String(value) => {
                                        ("string", serde_json::json!(value))
                                    }
                                };
                                serde_json::json!({"value_type": value_type, "value": value})
                            })
                        });
                    let present_value = wire_program.map(|wire| {
                        let (value_type, value) = match &wire.present_value {
                            crate::bacnet_server_schedule::ScheduleValue::Null => {
                                ("null", serde_json::Value::Null)
                            }
                            crate::bacnet_server_schedule::ScheduleValue::Boolean(value) => {
                                ("boolean", serde_json::json!(value))
                            }
                            crate::bacnet_server_schedule::ScheduleValue::Unsigned(value) => {
                                ("unsigned", serde_json::json!(value))
                            }
                            crate::bacnet_server_schedule::ScheduleValue::Signed(value) => {
                                ("signed", serde_json::json!(value))
                            }
                            crate::bacnet_server_schedule::ScheduleValue::Real(value) => {
                                ("real", serde_json::json!(value))
                            }
                            crate::bacnet_server_schedule::ScheduleValue::Enumerated(value) => {
                                ("enumerated", serde_json::json!(value))
                            }
                            crate::bacnet_server_schedule::ScheduleValue::String(value) => {
                                ("string", serde_json::json!(value))
                            }
                        };
                        serde_json::json!({"value_type": value_type, "value": value})
                    });
                    let weekly_schedule = wire_program
                        .map(|wire| {
                            serde_json::json!({
                                "value_type": "weekly_schedule",
                                "value": wire.weekly_schedule,
                                "effective_period": wire.effective_period,
                                "priority_for_writing": wire.priority_for_writing,
                                "calendar_reference": wire.calendar_reference,
                                "out_of_service": wire.out_of_service
                            })
                        })
                        .or_else(|| {
                            program.map(|program| {
                                serde_json::json!({
                                    "value_type": "weekly_schedule",
                                    "value": program.weekly_schedule,
                                    "effective_period": program.effective_period,
                                    "priority_for_writing": program.priority_for_writing,
                                    "calendar_reference": program.calendar_reference
                                })
                            })
                        });
                    let exception_events = if let Some(wire) = wire_program {
                        wire.exception_schedule
                            .iter()
                            .map(serde_json::to_value)
                            .collect::<Result<Vec<_>, _>>()
                            .map_err(|error| {
                                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                            })?
                    } else {
                        program
                            .map(|program| {
                                program
                                    .exception_schedule
                                    .iter()
                                    .map(serde_json::to_value)
                                    .collect::<Result<Vec<_>, _>>()
                            })
                            .transpose()
                            .map_err(|error| {
                                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                            })?
                            .unwrap_or_default()
                    };
                    let reference_list = if let Some(wire) = wire_program {
                        let mut references = wire
                            .list_of_object_property_references
                            .iter()
                            .map(|reference| {
                                serde_json::json!({
                                    "object_type": reference.object_type,
                                    "instance": reference.object_instance,
                                    "property_id": reference.property_id,
                                    "array_index": reference.array_index
                                })
                            })
                            .collect::<Vec<_>>();
                        if let Some(instance) = wire.calendar_reference {
                            references.push(serde_json::json!({
                                "object_type": 6,
                                "instance": instance
                            }));
                        }
                        for exception in &wire.exception_schedule {
                            for date in &exception.dates {
                                if let crate::bacnet_server_schedule::ScheduleExceptionDate::CalendarReference {
                                    instance,
                                } = date
                                {
                                    references.push(serde_json::json!({
                                        "object_type": 6,
                                        "instance": instance
                                    }));
                                }
                            }
                        }
                        Some(serde_json::Value::Array(references))
                    } else {
                        program.map(|program| {
                            let mut references = program
                                .list_of_object_property_references
                                .iter()
                                .map(|reference| {
                                    serde_json::json!({
                                        "object_type": reference.object_type,
                                        "instance": reference.object_instance,
                                        "property_id": reference.property_id,
                                        "array_index": reference.array_index
                                    })
                                })
                                .collect::<Vec<_>>();
                            if let Some(instance) = program.calendar_reference {
                                references.push(serde_json::json!({
                                    "object_type": 6,
                                    "instance": instance
                                }));
                            }
                            for exception in &program.exception_schedule {
                                for date in &exception.dates {
                                    if let ExceptionDate::CalendarReference { instance } = date {
                                        references.push(serde_json::json!({
                                            "object_type": 6,
                                            "instance": instance
                                        }));
                                    }
                                }
                            }
                            serde_json::Value::Array(references)
                        })
                    };
                    let station = snapshot
                        .stations
                        .iter_mut()
                        .find(|document| document.stations.iter().any(|item| item.id == station_id))
                        .and_then(|document| {
                            document
                                .stations
                                .iter_mut()
                                .find(|item| item.id == station_id)
                        })
                        .ok_or_else(|| {
                            EngineeringSnapshotStoreError::InvalidSnapshot(
                                "Schedule owner Station disappeared during projection".into(),
                            )
                        })?;
                    let calendar_identities: BTreeSet<(String, String, u32)> = station
                        .bacnet_calendars
                        .iter()
                        .map(|calendar| {
                            (
                                calendar.driver_id.clone(),
                                calendar.device_id.clone(),
                                calendar.object_instance,
                            )
                        })
                        .collect();
                    if reference_list.as_ref().is_some_and(|references| {
                        !bacnet_reference_list_calendar_references_resolve(
                            references,
                            &server_driver_id,
                            &server_device_id,
                            &calendar_identities,
                        )
                    }) {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Schedule CalendarReference does not resolve on the same Device".into(),
                        ));
                    }
                    if station.bacnet_schedules.iter().any(|item| {
                        item.id == descriptor.binding.schedule_id
                            || (item.device_instance == candidate.device_instance
                                && item.object_instance == event.object.instance)
                    }) {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Schedule already exists in canonical Station model".into(),
                        ));
                    }
                    station.bacnet_schedules.push(BacnetSchedule {
                        id: descriptor.binding.schedule_id.clone(),
                        origin: BacnetScheduleOrigin::StationExport,
                        name: descriptor.object_name.clone(),
                        revision: descriptor.property_revision,
                        driver_id: server_driver_id.clone(),
                        device_id: server_device_id.clone(),
                        device_instance: candidate.device_instance,
                        object_instance: event.object.instance,
                        protocol_revision,
                        value_kind,
                        schedule_default,
                        present_value,
                        weekly_schedule,
                        exception_count: program.map_or_else(
                            || wire_program.map_or(0, |wire| wire.exception_schedule.len() as u16),
                            |program| program.exception_schedule.len() as u16,
                        ),
                        exception_events,
                        reference_list,
                        wire_program: wire_program.cloned(),
                    });
                }
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Delete => {
                    let descriptor = previous_schedule.ok_or_else(|| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Schedule Delete has no committed Schedule Creator descriptor".into(),
                        )
                    })?;
                    let station = snapshot
                        .stations
                        .iter_mut()
                        .find(|document| document.stations.iter().any(|item| item.id == station_id))
                        .and_then(|document| {
                            document
                                .stations
                                .iter_mut()
                                .find(|item| item.id == station_id)
                        })
                        .ok_or_else(|| {
                            EngineeringSnapshotStoreError::InvalidSnapshot(
                                "Schedule owner Station disappeared during deletion".into(),
                            )
                        })?;
                    let before = station.bacnet_schedules.len();
                    station.bacnet_schedules.retain(|item| {
                        item.id != descriptor.binding.schedule_id
                            && !(item.device_instance == candidate.device_instance
                                && item.object_instance == event.object.instance)
                    });
                    if station.bacnet_schedules.len() == before {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "Schedule Creator component is missing from canonical Station model"
                                .into(),
                        ));
                    }
                }
            }
        }
        // Project Niagara's Event Enrollment, Notification Class and Trend Log
        // Creator results into the canonical Station Manager model in the same
        // generation-CAS transaction as the BACnet Server projection and audit.
        // Keep the full descriptor losslessly: it carries recipient masks,
        // event parameters, monitored Property_Reference and history bindings.
        if event.object.object_type == 15 {
            let previous = previous_projection.as_ref().and_then(|projection| {
                projection
                    .notification_classes
                    .descriptors
                    .get(&event.object.instance)
            });
            let next = candidate
                .notification_classes
                .descriptors
                .get(&event.object.instance);
            match event.operation {
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create => {
                    let descriptor = next.ok_or_else(|| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(
                            "NotificationClass Create has no typed Creator descriptor".into(),
                        )
                    })?;
                    if descriptor.component.station_id != station_id
                        || descriptor.component.generation != expected_station_generation
                    {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "NotificationClass component binding Station or generation is stale"
                                .into(),
                        ));
                    }
                    let payload = serde_json::to_value(descriptor).map_err(|error| {
                        EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                    })?;
                    let station = snapshot
                        .stations
                        .iter_mut()
                        .find(|document| document.stations.iter().any(|item| item.id == station_id))
                        .and_then(|document| {
                            document
                                .stations
                                .iter_mut()
                                .find(|item| item.id == station_id)
                        })
                        .ok_or_else(|| {
                            EngineeringSnapshotStoreError::InvalidSnapshot(
                                "NotificationClass owner Station disappeared during projection"
                                    .into(),
                            )
                        })?;
                    if station.bacnet_notification_classes.iter().any(|item| {
                        item.id == descriptor.component.component_id
                            || (item.device_instance == candidate.device_instance
                                && item.object_instance == event.object.instance)
                            || item.name == descriptor.object_name
                    }) {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "NotificationClass already exists in canonical Station model".into(),
                        ));
                    }
                    station.bacnet_notification_classes.push(
                        crate::station_model::BacnetNotificationClass {
                            id: descriptor.component.component_id.clone(),
                            origin: crate::station_model::BacnetServerObjectOrigin::StationExport,
                            name: descriptor.object_name.clone(),
                            revision: descriptor.revision,
                            driver_id: server_driver_id.clone(),
                            device_id: server_device_id.clone(),
                            device_instance: candidate.device_instance,
                            object_instance: event.object.instance,
                            description: descriptor.description.clone(),
                            priorities: descriptor.priorities,
                            ack_required_mask: descriptor.ack_required_mask,
                            recipients: descriptor.recipients.clone(),
                            folder_id: descriptor.folder_id.clone(),
                            descriptor: payload,
                        },
                    );
                }
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Delete => {
                    let descriptor = previous.ok_or_else(|| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(
                            "NotificationClass Delete has no committed Creator descriptor".into(),
                        )
                    })?;
                    let station = snapshot
                        .stations
                        .iter_mut()
                        .find(|document| document.stations.iter().any(|item| item.id == station_id))
                        .and_then(|document| {
                            document
                                .stations
                                .iter_mut()
                                .find(|item| item.id == station_id)
                        })
                        .ok_or_else(|| {
                            EngineeringSnapshotStoreError::InvalidSnapshot(
                                "NotificationClass owner Station disappeared during deletion"
                                    .into(),
                            )
                        })?;
                    if station.bacnet_event_enrollments.iter().any(|item| {
                        item.device_instance == candidate.device_instance
                            && item.notification_class_instance == event.object.instance
                    }) {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "NotificationClass is still referenced by a Station Event Enrollment"
                                .into(),
                        ));
                    }
                    let before = station.bacnet_notification_classes.len();
                    station.bacnet_notification_classes.retain(|item| {
                        item.id != descriptor.component.component_id
                            && !(item.device_instance == candidate.device_instance
                                && item.object_instance == event.object.instance)
                    });
                    if station.bacnet_notification_classes.len() == before {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "NotificationClass Creator component is missing from canonical Station model".into(),
                        ));
                    }
                }
            }
        }

        if event.object.object_type == 9 {
            let previous = previous_projection.as_ref().and_then(|projection| {
                projection
                    .event_enrollments
                    .descriptors
                    .get(&event.object.instance)
            });
            let next = candidate
                .event_enrollments
                .descriptors
                .get(&event.object.instance);
            match event.operation {
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create => {
                    let descriptor = next.ok_or_else(|| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(
                            "EventEnrollment Create has no typed Creator descriptor".into(),
                        )
                    })?;
                    if descriptor.component.station_id != station_id
                        || descriptor.component.generation != expected_station_generation
                    {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "EventEnrollment component binding Station or generation is stale"
                                .into(),
                        ));
                    }
                    if !snapshot
                        .stations
                        .iter()
                        .flat_map(|document| document.stations.iter())
                        .find(|station| station.id == station_id)
                        .is_some_and(|station| {
                            station.bacnet_notification_classes.iter().any(|class| {
                                class.device_instance == candidate.device_instance
                                    && class.object_instance
                                        == descriptor.notification_class.instance
                            })
                        })
                    {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "EventEnrollment NotificationClass reference is not present in canonical Station".into(),
                        ));
                    }
                    let payload = serde_json::to_value(descriptor).map_err(|error| {
                        EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                    })?;
                    let station = snapshot
                        .stations
                        .iter_mut()
                        .find(|document| document.stations.iter().any(|item| item.id == station_id))
                        .and_then(|document| {
                            document
                                .stations
                                .iter_mut()
                                .find(|item| item.id == station_id)
                        })
                        .ok_or_else(|| {
                            EngineeringSnapshotStoreError::InvalidSnapshot(
                                "EventEnrollment owner Station disappeared during projection"
                                    .into(),
                            )
                        })?;
                    if station.bacnet_event_enrollments.iter().any(|item| {
                        item.id == descriptor.component.component_id
                            || (item.device_instance == candidate.device_instance
                                && item.object_instance == event.object.instance)
                            || item.name == descriptor.object_name
                    }) {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "EventEnrollment already exists in canonical Station model".into(),
                        ));
                    }
                    station.bacnet_event_enrollments.push(
                        crate::station_model::BacnetEventEnrollment {
                            id: descriptor.component.component_id.clone(),
                            origin: crate::station_model::BacnetServerObjectOrigin::StationExport,
                            name: descriptor.object_name.clone(),
                            revision: descriptor.revision,
                            driver_id: server_driver_id.clone(),
                            device_id: server_device_id.clone(),
                            device_instance: candidate.device_instance,
                            object_instance: event.object.instance,
                            notification_class_instance: descriptor.notification_class.instance,
                            description: descriptor.description.clone(),
                            monitored_object: descriptor.monitored_object,
                            monitored_property: descriptor.monitored_property,
                            event_type: descriptor.event_type,
                            event_parameters: serde_json::to_value(&descriptor.event_parameters)
                                .map_err(|error| {
                                    EngineeringSnapshotStoreError::CorruptSnapshot(
                                        error.to_string(),
                                    )
                                })?,
                            notify_type: descriptor.notify_type,
                            event_detection_enable: descriptor.event_detection_enable,
                            event_enable_mask: descriptor.event_enable_mask,
                            folder_id: descriptor.folder_id.clone(),
                            descriptor: payload,
                        },
                    );
                }
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Delete => {
                    let descriptor = previous.ok_or_else(|| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(
                            "EventEnrollment Delete has no committed Creator descriptor".into(),
                        )
                    })?;
                    let station = snapshot
                        .stations
                        .iter_mut()
                        .find(|document| document.stations.iter().any(|item| item.id == station_id))
                        .and_then(|document| {
                            document
                                .stations
                                .iter_mut()
                                .find(|item| item.id == station_id)
                        })
                        .ok_or_else(|| {
                            EngineeringSnapshotStoreError::InvalidSnapshot(
                                "EventEnrollment owner Station disappeared during deletion".into(),
                            )
                        })?;
                    let before = station.bacnet_event_enrollments.len();
                    station.bacnet_event_enrollments.retain(|item| {
                        item.id != descriptor.component.component_id
                            && !(item.device_instance == candidate.device_instance
                                && item.object_instance == event.object.instance)
                    });
                    if station.bacnet_event_enrollments.len() == before {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "EventEnrollment Creator component is missing from canonical Station model".into(),
                        ));
                    }
                }
            }
        }

        if event.object.object_type == 20 {
            let key = format!("20:{}", event.object.instance);
            let previous = previous_projection
                .as_ref()
                .and_then(|projection| projection.history_exports.descriptors.get(&key));
            let next = candidate.history_exports.descriptors.get(&key);
            match event.operation {
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create => {
                    let descriptor = next.ok_or_else(|| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(
                            "TrendLog Create has no typed Niagara Log Export descriptor".into(),
                        )
                    })?;
                    if descriptor.log_kind
                        != crate::bacnet_server_resources::BacnetTrendLogKind::TrendLog
                        || descriptor.histories.iter().any(|binding| {
                            binding.station_id != station_id
                                || binding.generation > expected_station_generation
                        })
                    {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "TrendLog must bind valid histories from the owning Station generation"
                                .into(),
                        ));
                    }
                    let payload = serde_json::to_value(descriptor).map_err(|error| {
                        EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                    })?;
                    let station = snapshot
                        .stations
                        .iter_mut()
                        .find(|document| document.stations.iter().any(|item| item.id == station_id))
                        .and_then(|document| {
                            document
                                .stations
                                .iter_mut()
                                .find(|item| item.id == station_id)
                        })
                        .ok_or_else(|| {
                            EngineeringSnapshotStoreError::InvalidSnapshot(
                                "TrendLog owner Station disappeared during projection".into(),
                            )
                        })?;
                    if station.bacnet_trend_logs.iter().any(|item| {
                        (item.device_instance == candidate.device_instance
                            && item.object_instance == event.object.instance)
                            || item.name == descriptor.object_name
                    }) {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "TrendLog already exists in canonical Station model".into(),
                        ));
                    }
                    station
                        .bacnet_trend_logs
                        .push(crate::station_model::BacnetTrendLog {
                            id: descriptor.descriptor_slot_name(),
                            origin: crate::station_model::BacnetServerObjectOrigin::StationExport,
                            name: descriptor.object_name.clone(),
                            revision: descriptor.property_revision,
                            driver_id: server_driver_id.clone(),
                            device_id: server_device_id.clone(),
                            device_instance: candidate.device_instance,
                            object_instance: event.object.instance,
                            description: descriptor.description.clone(),
                            log_kind: descriptor.log_kind,
                            record_mode: descriptor.record_mode,
                            histories: descriptor.histories.clone(),
                            buffer_size: descriptor.buffer_size,
                            stop_when_full: descriptor.stop_when_full,
                            enable: descriptor.enable,
                            folder_id: descriptor.folder_id.clone(),
                            descriptor: payload,
                        });
                }
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Delete => {
                    let descriptor = previous.ok_or_else(|| {
                        EngineeringSnapshotStoreError::InvalidSnapshot(
                            "TrendLog Delete has no committed Niagara Log Export descriptor".into(),
                        )
                    })?;
                    let station = snapshot
                        .stations
                        .iter_mut()
                        .find(|document| document.stations.iter().any(|item| item.id == station_id))
                        .and_then(|document| {
                            document
                                .stations
                                .iter_mut()
                                .find(|item| item.id == station_id)
                        })
                        .ok_or_else(|| {
                            EngineeringSnapshotStoreError::InvalidSnapshot(
                                "TrendLog owner Station disappeared during deletion".into(),
                            )
                        })?;
                    let before = station.bacnet_trend_logs.len();
                    station.bacnet_trend_logs.retain(|item| {
                        item.id != descriptor.descriptor_slot_name()
                            && !(item.device_instance == candidate.device_instance
                                && item.object_instance == event.object.instance)
                    });
                    if station.bacnet_trend_logs.len() == before {
                        return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                            "TrendLog Creator component is missing from canonical Station model"
                                .into(),
                        ));
                    }
                }
            }
        }

        // Niagara's export manager publishes Station components, not arbitrary
        // peer-supplied names. Resolve every exported point binding against the
        // owning Station before the projection can become durable.
        let canonical_station = snapshot
            .stations
            .iter()
            .flat_map(|document| document.stations.iter())
            .find(|item| item.id == station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet export owner Station disappeared during validation".into(),
                )
            })?;
        // Point binding generation records the generation in which that
        // binding was established. It remains valid across later unrelated
        // object lifecycle commits, but a future-generation binding is fenced.
        for exported in candidate.export_table.objects.values() {
            if exported.point.station_id != station_id
                || exported.point.generation > expected_station_generation
                || !canonical_station
                    .points
                    .iter()
                    .any(|point| point.id == exported.point.point_id)
            {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet export point binding is missing, foreign, or from a future generation"
                        .into(),
                ));
            }
        }
        // A BACnet Server lifecycle operation changes the Station's engineering
        // model. Advance both owning revisions in the same manifest transaction
        // as the projection and audit record so compiled artifacts and clients
        // cannot mistake the new object graph for the previous Station state.
        let document = snapshot
            .stations
            .iter_mut()
            .find(|document| {
                document
                    .stations
                    .iter()
                    .any(|station| station.id == station_id)
            })
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server lifecycle Station disappeared from decoded snapshot".into(),
                )
            })?;
        document.revision = document.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station document revision exhausted".into(),
            )
        })?;
        let station = document
            .stations
            .iter_mut()
            .find(|station| station.id == station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server lifecycle Station disappeared from owning document".into(),
                )
            })?;
        let next_generation = expected_station_generation.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("Station generation exhausted".into())
        })?;
        // History bindings are Station-generation fenced. Advance every
        // existing TrendLog binding together with the catalog so unrelated
        // Creator mutations do not strand otherwise-valid logs after restart.
        for trend_log in &mut station.bacnet_trend_logs {
            for history in &mut trend_log.histories {
                if history.station_id != station_id
                    || history.generation != expected_station_generation
                {
                    return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                        "TrendLog History binding is stale or belongs to another Station".into(),
                    ));
                }
                history.generation = next_generation;
            }
        }
        station.revision = station.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("Station revision exhausted".into())
        })?;
        let committed_document_revision = document.revision;
        let committed_station_revision = station.revision;
        let trend_log_dependencies: Vec<(u32, u32, Vec<String>)> = station
            .bacnet_trend_logs
            .iter()
            .map(|trend_log| {
                (
                    trend_log.device_instance,
                    trend_log.object_instance,
                    trend_log
                        .histories
                        .iter()
                        .map(|history| history.history_id.clone())
                        .collect(),
                )
            })
            .collect();
        let project_id = document.project_id.clone();
        let application_id = document.application_id.clone();
        for binding in snapshot.bindings.iter_mut().filter(|binding| {
            binding.project_id == project_id
                && binding.application_id == application_id
                && binding.station_id == station_id
        }) {
            binding.revision = binding.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station binding document revision exhausted".into(),
                )
            })?;
            binding.station_document_revision = committed_document_revision;
            binding.station_revision = committed_station_revision;
        }
        let mut resources = encode_snapshot(&snapshot, actor, registry, next_generation)?;
        // Keep the Station History catalog in this exact same manifest commit
        // as every BACnet Creator lifecycle transition. A restart can therefore
        // never observe the new Station generation with an old History catalog.
        let history_resource_id = format!("station-history.{}", hex_id(station_id));
        let mut history_manager = match current.resources.get(&history_resource_id) {
            Some(resource) => serde_json::from_slice::<StationHistoryManager>(&resource.bytes)
                .map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })?,
            None => StationHistoryManager::new(station_id, expected_station_generation).map_err(
                |error| {
                    EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                        "cannot initialize Station History Manager: {error:?}"
                    ))
                },
            )?,
        };
        if history_manager.station_id != station_id
            || history_manager.schema_version != STATION_HISTORY_SCHEMA_VERSION
        {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "Station History Manager identity or schema mismatch during BACnet lifecycle"
                    .into(),
            ));
        }
        history_manager
            .advance_generation(expected_station_generation, next_generation)
            .map_err(|error| {
                EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                    "Station History Manager generation fence failed: {error:?}"
                ))
            })?;
        history_manager
            .synchronize_trend_logs(&trend_log_dependencies)
            .map_err(|error| {
                EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                    "Station TrendLog History dependency validation failed: {error:?}"
                ))
            })?;
        let history_bytes = serde_json::to_vec(&history_manager)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        resources.push(ResourceSnapshot {
            resource_id: history_resource_id,
            revision: next_generation,
            bytes: history_bytes,
        });
        // Fence the Niagara Schedule Manager envelope in the same manifest
        // commit. Historical jobs remain inspectable with their old generation,
        // but every executor must reject them via fence_generation before I/O.
        let schedule_resource_id = format!("station-schedule.{}", hex_id(station_id));
        if let Some(schedule_resource) = current.resources.get(&schedule_resource_id) {
            let mut schedule_snapshot: StationScheduleManagerSnapshot =
                serde_json::from_slice(&schedule_resource.bytes).map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })?;
            if schedule_snapshot.station_id != station_id
                || schedule_snapshot.generation != expected_station_generation
            {
                return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                    "Station Schedule Manager identity or generation is stale during BACnet lifecycle".into(),
                ));
            }
            schedule_snapshot.generation = next_generation;
            schedule_snapshot.validate()?;
            let schedule_bytes = serde_json::to_vec(&schedule_snapshot).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
            resources.push(ResourceSnapshot {
                resource_id: schedule_resource_id,
                revision: next_generation,
                bytes: schedule_bytes,
            });
        }
        // Carry the Niagara alarm correlation and hashed-event buffer into the
        // same Station generation commit. ACK dispatch state survives restart;
        // the destination address is never stored in this resource.
        let event_resource_id = format!("station-bacnet-events.{}", hex_id(station_id));
        if let Some(event_resource) = current.resources.get(&event_resource_id) {
            let mut event_snapshot: StationBacnetEventProcessorSnapshot =
                serde_json::from_slice(&event_resource.bytes).map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })?;
            if event_snapshot.station_id != station_id
                || event_snapshot.generation != expected_station_generation
            {
                return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                    "Station BACnet Event Processor identity or generation is stale during BACnet lifecycle".into(),
                ));
            }
            event_snapshot.generation = next_generation;
            event_snapshot.validate()?;
            let event_bytes = serde_json::to_vec(&event_snapshot).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
            resources.push(ResourceSnapshot {
                resource_id: event_resource_id,
                revision: next_generation,
                bytes: event_bytes,
            });
        }
        let projection_id = format!("bacnet-server.{}", hex_id(station_id));
        let projection_bytes = serde_json::to_vec(candidate)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        resources.push(ResourceSnapshot {
            resource_id: projection_id.clone(),
            revision: next_generation,
            bytes: projection_bytes,
        });
        let audit_id = format!("bacnet-server-audit.{}", hex_id(station_id));
        let mut audit_events: Vec<BacnetObjectLifecycleAuditEvent> =
            match current.resources.get(&audit_id) {
                Some(resource) => serde_json::from_slice(&resource.bytes).map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })?,
                None => Vec::new(),
            };
        if audit_events.len() >= 100_000 {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server lifecycle audit capacity reached".into(),
            ));
        }
        // The dispatcher creates the audit record before the durable commit.
        // Persist the terminal outcome only inside this transaction so the
        // audit never claims success when the Station manifest commit fails.
        let mut committed_event = event.clone();
        committed_event.outcome = "committed".to_owned();
        audit_events.push(committed_event);
        let audit_bytes = serde_json::to_vec(&audit_events)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        resources.push(ResourceSnapshot {
            resource_id: audit_id,
            revision: next_generation,
            bytes: audit_bytes,
        });
        self.inner
            .commit(transaction_id, Some(&current.transaction_id), resources)
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        self.inner
            .load_transaction(transaction_id)
            .map_err(EngineeringSnapshotStoreError::Transaction)
    }

    /// Commit one Server WriteProperty projection and its audit record without
    /// advancing the Station engineering generation. Lifecycle/Create/Delete
    /// transactions use commit_bacnet_server_lifecycle and do advance it.
    // Keep the full trusted ingress tuple explicit at this transaction boundary.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_bacnet_server_write(
        &self,
        request_id: &str,
        expected_station_generation: u64,
        station_id: &str,
        principal_id: &str,
        lease_epoch: u64,
        peer_id: &str,
        candidate: &BacnetServerDevice,
        events: &[BacnetWriteAuditEvent],
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        self.commit_bacnet_server_write_attempt(
            request_id,
            expected_station_generation,
            station_id,
            principal_id,
            lease_epoch,
            peer_id,
            candidate,
            events,
            0,
        )
    }

    // Retry context remains explicit so each CAS attempt is generation/lease fenced.
    #[allow(clippy::too_many_arguments)]
    fn commit_bacnet_server_write_attempt(
        &self,
        request_id: &str,
        expected_station_generation: u64,
        station_id: &str,
        principal_id: &str,
        lease_epoch: u64,
        peer_id: &str,
        candidate: &BacnetServerDevice,
        events: &[BacnetWriteAuditEvent],
        retry_attempt: usize,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if request_id.trim().is_empty()
            || request_id.len() > 60
            || station_id.trim().is_empty()
            || principal_id.trim().is_empty()
            || peer_id.trim().is_empty()
            || expected_station_generation == 0
            || lease_epoch == 0
            || events.is_empty()
            || events.len() > 64
            || (events.len() > 1 && request_id.len() > 57)
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid BACnet Server WriteProperty transaction context".into(),
            ));
        }
        if events.iter().any(|event| {
            event.principal_id != principal_id
                || event.station_id != station_id
                || event.station_generation != expected_station_generation
                || event.lease_epoch != lease_epoch
                || event.property_id != 85
                || !(1..=16).contains(&event.priority.0)
        }) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server write audit context does not match trusted ingress".into(),
            ));
        }
        candidate.validate().map_err(|error| {
            EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                "invalid BACnet Server write candidate: {error:?}"
            ))
        })?;

        let current = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server WriteProperty requires an existing Station generation".into(),
                )
            })?;
        let metadata_resource = current
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let metadata: EngineeringSnapshotMetadata =
            serde_json::from_slice(&metadata_resource.bytes).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
        if metadata.station_generation != expected_station_generation {
            return Err(EngineeringSnapshotStoreError::StationGenerationConflict {
                expected: expected_station_generation,
                actual: metadata.station_generation,
            });
        }

        let mut canonical_station = None;
        for (resource_id, resource) in &current.resources {
            if !resource_id.starts_with("station.") {
                continue;
            }
            let document = decode_station_document(&resource.bytes)
                .map_err(|error| EngineeringSnapshotStoreError::Station(format!("{error:?}")))?;
            if let Some(station) = document
                .stations
                .iter()
                .find(|station| station.id == station_id)
            {
                if canonical_station.is_some() {
                    return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                        "BACnet Server write Station identity is ambiguous".into(),
                    ));
                }
                canonical_station = Some(station.clone());
            }
        }
        let canonical_station = canonical_station.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server write Station does not exist".into(),
            )
        })?;
        if events.iter().any(|event| {
            !canonical_station
                .points
                .iter()
                .any(|point| point.id == event.point_id)
        }) {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server write Point binding is not in the canonical Station".into(),
            ));
        }

        let projection_id = format!("bacnet-server.{}", hex_id(station_id));
        let previous_resource = current
            .resources
            .get(&projection_id)
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource(projection_id.clone()))?;
        let previous: BacnetServerDevice = serde_json::from_slice(&previous_resource.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        previous.validate().map_err(|error| {
            EngineeringSnapshotStoreError::CorruptSnapshot(format!(
                "invalid committed BACnet Server projection: {error:?}"
            ))
        })?;
        if previous.device_instance != candidate.device_instance {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server Device instance cannot change during WriteProperty".into(),
            ));
        }
        if candidate.device_instance != previous.device_instance {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server WriteProperty cannot change the local Device Instance".into(),
            ));
        }
        let records = events
            .iter()
            .enumerate()
            .map(|(index, event)| BacnetServerWriteAuditRecord {
                request_id: if index == 0 {
                    request_id.to_owned()
                } else {
                    format!("{request_id}-{index:02}")
                },
                principal_id: principal_id.to_owned(),
                station_id: station_id.to_owned(),
                station_generation: expected_station_generation,
                lease_epoch,
                peer_id: peer_id.to_owned(),
                point_id: event.point_id.clone(),
                object: event.object,
                property_id: event.property_id,
                priority: event.priority.0,
                requested_value: event.requested_value.clone(),
                previous_value: event.previous_value.clone(),
                resulting_value: event.resulting_value.clone(),
                resulting_revision: event.resulting_revision,
                outcome: "committed".to_owned(),
            })
            .collect::<Vec<_>>();
        let audit_id = format!("bacnet-server-write-audit.{}", hex_id(station_id));
        let mut audit: Vec<BacnetServerWriteAuditRecord> = current
            .resources
            .get(&audit_id)
            .map(|resource| {
                serde_json::from_slice(&resource.bytes).map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })
            })
            .transpose()?
            .unwrap_or_default();
        let existing_count = records
            .iter()
            .filter(|record| {
                audit
                    .iter()
                    .any(|item| item.request_id == record.request_id)
            })
            .count();
        if existing_count > 0 {
            let records_match = records
                .iter()
                .all(|record| audit.iter().any(|existing| existing == record));
            let targets_match = events.iter().all(|event| {
                previous
                    .export_table
                    .get(event.object)
                    .ok()
                    .zip(candidate.export_table.get(event.object).ok())
                    .is_some_and(|(current, proposed)| current == proposed)
            });
            if existing_count == records.len() && records_match && targets_match {
                return self
                    .inner
                    .load_transaction(&current.transaction_id)
                    .map_err(EngineeringSnapshotStoreError::Transaction);
            }
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server WriteProperty request ID was already used for another operation"
                    .into(),
            ));
        }
        if audit.len().saturating_add(records.len()) > 100_000 {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server write audit capacity reached".into(),
            ));
        }
        if candidate
            .export_table
            .objects
            .keys()
            .any(|object_id| !previous.export_table.objects.contains_key(object_id))
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server WriteProperty cannot create exported objects".into(),
            ));
        }

        // Apply each confirmed item to a private copy in APDU order. This
        // validates repeated writes to the same object against the preceding
        // item's resulting value/revision, while publishing the entire WPM
        // projection and all item audit records in one manifest transaction.
        let mut committed_device = previous.clone();
        let mut touched_objects = Vec::new();
        for event in events {
            let target = committed_device
                .export_table
                .get_mut(event.object)
                .map_err(|error| {
                    EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                        "BACnet Server write target is not exported: {error:?}"
                    ))
                })?;
            if target.point.station_id != station_id
                || target.point.point_id != event.point_id
                || target.point.generation > expected_station_generation
                || target.present_value != event.previous_value
            {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server WriteProperty does not match the committed export/Point transition"
                        .into(),
                ));
            }
            let outcome = target
                .write_present_value(
                    event.requested_value.clone(),
                    BacnetPriority(event.priority.0),
                )
                .map_err(|error| {
                    EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                        "BACnet Server WPM item transition is invalid: {error:?}"
                    ))
                })?;
            if outcome.present_value != event.resulting_value
                || outcome.value_revision != event.resulting_revision
            {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server WPM item readback/revision does not match its transition".into(),
                ));
            }
            if !touched_objects.contains(&event.object) {
                touched_objects.push(event.object);
            }
        }
        for object_id in &touched_objects {
            let expected = committed_device.export_table.get(*object_id).map_err(|_| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server WPM target disappeared during merge".into(),
                )
            })?;
            let proposed = candidate.export_table.get(*object_id).map_err(|_| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server WPM candidate lost its export target".into(),
                )
            })?;
            if expected != proposed {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server WPM candidate does not match the ordered item transitions"
                        .into(),
                ));
            }
        }
        committed_device.validate().map_err(|error| {
            EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                "BACnet Server merged projection is invalid: {error:?}"
            ))
        })?;

        audit.extend(records);

        let next_projection_revision =
            previous_resource.revision.checked_add(1).ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet Server projection revision exhausted".into(),
                )
            })?;
        let previous_audit_revision = current
            .resources
            .get(&audit_id)
            .map(|resource| resource.revision)
            .unwrap_or(0);
        let next_audit_revision = previous_audit_revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Server write audit revision exhausted".into(),
            )
        })?;

        // Preserve every existing manifest resource (including lifecycle
        // audit and Station History) and replace only the projection/audit.
        let mut resources = current
            .resources
            .iter()
            .map(|(resource_id, resource)| ResourceSnapshot {
                resource_id: resource_id.clone(),
                revision: resource.revision,
                bytes: resource.bytes.clone(),
            })
            .collect::<Vec<_>>();
        let projection_bytes = serde_json::to_vec(&committed_device)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        let audit_bytes = serde_json::to_vec(&audit)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        let projection = resources
            .iter_mut()
            .find(|resource| resource.resource_id == projection_id)
            .expect("projection resource was resolved above");
        projection.revision = next_projection_revision;
        projection.bytes = projection_bytes;
        if let Some(audit_resource) = resources
            .iter_mut()
            .find(|resource| resource.resource_id == audit_id)
        {
            audit_resource.revision = next_audit_revision;
            audit_resource.bytes = audit_bytes;
        } else {
            resources.push(ResourceSnapshot {
                resource_id: audit_id,
                revision: next_audit_revision,
                bytes: audit_bytes,
            });
        }

        let transaction_id = format!("bws-{}", hex_id(request_id));
        match self
            .inner
            .commit(&transaction_id, Some(&current.transaction_id), resources)
        {
            Ok(_) => {}
            Err(TransactionStoreError::Conflict { .. }) if retry_attempt < 3 => {
                // A concurrent schedule/history/lifecycle transaction advanced
                // the manifest after our snapshot. Reload and revalidate the
                // same Station generation and target transition before retry.
                return self.commit_bacnet_server_write_attempt(
                    request_id,
                    expected_station_generation,
                    station_id,
                    principal_id,
                    lease_epoch,
                    peer_id,
                    candidate,
                    events,
                    retry_attempt + 1,
                );
            }
            Err(error) => {
                return Err(EngineeringSnapshotStoreError::Transaction(error));
            }
        }
        self.inner
            .load_transaction(&transaction_id)
            .map_err(EngineeringSnapshotStoreError::Transaction)
    }

    /// Load the persisted Station-owned BACnet Server export projection.
    pub fn load_bacnet_server_projection(
        &self,
        station_id: &str,
    ) -> Result<Option<BacnetServerDevice>, EngineeringSnapshotStoreError> {
        let Some(manifest) = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
        else {
            return Ok(None);
        };
        let resource_id = format!("bacnet-server.{}", hex_id(station_id));
        manifest
            .resources
            .get(&resource_id)
            .map(|resource| {
                serde_json::from_slice(&resource.bytes).map_err(|error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
                })
            })
            .transpose()
    }

    /// Read the durable BACnet Server lifecycle journal for one Station.
    /// The returned events are ordered by committed manifest generation.
    pub fn load_bacnet_server_lifecycle_audit(
        &self,
        station_id: &str,
    ) -> Result<Vec<BacnetObjectLifecycleAuditEvent>, EngineeringSnapshotStoreError> {
        if station_id.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet lifecycle audit Station ID is empty".into(),
            ));
        }
        let Some(manifest) = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
        else {
            return Ok(Vec::new());
        };
        let resource_id = format!("bacnet-server-audit.{}", hex_id(station_id));
        let Some(resource) = manifest.resources.get(&resource_id) else {
            return Ok(Vec::new());
        };
        let events: Vec<BacnetObjectLifecycleAuditEvent> = serde_json::from_slice(&resource.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if events
            .iter()
            .any(|event| event.station_id != station_id || event.outcome != "committed")
        {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "BACnet lifecycle audit contains an uncommitted or cross-Station event".into(),
            ));
        }
        Ok(events)
    }

    /// Recover the durable incoming BACnet Server WriteProperty audit ledger.
    pub fn load_bacnet_server_write_audit(
        &self,
        station_id: &str,
    ) -> Result<Vec<BacnetServerWriteAuditRecord>, EngineeringSnapshotStoreError> {
        if station_id.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet write audit Station ID is empty".into(),
            ));
        }
        let Some(manifest) = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
        else {
            return Ok(Vec::new());
        };
        let resource_id = format!("bacnet-server-write-audit.{}", hex_id(station_id));
        let Some(resource) = manifest.resources.get(&resource_id) else {
            return Ok(Vec::new());
        };
        let records: Vec<BacnetServerWriteAuditRecord> = serde_json::from_slice(&resource.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if records.iter().any(|record| {
            record.station_id != station_id
                || record.outcome != "committed"
                || record.request_id.trim().is_empty()
                || record.lease_epoch == 0
        }) {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "BACnet write audit contains an uncommitted or cross-Station record".into(),
            ));
        }
        Ok(records)
    }

    /// Resolve a previously committed BACnet WriteProperty APDU by its
    /// bounded idempotency key. The caller supplies the authenticated peer
    /// identity and decoded operation; a key collision with different content
    /// is an error, never a cache hit.
    // Replay identity is deliberately explicit: every field participates in collision checks.
    #[allow(clippy::too_many_arguments)]
    pub fn lookup_bacnet_server_write_replay(
        &self,
        request_id: &str,
        station_id: &str,
        station_generation: u64,
        principal_id: &str,
        peer_id: &str,
        point_id: &str,
        object: BacnetObjectId,
        property_id: u32,
        priority: u8,
        requested_value: &BacnetServerValue,
    ) -> Result<
        Option<(BacnetServerDevice, BacnetServerWriteAuditRecord)>,
        EngineeringSnapshotStoreError,
    > {
        if request_id.trim().is_empty()
            || station_id.trim().is_empty()
            || principal_id.trim().is_empty()
            || peer_id.trim().is_empty()
            || point_id.trim().is_empty()
            || station_generation == 0
            || !(1..=16).contains(&priority)
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet WriteProperty replay identity is invalid".into(),
            ));
        }
        let Some(manifest) = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
        else {
            return Ok(None);
        };
        let suffix = hex_id(station_id);
        let audit_id = format!("bacnet-server-write-audit.{suffix}");
        let Some(audit_resource) = manifest.resources.get(&audit_id) else {
            return Ok(None);
        };
        let records: Vec<BacnetServerWriteAuditRecord> =
            serde_json::from_slice(&audit_resource.bytes).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
        let Some(record) = records
            .into_iter()
            .find(|record| record.request_id == request_id)
        else {
            return Ok(None);
        };
        if record.station_id != station_id
            || record.station_generation != station_generation
            || record.principal_id != principal_id
            || record.peer_id != peer_id
            || record.point_id != point_id
            || record.object != object
            || record.property_id != property_id
            || record.priority != priority
            || record.requested_value != *requested_value
            || record.outcome != "committed"
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet WriteProperty replay key conflicts with the committed audit record".into(),
            ));
        }
        let projection_id = format!("bacnet-server.{suffix}");
        let projection_resource = manifest.resources.get(&projection_id).ok_or_else(|| {
            EngineeringSnapshotStoreError::CorruptSnapshot(
                "BACnet WriteProperty replay has no committed server projection".into(),
            )
        })?;
        let device: BacnetServerDevice = serde_json::from_slice(&projection_resource.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        device.validate().map_err(|error| {
            EngineeringSnapshotStoreError::CorruptSnapshot(format!(
                "BACnet WriteProperty replay projection is invalid: {error:?}"
            ))
        })?;
        Ok(Some((device, record)))
    }

    /// Load the Station History Manager from the currently committed manifest.
    /// Missing history state is initialized in memory for the current Station generation;
    /// it is not silently persisted until the caller commits it.
    pub fn load_station_history_manager(
        &self,
        station_id: &str,
    ) -> Result<StationHistoryManager, EngineeringSnapshotStoreError> {
        if station_id.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station History Manager Station ID is empty".into(),
            ));
        }
        let manifest = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station History Manager requires a committed Station snapshot".into(),
                )
            })?;
        let metadata_resource = manifest
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let metadata: EngineeringSnapshotMetadata =
            serde_json::from_slice(&metadata_resource.bytes).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
        if metadata.schema_version != SNAPSHOT_SCHEMA_VERSION || metadata.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "invalid snapshot metadata while loading Station History Manager".into(),
            ));
        }
        let resource_id = format!("station-history.{}", hex_id(station_id));
        let Some(resource) = manifest.resources.get(&resource_id) else {
            return StationHistoryManager::new(station_id, metadata.station_generation).map_err(
                |error| {
                    EngineeringSnapshotStoreError::CorruptSnapshot(format!(
                        "cannot initialize Station History Manager: {error:?}"
                    ))
                },
            );
        };
        let manager: StationHistoryManager = serde_json::from_slice(&resource.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if manager.schema_version != STATION_HISTORY_SCHEMA_VERSION
            || manager.station_id != station_id
            || manager.generation != metadata.station_generation
        {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "Station History Manager identity or generation does not match the committed Station".into(),
            ));
        }
        Ok(manager)
    }

    /// Persist the complete History catalog as one immutable manifest generation.
    /// The caller supplies the current manifest transaction ID as a CAS parent;
    /// a concurrent engineering or BACnet lifecycle commit therefore wins or
    /// rejects this write rather than losing either resource set.
    pub fn commit_station_history_manager(
        &self,
        transaction_id: &str,
        expected_parent_transaction: &str,
        manager: &StationHistoryManager,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if manager.station_id.trim().is_empty()
            || manager.schema_version != STATION_HISTORY_SCHEMA_VERSION
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid Station History Manager identity or schema".into(),
            ));
        }
        let current = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station History Manager commit requires an existing Station snapshot".into(),
                )
            })?;
        if current.transaction_id != expected_parent_transaction {
            return Err(EngineeringSnapshotStoreError::Transaction(
                TransactionStoreError::Conflict {
                    expected: Some(expected_parent_transaction.to_owned()),
                    actual: Some(current.transaction_id),
                },
            ));
        }
        let metadata_resource = current
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let metadata: EngineeringSnapshotMetadata =
            serde_json::from_slice(&metadata_resource.bytes).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
        if manager.generation != metadata.station_generation {
            return Err(EngineeringSnapshotStoreError::StationGenerationConflict {
                expected: metadata.station_generation,
                actual: manager.generation,
            });
        }
        // Validate round-trip and all internal identity/dependency invariants
        // before publishing. Deserialization alone is not sufficient.
        let encoded = serde_json::to_vec(manager)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        let decoded: StationHistoryManager = serde_json::from_slice(&encoded)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if decoded != *manager {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "Station History Manager round-trip mismatch".into(),
            ));
        }
        let resource_id = format!("station-history.{}", hex_id(&manager.station_id));
        let mut resources: Vec<ResourceSnapshot> = current
            .resources
            .values()
            .filter(|resource| resource.resource_id != resource_id)
            .cloned()
            .collect();
        resources.push(ResourceSnapshot {
            resource_id,
            revision: manager.generation.max(1),
            bytes: encoded,
        });
        self.inner
            .commit(transaction_id, Some(expected_parent_transaction), resources)
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        self.inner
            .load_transaction(transaction_id)
            .map_err(EngineeringSnapshotStoreError::Transaction)
    }

    /// Load the Niagara Schedule Manager catalog bound to one Station.
    /// An absent resource is an in-memory empty manager and is not persisted
    /// until the caller explicitly commits it.
    pub fn load_station_schedule_manager(
        &self,
        station_id: &str,
    ) -> Result<NiagaraScheduleManagerState, EngineeringSnapshotStoreError> {
        if station_id.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station Schedule Manager Station ID is empty".into(),
            ));
        }
        let manifest = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station Schedule Manager requires a committed Station snapshot".into(),
                )
            })?;
        let metadata_resource = manifest
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let metadata: EngineeringSnapshotMetadata =
            serde_json::from_slice(&metadata_resource.bytes).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
        if metadata.schema_version != SNAPSHOT_SCHEMA_VERSION || metadata.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "invalid snapshot metadata while loading Station Schedule Manager".into(),
            ));
        }
        let resource_id = format!("station-schedule.{}", hex_id(station_id));
        let Some(resource) = manifest.resources.get(&resource_id) else {
            return Ok(NiagaraScheduleManagerState::default());
        };
        let snapshot: StationScheduleManagerSnapshot = serde_json::from_slice(&resource.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if snapshot.station_id != station_id || snapshot.generation != metadata.station_generation {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "Station Schedule Manager identity or generation does not match the committed Station".into(),
            ));
        }
        snapshot.validate().map_err(|error| {
            EngineeringSnapshotStoreError::CorruptSnapshot(format!(
                "invalid committed Station Schedule Manager: {error:?}"
            ))
        })?;
        Ok(snapshot.manager)
    }

    /// Persist the entire Niagara Schedule Manager state in the same immutable
    /// manifest/CAS model as Station and History. Jobs are generation fenced;
    /// a stale job cannot be resurrected after a Station restart.
    pub fn commit_station_schedule_manager(
        &self,
        transaction_id: &str,
        expected_parent_transaction: &str,
        station_id: &str,
        manager: &NiagaraScheduleManagerState,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if transaction_id.trim().is_empty()
            || expected_parent_transaction.trim().is_empty()
            || station_id.trim().is_empty()
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station Schedule Manager transaction identity is empty".into(),
            ));
        }
        let current = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station Schedule Manager commit requires an existing Station snapshot".into(),
                )
            })?;
        if current.transaction_id != expected_parent_transaction {
            return Err(EngineeringSnapshotStoreError::Transaction(
                TransactionStoreError::Conflict {
                    expected: Some(expected_parent_transaction.to_owned()),
                    actual: Some(current.transaction_id),
                },
            ));
        }
        let metadata_resource = current
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let metadata: EngineeringSnapshotMetadata =
            serde_json::from_slice(&metadata_resource.bytes).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
        if metadata.schema_version != SNAPSHOT_SCHEMA_VERSION || metadata.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "invalid snapshot metadata while committing Station Schedule Manager".into(),
            ));
        }
        let snapshot = StationScheduleManagerSnapshot {
            schema_version: STATION_SCHEDULE_MANAGER_SCHEMA_VERSION,
            station_id: station_id.to_owned(),
            generation: metadata.station_generation,
            manager: manager.clone(),
        };
        snapshot.validate()?;
        let encoded = serde_json::to_vec(&snapshot)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        let decoded: StationScheduleManagerSnapshot = serde_json::from_slice(&encoded)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if decoded != snapshot {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "Station Schedule Manager round-trip mismatch".into(),
            ));
        }
        let resource_id = format!("station-schedule.{}", hex_id(station_id));
        let mut resources: Vec<ResourceSnapshot> = current
            .resources
            .values()
            .filter(|resource| resource.resource_id != resource_id)
            .cloned()
            .collect();
        resources.push(ResourceSnapshot {
            resource_id,
            revision: metadata.station_generation.max(1),
            bytes: encoded,
        });
        self.inner
            .commit(transaction_id, Some(expected_parent_transaction), resources)
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        self.inner
            .load_transaction(transaction_id)
            .map_err(EngineeringSnapshotStoreError::Transaction)
    }

    /// Load Niagara's alarm/event correlation buffer from the committed
    /// Station manifest. A missing resource yields an empty in-memory
    /// processor; it is persisted only by an explicit commit.
    pub fn load_station_bacnet_event_processor(
        &self,
        station_id: &str,
    ) -> Result<BacnetEventProcessor, EngineeringSnapshotStoreError> {
        if station_id.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station BACnet Event Processor Station ID is empty".into(),
            ));
        }
        let manifest = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station BACnet Event Processor requires a committed Station snapshot".into(),
                )
            })?;
        let metadata_resource = manifest
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let metadata: EngineeringSnapshotMetadata =
            serde_json::from_slice(&metadata_resource.bytes).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
        if metadata.schema_version != SNAPSHOT_SCHEMA_VERSION || metadata.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "invalid snapshot metadata while loading Station BACnet Event Processor".into(),
            ));
        }
        let resource_id = format!("station-bacnet-events.{}", hex_id(station_id));
        let Some(resource) = manifest.resources.get(&resource_id) else {
            return Ok(BacnetEventProcessor::default());
        };
        let snapshot: StationBacnetEventProcessorSnapshot = serde_json::from_slice(&resource.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if snapshot.station_id != station_id || snapshot.generation != metadata.station_generation {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "Station BACnet Event Processor identity or generation does not match the committed Station".into(),
            ));
        }
        snapshot.validate().map_err(|error| {
            EngineeringSnapshotStoreError::CorruptSnapshot(format!(
                "invalid committed Station BACnet Event Processor: {error:?}"
            ))
        })?;
        Ok(snapshot.processor)
    }

    /// Commit the complete Niagara alarm correlation/deduplication state
    /// using manifest CAS. This makes alarm transitions and ACK dispatch
    /// state restart-safe without persisting transient network addresses.
    pub fn commit_station_bacnet_event_processor(
        &self,
        transaction_id: &str,
        expected_parent_transaction: &str,
        station_id: &str,
        processor: &BacnetEventProcessor,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if transaction_id.trim().is_empty()
            || expected_parent_transaction.trim().is_empty()
            || station_id.trim().is_empty()
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station BACnet Event Processor transaction identity is empty".into(),
            ));
        }
        let current = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station BACnet Event Processor commit requires an existing Station snapshot"
                        .into(),
                )
            })?;
        if current.transaction_id != expected_parent_transaction {
            return Err(EngineeringSnapshotStoreError::Transaction(
                TransactionStoreError::Conflict {
                    expected: Some(expected_parent_transaction.to_owned()),
                    actual: Some(current.transaction_id),
                },
            ));
        }
        let metadata_resource = current
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let metadata: EngineeringSnapshotMetadata =
            serde_json::from_slice(&metadata_resource.bytes).map_err(|error| {
                EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string())
            })?;
        if metadata.schema_version != SNAPSHOT_SCHEMA_VERSION || metadata.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "invalid snapshot metadata while committing Station BACnet Event Processor".into(),
            ));
        }
        let snapshot = StationBacnetEventProcessorSnapshot {
            schema_version: STATION_BACNET_EVENT_PROCESSOR_SCHEMA_VERSION,
            station_id: station_id.to_owned(),
            generation: metadata.station_generation,
            processor: processor.clone(),
        };
        snapshot.validate()?;
        let encoded = serde_json::to_vec(&snapshot)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        let decoded: StationBacnetEventProcessorSnapshot = serde_json::from_slice(&encoded)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if decoded != snapshot {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "Station BACnet Event Processor round-trip mismatch".into(),
            ));
        }
        let resource_id = format!("station-bacnet-events.{}", hex_id(station_id));
        let mut resources: Vec<ResourceSnapshot> = current
            .resources
            .values()
            .filter(|resource| resource.resource_id != resource_id)
            .cloned()
            .collect();
        resources.push(ResourceSnapshot {
            resource_id,
            revision: metadata.station_generation.max(1),
            bytes: encoded,
        });
        self.inner
            .commit(transaction_id, Some(expected_parent_transaction), resources)
            .map_err(EngineeringSnapshotStoreError::Transaction)?;
        self.inner
            .load_transaction(transaction_id)
            .map_err(EngineeringSnapshotStoreError::Transaction)
    }

    /// Create a History owned by an existing Station and register it in the
    /// Station History Manager in one manifest transaction. The Point must
    /// already belong to that Station; arbitrary or cross-Station point IDs
    /// are rejected. The parent transaction is a CAS fence against concurrent
    /// engineering, History, or BACnet Creator writes.
    pub fn create_station_history(
        &self,
        transaction_id: &str,
        expected_parent_transaction: &str,
        station_id: &str,
        history_id: &str,
        point_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<(TransactionManifest, StationHistoryDescriptor), EngineeringSnapshotStoreError>
    {
        if transaction_id.trim().is_empty()
            || expected_parent_transaction.trim().is_empty()
            || station_id.trim().is_empty()
            || history_id.trim().is_empty()
            || point_id.trim().is_empty()
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station History creation identity is incomplete".into(),
            ));
        }
        let (current_transaction, snapshot, _actor) =
            self.load_current(registry)?.ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Station History creation requires a committed Station".into(),
                )
            })?;
        if current_transaction != expected_parent_transaction {
            return Err(EngineeringSnapshotStoreError::Transaction(
                TransactionStoreError::Conflict {
                    expected: Some(expected_parent_transaction.to_owned()),
                    actual: Some(current_transaction),
                },
            ));
        }
        let station_exists = snapshot
            .stations
            .iter()
            .flat_map(|document| document.stations.iter())
            .any(|station| station.id == station_id);
        if !station_exists {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station History target Station does not exist in the committed snapshot".into(),
            ));
        }
        let point_exists = snapshot
            .stations
            .iter()
            .flat_map(|document| document.stations.iter())
            .find(|station| station.id == station_id)
            .is_some_and(|station| station.points.iter().any(|point| point.id == point_id));
        if !point_exists {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station History target Point does not belong to the target Station".into(),
            ));
        }
        let generation = self.load_current_station_generation()?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("Station generation is missing".into())
        })?;
        let mut manager = self.load_station_history_manager(station_id)?;
        if manager.generation != generation {
            return Err(EngineeringSnapshotStoreError::StationGenerationConflict {
                expected: generation,
                actual: manager.generation,
            });
        }
        let descriptor = StationHistoryDescriptor {
            history_id: history_id.to_owned(),
            point_id: point_id.to_owned(),
            generation,
            revision: 1,
            enabled: true,
        };
        manager.register(descriptor.clone()).map_err(|error| {
            EngineeringSnapshotStoreError::InvalidSnapshot(format!(
                "Station History registration rejected: {error:?}"
            ))
        })?;
        let manifest = self.commit_station_history_manager(
            transaction_id,
            expected_parent_transaction,
            &manager,
        )?;
        let recovered = self.load_station_history_manager(station_id)?;
        if recovered.histories().get(history_id) != Some(&descriptor) {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "Station History registration did not survive committed reload".into(),
            ));
        }
        Ok((manifest, descriptor))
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

    /// Load the canonical snapshot and its fencing generation from one
    /// manifest read. Callers performing network-side mutations must use this
    /// tuple so a concurrent commit cannot pair stale configuration with a
    /// newer generation number.
    pub fn load_current_with_station_generation(
        &self,
        registry: &BlockTypeRegistry,
    ) -> Result<
        Option<(String, EngineeringConfigurationSnapshot, String, u64)>,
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
        let resource = manifest
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let metadata: EngineeringSnapshotMetadata = serde_json::from_slice(&resource.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if metadata.schema_version != SNAPSHOT_SCHEMA_VERSION || metadata.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "invalid snapshot metadata".into(),
            ));
        }
        Ok(Some((
            manifest.transaction_id,
            snapshot,
            metadata.actor,
            metadata.station_generation,
        )))
    }

    /// Return the monotonic Station fencing generation from the same
    /// committed manifest as the engineering snapshot.
    pub fn load_current_station_generation(
        &self,
    ) -> Result<Option<u64>, EngineeringSnapshotStoreError> {
        let Some(manifest) = self
            .inner
            .load_current()
            .map_err(EngineeringSnapshotStoreError::Transaction)?
        else {
            return Ok(None);
        };
        let resource = manifest
            .resources
            .get("metadata")
            .ok_or_else(|| EngineeringSnapshotStoreError::MissingResource("metadata".into()))?;
        let metadata: EngineeringSnapshotMetadata = serde_json::from_slice(&resource.bytes)
            .map_err(|error| EngineeringSnapshotStoreError::CorruptSnapshot(error.to_string()))?;
        if metadata.schema_version != SNAPSHOT_SCHEMA_VERSION || metadata.actor.trim().is_empty() {
            return Err(EngineeringSnapshotStoreError::CorruptSnapshot(
                "invalid snapshot metadata".into(),
            ));
        }
        Ok(Some(metadata.station_generation))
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
                    station: station.clone(),
                    driver_catalog: station_document.driver_catalog.clone(),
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
            || batch.observations.len() > MAX_DISCOVERY_INBOX_OBSERVATIONS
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
                || document
                    .discovery_inbox
                    .iter()
                    .any(|existing| existing.id == observation.id)
            {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "discovery observation has wrong source/protocol or duplicate identity".into(),
                ));
            }
        }
        document
            .discovery_inbox
            .extend(batch.observations.iter().cloned());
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

    /// Delete one Station-owned Schedule (17) or Calendar (6) and publish
    /// the complete engineering snapshot atomically. Calendar deletion is
    /// refused while any Station Schedule exception references that Calendar.
    pub fn delete_bacnet_schedule_calendar(
        &self,
        transaction_id: &str,
        request: &BacnetScheduleCalendarDeletion,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty()
            || transaction_id.trim().is_empty()
            || !matches!(request.object_type, 6 | 17)
            || request.object_instance > 4_194_302
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid BACnet Schedule/Calendar deletion request".into(),
            ));
        }
        let (generation, mut snapshot, _) = self.load_current(registry)?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "no committed engineering generation".into(),
            )
        })?;
        if generation != request.expected_generation || snapshot.project.id != request.project_id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet object deletion generation or project scope conflict".into(),
            ));
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == request.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet object deletion application not found".into(),
                )
            })?;
        if application.revision != request.expected_application_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet object deletion application revision conflict".into(),
            ));
        }
        let document = snapshot
            .stations
            .iter_mut()
            .find(|item| item.application_id == request.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet object deletion Station document not found".into(),
                )
            })?;
        if document.project_id != request.project_id
            || document.revision != request.expected_document_revision
            || document.application_revision != request.expected_application_revision
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet object deletion Station document scope or revision conflict".into(),
            ));
        }
        let original_document = document.clone();
        let station = document
            .stations
            .iter_mut()
            .find(|item| item.id == request.station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet object deletion Station not found".into(),
                )
            })?;
        if station.revision != request.expected_station_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet object deletion Station revision conflict".into(),
            ));
        }
        let driver = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .find(|item| item.id == request.driver_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet object deletion driver does not belong to Station".into(),
                )
            })?;
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet object deletion driver manifest not found".into(),
                )
            })?;
        if manifest.protocol.0 != "bacnet" {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet object deletion requires a BACnet driver".into(),
            ));
        }
        let device = driver
            .devices
            .iter()
            .find(|item| item.id == request.device_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "BACnet object deletion Device does not belong to selected driver".into(),
                )
            })?;
        let configured_instance = bacnet_device_instance_from_protocol_address(
            &device.protocol_address,
        )
        .ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "configured BACnet Device Instance is invalid".into(),
            )
        })?;
        if configured_instance != request.device_instance {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet object deletion Device Instance mismatch".into(),
            ));
        }

        let removed = match request.object_type {
            6 => {
                let referenced = station.bacnet_schedules.iter().any(|schedule| {
                    schedule.driver_id == request.driver_id
                        && schedule.device_id == request.device_id
                        && schedule.device_instance == request.device_instance
                        && (schedule.exception_events.iter().any(|event| {
                            let Some(period) = event.get("period") else {
                                return false;
                            };
                            if period.get("kind").and_then(serde_json::Value::as_str)
                                != Some("calendar_reference")
                            {
                                return false;
                            }
                            let Some(reference) = period.get("value") else {
                                return false;
                            };
                            reference
                                .get("object_type")
                                .and_then(serde_json::Value::as_u64)
                                == Some(6)
                                && reference
                                    .get("instance")
                                    .and_then(serde_json::Value::as_u64)
                                    == Some(u64::from(request.object_instance))
                        }) || schedule.reference_list.as_ref().is_some_and(|references| {
                            bacnet_reference_list_contains_object(
                                references,
                                6,
                                request.object_instance,
                            )
                        }))
                });
                if referenced {
                    return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                        "Calendar is referenced by a Schedule exception and cannot be deleted"
                            .into(),
                    ));
                }
                let before = station.bacnet_calendars.len();
                station.bacnet_calendars.retain(|item| {
                    !(item.driver_id == request.driver_id
                        && item.device_id == request.device_id
                        && item.device_instance == request.device_instance
                        && item.object_instance == request.object_instance)
                });
                station.bacnet_calendars.len() != before
            }
            17 => {
                let before = station.bacnet_schedules.len();
                station.bacnet_schedules.retain(|item| {
                    !(item.driver_id == request.driver_id
                        && item.device_id == request.device_id
                        && item.device_instance == request.device_instance
                        && item.object_instance == request.object_instance)
                });
                station.bacnet_schedules.len() != before
            }
            _ => false,
        };
        if !removed {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "BACnet Schedule/Calendar object not found in the selected Station Device".into(),
            ));
        }
        station.revision = station.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot("Station revision exhausted".into())
        })?;
        document.revision = document.revision.checked_add(1).ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "Station document revision exhausted".into(),
            )
        })?;
        let committed_station_revision = station.revision;
        let committed_document_revision = document.revision;
        // Station and binding documents form one engineering generation.
        // Advance the binding fence with the Station mutation so the tree/FBD
        // compiler cannot consume bindings from the previous Station revision.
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
                expected_document_revision: request.expected_document_revision,
                expected_station_revision: request.expected_station_revision,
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

    /// Import a selected Schedule after its complete detail page has been
    /// read. The operation is Station-scoped, revision-fenced and refuses to
    /// overwrite an existing BACnet object silently.
    pub fn accept_bacnet_schedule(
        &self,
        transaction_id: &str,
        request: &BacnetScheduleAcceptance,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        self.accept_bacnet_schedule_calendar_batch(
            transaction_id,
            &BacnetScheduleCalendarAcceptanceBatch {
                project_id: request.project_id.clone(),
                application_id: request.application_id.clone(),
                station_id: request.station_id.clone(),
                driver_id: request.driver_id.clone(),
                device_id: request.device_id.clone(),
                expected_generation: request.expected_generation.clone(),
                expected_application_revision: request.expected_application_revision,
                expected_document_revision: request.expected_document_revision,
                expected_station_revision: request.expected_station_revision,
                calendars: Vec::new(),
                schedules: vec![request.schedule.clone()],
            },
            actor,
            registry,
        )
    }

    /// Atomically promote a complete set of Schedule and Calendar Learn rows.
    /// A Schedule exception CalendarReference must resolve by ObjectIdentifier
    /// on the same configured BACnet Device before the Station is committed.
    pub fn accept_bacnet_schedule_calendar_batch(
        &self,
        transaction_id: &str,
        request: &BacnetScheduleCalendarAcceptanceBatch,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<TransactionManifest, EngineeringSnapshotStoreError> {
        if actor.trim().is_empty()
            || transaction_id.trim().is_empty()
            || (request.calendars.is_empty() && request.schedules.is_empty())
            || request.calendars.len() > 512
            || request.schedules.len() > 512
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "invalid BACnet Schedule/Calendar import batch".into(),
            ));
        }
        let (generation, mut snapshot, _) = self.load_current(registry)?.ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "no committed engineering generation".into(),
            )
        })?;
        if generation != request.expected_generation || snapshot.project.id != request.project_id {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule/Calendar import generation or project scope conflict".into(),
            ));
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == request.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule/Calendar import application not found".into(),
                )
            })?;
        if application.revision != request.expected_application_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule/Calendar import application revision conflict".into(),
            ));
        }
        let document = snapshot
            .stations
            .iter_mut()
            .find(|item| item.application_id == request.application_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule/Calendar import Station document not found".into(),
                )
            })?;
        if document.project_id != request.project_id
            || document.revision != request.expected_document_revision
            || document.application_revision != request.expected_application_revision
        {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule/Calendar import Station document scope or revision conflict".into(),
            ));
        }
        let original_document = document.clone();
        let station = document
            .stations
            .iter_mut()
            .find(|item| item.id == request.station_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule/Calendar import Station not found".into(),
                )
            })?;
        if station.revision != request.expected_station_revision {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule/Calendar import Station revision conflict".into(),
            ));
        }
        let driver = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .find(|driver| driver.id == request.driver_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule/Calendar import driver does not belong to Station".into(),
                )
            })?;
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule/Calendar import driver manifest not found".into(),
                )
            })?;
        if manifest.protocol.0 != "bacnet" {
            return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                "Schedule/Calendar import requires a BACnet driver".into(),
            ));
        }
        let device = driver
            .devices
            .iter()
            .find(|device| device.id == request.device_id)
            .ok_or_else(|| {
                EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule/Calendar import Device does not belong to selected driver".into(),
                )
            })?;
        let configured_instance = bacnet_device_instance_from_protocol_address(
            &device.protocol_address,
        )
        .ok_or_else(|| {
            EngineeringSnapshotStoreError::InvalidSnapshot(
                "configured BACnet Device Instance is invalid".into(),
            )
        })?;

        let mut identities = BTreeSet::new();
        for existing in &station.bacnet_calendars {
            identities.insert((existing.device_instance, 6u32, existing.object_instance));
        }
        for existing in &station.bacnet_schedules {
            identities.insert((existing.device_instance, 17u32, existing.object_instance));
        }
        let mut ids = BTreeSet::new();
        for calendar in &request.calendars {
            if calendar.origin != BacnetCalendarOrigin::DeviceImport
                || calendar.driver_id != request.driver_id
                || calendar.device_id != request.device_id
                || calendar.device_instance != configured_instance
                || calendar.object_instance > 4_194_302
                || !identities.insert((calendar.device_instance, 6u32, calendar.object_instance))
                || !ids.insert(calendar.id.as_str())
                || station
                    .bacnet_calendars
                    .iter()
                    .any(|item| item.id == calendar.id)
                || station
                    .bacnet_schedules
                    .iter()
                    .any(|item| item.id == calendar.id)
            {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Calendar candidate identity, Device scope, or duplicate check failed".into(),
                ));
            }
        }
        for schedule in &request.schedules {
            if schedule.origin != BacnetScheduleOrigin::DeviceImport
                || schedule.driver_id != request.driver_id
                || schedule.device_id != request.device_id
                || schedule.device_instance != configured_instance
                || schedule.object_instance > 4_194_302
                || !identities.insert((schedule.device_instance, 17u32, schedule.object_instance))
                || !ids.insert(schedule.id.as_str())
                || station
                    .bacnet_calendars
                    .iter()
                    .any(|item| item.id == schedule.id)
                || station
                    .bacnet_schedules
                    .iter()
                    .any(|item| item.id == schedule.id)
            {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule candidate identity, Device scope, or duplicate check failed".into(),
                ));
            }
        }
        let calendar_identities = station
            .bacnet_calendars
            .iter()
            .map(|item| {
                (
                    item.driver_id.clone(),
                    item.device_id.clone(),
                    item.object_instance,
                )
            })
            .chain(request.calendars.iter().map(|item| {
                (
                    item.driver_id.clone(),
                    item.device_id.clone(),
                    item.object_instance,
                )
            }))
            .collect::<BTreeSet<_>>();
        for schedule in &request.schedules {
            for event in &schedule.exception_events {
                let Some(period) = event.get("period") else {
                    continue;
                };
                if period.get("kind").and_then(serde_json::Value::as_str)
                    != Some("calendar_reference")
                {
                    continue;
                }
                let Some(reference) = period.get("value") else {
                    return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                        "Schedule exception has an incomplete CalendarReference".into(),
                    ));
                };
                let object_type = reference
                    .get("object_type")
                    .and_then(serde_json::Value::as_u64);
                let instance = reference
                    .get("instance")
                    .and_then(serde_json::Value::as_u64);
                let calendar_instance = instance.and_then(|value| u32::try_from(value).ok());
                if object_type != Some(6)
                    || calendar_instance.is_none_or(|value| value > 4_194_302)
                    || !calendar_identities.contains(&(
                        schedule.driver_id.clone(),
                        schedule.device_id.clone(),
                        calendar_instance.unwrap_or(u32::MAX),
                    ))
                {
                    return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                        "Schedule CalendarReference does not resolve on the same Device".into(),
                    ));
                }
            }
            if schedule.reference_list.as_ref().is_some_and(|references| {
                !bacnet_reference_list_calendar_references_resolve(
                    references,
                    &schedule.driver_id,
                    &schedule.device_id,
                    &calendar_identities,
                )
            }) {
                return Err(EngineeringSnapshotStoreError::InvalidSnapshot(
                    "Schedule referenceList Calendar reference does not resolve on the same Device"
                        .into(),
                ));
            }
        }

        station
            .bacnet_calendars
            .extend(request.calendars.iter().cloned());
        station
            .bacnet_schedules
            .extend(request.schedules.iter().cloned());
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
                || !physical_candidate_access_matches_protocol(&batch.protocol, candidate)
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
                direction: match candidate.access {
                    PointAccess::ReadOnly => PointDirection::Input,
                    PointAccess::WriteOnly => PointDirection::Output,
                    PointAccess::ReadWrite => PointDirection::Bidirectional,
                },
                access: candidate.access,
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
    station_generation: u64,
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
                station_generation,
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
    encode_snapshot(&snapshot, "store-read-validation", registry, 0)?;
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
    use crate::bacnet_server_contract::BacnetPriority;
    use crate::point_binding_store::FbdPointBinding;
    use crate::project_model::{Application, ApplicationKind, ExecutionTarget};
    use crate::station_model::{
        BacnetSchedule, BacnetScheduleValueKind, Device, DriverInstance, DriverManifest, Network,
        NetworkKind, Point, PointAccess, PointDirection, PointOwner, PointValueType, ProtocolId,
        QualitySemantics, ScalarType as StationScalar, Station, TransportBinding, TransportKind,
        UnitDimension, STATION_MODEL_SCHEMA_VERSION,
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
            bacnet_proxy: None,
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
                interlocks: vec![],
                bacnet_schedules: vec![],
                bacnet_calendars: vec![],
                bacnet_notification_classes: vec![],
                bacnet_event_enrollments: vec![],
                bacnet_trend_logs: vec![],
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
            configuration: None,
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
                protocol_configuration: Some(
                    crate::driver_protocol_config::DriverProtocolConfiguration::Unconfigured {
                        protocol_id: "modbus".into(),
                        transport: crate::station_model::TransportKind::Ip,
                    },
                ),
                bacnet_ports: vec![],
                devices: vec![Device {
                    id: "device-1".into(),
                    name: "Simulator".into(),
                    revision: 1,
                    protocol_address: "127.0.0.1:5020/unit/1".into(),
                    port_id: None,
                    origin: crate::station_model::DeviceOrigin::Unknown,
                    verified_identity: None,
                }],
            }],
        });
    }

    fn add_bacnet_device(snapshot: &mut EngineeringConfigurationSnapshot) {
        let document = &mut snapshot.stations[0];
        document.driver_catalog.push(DriverManifest {
            id: "bacnet-ip".into(),
            version: 1,
            protocol: ProtocolId("bacnet".into()),
            supported_transports: vec![TransportKind::Ip],
        });
        document.stations[0].networks.push(Network {
            id: "bacnet-network".into(),
            name: "BACnet/IP".into(),
            revision: 1,
            kind: NetworkKind::Ip,
            configuration: None,
            drivers: vec![DriverInstance {
                id: "bacnet-driver".into(),
                name: "BACnet/IP".into(),
                revision: 1,
                manifest_id: "bacnet-ip".into(),
                manifest_version: 1,
                transport: TransportBinding::Ip {
                    host: "192.0.2.10".into(),
                    port: 47808,
                },
                protocol_configuration: Some(
                    crate::driver_protocol_config::DriverProtocolConfiguration::Unconfigured {
                        protocol_id: "bacnet".into(),
                        transport: crate::station_model::TransportKind::Ip,
                    },
                ),
                bacnet_ports: vec![],
                devices: vec![Device {
                    id: "bacnet-device".into(),
                    name: "BACnet Device 1001".into(),
                    revision: 1,
                    protocol_address: "192.0.2.10:47808/device-instance/1001".into(),
                    port_id: None,
                    origin: crate::station_model::DeviceOrigin::Unknown,
                    verified_identity: None,
                }],
            }],
        });
    }

    fn bacnet_acceptance(generation: &str) -> PhysicalPointAcceptanceBatch {
        PhysicalPointAcceptanceBatch {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            network_id: "bacnet-network".into(),
            driver_id: "bacnet-driver".into(),
            device_id: "bacnet-device".into(),
            device_protocol_address: "192.0.2.10:47808/device-instance/1001".into(),
            protocol: "bacnet".into(),
            expected_generation: generation.into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
            points: vec![PhysicalPointCandidate {
                id: "bacnet.ai.7".into(),
                name: "Supply Air Temperature".into(),
                value_type: PointValueType {
                    scalar: StationScalar::F64,
                    dimension: UnitDimension::Temperature,
                    unit_code: "degC".into(),
                },
                source_binding: "bacnet://device/1001/object/0:7/property/85".into(),
                quality_semantics: QualitySemantics::ReportedBySource,
                access: PointAccess::ReadOnly,
                bacnet_priority_array_verified: false,
                bacnet_proxy: Some(BacnetProxyExt {
                    device_instance: 1001,
                    object_type: 0,
                    object_instance: 7,
                    property_id: 85,
                    array_index: None,
                    write_priority: 16,
                    enabled: false,
                    tuning_policy_name: Some("SlowPoll".into()),
                    asn_type: Some(4),
                    facets: Some(serde_json::json!({"units":"degC","precision":1})),
                    device_facets: Some(
                        serde_json::json!([{"property_id":117,"value":"degreesCelsius"}]),
                    ),
                    conversion: None,
                    description: Some("Supply air temperature".into()),
                    niagara_type: Some("BNumericPoint".into()),
                    property_name: Some("Present_Value".into()),
                }),
            }],
        }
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
                source_binding: "holding_register:40001".into(),
                quality_semantics: QualitySemantics::ReportedBySource,
                access: PointAccess::ReadOnly,
                bacnet_priority_array_verified: false,
                bacnet_proxy: None,
            }],
        }
    }

    #[test]
    fn bacnet_physical_candidate_requires_matching_typed_proxy_binding() {
        let proxy = BacnetProxyExt {
            device_instance: 1001,
            object_type: 0,
            object_instance: 7,
            property_id: 85,
            array_index: None,
            write_priority: 16,
            enabled: true,
            tuning_policy_name: None,
            asn_type: None,
            facets: None,
            device_facets: None,
            conversion: None,
            description: None,
            niagara_type: None,
            property_name: None,
        };
        let mut candidate = PhysicalPointCandidate {
            id: "bacnet.ai.7".into(),
            name: "Supply Air Temperature".into(),
            value_type: PointValueType {
                scalar: StationScalar::F64,
                dimension: UnitDimension::Temperature,
                unit_code: "degC".into(),
            },
            source_binding: "bacnet://device/1001/object/0:7/property/85".into(),
            quality_semantics: QualitySemantics::ReportedBySource,
            access: PointAccess::ReadOnly,
            bacnet_priority_array_verified: false,
            bacnet_proxy: Some(proxy.clone()),
        };
        assert!(physical_candidate_binding_matches_protocol(
            "bacnet", &candidate
        ));

        candidate.source_binding.push_str("/array/0");
        assert!(!physical_candidate_binding_matches_protocol(
            "bacnet", &candidate
        ));
        candidate.source_binding = "bacnet://device/1001/object/0:7/property/85".into();
        candidate.bacnet_proxy = None;
        assert!(!physical_candidate_binding_matches_protocol(
            "bacnet", &candidate
        ));

        candidate.bacnet_proxy = Some(proxy);
        assert!(!physical_candidate_binding_matches_protocol(
            "modbus_tcp",
            &candidate
        ));
    }

    #[test]
    fn canonical_store_rejects_unverified_or_unsupported_bacnet_writable_access() {
        let mut candidate = bacnet_acceptance("generation-1").points.remove(0);
        candidate.access = PointAccess::ReadWrite;
        candidate.bacnet_priority_array_verified = false;

        // Read-only BACnet inputs may reference any supported property/object.
        candidate.bacnet_proxy.as_mut().unwrap().object_type = 0;
        assert!(!physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));

        // Even a structurally valid AO/AV write remains blocked without live probe evidence.
        candidate.bacnet_proxy.as_mut().unwrap().object_type = 1;
        candidate.value_type.scalar = StationScalar::F64;
        assert!(!physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));
        candidate.bacnet_priority_array_verified = true;
        assert!(physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));

        // AO/AV Present_Value supports numeric scalar writes.
        candidate.bacnet_proxy.as_mut().unwrap().object_type = 1;
        candidate.value_type.scalar = StationScalar::F64;
        assert!(physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));

        // Binary objects require Boolean, and multi-state requires an integer state.
        candidate.bacnet_proxy.as_mut().unwrap().object_type = 4;
        assert!(!physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));
        candidate.value_type.scalar = StationScalar::Bool;
        assert!(physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));
        candidate.bacnet_proxy.as_mut().unwrap().object_type = 14;
        assert!(!physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));
        candidate.value_type.scalar = StationScalar::U32;
        assert!(physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));

        // No array element, non-Present_Value property, or WriteOnly bypass.
        candidate.bacnet_proxy.as_mut().unwrap().array_index = Some(1);
        assert!(!physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));
        candidate.bacnet_proxy.as_mut().unwrap().array_index = None;
        candidate.bacnet_proxy.as_mut().unwrap().property_id = 117;
        assert!(!physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));
        candidate.bacnet_proxy.as_mut().unwrap().property_id = 85;
        candidate.access = PointAccess::WriteOnly;
        assert!(!physical_candidate_access_matches_protocol(
            "bacnet", &candidate
        ));

        // The BACnet ProxyExt cannot be smuggled into another protocol's store path.
        candidate.access = PointAccess::ReadOnly;
        candidate.bacnet_priority_array_verified = false;
        assert!(!physical_candidate_access_matches_protocol(
            "modbus_tcp",
            &candidate
        ));
    }

    #[test]
    fn accepts_bacnet_point_with_proxy_ext_and_rejects_duplicate_object_binding() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_bacnet_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();

        // The store itself must reject a forged Writable access claim;
        // the API's live Priority_Array probe is not the storage trust boundary.
        let mut forged = bacnet_acceptance("generation-1");
        forged.points[0].access = PointAccess::ReadWrite;
        assert!(store
            .accept_physical_input_points("forged-writable", &forged, "engineer", &registry,)
            .is_err());
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-1"
        );

        let committed = store
            .accept_physical_input_points(
                "generation-2",
                &bacnet_acceptance("generation-1"),
                "engineer",
                &registry,
            )
            .unwrap();
        assert_eq!(committed.transaction_id, "generation-2");

        let (generation, loaded, _) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-2");
        let point = loaded.stations[0].stations[0]
            .points
            .iter()
            .find(|point| point.id == "bacnet.ai.7")
            .unwrap();
        assert_eq!(point.access, PointAccess::ReadOnly);
        assert_eq!(
            point.bacnet_proxy,
            Some(BacnetProxyExt {
                device_instance: 1001,
                object_type: 0,
                object_instance: 7,
                property_id: 85,
                array_index: None,
                write_priority: 16,
                enabled: false,
                tuning_policy_name: Some("SlowPoll".into()),
                asn_type: Some(4),
                facets: Some(serde_json::json!({"units":"degC","precision":1})),
                device_facets: Some(
                    serde_json::json!([{"property_id":117,"value":"degreesCelsius"}])
                ),
                conversion: None,
                description: Some("Supply air temperature".into()),
                niagara_type: Some("BNumericPoint".into()),
                property_name: Some("Present_Value".into()),
            })
        );

        let mut duplicate = bacnet_acceptance("generation-2");
        duplicate.expected_document_revision = 2;
        duplicate.expected_station_revision = 2;
        duplicate.points[0].id = "bacnet.ai.7.duplicate".into();
        // Niagara identity excludes write priority; changing it must not
        // create a second point for the same Object/Property/Array Index.
        duplicate.points[0]
            .bacnet_proxy
            .as_mut()
            .unwrap()
            .write_priority = 15;
        assert!(store
            .accept_physical_input_points("generation-3", &duplicate, "engineer", &registry)
            .is_err());
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-2"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn imports_bacnet_schedule_into_station_with_generation_fencing() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_bacnet_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();
        let request = BacnetScheduleAcceptance {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "bacnet-driver".into(),
            device_id: "bacnet-device".into(),
            expected_generation: "generation-1".into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
            schedule: BacnetSchedule {
                id: "bacnet.schedule.7".into(),
                origin: BacnetScheduleOrigin::DeviceImport,
                name: "Occupied Schedule".into(),
                revision: 1,
                driver_id: "bacnet-driver".into(),
                device_id: "bacnet-device".into(),
                device_instance: 1001,
                object_instance: 7,
                protocol_revision: 4,
                value_kind: BacnetScheduleValueKind::Boolean,
                schedule_default: Some(serde_json::json!({
                    "value_type": "boolean",
                    "value": false
                })),
                present_value: None,
                weekly_schedule: Some(serde_json::json!({
                    "value_type": "weekly_schedule",
                    "value": []
                })),
                exception_count: 0,
                exception_events: vec![],
                reference_list: None,
                wire_program: None,
            },
        };
        let committed = store
            .accept_bacnet_schedule("generation-2", &request, "engineer", &registry)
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
        assert_eq!(station.bacnet_schedules, vec![request.schedule.clone()]);

        let mut duplicate = request;
        duplicate.expected_generation = "generation-2".into();
        duplicate.expected_document_revision = 2;
        duplicate.expected_station_revision = 2;
        assert!(store
            .accept_bacnet_schedule("generation-3", &duplicate, "engineer", &registry)
            .is_err());
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-2"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn imports_calendar_and_referencing_schedule_as_one_atomic_station_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_bacnet_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();

        let calendar = BacnetCalendar {
            id: "bacnet.calendar.4".into(),
            origin: BacnetCalendarOrigin::DeviceImport,
            name: "Holiday Calendar".into(),
            revision: 1,
            driver_id: "bacnet-driver".into(),
            device_id: "bacnet-device".into(),
            device_instance: 1001,
            object_instance: 4,
            description: Some("Site holidays".into()),
            entries: vec![serde_json::json!({
                "value_type": "calendar_entry",
                "value": {
                    "kind": "date",
                    "value": {"year": 255, "month": 12, "day": 25, "weekday": 255}
                }
            })],
        };
        let schedule = BacnetSchedule {
            id: "bacnet.schedule.7".into(),
            origin: BacnetScheduleOrigin::DeviceImport,
            name: "Occupied Schedule".into(),
            revision: 1,
            driver_id: "bacnet-driver".into(),
            device_id: "bacnet-device".into(),
            device_instance: 1001,
            object_instance: 7,
            protocol_revision: 4,
            value_kind: BacnetScheduleValueKind::Boolean,
            schedule_default: Some(serde_json::json!({
                "value_type": "boolean", "value": false
            })),
            present_value: None,
            weekly_schedule: Some(serde_json::json!({
                "value_type": "weekly_schedule", "value": []
            })),
            exception_count: 1,
            exception_events: vec![],
            reference_list: Some(serde_json::json!([
                {"object_type": 6, "instance": 4}
            ])),
            wire_program: None,
        };
        let batch = BacnetScheduleCalendarAcceptanceBatch {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "bacnet-driver".into(),
            device_id: "bacnet-device".into(),
            expected_generation: "generation-1".into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
            calendars: vec![calendar.clone()],
            schedules: vec![schedule.clone()],
        };

        // A Schedule with a CalendarReference cannot be committed without
        // the referenced Calendar in the same Device scope.
        let mut missing_calendar = batch.clone();
        missing_calendar.calendars.clear();
        assert!(store
            .accept_bacnet_schedule_calendar_batch(
                "generation-invalid",
                &missing_calendar,
                "engineer",
                &registry,
            )
            .is_err());
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-1"
        );
        let mut wrong_origin = batch.clone();
        wrong_origin.schedules[0].origin = BacnetScheduleOrigin::StationExport;
        assert!(store
            .accept_bacnet_schedule_calendar_batch(
                "generation-invalid-origin",
                &wrong_origin,
                "engineer",
                &registry,
            )
            .is_err());

        store
            .accept_bacnet_schedule_calendar_batch("generation-2", &batch, "engineer", &registry)
            .unwrap();
        let (generation, loaded, actor) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-2");
        assert_eq!(actor, "engineer");
        let station = &loaded.stations[0].stations[0];
        assert_eq!(station.bacnet_calendars, vec![calendar]);
        assert_eq!(station.bacnet_schedules, vec![schedule]);
        assert_eq!(station.revision, 2);
        assert_eq!(loaded.stations[0].revision, 2);
        fs::remove_dir_all(root).unwrap();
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
        assert_eq!(
            point.owner,
            PointOwner::Physical {
                network_id: "network-1".into(),
                driver_id: "driver-1".into(),
                device_id: "device-1".into(),
                source_binding: "holding_register:40001".into(),
            }
        );

        let tree = crate::engineering_tree_service::EngineeringTreeReadService::new_transactional(
            store.clone(),
            registry.clone(),
        );
        let page = tree
            .children(
                "p",
                &crate::tree_api::TreeQuery {
                    parent_id:
                        "application/a/station/s/networks/network/network-1/driver/driver-1/device/device-1"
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
                port_id: None,
                origin: crate::station_model::DeviceOrigin::Unknown,
                observed_at_unix_ms: 1_800_000_000_000,
                confidence_basis_points: 10_000,
                identity_evidence: vec![],
            }],
        };
        store
            .record_discovery_observations("generation-2", &batch, "engineer", &registry)
            .unwrap();
        let (generation, loaded, _) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-2");
        assert_eq!(loaded.stations[0].discovery_inbox.len(), 1);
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
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();

        let observation = DiscoveryObservation {
            id: "scan-device-1".into(),
            source_driver_id: "driver-1".into(),
            protocol: ProtocolId("modbus".into()),
            protocol_address: "127.0.0.1:5020/unit/7".into(),
            port_id: None,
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
                port_id: None,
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
            port_id: None,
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
    #[test]
    fn bacnet_server_lifecycle_projection_and_audit_commit_atomically_with_station_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_bacnet_device(&mut snapshot);
        let original_document_revision = snapshot.stations[0].revision;
        let original_station_revision = snapshot.stations[0].stations[0].revision;
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();

        let mut candidate = BacnetServerDevice {
            device_instance: 1001,
            object_name: "AVIC-Station".into(),
            vendor_identifier: 999,
            vendor_name: "AVIC".into(),
            model_name: "AVIC Core".into(),
            firmware_revision: "1".into(),
            application_software_version: "1".into(),
            protocol_revision: 24,
            max_apdu_length_accepted: 1476,
            segmentation_supported: crate::bacnet_server_contract::BacnetSegmentationSupport::Both,
            export_table: crate::bacnet_server_contract::BacnetExportTable::default(),
            auxiliary_objects: crate::bacnet_server_contract::BacnetServerAuxObjectTable::default(),
            export_folders: crate::bacnet_server_contract::BacnetServerExportFolderTable::default(),
            file_descriptors:
                crate::bacnet_server_contract::BacnetServerFileDescriptorTable::default(),
            notification_classes:
                crate::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: crate::bacnet_server_calendar::BacnetCalendarTable::default(),
            schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        candidate
            .export_table
            .insert(
                crate::bacnet_server_contract::BacnetExportObject::new(
                    crate::bacnet_server_contract::BacnetObjectId {
                        object_type: 0,
                        instance: 2,
                    },
                    ExportObjectType::AnalogInput,
                    "SupplyTemperature".into(),
                    crate::bacnet_server_contract::BacnetPointBinding {
                        station_id: "s".into(),
                        point_id: "space.temp".into(),
                        generation: 1,
                    },
                    crate::bacnet_server_contract::BacnetServerValue::Real(21.5),
                )
                .unwrap(),
            )
            .unwrap();
        let event = BacnetObjectLifecycleAuditEvent {
            principal_id: "engineer".into(),
            station_id: "s".into(),
            station_generation: 1,
            lease_epoch: 7,
            peer_id: "bacnet-peer-1".into(),
            operation:
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create,
            object: crate::bacnet_server_contract::BacnetObjectId {
                object_type: 0,
                instance: 2,
            },
            outcome: "accepted".into(),
            reason: "Station point export manager".into(),
        };

        let mut unbound_candidate = candidate.clone();
        unbound_candidate
            .export_table
            .objects
            .values_mut()
            .next()
            .unwrap()
            .point
            .point_id = "missing-point".into();
        assert!(matches!(
            store.commit_bacnet_server_lifecycle(
                "bacnet-invalid-point-binding",
                1,
                "s",
                &unbound_candidate,
                &event,
                "engineer",
                &registry,
            ),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(message))
                if message.contains("export point binding")
        ));
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-1"
        );
        let mut future_binding_candidate = candidate.clone();
        future_binding_candidate
            .export_table
            .objects
            .values_mut()
            .next()
            .unwrap()
            .point
            .generation = 2;
        assert!(store
            .commit_bacnet_server_lifecycle(
                "bacnet-future-point-binding",
                1,
                "s",
                &future_binding_candidate,
                &event,
                "engineer",
                &registry,
            )
            .is_err());
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-1"
        );

        store
            .commit_bacnet_server_lifecycle(
                "bacnet-generation-1",
                1,
                "s",
                &candidate,
                &event,
                "engineer",
                &registry,
            )
            .unwrap();

        let (generation, committed_snapshot, actor) =
            store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "bacnet-generation-1");
        assert_eq!(actor, "engineer");
        assert_eq!(
            committed_snapshot.stations[0].revision,
            original_document_revision + 1
        );
        assert_eq!(
            committed_snapshot.stations[0].stations[0].revision,
            original_station_revision + 1
        );
        assert_eq!(
            store
                .load_bacnet_server_projection("s")
                .unwrap()
                .unwrap()
                .device_instance,
            1001
        );
        let audit = store.load_bacnet_server_lifecycle_audit("s").unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].outcome, "committed");
        assert_eq!(audit[0].object.object_type, 0);
        assert_eq!(audit[0].object.instance, 2);

        let stale = store.commit_bacnet_server_lifecycle(
            "bacnet-stale-generation",
            1,
            "s",
            &candidate,
            &event,
            "engineer",
            &registry,
        );
        assert!(matches!(
            stale,
            Err(EngineeringSnapshotStoreError::StationGenerationConflict {
                expected: 1,
                actual: 2
            })
        ));
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "bacnet-generation-1"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bacnet_server_write_projection_and_audit_commit_without_advancing_station_generation() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_bacnet_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();

        let object = BacnetObjectId {
            object_type: 2,
            instance: 2,
        };
        let mut device = BacnetServerDevice {
            device_instance: 1001,
            object_name: "AVIC-Station".into(),
            vendor_identifier: 999,
            vendor_name: "AVIC".into(),
            model_name: "AVIC Core".into(),
            firmware_revision: "1".into(),
            application_software_version: "1".into(),
            protocol_revision: 24,
            max_apdu_length_accepted: 1476,
            segmentation_supported: crate::bacnet_server_contract::BacnetSegmentationSupport::Both,
            export_table: crate::bacnet_server_contract::BacnetExportTable::default(),
            auxiliary_objects: crate::bacnet_server_contract::BacnetServerAuxObjectTable::default(),
            export_folders: crate::bacnet_server_contract::BacnetServerExportFolderTable::default(),
            file_descriptors:
                crate::bacnet_server_contract::BacnetServerFileDescriptorTable::default(),
            notification_classes:
                crate::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: crate::bacnet_server_calendar::BacnetCalendarTable::default(),
            schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        device
            .export_table
            .insert(
                crate::bacnet_server_contract::BacnetExportObject::new(
                    object,
                    ExportObjectType::AnalogValue,
                    "SpaceTemperature".into(),
                    crate::bacnet_server_contract::BacnetPointBinding {
                        station_id: "s".into(),
                        point_id: "space.temp".into(),
                        generation: 1,
                    },
                    BacnetServerValue::Real(21.5),
                )
                .unwrap(),
            )
            .unwrap();
        let create_event = BacnetObjectLifecycleAuditEvent {
            principal_id: "engineer".into(),
            station_id: "s".into(),
            station_generation: 1,
            lease_epoch: 7,
            peer_id: "192.0.2.1:47808".into(),
            operation:
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create,
            object,
            outcome: "accepted".into(),
            reason: "Niagara Point Manager export binding".into(),
        };
        store
            .commit_bacnet_server_lifecycle(
                "bacnet-server-write-create",
                1,
                "s",
                &device,
                &create_event,
                "engineer",
                &registry,
            )
            .unwrap();
        assert_eq!(store.load_current_station_generation().unwrap(), Some(2));

        let mut candidate = store.load_bacnet_server_projection("s").unwrap().unwrap();
        let outcome = candidate
            .export_table
            .objects
            .values_mut()
            .find(|exported| exported.id == object)
            .unwrap()
            .write_present_value(BacnetServerValue::Real(22.0), BacnetPriority(8))
            .unwrap();
        let event = BacnetWriteAuditEvent {
            principal_id: "engineer".into(),
            station_id: "s".into(),
            station_generation: 2,
            lease_epoch: 7,
            object,
            point_id: "space.temp".into(),
            property_id: 85,
            priority: BacnetPriority(8),
            requested_value: BacnetServerValue::Real(22.0),
            previous_value: BacnetServerValue::Real(21.5),
            resulting_value: outcome.present_value.clone(),
            resulting_revision: outcome.value_revision,
        };
        // Simulate a concurrent Station transaction that changes device
        // metadata after this APDU was staged but before its durable commit.
        let mut concurrent_device = store.load_bacnet_server_projection("s").unwrap().unwrap();
        concurrent_device.object_name = "AVIC-Station-Renamed".into();
        let current = store.inner.load_current().unwrap().unwrap();
        let projection_id = format!("bacnet-server.{}", hex_id("s"));
        let mut resources = current
            .resources
            .iter()
            .map(|(resource_id, resource)| ResourceSnapshot {
                resource_id: resource_id.clone(),
                revision: resource.revision,
                bytes: resource.bytes.clone(),
            })
            .collect::<Vec<_>>();
        let projection = resources
            .iter_mut()
            .find(|resource| resource.resource_id == projection_id)
            .unwrap();
        projection.revision += 1;
        projection.bytes = serde_json::to_vec(&concurrent_device).unwrap();
        store
            .inner
            .commit(
                "concurrent-device-metadata-0001",
                Some(&current.transaction_id),
                resources,
            )
            .unwrap();

        let committed = store
            .commit_bacnet_server_write(
                "rpc-write-0001",
                2,
                "s",
                "engineer",
                7,
                "192.0.2.1:47808",
                &candidate,
                std::slice::from_ref(&event),
            )
            .unwrap();
        assert_eq!(committed.transaction_id, "bws-7270632d77726974652d30303031");
        assert_eq!(store.load_current_station_generation().unwrap(), Some(2));
        let projection = store.load_bacnet_server_projection("s").unwrap().unwrap();
        assert_eq!(projection.object_name, "AVIC-Station-Renamed");
        assert_eq!(
            projection.export_table.get(object).unwrap().present_value,
            BacnetServerValue::Real(22.0)
        );
        let audit = store.load_bacnet_server_write_audit("s").unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].request_id, "rpc-write-0001");
        assert_eq!(audit[0].point_id, "space.temp");
        assert_eq!(audit[0].priority, 8);
        assert_eq!(audit[0].outcome, "committed");

        let (replayed_device, replayed_audit) = store
            .lookup_bacnet_server_write_replay(
                "rpc-write-0001",
                "s",
                2,
                "engineer",
                "192.0.2.1:47808",
                &event.point_id,
                event.object,
                event.property_id,
                event.priority.0,
                &event.requested_value,
            )
            .unwrap()
            .expect("committed BACnet WriteProperty must be replayable");
        assert_eq!(replayed_device.object_name, "AVIC-Station-Renamed");
        assert_eq!(
            replayed_audit.resulting_value,
            BacnetServerValue::Real(22.0)
        );
        assert!(store
            .lookup_bacnet_server_write_replay(
                "rpc-write-0001",
                "s",
                2,
                "engineer",
                "192.0.2.1:47808",
                &event.point_id,
                event.object,
                event.property_id,
                event.priority.0,
                &BacnetServerValue::Real(99.0),
            )
            .is_err());

        // A retransmitted APDU with the same stable RPC ID and identical
        // accepted transition returns the already committed transaction.
        let replay = store
            .commit_bacnet_server_write(
                "rpc-write-0001",
                2,
                "s",
                "engineer",
                7,
                "192.0.2.1:47808",
                &candidate,
                std::slice::from_ref(&event),
            )
            .unwrap();
        assert_eq!(replay.transaction_id, committed.transaction_id);
        assert_eq!(store.load_bacnet_server_write_audit("s").unwrap().len(), 1);

        // A WPM batch is one atomic projection transaction with one durable
        // audit record per ordered item, including repeated writes to one object.
        let mut wpm_candidate = store
            .load_bacnet_server_projection("s")
            .unwrap()
            .expect("committed BACnet Server projection");
        let target = wpm_candidate.export_table.get_mut(object).unwrap();
        let mut wpm_events = Vec::new();
        for (priority, value) in [
            (4, BacnetServerValue::Real(23.0)),
            (4, BacnetServerValue::Real(24.0)),
        ] {
            let previous_value = target.present_value.clone();
            let outcome = target
                .write_present_value(value.clone(), BacnetPriority(priority))
                .unwrap();
            let mut item = event.clone();
            item.priority = BacnetPriority(priority);
            item.previous_value = previous_value;
            item.requested_value = value;
            item.resulting_value = outcome.present_value;
            item.resulting_revision = outcome.value_revision;
            wpm_events.push(item);
        }
        let wpm_commit = store
            .commit_bacnet_server_write(
                "rpc-wpm-0001",
                2,
                "s",
                "engineer",
                7,
                "192.0.2.1:47808",
                &wpm_candidate,
                &wpm_events,
            )
            .unwrap();
        assert_eq!(store.load_bacnet_server_write_audit("s").unwrap().len(), 3);
        let wpm_audit = store.load_bacnet_server_write_audit("s").unwrap();
        assert_eq!(wpm_audit[1].request_id, "rpc-wpm-0001");
        assert_eq!(wpm_audit[2].request_id, "rpc-wpm-0001-01");
        let wpm_replay = store
            .lookup_bacnet_server_write_replay(
                "rpc-wpm-0001",
                "s",
                2,
                "engineer",
                "192.0.2.1:47808",
                &wpm_events[0].point_id,
                wpm_events[0].object,
                wpm_events[0].property_id,
                wpm_events[0].priority.0,
                &wpm_events[0].requested_value,
            )
            .unwrap()
            .expect("WPM first item must be replayable");
        assert_eq!(wpm_replay.1.resulting_value, BacnetServerValue::Real(23.0));
        let wpm_commit_replay = store
            .commit_bacnet_server_write(
                "rpc-wpm-0001",
                2,
                "s",
                "engineer",
                7,
                "192.0.2.1:47808",
                &wpm_candidate,
                &wpm_events,
            )
            .unwrap();
        assert_eq!(wpm_commit_replay.transaction_id, wpm_commit.transaction_id);
        assert_eq!(store.load_bacnet_server_write_audit("s").unwrap().len(), 3);

        // A bad later WPM item must reject the entire batch without publishing
        // the valid prefix or any of its audit records.
        let projection_before_invalid_wpm = store
            .load_bacnet_server_projection("s")
            .unwrap()
            .expect("committed BACnet Server projection");
        let mut invalid_wpm_events = wpm_events.clone();
        invalid_wpm_events[1].resulting_revision += 1;
        assert!(store
            .commit_bacnet_server_write(
                "rpc-wpm-invalid",
                2,
                "s",
                "engineer",
                7,
                "192.0.2.1:47808",
                &wpm_candidate,
                &invalid_wpm_events,
            )
            .is_err());
        assert_eq!(
            store.load_bacnet_server_projection("s").unwrap().unwrap(),
            projection_before_invalid_wpm
        );
        assert_eq!(store.load_bacnet_server_write_audit("s").unwrap().len(), 3);

        // Model a retry that committed item 1 earlier and now commits only
        // item 2 under the next monotonic partial-prefix key.
        let mut partial_one_candidate = store
            .load_bacnet_server_projection("s")
            .unwrap()
            .expect("committed BACnet Server projection");
        let partial_one_target = partial_one_candidate.export_table.get_mut(object).unwrap();
        let partial_one_previous = partial_one_target.present_value.clone();
        let partial_one_value = BacnetServerValue::Real(25.0);
        let partial_one_outcome = partial_one_target
            .write_present_value(partial_one_value.clone(), BacnetPriority(4))
            .unwrap();
        let mut partial_one_event = wpm_events[0].clone();
        partial_one_event.priority = BacnetPriority(4);
        partial_one_event.previous_value = partial_one_previous;
        partial_one_event.requested_value = partial_one_value;
        partial_one_event.resulting_value = partial_one_outcome.present_value;
        partial_one_event.resulting_revision = partial_one_outcome.value_revision;
        store
            .commit_bacnet_server_write(
                "rpc-wpm-partial-1",
                2,
                "s",
                "engineer",
                7,
                "192.0.2.1:47808",
                &partial_one_candidate,
                std::slice::from_ref(&partial_one_event),
            )
            .unwrap();

        let mut partial_two_candidate = store
            .load_bacnet_server_projection("s")
            .unwrap()
            .expect("committed partial WPM prefix");
        let partial_two_target = partial_two_candidate.export_table.get_mut(object).unwrap();
        let partial_two_previous = partial_two_target.present_value.clone();
        let partial_two_value = BacnetServerValue::Real(26.0);
        let partial_two_outcome = partial_two_target
            .write_present_value(partial_two_value.clone(), BacnetPriority(4))
            .unwrap();
        let mut partial_two_event = partial_one_event.clone();
        partial_two_event.previous_value = partial_two_previous;
        partial_two_event.requested_value = partial_two_value;
        partial_two_event.resulting_value = partial_two_outcome.present_value;
        partial_two_event.resulting_revision = partial_two_outcome.value_revision;
        let partial_two_commit = store
            .commit_bacnet_server_write(
                "rpc-wpm-partial-2",
                2,
                "s",
                "engineer",
                7,
                "192.0.2.1:47808",
                &partial_two_candidate,
                std::slice::from_ref(&partial_two_event),
            )
            .unwrap();
        let partial_two_replay = store
            .commit_bacnet_server_write(
                "rpc-wpm-partial-2",
                2,
                "s",
                "engineer",
                7,
                "192.0.2.1:47808",
                &partial_two_candidate,
                std::slice::from_ref(&partial_two_event),
            )
            .unwrap();
        assert_eq!(
            partial_two_replay.transaction_id,
            partial_two_commit.transaction_id
        );
        let partial_two_suffix_replay = store
            .lookup_bacnet_server_write_replay(
                "rpc-wpm-partial-2",
                "s",
                2,
                "engineer",
                "192.0.2.1:47808",
                &partial_two_event.point_id,
                partial_two_event.object,
                partial_two_event.property_id,
                partial_two_event.priority.0,
                &partial_two_event.requested_value,
            )
            .unwrap()
            .expect("partial-2 key must resolve its suffix event");
        assert_eq!(
            partial_two_suffix_replay.1.requested_value,
            partial_two_event.requested_value
        );
        assert!(store
            .lookup_bacnet_server_write_replay(
                "rpc-wpm-partial-2",
                "s",
                2,
                "engineer",
                "192.0.2.1:47808",
                &partial_one_event.point_id,
                partial_one_event.object,
                partial_one_event.property_id,
                partial_one_event.priority.0,
                &partial_one_event.requested_value,
            )
            .is_err());
        assert_eq!(store.load_bacnet_server_write_audit("s").unwrap().len(), 5);
        assert_eq!(
            store
                .load_bacnet_server_projection("s")
                .unwrap()
                .unwrap()
                .export_table
                .get(object)
                .unwrap()
                .present_value,
            BacnetServerValue::Real(26.0)
        );

        let mut tampered = candidate.clone();
        tampered.object_name = "Unrelated mutation".into();
        assert!(store
            .commit_bacnet_server_write(
                "rpc-write-0002",
                2,
                "s",
                "engineer",
                7,
                "192.0.2.1:47808",
                &tampered,
                std::slice::from_ref(&event),
            )
            .is_err());
        assert_eq!(store.load_current_station_generation().unwrap(), Some(2));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bacnet_calendar_and_schedule_creators_publish_canonical_station_components() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        snapshot.stations[0].stations[0].points.push(Point {
            id: "schedule-target".into(),
            name: "Schedule Target".into(),
            revision: 1,
            value_type: PointValueType {
                scalar: StationScalar::F64,
                dimension: crate::station_model::UnitDimension::Temperature,
                unit_code: "degC".into(),
            },
            direction: PointDirection::Bidirectional,
            access: PointAccess::ReadWrite,
            owner: PointOwner::Virtual,
            quality_semantics: QualitySemantics::NotProvidedBySource,
            bacnet_proxy: None,
        });
        add_bacnet_device(&mut snapshot);
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();

        let mut candidate = BacnetServerDevice {
            device_instance: 1001,
            object_name: "AVIC-Station".into(),
            vendor_identifier: 999,
            vendor_name: "AVIC".into(),
            model_name: "AVIC Core".into(),
            firmware_revision: "1".into(),
            application_software_version: "1".into(),
            protocol_revision: 24,
            max_apdu_length_accepted: 1476,
            segmentation_supported: crate::bacnet_server_contract::BacnetSegmentationSupport::Both,
            export_table: crate::bacnet_server_contract::BacnetExportTable::default(),
            auxiliary_objects: crate::bacnet_server_contract::BacnetServerAuxObjectTable::default(),
            export_folders: crate::bacnet_server_contract::BacnetServerExportFolderTable::default(),
            file_descriptors:
                crate::bacnet_server_contract::BacnetServerFileDescriptorTable::default(),
            notification_classes:
                crate::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: crate::bacnet_server_calendar::BacnetCalendarTable::default(),
            schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        candidate
            .export_table
            .insert(
                crate::bacnet_server_contract::BacnetExportObject::new(
                    crate::bacnet_server_contract::BacnetObjectId {
                        object_type: 2,
                        instance: 2,
                    },
                    ExportObjectType::AnalogValue,
                    "SupplyTemperature".into(),
                    crate::bacnet_server_contract::BacnetPointBinding {
                        station_id: "s".into(),
                        point_id: "schedule-target".into(),
                        generation: 1,
                    },
                    crate::bacnet_server_contract::BacnetServerValue::Real(21.5),
                )
                .unwrap(),
            )
            .unwrap();
        candidate
            .calendars
            .insert(crate::bacnet_server_calendar::BacnetCalendarDescriptor {
                id: crate::bacnet_server_contract::BacnetObjectId {
                    object_type: 6,
                    instance: 4,
                },
                object_name: "Holiday Calendar".into(),
                description: "Site holidays".into(),
                component: crate::bacnet_server_contract::BacnetServerComponentBinding {
                    station_id: "s".into(),
                    component_id: "calendar.holidays".into(),
                    generation: 1,
                },
                date_list: vec![
                    crate::bacnet_server_calendar::BacnetCalendarEntry::Date {
                        date: crate::bacnet_server_calendar::BacnetCalendarDate {
                            year: 255,
                            month: 12,
                            day: 25,
                            weekday: 255,
                        },
                    },
                    crate::bacnet_server_calendar::BacnetCalendarEntry::DateRange {
                        start: crate::bacnet_server_calendar::BacnetCalendarDate {
                            year: 126,
                            month: 1,
                            day: 1,
                            weekday: 255,
                        },
                        end: crate::bacnet_server_calendar::BacnetCalendarDate {
                            year: 126,
                            month: 12,
                            day: 31,
                            weekday: 255,
                        },
                    },
                    crate::bacnet_server_calendar::BacnetCalendarEntry::WeekNDay {
                        month: 255,
                        week: 6,
                        weekday: 1,
                    },
                ],
                folder_id: None,
                revision: 1,
            })
            .unwrap();
        let calendar_event = BacnetObjectLifecycleAuditEvent {
            principal_id: "engineer".into(),
            station_id: "s".into(),
            station_generation: 1,
            lease_epoch: 7,
            peer_id: "bacnet-peer-1".into(),
            operation:
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create,
            object: crate::bacnet_server_contract::BacnetObjectId {
                object_type: 6,
                instance: 4,
            },
            outcome: "accepted".into(),
            reason: "Station Calendar Creator".into(),
        };
        store
            .commit_bacnet_server_lifecycle(
                "bacnet-calendar-generation",
                1,
                "s",
                &candidate,
                &calendar_event,
                "engineer",
                &registry,
            )
            .unwrap();

        candidate
            .schedule_exports
            .insert(
                crate::bacnet_server_resources::BacnetScheduleExportDescriptor {
                    object_instance: 7,
                    object_name: "Occupied Schedule".into(),
                    description: "Building occupancy".into(),
                    source_mode:
                        crate::bacnet_server_resources::BacnetScheduleSourceMode::StationSchedule,
                    data_type: ScheduleDataType::Real,
                    binding: crate::bacnet_server_resources::BacnetScheduleBinding {
                        station_id: "s".into(),
                        schedule_id: "schedule.occupied".into(),
                        generation: 2,
                    },
                    folder_id: None,
                    property_revision: 1,
                    wire_program: None,
                    program: Some(crate::bacnet_server_schedule::BacnetScheduleProgram {
                        value_type: crate::bacnet_server_schedule::ScheduleValueType::Real,
                        effective_period: crate::bacnet_server_schedule::ScheduleDateRange {
                            start: crate::bacnet_server_schedule::ScheduleDate {
                                year: 2026,
                                month: 1,
                                day: 1,
                            },
                            end: crate::bacnet_server_schedule::ScheduleDate {
                                year: 2154,
                                month: 12,
                                day: 31,
                            },
                        },
                        weekly_schedule: std::array::from_fn(|_| {
                            crate::bacnet_server_schedule::ScheduleDailyProgram {
                                entries: Vec::new(),
                            }
                        }),
                        exception_schedule: Vec::new(),
                        schedule_default: crate::bacnet_server_schedule::ScheduleValue::Real(21.5),
                        list_of_object_property_references: vec![
                            crate::bacnet_server_schedule::ScheduleObjectPropertyReference {
                                object_type: 2,
                                object_instance: 2,
                                property_id: 85,
                                array_index: None,
                            },
                        ],
                        priority_for_writing: 16,
                        calendar_reference: Some(4),
                    }),
                },
            )
            .unwrap();
        let schedule_event = BacnetObjectLifecycleAuditEvent {
            principal_id: "engineer".into(),
            station_id: "s".into(),
            station_generation: 2,
            lease_epoch: 7,
            peer_id: "bacnet-peer-1".into(),
            operation:
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Create,
            object: crate::bacnet_server_contract::BacnetObjectId {
                object_type: 17,
                instance: 7,
            },
            outcome: "accepted".into(),
            reason: "Station Schedule Creator".into(),
        };
        let mut unresolved_schedule_candidate = candidate.clone();
        unresolved_schedule_candidate
            .schedule_exports
            .descriptors
            .get_mut(&7)
            .unwrap()
            .program
            .as_mut()
            .unwrap()
            .list_of_object_property_references[0]
            .object_instance = 999;
        assert!(matches!(
            store.commit_bacnet_server_lifecycle(
                "bacnet-schedule-invalid-target",
                2,
                "s",
                &unresolved_schedule_candidate,
                &schedule_event,
                "engineer",
                &registry,
            ),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(message))
                if message.contains("target reference")
        ));
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "bacnet-calendar-generation"
        );

        store
            .commit_bacnet_server_lifecycle(
                "bacnet-schedule-generation",
                2,
                "s",
                &candidate,
                &schedule_event,
                "engineer",
                &registry,
            )
            .unwrap();

        let (_, committed, _) = store.load_current(&registry).unwrap().unwrap();
        let document = &committed.stations[0];
        let station = &document.stations[0];
        assert_eq!(document.revision, 3);
        assert_eq!(station.revision, 3);
        assert_eq!(committed.bindings[0].revision, 3);
        assert_eq!(committed.bindings[0].station_document_revision, 3);
        assert_eq!(committed.bindings[0].station_revision, 3);
        assert_eq!(station.bacnet_calendars.len(), 1);
        assert_eq!(station.bacnet_calendars[0].id, "calendar.holidays");
        assert_eq!(station.bacnet_calendars[0].entries.len(), 3);
        assert_eq!(
            station.bacnet_calendars[0].entries[0]["value"]["kind"],
            "date"
        );
        assert_eq!(
            station.bacnet_calendars[0].entries[1]["value"]["kind"],
            "date_range"
        );
        assert_eq!(
            station.bacnet_calendars[0].entries[2]["value"]["kind"],
            "week_n_day"
        );
        assert_eq!(station.bacnet_schedules.len(), 1);
        assert_eq!(station.bacnet_schedules[0].id, "schedule.occupied");
        assert_eq!(station.bacnet_schedules[0].object_instance, 7);
        let tree = crate::engineering_tree_service::EngineeringTreeReadService::new_transactional(
            store.clone(),
            registry.clone(),
        );
        let schedule_manager_id = concat!(
            "application/a/station/s/networks/network/bacnet-network/",
            "driver/bacnet-driver/devices/device/bacnet-device/manager/bacnet-schedule-export"
        );
        let manager_page = tree
            .children(
                "p",
                &crate::tree_api::TreeQuery {
                    parent_id: schedule_manager_id.into(),
                    offset: 0,
                    limit: crate::tree_api::DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert!(manager_page.nodes.iter().any(|node| {
            node.kind == crate::tree_api::TreeNodeKind::Schedule
                && node.node_id == "schedule/a/s/schedule.occupied"
        }));
        assert!(manager_page.nodes.iter().any(|node| {
            node.kind == crate::tree_api::TreeNodeKind::Calendar
                && node.node_id == "calendar/a/s/calendar.holidays"
        }));

        let mut calendar_delete_candidate = candidate.clone();
        calendar_delete_candidate
            .calendars
            .descriptors
            .remove("6:4")
            .unwrap();
        let premature_calendar_delete = BacnetObjectLifecycleAuditEvent {
            principal_id: "engineer".into(),
            station_id: "s".into(),
            station_generation: 3,
            lease_epoch: 7,
            peer_id: "bacnet-peer-1".into(),
            operation:
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Delete,
            object: crate::bacnet_server_contract::BacnetObjectId {
                object_type: 6,
                instance: 4,
            },
            outcome: "accepted".into(),
            reason: "Station Calendar Manager delete".into(),
        };
        assert!(matches!(
            store.commit_bacnet_server_lifecycle(
                "bacnet-calendar-delete-too-early",
                3,
                "s",
                &calendar_delete_candidate,
                &premature_calendar_delete,
                "engineer",
                &registry,
            ),
            Err(EngineeringSnapshotStoreError::InvalidSnapshot(message))
                if message.contains("still referenced")
        ));
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "bacnet-schedule-generation"
        );

        candidate.schedule_exports.descriptors.remove(&7).unwrap();
        let schedule_delete = BacnetObjectLifecycleAuditEvent {
            principal_id: "engineer".into(),
            station_id: "s".into(),
            station_generation: 3,
            lease_epoch: 7,
            peer_id: "bacnet-peer-1".into(),
            operation:
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Delete,
            object: crate::bacnet_server_contract::BacnetObjectId {
                object_type: 17,
                instance: 7,
            },
            outcome: "accepted".into(),
            reason: "Station Schedule Manager delete".into(),
        };
        store
            .commit_bacnet_server_lifecycle(
                "bacnet-schedule-delete",
                3,
                "s",
                &candidate,
                &schedule_delete,
                "engineer",
                &registry,
            )
            .unwrap();

        candidate.calendars.descriptors.remove("6:4").unwrap();
        let calendar_delete = BacnetObjectLifecycleAuditEvent {
            principal_id: "engineer".into(),
            station_id: "s".into(),
            station_generation: 4,
            lease_epoch: 7,
            peer_id: "bacnet-peer-1".into(),
            operation:
                crate::bacnet_server_object_lifecycle::BacnetObjectLifecycleOperation::Delete,
            object: crate::bacnet_server_contract::BacnetObjectId {
                object_type: 6,
                instance: 4,
            },
            outcome: "accepted".into(),
            reason: "Station Calendar Manager delete".into(),
        };
        store
            .commit_bacnet_server_lifecycle(
                "bacnet-calendar-delete",
                4,
                "s",
                &candidate,
                &calendar_delete,
                "engineer",
                &registry,
            )
            .unwrap();

        let (_, committed, _) = store.load_current(&registry).unwrap().unwrap();
        let document = &committed.stations[0];
        let station = &document.stations[0];
        assert!(station.bacnet_calendars.is_empty());
        assert!(station.bacnet_schedules.is_empty());
        assert_eq!(document.revision, 5);
        assert_eq!(station.revision, 5);
        assert_eq!(committed.bindings[0].revision, 5);
        assert_eq!(
            store.load_bacnet_server_lifecycle_audit("s").unwrap().len(),
            4
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn deletes_station_owned_schedule_then_calendar_with_reference_and_revision_fencing() {
        let root = root();
        let (mut snapshot, registry) = fixture();
        add_bacnet_device(&mut snapshot);
        snapshot.stations[0].stations[0]
            .bacnet_calendars
            .push(BacnetCalendar {
                id: "calendar-4".into(),
                origin: BacnetCalendarOrigin::DeviceImport,
                name: "Holiday Calendar".into(),
                revision: 1,
                driver_id: "bacnet-driver".into(),
                device_id: "bacnet-device".into(),
                device_instance: 1001,
                object_instance: 4,
                description: Some("Site holidays".into()),
                entries: vec![],
            });
        snapshot.stations[0].stations[0]
            .bacnet_schedules
            .push(BacnetSchedule {
                id: "schedule-7".into(),
                origin: BacnetScheduleOrigin::DeviceImport,
                name: "Occupied Schedule".into(),
                revision: 1,
                driver_id: "bacnet-driver".into(),
                device_id: "bacnet-device".into(),
                device_instance: 1001,
                object_instance: 7,
                protocol_revision: 4,
                value_kind: BacnetScheduleValueKind::Boolean,
                schedule_default: None,
                present_value: None,
                weekly_schedule: None,
                exception_count: 0,
                // Niagara exposes Calendar dependencies through Schedule.referenceList
                // independently of ExceptionSchedule.period.calendarReference.
                exception_events: vec![],
                reference_list: Some(serde_json::json!([
                    {"object_type": 6, "instance": 4}
                ])),
                wire_program: None,
            });
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit("generation-1", None, &snapshot, "engineer", &registry)
            .unwrap();

        let calendar_delete = BacnetScheduleCalendarDeletion {
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            driver_id: "bacnet-driver".into(),
            device_id: "bacnet-device".into(),
            device_instance: 1001,
            object_type: 6,
            object_instance: 4,
            expected_generation: "generation-1".into(),
            expected_application_revision: 1,
            expected_document_revision: 1,
            expected_station_revision: 1,
        };
        assert!(store
            .delete_bacnet_schedule_calendar(
                "generation-blocked",
                &calendar_delete,
                "engineer",
                &registry
            )
            .is_err());
        assert_eq!(
            store.load_current(&registry).unwrap().unwrap().0,
            "generation-1"
        );

        let schedule_delete = BacnetScheduleCalendarDeletion {
            object_type: 17,
            object_instance: 7,
            ..calendar_delete.clone()
        };
        store
            .delete_bacnet_schedule_calendar(
                "generation-2",
                &schedule_delete,
                "engineer",
                &registry,
            )
            .unwrap();
        let (generation, after_schedule, _) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-2");
        assert!(after_schedule.stations[0].stations[0]
            .bacnet_schedules
            .is_empty());
        assert_eq!(
            after_schedule.stations[0].stations[0]
                .bacnet_calendars
                .len(),
            1
        );
        assert_eq!(after_schedule.stations[0].revision, 2);
        assert_eq!(after_schedule.stations[0].stations[0].revision, 2);

        let calendar_delete = BacnetScheduleCalendarDeletion {
            expected_generation: "generation-2".into(),
            expected_document_revision: 2,
            expected_station_revision: 2,
            ..calendar_delete
        };
        store
            .delete_bacnet_schedule_calendar(
                "generation-3",
                &calendar_delete,
                "engineer",
                &registry,
            )
            .unwrap();
        let (generation, after_calendar, actor) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-3");
        assert_eq!(actor, "engineer");
        assert!(after_calendar.stations[0].stations[0]
            .bacnet_calendars
            .is_empty());
        assert_eq!(after_calendar.stations[0].revision, 3);
        assert_eq!(after_calendar.stations[0].stations[0].revision, 3);
        fs::remove_dir_all(root).unwrap();
    }
}

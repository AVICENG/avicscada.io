// Station Runtime foundation: canonical Point/Signal values, Generation fencing and WAL ownership.
//
// WAL codec/storage modules are nested here to make Station Runtime ownership explicit;
// Rust Supervisor must not call them or own telemetry persistence.
//
// This module owns canonical Point/Signal state and the single-writer FBD scan
// engine. It remains independent from Host Control and Worker process
// supervision; physical command arbitration and Worker IPC are separate stages.

#[path = "ingress_journal.rs"]
pub mod ingress_journal;

#[path = "ingress_journal_store.rs"]
pub mod ingress_journal_store;

#[path = "bacnet_client_cov_store.rs"]
pub mod bacnet_client_cov_store;

#[path = "bacnet_cov_delivery_store.rs"]
pub mod bacnet_cov_delivery_store;

#[path = "bacnet_priority_store.rs"]
pub mod bacnet_priority_store;

#[path = "point_publication_store.rs"]
pub mod point_publication_store;

use self::bacnet_client_cov_store::BacnetClientCovJournalStore;
use self::bacnet_cov_delivery_store::{BacnetCovDeliveryJournalStore, BacnetCovDeliverySnapshot};
use self::bacnet_priority_store::BacnetPriorityJournalStore;
use self::point_publication_store::{PointPublicationJournalStore, PointPublicationWalPayload};
use crate::bacnet_client_cov::{
    CovCommand, CovDesiredSubscription, CovError, CovKey, CovOperation, CovRegistry, CovSnapshot,
    CovState,
};
use crate::bacnet_priority::{
    BacnetPriorityOwnership, BacnetPriorityWriteValue, PrioritySlotObservation, PriorityTransition,
    PriorityTransitionError,
};

use crate::command_admission::{point_contract_from_station, PointContract};
use crate::command_channel::{CommandDispatchFrame, TrustedCommandBinding};
use crate::command_ledger::{CommandLedgerError, CommandLedgerRecovery, CommandLedgerStore};
use crate::control_protocol::{
    ControlEnvelope, ControlMessageType, ControlProtocolError, CONTROL_PROTOCOL_VERSION,
};
use crate::control_sync::{
    BindingDescriptor, ControlBindingRegistry, ControlMessageAcceptance, ControlMessageReplayGuard,
    ControlSyncError, ProcessIdentity,
};
use crate::fbd_runtime::{
    FbdExecutionEngine, FbdExecutionError, FbdQuality, FbdScanScheduler, FbdSignal, FbdTickResult,
};
use crate::point_value_v2::EffectiveQuality;
use crate::session_auth::{SessionContext, SessionKeyMaterial};
use crate::startup_grace::{
    CommandAdmission, DependencyReadiness, StartupDependencyPolicy, StartupGraceCoordinator,
    StartupGraceError,
};
use crate::station_deployment_identity::StationDeploymentIdentity;
use crate::worker_ingress::TrustedWorkerIngressBinding;
use avic_engineering_core::bacnet_manager_contract::{
    NiagaraPollFrequency, NiagaraPollList, NiagaraPollScheduler, NiagaraRpmCapability,
    NiagaraRpmRecovery, NiagaraRpmReject,
};
use avic_engineering_core::bacnet_server_cov::{
    BacnetCovError, BacnetCovSubscribeRequest, BacnetCovSubscriber, BacnetCovSubscription,
    BacnetCovSubscriptionTable,
};
use avic_engineering_core::bacnet_server_cov_publish::{
    acknowledge_cov_delivery, evaluate_cov_change, BacnetCovDeliveryLease, BacnetCovDeliveryQueue,
    BacnetCovPublishError, BacnetCovPublisherStateTable, BacnetCovQueueError, BacnetCovSettlement,
    BacnetCovSourceSnapshot,
};
use avic_engineering_core::bacnet_server_device::BacnetDeviceCommunicationState;
use avic_engineering_core::bacnet_server_history::{
    BacnetHistoryBufferStatus, BacnetHistoryError, BacnetHistoryReadRangeAck,
    BacnetHistoryReadRangeRequest, BacnetHistoryRuntimeTable, BacnetHistorySample,
    BacnetLogTimestamp,
};
use avic_engineering_core::bacnet_server_resources::{
    BacnetHistoryBinding, BacnetHistoryExportDescriptor, BacnetHistoryExportTable,
    BacnetTrendLogKind,
};
use avic_engineering_core::station_history_manager::{
    StationHistoryDescriptor, StationHistoryError as StationHistoryManagerError,
    StationHistoryManager,
};
use avic_engineering_core::station_model::{BacnetProxyExt, DriverManifest, PointOwner, Station};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Version of the canonical Point/Signal value envelope.
pub const POINT_VALUE_SCHEMA_VERSION: u16 = 1;
/// Maximum age of the command target's live Runtime observation at admission/reservation.
pub const BACNET_POINT_COMMAND_MAX_AGE_NS: u64 = 5_000_000_000;

/// Immutable event emitted for every accepted canonical Point publication.
/// event_id is monotonic within one Station Runtime generation.
#[derive(Clone, Debug, PartialEq)]
pub struct PointPublicationEvent {
    pub event_id: u64,
    pub point_id: String,
    pub point: PointValue,
}

pub const POINT_PUBLICATION_JOURNAL_CAPACITY: usize = 65_536;

/// Owner-consistent command contract snapshot derived from the signed Station
/// model and the current Point Runtime observation.
#[derive(Clone, Debug, PartialEq)]
pub struct StationPointCommandSnapshot {
    pub station_id: String,
    pub point_id: String,
    pub point_revision: u64,
    pub generation: u64,
    pub network_id: String,
    pub driver_id: String,
    pub device_id: String,
    pub proxy: BacnetProxyExt,
    pub contract: PointContract,
}

impl StationPointCommandSnapshot {
    /// Match every BACnet target field carried by the Host command request
    /// against the signed Station ProxyExt. No worker-supplied address can
    /// redirect a configured Point to a different device or object.
    pub fn matches_bacnet_target(
        &self,
        device_instance: u64,
        object_type: u64,
        object_instance: u64,
        property_id: u64,
        priority: u64,
    ) -> bool {
        self.point_revision > 0
            && self.generation > 0
            && u32::try_from(device_instance).ok() == Some(self.proxy.device_instance)
            && u32::try_from(object_type).ok() == Some(self.proxy.object_type)
            && u32::try_from(object_instance).ok() == Some(self.proxy.object_instance)
            && u32::try_from(property_id).ok() == Some(self.proxy.property_id)
            // Niagara carries the active command priority in the write
            // context; it is not a fixed ProxyExt address field. The caller
            // must separately prove that the Station lease allows this slot.
            && (1..=16).contains(&priority)
            // Host WriteProperty currently has no array-index field. Refuse
            // array-bound ProxyExts until the command DTO carries it end-to-end.
            && self.proxy.array_index.is_none()
            && self.proxy.is_valid()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PointQuality {
    Good,
    Uncertain,
    Bad,
    CommLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StationRuntimeState {
    Prepared,
    Running,
    Stopped,
    Faulted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PointValue {
    pub value: Value,
    pub quality: PointQuality,
    /// Source wall-clock timestamp in Unix nanoseconds, only when supplied by source.
    pub source_timestamp_ns: Option<u64>,
    /// AVIC receive wall-clock timestamp in Unix nanoseconds.
    pub receive_timestamp_ns: u64,
    /// AVIC server/commit wall-clock timestamp in Unix nanoseconds.
    pub server_timestamp_ns: u64,
    pub source_id: String,
    /// Fencing generation of the active Worker/Runtime owner.
    pub generation: u64,
    /// Monotonic per-point sequence within a generation.
    pub sequence: u64,
    pub status_flags: u32,
    pub schema_version: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationCovError {
    InvalidRuntimeState(StationRuntimeState),
    GenerationMismatch { expected: u64, received: u64 },
    Subscription(BacnetCovError),
    Publish(BacnetCovPublishError),
    Queue(BacnetCovQueueError),
    Persistence(String),
}

impl From<BacnetCovError> for StationCovError {
    fn from(value: BacnetCovError) -> Self {
        Self::Subscription(value)
    }
}

impl From<BacnetCovPublishError> for StationCovError {
    fn from(value: BacnetCovPublishError) -> Self {
        Self::Publish(value)
    }
}

impl From<BacnetCovQueueError> for StationCovError {
    fn from(value: BacnetCovQueueError) -> Self {
        Self::Queue(value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationHistoryError {
    InvalidRuntimeState(StationRuntimeState),
    InvalidStationBinding,
    UnsupportedLogKind,
    Resource(avic_engineering_core::bacnet_server_resources::BacnetResourceError),
    History(BacnetHistoryError),
    Manager(StationHistoryManagerError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointPublishError {
    RuntimeNotRunning,
    InvalidPointId,
    InvalidSourceId,
    UnsupportedSchemaVersion,
    StaleGeneration { expected: u64, received: u64 },
    StaleSequence { current: u64, received: u64 },
    SessionNotAdmitted,
    StartupReadinessRejected,
    PublicationPersistenceFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupReadinessError {
    NotConfigured,
    InvalidRuntimeState(StationRuntimeState),
    Policy(StartupGraceError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationFbdError {
    InvalidRuntimeState(StationRuntimeState),
    EngineNotInstalled,
    ScheduleNotConfigured,
    GenerationMismatch { expected: u64, received: u64 },
    InvalidOutputBinding,
    InvalidMonotonicTimestamp,
    Engine(FbdExecutionError),
    Schedule(FbdExecutionError),
    Point(PointPublishError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeControlError {
    InvalidRuntimeState(StationRuntimeState),
    InvalidSessionContext,
    UnknownSession(String),
    CapabilityDigestMismatch,
    WrongStation,
    WrongGeneration,
    InvalidPayload,
    UnexpectedMessageDirection(ControlMessageType),
    Frame(ControlProtocolError),
    Binding(ControlSyncError),
    MonotonicOverflow,
}

impl From<ControlProtocolError> for RuntimeControlError {
    fn from(value: ControlProtocolError) -> Self {
        Self::Frame(value)
    }
}

impl From<ControlSyncError> for RuntimeControlError {
    fn from(value: ControlSyncError) -> Self {
        Self::Binding(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeControlOutcome {
    BindingPrepared,
    WorkerReady,
    BindingActive,
    LeaseRenewed,
    BindingRevoking,
    BindingRevoked,
    StationRpc,
    Duplicate,
}

const REVOKED_CONTROL_TOMBSTONE_CAPACITY: usize = 256;

#[derive(Debug)]
struct RevokedControlTombstone {
    key: SessionKeyMaterial,
    sequence: u64,
    message_id: [u8; 16],
    canonical_digest: [u8; 32],
    capability_digest: [u8; 32],
    outbound_sequence: u64,
}

fn decode_process_identity(payload: &[u8]) -> Result<ProcessIdentity, RuntimeControlError> {
    if payload.len() != 44 {
        return Err(RuntimeControlError::InvalidPayload);
    }
    let pid = u32::from_be_bytes(
        payload[0..4]
            .try_into()
            .map_err(|_| RuntimeControlError::InvalidPayload)?,
    );
    let start_token = u64::from_be_bytes(
        payload[4..12]
            .try_into()
            .map_err(|_| RuntimeControlError::InvalidPayload)?,
    );
    let mut executable_sha256 = String::with_capacity(64);
    for byte in &payload[12..44] {
        use std::fmt::Write as _;
        write!(&mut executable_sha256, "{byte:02x}")
            .map_err(|_| RuntimeControlError::InvalidPayload)?;
    }
    Ok(ProcessIdentity {
        pid,
        start_token,
        executable_sha256,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeTransitionError {
    InvalidStationId,
    InvalidGeneration,
    InvalidState {
        current: StationRuntimeState,
        operation: &'static str,
    },
    GenerationMustIncrease {
        current: u64,
        requested: u64,
    },
    BindingsStillOwned,
    FbdScheduleNotConfigured,
    DeploymentIdentityMismatch,
    StationModelMismatch,
}

/// Errors returned by the Station-owned durable command reservation boundary.
#[derive(Debug, PartialEq, Eq)]
pub enum RuntimeCommandLedgerError {
    InvalidRuntimeState(StationRuntimeState),
    NotConfigured,
    StationOrGenerationMismatch,
    WorkerBindingNotActive,
    LeaseDeadlineInvalid,
    Ledger(CommandLedgerError),
}

impl From<CommandLedgerError> for RuntimeCommandLedgerError {
    fn from(value: CommandLedgerError) -> Self {
        Self::Ledger(value)
    }
}

/// Immutable, generation-scoped lookup from the canonical Station BACnet Network
/// and port identity to the selected C transport backend. Device/Point managers
/// remain shared by the Network; this index is transport routing only.
type BacnetNetworkPortDispatchIndex =
    BTreeMap<(String, String), avic_engineering_core::bacnet_port_contract::BacnetPortDispatch>;

fn build_bacnet_network_port_dispatch_index(
    networks: impl IntoIterator<
        Item = (
            String,
            Vec<avic_engineering_core::bacnet_port_contract::BacnetNetworkPort>,
        ),
    >,
) -> Result<BacnetNetworkPortDispatchIndex, RuntimeTransitionError> {
    use avic_engineering_core::bacnet_port_contract::{
        dispatch_for_port, validate_bacnet_port_set,
    };

    let mut index = BacnetNetworkPortDispatchIndex::new();
    for (network_id, ports) in networks {
        if ports.is_empty() {
            continue;
        }
        if ports
            .iter()
            .any(|port| port.identity.network_id != network_id)
            || validate_bacnet_port_set(&ports).is_err()
        {
            return Err(RuntimeTransitionError::StationModelMismatch);
        }
        for port in &ports {
            if let Some(dispatch) =
                dispatch_for_port(port).map_err(|_| RuntimeTransitionError::StationModelMismatch)?
            {
                let key = (dispatch.network_id.clone(), dispatch.port_id.clone());
                if index.insert(key, dispatch).is_some() {
                    return Err(RuntimeTransitionError::StationModelMismatch);
                }
            }
        }
    }
    Ok(index)
}

/// Remove only points whose canonical Station BACnet ProxyExt has one unique,
/// ACK-confirmed client COV binding. This operates on the scheduler's returned
/// copy, so a later COV failure can resume the original PollList without rebuild.
fn filter_acknowledged_cov_points(
    mut list: NiagaraPollList,
    active_cov_point_ids: &std::collections::BTreeSet<String>,
) -> Option<NiagaraPollList> {
    list.entries
        .retain(|entry| !active_cov_point_ids.contains(&entry.point_id));
    if list.entries.is_empty() {
        return None;
    }
    list.estimated_data_size = list.entries.iter().fold(0_u32, |size, entry| {
        size.saturating_add(entry.estimated_data_size)
    });
    Some(list)
}

/// Single-writer Point/Signal state owned by one Station Runtime instance.
/// Mutation requires &mut self; readers obtain consistent cloned snapshots.
#[derive(Debug)]
pub struct StationRuntime {
    /// Durable command ID/correlation reservations; owned by this Station Runtime.
    command_ledger: Option<CommandLedgerStore>,
    /// Generic Station command arbitration; separate from BACnet Priority_Array ownership.
    station_command_ownership:
        Option<crate::station_command_ownership::StationCommandSourceRegistry>,
    /// Station-owned BACnet lastWriteLevel transition state and durable journal.
    bacnet_priority: BacnetPriorityOwnership,
    /// Outbound BACnet client COV desired state and transaction correlation.
    /// Mutated only by the Station Runtime owner thread; C Worker owns transport only.
    bacnet_client_cov: CovRegistry,
    /// Durable desired-state WAL for outbound client COV; distinct from server delivery state.
    bacnet_client_cov_store: Option<BacnetClientCovJournalStore>,
    bacnet_priority_store: Option<BacnetPriorityJournalStore>,
    point_publication_store: Option<PointPublicationJournalStore>,
    station_id: String,
    generation: u64,
    /// Set once from the sealed verified Manifest set before activation.
    deployment_identity: Option<StationDeploymentIdentity>,
    /// Canonical engineering model installed only from the verified signed Station Artifact.
    station_model: Option<Station>,
    /// Driver protocol catalog captured with the same signed Station Artifact.
    driver_catalog: Option<Vec<DriverManifest>>,
    /// Verified Niagara-style BACnet Network → Port → C backend routing index.
    bacnet_port_dispatches: BacnetNetworkPortDispatchIndex,
    state: StationRuntimeState,
    points: BTreeMap<String, PointValue>,
    /// Ephemeral monotonic receive time for each live point sample. Deliberately
    /// not restored from WAL: after restart a point must be refreshed before writes.
    point_receive_monotonic_ns: BTreeMap<String, u64>,
    /// Runtime-owner event stream. Overflow is detected by cursor readers; events are never silently skipped.
    point_publication_sequence: u64,
    point_publication_start_cursor: u64,
    point_publications: VecDeque<PointPublicationEvent>,
    /// Runtime-owned binding admission state; Supervisor owns process lifecycle.
    control_bindings: ControlBindingRegistry,
    /// Per-dependency warm-up policy compiled from the active Artifact manifest.
    startup_readiness: Option<StartupGraceCoordinator>,
    /// Single-writer FBD scan engine and its canonical Station Point bindings.
    fbd_engine: Option<FbdExecutionEngine>,
    fbd_scheduler: Option<FbdScanScheduler>,
    /// Niagara-compatible BACnet PollList queues; the Station Runtime is the single owner.
    bacnet_poll_scheduler: NiagaraPollScheduler,
    /// Points with an ACK-confirmed client COV subscription are omitted from cyclic PollLists.
    /// DIBS pollNow remains an explicit forced poll. Any COV failure/restart restores polling.
    bacnet_cov_poll_suppressed_points: std::collections::BTreeSet<String>,
    /// Per-device RPM negotiation state; Reject 9/1 is isolated to that BACnet Device.
    bacnet_rpm_capabilities: BTreeMap<(u16, u32), NiagaraRpmCapability>,
    /// Station-owned execution gate mirrored from the durable Niagara DeviceHandler state.
    bacnet_device_communication: BacnetDeviceCommunicationState,
    /// Station-owned bounded TrendLog buffers, configured from the validated Niagara Log Export table.
    bacnet_history: BacnetHistoryRuntimeTable,
    /// Canonical Station History identities and TrendLog dependency edges.
    station_history_manager: StationHistoryManager,
    /// Station-owned COV subscriptions, last-delivered baselines and recipient queues.
    bacnet_cov_subscriptions: BacnetCovSubscriptionTable,
    bacnet_cov_publisher_state: BacnetCovPublisherStateTable,
    bacnet_cov_delivery_queue: BacnetCovDeliveryQueue,
    /// Optional Station-owned durable COV delivery journal, attached by trusted Host configuration.
    bacnet_cov_delivery_store: Option<BacnetCovDeliveryJournalStore>,
    /// Last Station monotonic sample used to checkpoint finite COV subscription lifetimes.
    bacnet_cov_last_monotonic_ms: u64,
    fbd_output_bindings: BTreeMap<String, (String, String)>,
    /// Artifact-declared Worker Point → FBD external input bindings.
    fbd_input_bindings: BTreeMap<String, String>,
    /// Session keys exist only after a completed mutual handshake.
    control_session_keys: BTreeMap<String, SessionKeyMaterial>,
    /// Trusted Artifact capability digest for each pending/active control session.
    control_capability_digests: BTreeMap<String, [u8; 32]>,
    /// Per-session idempotency and strict in-order control message admission.
    control_replay_guards: BTreeMap<String, ControlMessageReplayGuard>,
    /// Independent Runtime → Supervisor response sequence per control session.
    control_outbound_sequences: BTreeMap<String, u64>,
    /// Terminal revocation receipts allow exact retry after a lost final ACK,
    /// without permitting any further lifecycle mutation under the old session.
    revoked_control_tombstones: BTreeMap<String, RevokedControlTombstone>,
    revoked_control_order: std::collections::VecDeque<String>,
}

fn clamp_bacnet_server_deadline_budget_ms(
    request_budget_ms: u32,
    rpc_deadline_ns: u64,
    envelope_deadline_ns: u64,
    now_monotonic_ns: u64,
) -> u32 {
    let effective_deadline_ns = rpc_deadline_ns.min(envelope_deadline_ns);
    let remaining_budget_ms = effective_deadline_ns.saturating_sub(now_monotonic_ns) / 1_000_000;
    request_budget_ms.min(u32::try_from(remaining_budget_ms).unwrap_or(u32::MAX))
}

fn build_station_bacnet_poll_lists(
    station: &Station,
) -> Result<Vec<NiagaraPollList>, RuntimeTransitionError> {
    use avic_engineering_core::bacnet_manager_contract::{
        niagara_balance_poll_order, niagara_build_poll_lists, NiagaraPollEntry,
    };
    use avic_engineering_core::station_model::bacnet_device_instance_from_protocol_address;

    let mut entries = Vec::new();
    let mut seen_point_ids = std::collections::BTreeSet::new();
    for network in &station.networks {
        for driver in &network.drivers {
            for point in &station.points {
                let PointOwner::Physical {
                    network_id,
                    driver_id,
                    device_id,
                    ..
                } = &point.owner
                else {
                    continue;
                };
                if network_id != &network.id || driver_id != &driver.id {
                    continue;
                }
                let Some(proxy) = point.bacnet_proxy.as_ref() else {
                    continue;
                };
                let device = driver
                    .devices
                    .iter()
                    .find(|device| &device.id == device_id)
                    .ok_or(RuntimeTransitionError::StationModelMismatch)?;
                let device_instance =
                    bacnet_device_instance_from_protocol_address(&device.protocol_address)
                        .ok_or(RuntimeTransitionError::StationModelMismatch)?;
                if !proxy.is_valid() || proxy.device_instance != device_instance {
                    return Err(RuntimeTransitionError::StationModelMismatch);
                }
                let port_id = device
                    .port_id
                    .as_deref()
                    .ok_or(RuntimeTransitionError::StationModelMismatch)?;
                let port = driver
                    .bacnet_ports
                    .iter()
                    .find(|port| {
                        port.enabled
                            && port.identity.network_id == network.id
                            && port.identity.port_id == port_id
                    })
                    .ok_or(RuntimeTransitionError::StationModelMismatch)?;
                if !seen_point_ids.insert(point.id.as_str()) {
                    return Err(RuntimeTransitionError::StationModelMismatch);
                }
                entries.push(NiagaraPollEntry {
                    point_id: point.id.clone(),
                    device_instance,
                    network_number: port.identity.network_number,
                    // Conservative ReadAccessSpecification estimate; the Host
                    // re-packs again against each device's negotiated APDU.
                    estimated_data_size: 32,
                });
            }
        }
    }
    if station
        .points
        .iter()
        .any(|point| point.bacnet_proxy.is_some() && !seen_point_ids.contains(point.id.as_str()))
    {
        return Err(RuntimeTransitionError::StationModelMismatch);
    }
    let lists = niagara_build_poll_lists(&entries, 1_476, 1_476)
        .map_err(|_| RuntimeTransitionError::StationModelMismatch)?;
    Ok(niagara_balance_poll_order(&lists))
}

impl StationRuntime {
    /// Construct a Runtime already fenced to a sealed, verified deployment.
    pub fn new_with_deployment_identity(
        identity: StationDeploymentIdentity,
    ) -> Result<Self, RuntimeTransitionError> {
        let mut runtime = Self::new(identity.station_id().to_owned(), identity.generation())?;
        runtime.bind_deployment_identity(identity)?;
        Ok(runtime)
    }

    pub fn new(
        station_id: impl Into<String>,
        generation: u64,
    ) -> Result<Self, RuntimeTransitionError> {
        let station_id = station_id.into();
        if station_id.trim().is_empty() {
            return Err(RuntimeTransitionError::InvalidStationId);
        }
        if generation == 0 {
            return Err(RuntimeTransitionError::InvalidGeneration);
        }
        let station_history_manager = StationHistoryManager::new(station_id.clone(), generation)
            .map_err(|_| RuntimeTransitionError::InvalidStationId)?;
        let point_publication_start_cursor = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos().min(u64::MAX as u128) as u64)
            .unwrap_or(1);
        Ok(Self {
            command_ledger: None,
            station_command_ownership: None,
            bacnet_priority: BacnetPriorityOwnership::default(),
            bacnet_client_cov: CovRegistry::default(),
            bacnet_client_cov_store: None,
            bacnet_priority_store: None,
            point_publication_store: None,
            station_id,
            generation,
            deployment_identity: None,
            station_model: None,
            driver_catalog: None,
            bacnet_port_dispatches: BacnetNetworkPortDispatchIndex::new(),
            state: StationRuntimeState::Prepared,
            points: BTreeMap::new(),
            point_receive_monotonic_ns: BTreeMap::new(),
            point_publication_sequence: point_publication_start_cursor,
            point_publication_start_cursor,
            point_publications: VecDeque::new(),
            control_bindings: ControlBindingRegistry::new(),
            startup_readiness: None,
            fbd_engine: None,
            fbd_scheduler: None,
            bacnet_poll_scheduler: NiagaraPollScheduler::default(),
            bacnet_cov_poll_suppressed_points: std::collections::BTreeSet::new(),
            bacnet_rpm_capabilities: BTreeMap::new(),
            bacnet_device_communication: BacnetDeviceCommunicationState::Enabled,
            bacnet_history: BacnetHistoryRuntimeTable::default(),
            station_history_manager,
            bacnet_cov_subscriptions: BacnetCovSubscriptionTable::default(),
            bacnet_cov_publisher_state: BacnetCovPublisherStateTable::default(),
            bacnet_cov_delivery_queue: BacnetCovDeliveryQueue::default(),
            bacnet_cov_delivery_store: None,
            bacnet_cov_last_monotonic_ms: 0,
            fbd_output_bindings: BTreeMap::new(),
            fbd_input_bindings: BTreeMap::new(),
            control_session_keys: BTreeMap::new(),
            control_capability_digests: BTreeMap::new(),
            control_replay_guards: BTreeMap::new(),
            control_outbound_sequences: BTreeMap::new(),
            revoked_control_tombstones: BTreeMap::new(),
            revoked_control_order: std::collections::VecDeque::new(),
        })
    }

    /// Bind the exact sealed Station deployment before Runtime activation.
    /// This is one-way for the lifetime of this Runtime instance.
    pub fn bind_deployment_identity(
        &mut self,
        identity: StationDeploymentIdentity,
    ) -> Result<(), RuntimeTransitionError> {
        if self.state != StationRuntimeState::Prepared
            || identity.station_id() != self.station_id.as_str()
            || identity.generation() != self.generation
            || identity.installation_id().trim().is_empty()
            || identity.project_id().trim().is_empty()
        {
            return Err(RuntimeTransitionError::DeploymentIdentityMismatch);
        }
        match self.deployment_identity.as_ref() {
            Some(existing) if existing == &identity => Ok(()),
            Some(_) => Err(RuntimeTransitionError::DeploymentIdentityMismatch),
            None => {
                self.deployment_identity = Some(identity);
                Ok(())
            }
        }
    }

    pub fn deployment_identity(&self) -> Option<&StationDeploymentIdentity> {
        self.deployment_identity.as_ref()
    }

    /// Install the canonical Station model from the same verified Artifact as
    /// the deployment identity. This is one-way and available only pre-start.
    pub(crate) fn install_station_model(
        &mut self,
        station: Station,
        driver_catalog: Vec<DriverManifest>,
    ) -> Result<(), RuntimeTransitionError> {
        let identity = self
            .deployment_identity
            .as_ref()
            .ok_or(RuntimeTransitionError::DeploymentIdentityMismatch)?;
        if self.state != StationRuntimeState::Prepared
            || station.id != self.station_id
            || station.revision == 0
            || self.station_model.is_some()
            || self.driver_catalog.is_some()
            || identity.station_id() != station.id
        {
            return Err(RuntimeTransitionError::StationModelMismatch);
        }
        let mut point_ids = std::collections::BTreeSet::new();
        if station
            .points
            .iter()
            .any(|point| point.id.trim().is_empty() || !point_ids.insert(point.id.as_str()))
        {
            return Err(RuntimeTransitionError::StationModelMismatch);
        }
        let mut manifests = std::collections::BTreeMap::new();
        if driver_catalog.iter().any(|manifest| {
            manifest.id.trim().is_empty()
                || manifest.version == 0
                || manifests
                    .insert(manifest.id.as_str(), manifest.version)
                    .is_some()
        }) {
            return Err(RuntimeTransitionError::StationModelMismatch);
        }
        if station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .any(|driver| {
                manifests.get(driver.manifest_id.as_str()) != Some(&driver.manifest_version)
            })
        {
            return Err(RuntimeTransitionError::StationModelMismatch);
        }
        let bacnet_port_dispatches =
            build_bacnet_network_port_dispatch_index(station.networks.iter().map(|network| {
                (
                    network.id.clone(),
                    network
                        .drivers
                        .iter()
                        .flat_map(|driver| driver.bacnet_ports.iter().cloned())
                        .collect(),
                )
            }))?;
        // Build the periodic PollLists from the exact signed ProxyExt bindings.
        // Without this step the scheduler remains empty after deployment and
        // points only update when an engineer explicitly invokes pollNow().
        let poll_lists = build_station_bacnet_poll_lists(&station)?;
        self.bacnet_poll_scheduler
            .replace_bucket(NiagaraPollFrequency::Normal, poll_lists);
        self.station_model = Some(station);
        self.driver_catalog = Some(driver_catalog);
        self.bacnet_port_dispatches = bacnet_port_dispatches;
        Ok(())
    }

    /// Read-only canonical Station model sealed into the active deployment.
    pub fn station_model(&self) -> Option<&Station> {
        self.station_model.as_ref()
    }

    /// Resolve one configured port under its canonical BACnet Network.
    /// Disabled ports are absent from this immutable lookup.
    pub fn bacnet_port_dispatch(
        &self,
        network_id: &str,
        port_id: &str,
    ) -> Option<&avic_engineering_core::bacnet_port_contract::BacnetPortDispatch> {
        self.bacnet_port_dispatches
            .get(&(network_id.to_owned(), port_id.to_owned()))
    }

    /// Enumerate enabled transport ports belonging to one shared Network.
    pub fn bacnet_network_port_dispatches(
        &self,
        network_id: &str,
    ) -> impl Iterator<Item = &avic_engineering_core::bacnet_port_contract::BacnetPortDispatch> + '_
    {
        let network_id = network_id.to_owned();
        self.bacnet_port_dispatches
            .iter()
            .filter(move |((id, _), _)| id == &network_id)
            .map(|(_, dispatch)| dispatch)
    }

    /// Resolve a Niagara manager operation through the exact port declared by
    /// the signed Station Artifact. None means the Network/port pair is unknown;
    /// a disabled or unsupported operation is returned as an explicit error.
    pub fn resolve_bacnet_manager_port_dispatch(
        &self,
        network_id: &str,
        port_id: &str,
        manager: avic_engineering_core::bacnet_manager_contract::BacnetManagerId,
        owner: avic_engineering_core::bacnet_manager_contract::BacnetManagerOwner,
        operation: avic_engineering_core::bacnet_manager_contract::BacnetManagerOperation,
    ) -> Option<
        Result<
            avic_engineering_core::bacnet_manager_contract::BacnetManagerPortDispatch,
            avic_engineering_core::bacnet_manager_contract::BacnetManagerDispatchError,
        >,
    > {
        let station = self.station_model.as_ref()?;
        let port = station
            .networks
            .iter()
            .find(|network| network.id == network_id)?
            .drivers
            .iter()
            .flat_map(|driver| driver.bacnet_ports.iter())
            .find(|port| port.identity.port_id == port_id)?;
        Some(
            avic_engineering_core::bacnet_manager_contract::resolve_manager_port_dispatch(
                manager, owner, operation, port,
            ),
        )
    }

    /// Read-only driver protocol catalog sealed into the same deployment.
    pub fn driver_catalog(&self) -> Option<&[DriverManifest]> {
        self.driver_catalog.as_deref()
    }

    /// Install a compiler-produced FBD IR engine before the Station starts.
    /// The engine is fenced to this exact Station Generation.
    pub fn install_fbd_engine(
        &mut self,
        engine: FbdExecutionEngine,
    ) -> Result<(), StationFbdError> {
        if self.state != StationRuntimeState::Prepared {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        if engine.generation() != self.generation {
            return Err(StationFbdError::GenerationMismatch {
                expected: self.generation,
                received: engine.generation(),
            });
        }
        if self.fbd_engine.is_some() {
            return Err(StationFbdError::InvalidOutputBinding);
        }
        self.fbd_engine = Some(engine);
        Ok(())
    }

    /// Configure a fixed-period scan before Station start. The first deadline
    /// is supplied by the owning monotonic scheduler, not wall-clock time.
    pub fn configure_fbd_schedule(
        &mut self,
        period: Duration,
        first_deadline: Instant,
    ) -> Result<(), StationFbdError> {
        if self.state != StationRuntimeState::Prepared {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        if self.fbd_engine.is_none() || self.fbd_scheduler.is_some() {
            return Err(StationFbdError::InvalidOutputBinding);
        }
        self.fbd_scheduler =
            Some(FbdScanScheduler::new(period, first_deadline).map_err(StationFbdError::Schedule)?);
        Ok(())
    }

    /// Run at most one scan when due. Missed periods are reported and skipped,
    /// never replayed as an unbounded catch-up burst.
    /// Expose the next monotonic FBD deadline to the single Runtime owner loop.
    /// No deadline means no FBD engine/schedule is installed.
    pub fn next_fbd_deadline(&self) -> Option<Instant> {
        self.fbd_scheduler
            .as_ref()
            .map(FbdScanScheduler::next_deadline)
    }

    /// Put the Station into a fail-closed state after an owner-loop execution fault.
    pub(crate) fn fault_owner(&mut self) {
        self.state = StationRuntimeState::Faulted;
    }

    pub fn tick_fbd_scheduled(
        &mut self,
        now_monotonic: Instant,
        now_monotonic_ns: u64,
        now_unix_ns: u64,
    ) -> Result<Option<(u32, FbdTickResult)>, StationFbdError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        let decision = self
            .fbd_scheduler
            .as_mut()
            .ok_or(StationFbdError::ScheduleNotConfigured)?
            .poll(now_monotonic)
            .map_err(StationFbdError::Schedule)?;
        if !decision.due {
            return Ok(None);
        }
        if now_monotonic_ns == 0 {
            return Err(StationFbdError::InvalidMonotonicTimestamp);
        }
        self.execute_fbd_tick(now_monotonic_ns, now_unix_ns)
            .map(|result| Some((decision.skipped_periods, result)))
    }

    /// Rebuild polling suppression from canonical Station Points and
    /// ACK-confirmed COV snapshots. Matching is deliberately one-to-one:
    /// ambiguous duplicate ProxyExts remain polled rather than losing fallback.
    fn refresh_bacnet_cov_poll_suppression(&mut self) {
        self.bacnet_cov_poll_suppressed_points.clear();
        let Some(station) = self.station_model.as_ref() else {
            return;
        };
        let active: Vec<_> = self
            .bacnet_client_cov
            .snapshots()
            .into_iter()
            .filter(|snapshot| {
                matches!(snapshot.state, CovState::Active | CovState::PendingRenew)
                    && snapshot.key.property_identifier.is_some()
            })
            .collect();
        for snapshot in active {
            // CovKey intentionally carries the transport identity, not a UI Point ID.
            // Resolve it back through the signed Station topology and require a
            // unique Device Instance within the exact DriverInstance. If the same
            // instance is present on multiple networks/devices, keep polling.
            let mut devices = station
                .networks
                .iter()
                .flat_map(|network| network.drivers.iter())
                .filter(|driver| driver.id == snapshot.key.driver_instance_id)
                .flat_map(|driver| driver.devices.iter())
                .filter(|device| {
                    avic_engineering_core::station_model::bacnet_device_instance_from_protocol_address(
                        &device.protocol_address,
                    ) == Some(snapshot.key.device_instance)
                });
            let Some(device) = devices.next() else {
                continue;
            };
            if devices.next().is_some() {
                continue;
            }
            let device_id = device.id.as_str();
            let mut matches = station.points.iter().filter(|point| {
                let PointOwner::Physical {
                    driver_id: point_driver_id,
                    device_id: point_device_id,
                    ..
                } = &point.owner
                else {
                    return false;
                };
                let Some(proxy) = point.bacnet_proxy.as_ref() else {
                    return false;
                };
                point_driver_id == &snapshot.key.driver_instance_id
                    && point_device_id == device_id
                    && proxy.device_instance == snapshot.key.device_instance
                    && proxy.object_type == u32::from(snapshot.key.object_type)
                    && proxy.object_instance == snapshot.key.object_instance
                    && Some(proxy.property_id) == snapshot.key.property_identifier
                    && proxy.array_index == snapshot.key.array_index
            });
            if let Some(point) = matches.next() {
                if matches.next().is_none() {
                    self.bacnet_cov_poll_suppressed_points
                        .insert(point.id.clone());
                }
            }
        }
    }

    /// Apply the durable DeviceHandler communication state to Station acquisition.
    /// The DeviceHandler dispatcher calls this only after its state + audit commit.
    pub fn set_bacnet_device_communication_state(&mut self, state: BacnetDeviceCommunicationState) {
        self.bacnet_device_communication = state;
    }

    pub fn bacnet_device_communication_state(&self) -> &BacnetDeviceCommunicationState {
        &self.bacnet_device_communication
    }

    /// Replace one Niagara BACnet polling bucket while the Station is prepared.
    /// PollList identity is scoped to one BACnet network and Device Instance.
    pub fn configure_bacnet_poll_bucket(
        &mut self,
        frequency: NiagaraPollFrequency,
        lists: Vec<NiagaraPollList>,
    ) -> Result<(), StationFbdError> {
        if self.state != StationRuntimeState::Prepared {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        if lists.iter().any(|list| {
            list.device_instance > 4_194_302
                || list.entries.is_empty()
                || list.entries.iter().any(|entry| {
                    entry.point_id.trim().is_empty()
                        || entry.device_instance != list.device_instance
                        || entry.network_number != list.network_number
                })
        }) {
            return Err(StationFbdError::InvalidOutputBinding);
        }
        self.bacnet_poll_scheduler.replace_bucket(frequency, lists);
        Ok(())
    }

    /// Niagara pollNow(): enqueue a device-scoped PollList on the DIBS LIFO stack.
    pub fn queue_bacnet_poll_now(&mut self, list: NiagaraPollList) -> Result<(), StationFbdError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        if list.device_instance > 4_194_302
            || list.entries.is_empty()
            || list.entries.iter().any(|entry| {
                entry.point_id.trim().is_empty()
                    || entry.device_instance != list.device_instance
                    || entry.network_number != list.network_number
            })
        {
            return Err(StationFbdError::InvalidOutputBinding);
        }
        self.bacnet_poll_scheduler.poll_now(list);
        Ok(())
    }

    /// Retry a failed Station-owned PollList using Niagara's adaptive split
    /// policy. This is deliberately separate from RPM capability downgrade:
    /// first retry smaller lists; only a terminal single-entry failure should
    /// drive the per-device ReadProperty fallback decision.
    pub fn retry_failed_bacnet_poll_list(
        &mut self,
        list: &NiagaraPollList,
        failed_count: u32,
        split_count: u32,
    ) -> Result<bool, StationFbdError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        if list.device_instance > 4_194_302
            || list.entries.len() < 2
            || list.entries.iter().any(|entry| {
                entry.point_id.trim().is_empty()
                    || entry.device_instance != list.device_instance
                    || entry.network_number != list.network_number
            })
        {
            return Err(StationFbdError::InvalidOutputBinding);
        }
        Ok(self
            .bacnet_poll_scheduler
            .retry_failed_poll_list(list, failed_count, split_count))
    }

    /// Drain DIBS first, then take at most one due PollList per Fast/Normal/Slow
    /// bucket. The caller dispatches each returned list through Rust Host Control.
    pub fn take_due_bacnet_poll_lists(
        &mut self,
        now_monotonic_ms: u64,
    ) -> Result<Vec<(Option<NiagaraPollFrequency>, NiagaraPollList)>, StationFbdError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        if !self.bacnet_device_communication.permits_initiation() {
            return Ok(Vec::new());
        }
        let mut due = Vec::new();
        // Niagara BBacnetMultiPoll defaults maxDibsPolls to five per pass.
        // DIBS is an explicit pollNow request and is never suppressed by COV.
        for _ in 0..5 {
            let Some(list) = self.bacnet_poll_scheduler.pop_dibs() else {
                break;
            };
            due.push((None, list));
        }
        // Periodic PollLists exclude only uniquely-bound points whose initial
        // SubscribeCOV SimpleACK has been admitted by the Station owner.
        // Empty lists are discarded; a failed/expired/restarted COV immediately
        // returns its point to the ordinary Fast/Normal/Slow scheduler.
        for (frequency, list) in self.bacnet_poll_scheduler.poll_due(now_monotonic_ms) {
            if let Some(filtered) =
                filter_acknowledged_cov_points(list, &self.bacnet_cov_poll_suppressed_points)
            {
                due.push((Some(frequency), filtered));
            }
        }
        Ok(due)
    }

    /// Feed measured C Worker round-trip duration back into Niagara bucket spacing.
    pub fn record_bacnet_poll_duration(
        &mut self,
        frequency: NiagaraPollFrequency,
        duration_ms: u64,
    ) -> Result<(), StationFbdError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        self.bacnet_poll_scheduler
            .record_poll_duration(frequency, duration_ms);
        Ok(())
    }

    /// Return the Station-owned RPM capability for one BACnet Device.
    /// A device starts with the local ceiling; the C Worker's I-Am result is merged after polling.
    pub fn bacnet_rpm_capability(
        &mut self,
        network_number: u16,
        device_instance: u32,
        advertised_max_apdu: u32,
    ) -> Result<NiagaraRpmCapability, StationFbdError> {
        if device_instance > 4_194_302 || !(50..=65_535).contains(&advertised_max_apdu) {
            return Err(StationFbdError::InvalidOutputBinding);
        }
        if self.state != StationRuntimeState::Running {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        Ok(*self
            .bacnet_rpm_capabilities
            .entry((network_number, device_instance))
            .or_insert_with(|| NiagaraRpmCapability::new(advertised_max_apdu)))
    }

    /// Merge the remote I-Am APDU ceiling reported by the active C Worker.
    /// Never raise a ceiling already reduced by a Niagara Reject retry.
    pub fn update_bacnet_rpm_remote_max_apdu(
        &mut self,
        network_number: u16,
        device_instance: u32,
        remote_max_apdu: u32,
    ) -> Result<(), StationFbdError> {
        if device_instance > 4_194_302 || !(50..=65_535).contains(&remote_max_apdu) {
            return Err(StationFbdError::InvalidOutputBinding);
        }
        if self.state != StationRuntimeState::Running {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        let capability = self
            .bacnet_rpm_capabilities
            .get_mut(&(network_number, device_instance))
            .ok_or(StationFbdError::InvalidOutputBinding)?;
        capability.max_apdu = capability.max_apdu.min(remote_max_apdu);
        Ok(())
    }

    /// Record the per-device downgrade after a BACnet Reject. This is Station
    /// Runtime state, never a Host-local cache mutation; a fresh Station start
    /// rebuilds the capability from the next BACnet discovery session.
    pub fn record_bacnet_rpm_reject(
        &mut self,
        network_number: u16,
        device_instance: u32,
        reject: NiagaraRpmReject,
    ) -> Result<NiagaraRpmRecovery, StationFbdError> {
        if device_instance > 4_194_302 {
            return Err(StationFbdError::InvalidOutputBinding);
        }
        if self.state != StationRuntimeState::Running {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        let capability = self
            .bacnet_rpm_capabilities
            .get_mut(&(network_number, device_instance))
            .ok_or(StationFbdError::InvalidOutputBinding)?;
        Ok(
            avic_engineering_core::bacnet_manager_contract::niagara_apply_rpm_reject(
                capability, reject,
            ),
        )
    }

    /// Bind one compiled FBD output to one canonical Station Point before start.
    pub fn bind_fbd_output(
        &mut self,
        point_id: impl Into<String>,
        block_id: impl Into<String>,
        port_id: impl Into<String>,
    ) -> Result<(), StationFbdError> {
        if self.state != StationRuntimeState::Prepared {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        let point_id = point_id.into();
        let block_id = block_id.into();
        let port_id = port_id.into();
        let engine = self
            .fbd_engine
            .as_ref()
            .ok_or(StationFbdError::EngineNotInstalled)?;
        // FBD scan output is an internal Station value publication, not a
        // physical command. Never let it overwrite the last device-reported
        // value of a physical point. Physical outputs require the separately
        // admitted Station command path (LEASE → ARB → VALID → Worker).
        let targets_physical_point = self.station_model.as_ref().is_some_and(|station| {
            station.points.iter().any(|point| {
                point.id == point_id
                    && matches!(
                        &point.owner,
                        avic_engineering_core::station_model::PointOwner::Physical { .. }
                    )
            })
        });
        if targets_physical_point
            || point_id.trim().is_empty()
            || self.points.contains_key(&point_id)
            || self.fbd_output_bindings.contains_key(&point_id)
            || self
                .fbd_output_bindings
                .values()
                .any(|source| source.0 == block_id && source.1 == port_id)
            || !engine.has_output_port(&block_id, &port_id)
        {
            return Err(StationFbdError::InvalidOutputBinding);
        }
        self.fbd_output_bindings
            .insert(point_id, (block_id, port_id));
        Ok(())
    }

    /// Bind one canonical Worker Point to one typed FBD external input before start.
    /// The mapping is explicit and belongs to the active Station Artifact.
    pub fn bind_fbd_input(
        &mut self,
        point_id: impl Into<String>,
        block_id: impl Into<String>,
    ) -> Result<(), StationFbdError> {
        if self.state != StationRuntimeState::Prepared {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        let point_id = point_id.into();
        let block_id = block_id.into();
        let engine = self
            .fbd_engine
            .as_ref()
            .ok_or(StationFbdError::EngineNotInstalled)?;
        if point_id.trim().is_empty()
            || block_id.trim().is_empty()
            || self.fbd_input_bindings.contains_key(&point_id)
            || self
                .fbd_input_bindings
                .values()
                .any(|existing| existing == &block_id)
            || self.fbd_output_bindings.contains_key(&point_id)
            || !engine.has_external_input(&block_id)
        {
            return Err(StationFbdError::InvalidOutputBinding);
        }
        self.fbd_input_bindings.insert(point_id, block_id);
        Ok(())
    }

    /// Admit an external FBD input only while this Station Generation is running.
    pub fn set_fbd_external_input(
        &mut self,
        block_id: &str,
        signal: FbdSignal,
    ) -> Result<(), StationFbdError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        self.fbd_engine
            .as_mut()
            .ok_or(StationFbdError::EngineNotInstalled)?
            .set_external_input(block_id, signal)
            .map_err(StationFbdError::Engine)
    }

    /// Execute exactly one bounded FBD scan and atomically publish all configured
    /// outputs into the Station's canonical Point store.
    fn execute_fbd_tick(
        &mut self,
        now_monotonic_ns: u64,
        now_unix_ns: u64,
    ) -> Result<FbdTickResult, StationFbdError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationFbdError::InvalidRuntimeState(self.state));
        }
        if now_monotonic_ns == 0 {
            return Err(StationFbdError::InvalidMonotonicTimestamp);
        }
        let result = match self
            .fbd_engine
            .as_mut()
            .ok_or(StationFbdError::EngineNotInstalled)?
            .tick()
        {
            Ok(result) => result,
            Err(error) => {
                self.state = StationRuntimeState::Faulted;
                return Err(StationFbdError::Engine(error));
            }
        };

        let mut pending = Vec::with_capacity(self.fbd_output_bindings.len());
        for (point_id, (block_id, port_id)) in &self.fbd_output_bindings {
            let signal = result
                .outputs
                .get(&(block_id.clone(), port_id.clone()))
                .ok_or(StationFbdError::InvalidOutputBinding)?;
            let quality = match signal.quality {
                FbdQuality::Good => PointQuality::Good,
                FbdQuality::Uncertain => PointQuality::Uncertain,
                FbdQuality::Bad => PointQuality::Bad,
                FbdQuality::CommLost => PointQuality::CommLost,
            };
            let point = PointValue {
                value: match signal.value {
                    Some(crate::fbd_runtime::FbdValue::Bool(value)) => Value::Bool(value),
                    Some(crate::fbd_runtime::FbdValue::F64(value)) => {
                        serde_json::Number::from_f64(value)
                            .map(Value::Number)
                            .unwrap_or(Value::Null)
                    }
                    None => Value::Null,
                },
                quality,
                source_timestamp_ns: signal.source_timestamp_ns,
                receive_timestamp_ns: now_unix_ns,
                server_timestamp_ns: now_unix_ns,
                source_id: format!("fbd:{}:{}:{}", result.artifact_id, block_id, port_id),
                generation: result.generation,
                sequence: result.tick_sequence,
                status_flags: 0,
                schema_version: POINT_VALUE_SCHEMA_VERSION,
            };
            self.validate_point(point_id, &point)
                .map_err(StationFbdError::Point)?;
            pending.push((point_id.clone(), point));
        }

        for (point_id, point) in pending {
            self.record_point_publication(&point_id, &point)
                .map_err(StationFbdError::Point)?;
            self.points.insert(point_id.clone(), point);
            self.point_receive_monotonic_ns
                .insert(point_id, now_monotonic_ns);
        }
        Ok(result)
    }

    /// Attach a trusted Station-owned Point publication WAL. This may also be
    /// called by a Runtime endpoint that receives an already-running Station;
    /// the in-memory tail is first committed before the WAL becomes authoritative.
    pub fn attach_point_publication_journal(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> Result<(), RuntimeCommandLedgerError> {
        if !matches!(
            self.state,
            StationRuntimeState::Prepared | StationRuntimeState::Running
        ) || self.point_publication_store.is_some()
        {
            return Err(RuntimeCommandLedgerError::InvalidRuntimeState(self.state));
        }
        let existing_events = self.point_publications.clone();
        if existing_events.front().is_some_and(|first| {
            first.event_id > self.point_publication_start_cursor.saturating_add(1)
        }) {
            // The volatile ring already overflowed before the durable journal
            // was attached. Do not initialize a WAL that would hide that gap.
            return Err(RuntimeCommandLedgerError::NotConfigured);
        }
        let (mut store, recovered) = PointPublicationJournalStore::open(&path, &self.station_id)
            .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
        let mut recovered_point_snapshots = BTreeMap::new();
        for payload in &recovered {
            let point: PointValue = serde_json::from_value(payload.point.clone())
                .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
            recovered_point_snapshots.insert(payload.point_id.clone(), point);
        }
        self.points.extend(recovered_point_snapshots);
        let recovered_last = store.last_event_id();
        let mut events = VecDeque::new();
        for payload in recovered
            .into_iter()
            .rev()
            .take(POINT_PUBLICATION_JOURNAL_CAPACITY)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            let point: PointValue = serde_json::from_value(payload.point)
                .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
            self.points.insert(payload.point_id.clone(), point.clone());
            events.push_back(PointPublicationEvent {
                event_id: payload.event_id,
                point_id: payload.point_id,
                point,
            });
        }
        let mut last_event_id = recovered_last;
        for event in existing_events {
            if event.event_id > last_event_id {
                let payload = PointPublicationWalPayload {
                    event_id: event.event_id,
                    point_id: event.point_id.clone(),
                    point: event.point.clone(),
                };
                store
                    .append(&payload)
                    .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
                self.points
                    .insert(event.point_id.clone(), event.point.clone());
                last_event_id = event.event_id;
                events.push_back(event);
            }
        }
        while events.len() > POINT_PUBLICATION_JOURNAL_CAPACITY {
            events.pop_front();
        }
        self.point_publication_sequence = self.point_publication_sequence.max(last_event_id);
        self.point_publication_start_cursor = if last_event_id == 0 {
            self.point_publication_sequence
        } else {
            0
        };
        self.point_publications = events;
        self.point_publication_store = Some(store);
        Ok(())
    }

    /// Attach the durable command ledger before activation. The path must be
    /// supplied by trusted Host configuration, never by an API request.
    pub fn attach_command_ledger(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> Result<CommandLedgerRecovery, RuntimeCommandLedgerError> {
        if self.state != StationRuntimeState::Prepared
            || self.command_ledger.is_some()
            || self.bacnet_priority_store.is_some()
            || self.point_publication_store.is_some()
        {
            return Err(RuntimeCommandLedgerError::InvalidRuntimeState(self.state));
        }
        let ledger_path = path.as_ref();
        let publication_path = ledger_path.with_extension("point-publications.wal");
        let (publication_store, recovered_publications) =
            PointPublicationJournalStore::open(&publication_path, &self.station_id)
                .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
        let mut recovered_point_snapshots = BTreeMap::new();
        for payload in &recovered_publications {
            let point: PointValue = serde_json::from_value(payload.point.clone())
                .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
            recovered_point_snapshots.insert(payload.point_id.clone(), point);
        }
        self.points.extend(recovered_point_snapshots);
        let priority_path = ledger_path.with_extension("bacnet-priority.wal");
        let (priority_store, recovered_priority) =
            BacnetPriorityJournalStore::open(&priority_path, &self.station_id)
                .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
        let recovered_state: Option<BacnetPriorityOwnership> = recovered_priority
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
        let (ledger, recovery) = CommandLedgerStore::open(ledger_path, self.station_id.clone())?;
        if let Some(mut state) = recovered_state {
            state.require_reconciliation_after_restart();
            self.bacnet_priority = state;
        }
        let recovered_last_event_id = publication_store.last_event_id();
        let mut recovered_events = VecDeque::new();
        for payload in recovered_publications
            .into_iter()
            .rev()
            .take(POINT_PUBLICATION_JOURNAL_CAPACITY)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            let point: PointValue = serde_json::from_value(payload.point)
                .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
            self.points.insert(payload.point_id.clone(), point.clone());
            recovered_events.push_back(PointPublicationEvent {
                event_id: payload.event_id,
                point_id: payload.point_id,
                point,
            });
        }
        self.point_publication_sequence =
            self.point_publication_sequence.max(recovered_last_event_id);
        // A recovered WAL is the source of truth: cursor zero must replay from
        // its first retained record, including records older than the RAM tail.
        self.point_publication_start_cursor = if recovered_last_event_id == 0 {
            self.point_publication_sequence
        } else {
            0
        };
        self.point_publications = recovered_events;
        self.point_publication_store = Some(publication_store);
        self.bacnet_priority_store = Some(priority_store);
        self.command_ledger = Some(ledger);
        Ok(recovery)
    }

    /// True only when the Station Runtime owns an opened durable Point publication WAL.
    pub fn has_durable_point_publication_journal(&self) -> bool {
        self.point_publication_store.is_some()
    }

    pub fn register_point_publication_consumer(
        &mut self,
        consumer_id: &str,
        initial_cursor: u64,
    ) -> Result<u64, RuntimeCommandLedgerError> {
        if !matches!(
            self.state,
            StationRuntimeState::Prepared | StationRuntimeState::Running
        ) {
            return Err(RuntimeCommandLedgerError::InvalidRuntimeState(self.state));
        }
        self.point_publication_store
            .as_mut()
            .ok_or(RuntimeCommandLedgerError::NotConfigured)?
            .register_consumer(consumer_id, initial_cursor)
            .map_err(|_| RuntimeCommandLedgerError::NotConfigured)
    }

    pub fn acknowledge_point_publications(
        &mut self,
        consumer_id: &str,
        event_id: u64,
    ) -> Result<(), RuntimeCommandLedgerError> {
        if !matches!(
            self.state,
            StationRuntimeState::Prepared | StationRuntimeState::Running
        ) {
            return Err(RuntimeCommandLedgerError::InvalidRuntimeState(self.state));
        }
        let store = self
            .point_publication_store
            .as_mut()
            .ok_or(RuntimeCommandLedgerError::NotConfigured)?;
        store
            .acknowledge_consumer(consumer_id, event_id)
            .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
        store
            .compact_acknowledged()
            .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
        Ok(())
    }

    pub fn unregister_point_publication_consumer(
        &mut self,
        consumer_id: &str,
    ) -> Result<bool, RuntimeCommandLedgerError> {
        if !matches!(
            self.state,
            StationRuntimeState::Prepared | StationRuntimeState::Running
        ) {
            return Err(RuntimeCommandLedgerError::InvalidRuntimeState(self.state));
        }
        let store = self
            .point_publication_store
            .as_mut()
            .ok_or(RuntimeCommandLedgerError::NotConfigured)?;
        let removed = store
            .unregister_consumer(consumer_id)
            .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
        store
            .compact_acknowledged()
            .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
        Ok(removed)
    }

    pub fn point_publication_consumers(&self) -> Vec<(String, u64)> {
        self.point_publication_store
            .as_ref()
            .map(|store| store.registered_consumers())
            .unwrap_or_default()
    }

    pub fn minimum_point_publication_consumer_ack(&self) -> Option<u64> {
        self.point_publication_store
            .as_ref()?
            .minimum_consumer_ack()
    }

    /// Attach and recover the Station-owned BACnet priority ownership journal before activation.
    /// The path is trusted Host configuration; a Worker or UI request cannot select it.
    pub fn attach_bacnet_priority_journal(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> Result<(), RuntimeCommandLedgerError> {
        if self.state != StationRuntimeState::Prepared || self.bacnet_priority_store.is_some() {
            return Err(RuntimeCommandLedgerError::InvalidRuntimeState(self.state));
        }
        let (store, recovered) = BacnetPriorityJournalStore::open(path, &self.station_id)
            .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
        if let Some(snapshot) = recovered {
            self.bacnet_priority = serde_json::from_value(snapshot)
                .map_err(|_| RuntimeCommandLedgerError::NotConfigured)?;
            self.bacnet_priority.require_reconciliation_after_restart();
        }
        self.bacnet_priority_store = Some(store);
        Ok(())
    }

    fn persist_bacnet_priority_state(&mut self) -> Result<(), PriorityTransitionError> {
        let Some(store) = self.bacnet_priority_store.as_mut() else {
            return Err(PriorityTransitionError::PersistenceUnavailable);
        };
        let snapshot = serde_json::to_value(&self.bacnet_priority)
            .map_err(|_| PriorityTransitionError::PersistenceFailed)?;
        if store.persist(&snapshot).is_err() {
            self.fault_owner();
            return Err(PriorityTransitionError::PersistenceFailed);
        }
        Ok(())
    }

    /// Begin a serialized Niagara lastWriteLevel transition after LEASE/ARB/VALID admission.
    pub fn begin_bacnet_priority_write(
        &mut self,
        point_id: &str,
        command_id: &str,
        requested_priority: u8,
        requested_value: BacnetPriorityWriteValue,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        if self.state != StationRuntimeState::Running {
            return Err(PriorityTransitionError::RuntimeNotRunning);
        }
        let transition = self.bacnet_priority.begin_write(
            point_id,
            command_id,
            requested_priority,
            requested_value,
        )?;
        self.persist_bacnet_priority_state()?;
        Ok(transition)
    }

    /// Begin a manual NULL relinquish only for the currently Station-owned level.
    pub fn begin_bacnet_priority_relinquish(
        &mut self,
        point_id: &str,
        command_id: &str,
        priority: u8,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        if self.state != StationRuntimeState::Running {
            return Err(PriorityTransitionError::RuntimeNotRunning);
        }
        let transition = self
            .bacnet_priority
            .begin_relinquish(point_id, command_id, priority)?;
        self.persist_bacnet_priority_state()?;
        Ok(transition)
    }
    /// Record the independently verified new Priority_Array slot.
    pub fn confirm_bacnet_priority_new_slot(
        &mut self,
        token: u64,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        let transition = self.bacnet_priority.confirm_new_slot(token)?;
        self.persist_bacnet_priority_state()?;
        Ok(transition)
    }

    /// Complete only after the previous slot was independently read back as NULL.
    pub fn confirm_bacnet_priority_previous_relinquished(
        &mut self,
        token: u64,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        let transition = self.bacnet_priority.confirm_previous_relinquished(token)?;
        self.persist_bacnet_priority_state()?;
        Ok(transition)
    }

    /// Poison a transition after timeout or ambiguous Worker outcome.
    pub fn mark_bacnet_priority_uncertain(
        &mut self,
        token: u64,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        let transition = self.bacnet_priority.mark_uncertain(token)?;
        self.persist_bacnet_priority_state()?;
        Ok(transition)
    }

    /// Return the Station-owned in-flight transition for Host recovery planning.
    pub fn pending_bacnet_priority_transition(&self, point_id: &str) -> Option<PriorityTransition> {
        self.bacnet_priority.pending_transition(point_id)
    }

    /// Reconcile only from independent reads of the exact old/new Priority_Array slots.
    /// A returned transition means Host Control must still relinquish the old slot.
    pub fn reconcile_bacnet_priority(
        &mut self,
        point_id: &str,
        observations: &[PrioritySlotObservation],
    ) -> Result<Option<PriorityTransition>, PriorityTransitionError> {
        let transition = self
            .bacnet_priority
            .reconcile_from_slots(point_id, observations)?;
        self.persist_bacnet_priority_state()?;
        Ok(transition)
    }

    pub fn bacnet_last_write_level(&self, point_id: &str) -> Option<u8> {
        self.bacnet_priority.last_write_level(point_id)
    }

    pub fn bacnet_last_write_value(&self, point_id: &str) -> Option<BacnetPriorityWriteValue> {
        self.bacnet_priority.last_write_value(point_id)
    }

    /// Attach the Station-owned durable client COV intent journal before activation.
    /// The trusted Host supplies the path; no Worker/API caller may choose it.
    pub fn attach_bacnet_client_cov_journal(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> Result<usize, CovError> {
        if self.state != StationRuntimeState::Prepared
            || self.bacnet_client_cov_store.is_some()
            || !self.bacnet_client_cov.is_empty()
        {
            return Err(CovError::AlreadyExists);
        }
        let (store, desired) = BacnetClientCovJournalStore::open(path, &self.station_id)
            .map_err(|_| CovError::Persistence)?;
        self.bacnet_client_cov.restore_desired(desired.clone())?;
        self.bacnet_client_cov_store = Some(store);
        Ok(desired.len())
    }

    pub fn has_durable_bacnet_client_cov_journal(&self) -> bool {
        self.bacnet_client_cov_store.is_some()
    }

    fn persist_bacnet_client_cov_intent(&mut self) -> Result<(), CovError> {
        let Some(store) = self.bacnet_client_cov_store.as_mut() else {
            #[cfg(test)]
            {
                return Ok(());
            }
            #[cfg(not(test))]
            {
                self.fault_owner();
                return Err(CovError::Persistence);
            }
        };
        let desired: Vec<CovDesiredSubscription> = self.bacnet_client_cov.desired_subscriptions();
        if store.persist(&desired).is_err() {
            self.fault_owner();
            return Err(CovError::Persistence);
        }
        Ok(())
    }

    /// Begin a COV operation; its desired state is fsynced before the command may leave Station.
    pub fn begin_bacnet_client_cov(
        &mut self,
        key: CovKey,
        operation: CovOperation,
        confirmed: bool,
        lifetime_seconds: u32,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<CovCommand, CovError> {
        self.begin_bacnet_client_cov_with_increment(
            key,
            operation,
            confirmed,
            lifetime_seconds,
            None,
            now_monotonic_ms,
            worker_epoch,
        )
    }

    // The method deliberately carries the complete COV operation and worker fence.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_bacnet_client_cov_with_increment(
        &mut self,
        key: CovKey,
        operation: CovOperation,
        confirmed: bool,
        lifetime_seconds: u32,
        cov_increment: Option<crate::bacnet_client_cov::CovIncrement>,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<CovCommand, CovError> {
        let previous = self.bacnet_client_cov.clone();
        let command = match operation {
            CovOperation::Subscribe => self.bacnet_client_cov.subscribe_with_increment(
                key.clone(),
                confirmed,
                lifetime_seconds,
                cov_increment,
                now_monotonic_ms,
                self.generation,
                worker_epoch,
            ),
            CovOperation::Unsubscribe => {
                if cov_increment.is_some() {
                    return Err(CovError::InvalidCovIncrement);
                }
                self.bacnet_client_cov.unsubscribe(
                    &key,
                    now_monotonic_ms,
                    self.generation,
                    worker_epoch,
                )
            }
            CovOperation::Renew => {
                if cov_increment.is_some()
                    && self
                        .bacnet_client_cov
                        .snapshot(&key)
                        .is_none_or(|snapshot| snapshot.cov_increment != cov_increment)
                {
                    return Err(CovError::ConfigurationMismatch);
                }
                self.bacnet_client_cov.renew(
                    &key,
                    confirmed,
                    lifetime_seconds,
                    now_monotonic_ms,
                    self.generation,
                    worker_epoch,
                )
            }
        }?;
        if let Err(error) = self.persist_bacnet_client_cov_intent() {
            self.bacnet_client_cov = previous;
            return Err(error);
        }
        Ok(command)
    }

    /// Apply a verified C Worker SimpleACK and persist the resulting desired state.
    pub fn acknowledge_bacnet_client_cov(
        &mut self,
        driver_instance_id: &str,
        request_id: u8,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<(), CovError> {
        let previous = self.bacnet_client_cov.clone();
        self.bacnet_client_cov.acknowledge(
            driver_instance_id,
            request_id,
            now_monotonic_ms,
            self.generation,
            worker_epoch,
        )?;
        if let Err(error) = self.persist_bacnet_client_cov_intent() {
            self.bacnet_client_cov = previous;
            return Err(error);
        }
        self.refresh_bacnet_cov_poll_suppression();
        Ok(())
    }

    /// Apply a verified C Worker Error/Reject/Abort/timeout and persist the intent.
    pub fn fail_bacnet_client_cov(
        &mut self,
        driver_instance_id: &str,
        request_id: u8,
        reason: &str,
        worker_epoch: u64,
    ) -> Result<(), CovError> {
        let previous = self.bacnet_client_cov.clone();
        self.bacnet_client_cov.fail(
            driver_instance_id,
            request_id,
            reason,
            self.generation,
            worker_epoch,
        )?;
        if let Err(error) = self.persist_bacnet_client_cov_intent() {
            self.bacnet_client_cov = previous;
            return Err(error);
        }
        self.refresh_bacnet_cov_poll_suppression();
        Ok(())
    }

    /// Reconcile only after a new trusted Worker binding is installed.
    /// The intent snapshot is committed before any returned command is dispatched.
    pub fn restart_bacnet_client_cov(
        &mut self,
        driver_instance_id: &str,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<Vec<CovCommand>, CovError> {
        let previous = self.bacnet_client_cov.clone();
        let commands = self.bacnet_client_cov.worker_restarted(
            driver_instance_id,
            now_monotonic_ms,
            self.generation,
            worker_epoch,
        )?;
        if let Err(error) = self.persist_bacnet_client_cov_intent() {
            self.bacnet_client_cov = previous;
            return Err(error);
        }
        self.refresh_bacnet_cov_poll_suppression();
        Ok(commands)
    }

    pub fn bacnet_client_cov_tick(
        &mut self,
        driver_instance_id: &str,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Vec<CovCommand> {
        let previous = self.bacnet_client_cov.clone();
        let previous_snapshots = self.bacnet_client_cov.snapshots();
        let commands = self.bacnet_client_cov.tick(
            driver_instance_id,
            now_monotonic_ms,
            self.generation,
            worker_epoch,
        );
        // The Host calls this pump frequently. Avoid appending identical WAL
        // snapshots on every idle cycle; persist only an actual state transition
        // (including timeout-to-Failed) or a newly issued Worker command.
        if commands.is_empty() && self.bacnet_client_cov.snapshots() == previous_snapshots {
            return commands;
        }
        if self.persist_bacnet_client_cov_intent().is_err() {
            self.bacnet_client_cov = previous;
            return Vec::new();
        }
        self.refresh_bacnet_cov_poll_suppression();
        commands
    }

    pub fn bacnet_client_cov_snapshot(&self, key: &CovKey) -> Option<CovSnapshot> {
        self.bacnet_client_cov.snapshot(key)
    }

    pub fn bacnet_client_cov_snapshots(&self) -> Vec<CovSnapshot> {
        self.bacnet_client_cov.snapshots()
    }

    /// Attach the Station-owned durable COV delivery journal before activation.
    /// The path is trusted Host configuration and is never accepted from a Worker/API request.
    pub fn attach_bacnet_cov_delivery_journal(
        &mut self,
        path: impl AsRef<std::path::Path>,
        now_monotonic_ms: u64,
    ) -> Result<usize, StationCovError> {
        if self.state != StationRuntimeState::Prepared || self.bacnet_cov_delivery_store.is_some() {
            return Err(StationCovError::InvalidRuntimeState(self.state));
        }
        let (store, recovered) =
            BacnetCovDeliveryJournalStore::open(path, &self.station_id, now_monotonic_ms)
                .map_err(|error| StationCovError::Persistence(format!("{error:?}")))?;
        self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
        let recovered_count = if let Some(snapshot) = recovered {
            self.restore_bacnet_cov_delivery_snapshot(snapshot, now_monotonic_ms)?
        } else {
            0
        };
        self.bacnet_cov_delivery_store = Some(store);
        self.persist_bacnet_cov_delivery_state()?;
        Ok(recovered_count)
    }

    fn restore_bacnet_cov_delivery_snapshot(
        &mut self,
        snapshot: BacnetCovDeliverySnapshot,
        now_monotonic_ms: u64,
    ) -> Result<usize, StationCovError> {
        self.bacnet_cov_subscriptions = snapshot.subscriptions;
        self.bacnet_cov_publisher_state = snapshot.publisher_state;
        self.bacnet_cov_delivery_queue = snapshot.queue;
        Ok(self
            .bacnet_cov_delivery_queue
            .recover_after_restart(now_monotonic_ms))
    }

    fn persist_bacnet_cov_delivery_state(&mut self) -> Result<(), StationCovError> {
        let result = if let Some(store) = self.bacnet_cov_delivery_store.as_mut() {
            store.persist(
                &self.bacnet_cov_delivery_queue,
                &self.bacnet_cov_subscriptions,
                &self.bacnet_cov_publisher_state,
                self.bacnet_cov_last_monotonic_ms,
            )
        } else {
            return Ok(());
        };
        if let Err(error) = result {
            // Do not continue or retry against mutated in-memory state after a
            // failed durable commit. Fault the owner; restart recovery restores
            // the last committed snapshot and reclaims any uncommitted lease.
            self.fault_owner();
            return Err(StationCovError::Persistence(format!("{error:?}")));
        }
        Ok(())
    }

    /// Persist and sync the command reservation before the caller may write
    /// any bytes to an authenticated Worker command transport.
    pub fn reserve_command_before_dispatch(
        &mut self,
        frame: &CommandDispatchFrame,
        binding: &TrustedCommandBinding,
        now_monotonic_ns: u64,
    ) -> Result<u64, RuntimeCommandLedgerError> {
        if self.state != StationRuntimeState::Running {
            return Err(RuntimeCommandLedgerError::InvalidRuntimeState(self.state));
        }
        if binding.station_id != self.station_id
            || binding.generation != self.generation
            || frame.station_id != self.station_id
            || frame.generation != self.generation
        {
            return Err(RuntimeCommandLedgerError::StationOrGenerationMismatch);
        }
        let ledger = self
            .command_ledger
            .as_mut()
            .ok_or(RuntimeCommandLedgerError::NotConfigured)?;
        Ok(ledger.reserve(frame, binding, now_monotonic_ns)?)
    }

    /// Reserve a command against the currently active Supervisor-issued Worker
    /// lease. This is the single conversion boundary from the sealed ingress
    /// binding to the command-channel identity; callers cannot supply lease IDs.
    /// The command deadline must not outlive the active lease deadline.
    pub fn reserve_command_from_active_worker(
        &mut self,
        frame: &CommandDispatchFrame,
        ingress: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
        now_monotonic_ns: u64,
    ) -> Result<u64, RuntimeCommandLedgerError> {
        if !self.validate_worker_ingress_binding(ingress, now_monotonic_ms) {
            return Err(RuntimeCommandLedgerError::WorkerBindingNotActive);
        }
        let lease_deadline_ns = ingress
            .lease_deadline_ms()
            .checked_mul(1_000_000)
            .ok_or(RuntimeCommandLedgerError::LeaseDeadlineInvalid)?;
        if frame.deadline_monotonic_ns >= lease_deadline_ns
            || frame.worker_id != ingress.worker_id()
            || frame.driver_instance_id != ingress.driver_instance_id()
            || frame.station_id != ingress.station_id()
            || frame.artifact_id != ingress.artifact_id()
            || frame.lease_id != ingress.lease_id()
            || frame.generation != ingress.generation()
            || frame.fencing_epoch != ingress.epoch()
        {
            return Err(RuntimeCommandLedgerError::StationOrGenerationMismatch);
        }
        let trusted = ingress.trusted_command_binding();
        self.reserve_command_before_dispatch(frame, &trusted, now_monotonic_ns)
    }

    /// Host startup preflight: command dispatch is unavailable until the
    /// Station-specific journal has been opened, recovered and exclusively locked.
    pub fn command_ledger_ready(&self) -> bool {
        self.command_ledger
            .as_ref()
            .is_some_and(|ledger| !ledger.is_poisoned())
    }

    pub fn command_reservation_count(&self) -> Option<usize> {
        self.command_ledger
            .as_ref()
            .map(CommandLedgerStore::reservation_count)
    }

    pub fn station_id(&self) -> &str {
        &self.station_id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn state(&self) -> StationRuntimeState {
        self.state
    }

    pub fn start(&mut self) -> Result<(), RuntimeTransitionError> {
        if self.state != StationRuntimeState::Prepared {
            return Err(RuntimeTransitionError::InvalidState {
                current: self.state,
                operation: "start",
            });
        }
        if self.fbd_engine.is_some() && self.fbd_scheduler.is_none() {
            return Err(RuntimeTransitionError::FbdScheduleNotConfigured);
        }
        self.state = StationRuntimeState::Running;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), RuntimeTransitionError> {
        if self.state != StationRuntimeState::Running {
            return Err(RuntimeTransitionError::InvalidState {
                current: self.state,
                operation: "stop",
            });
        }
        self.clear_bacnet_cov_state();
        self.state = StationRuntimeState::Stopped;
        Ok(())
    }

    /// Mark a running runtime as faulted and reject further point publication.
    /// This local state transition is not HA fencing or process supervision.
    pub fn fault(&mut self) -> Result<(), RuntimeTransitionError> {
        if self.state != StationRuntimeState::Running {
            return Err(RuntimeTransitionError::InvalidState {
                current: self.state,
                operation: "fault",
            });
        }
        self.clear_bacnet_cov_state();
        self.state = StationRuntimeState::Faulted;
        Ok(())
    }

    /// Prepare a newer generation after a clean stop or explicit fault.
    /// Old values are discarded; this is not Hot Reload or HA takeover.
    pub fn prepare_generation(&mut self, generation: u64) -> Result<(), RuntimeTransitionError> {
        if !matches!(
            self.state,
            StationRuntimeState::Stopped | StationRuntimeState::Faulted
        ) {
            return Err(RuntimeTransitionError::InvalidState {
                current: self.state,
                operation: "prepare_generation",
            });
        }
        if generation <= self.generation {
            return Err(RuntimeTransitionError::GenerationMustIncrease {
                current: self.generation,
                requested: generation,
            });
        }
        if self.control_bindings.has_unreleased_bindings()
            || !self.control_session_keys.is_empty()
            || !self.control_replay_guards.is_empty()
        {
            return Err(RuntimeTransitionError::BindingsStillOwned);
        }
        self.generation = generation;
        self.points.clear();
        // Monotonic timestamps are process-local evidence; never carry them
        // across Station generations, even when the Point IDs are unchanged.
        self.point_receive_monotonic_ns.clear();
        self.fbd_engine = None;
        self.fbd_scheduler = None;
        self.bacnet_poll_scheduler = NiagaraPollScheduler::default();
        self.bacnet_device_communication = BacnetDeviceCommunicationState::Enabled;
        self.bacnet_history = BacnetHistoryRuntimeTable::default();
        self.clear_bacnet_cov_state();
        self.fbd_output_bindings.clear();
        // A new Artifact Generation must load its own signed dependency policy.
        self.startup_readiness = None;
        self.state = StationRuntimeState::Prepared;
        Ok(())
    }

    /// Resolve the unique live control binding for a Worker in this Station
    /// Generation. Transport adapters may use this to bind an endpoint, but
    /// MUST revalidate the lease before every enqueue and before publication.
    pub fn active_worker_ingress_binding(
        &self,
        worker_id: &str,
        now_monotonic_ms: u64,
    ) -> Option<TrustedWorkerIngressBinding> {
        if self.state != StationRuntimeState::Running {
            return None;
        }
        let binding = self
            .control_bindings
            .active_binding_for_worker(worker_id, now_monotonic_ms)?;
        if binding.descriptor.station_id != self.station_id
            || binding.descriptor.generation != self.generation
        {
            return None;
        }
        TrustedWorkerIngressBinding::from_active_snapshot(&binding, now_monotonic_ms)
    }

    /// Revalidate an opaque ingress binding at the transport admission point.
    /// This checks the current Runtime registry, exact process identity, Station
    /// Generation and live lease; a previously issued token is never sufficient
    /// authority on its own.
    pub fn validate_worker_ingress_binding(
        &mut self,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> bool {
        if self.state != StationRuntimeState::Running || binding.generation() != self.generation {
            return false;
        }
        let Some(snapshot) = self.control_bindings.snapshot(binding.session_id()) else {
            return false;
        };
        if snapshot.state != crate::control_sync::BindingState::Active
            || snapshot.descriptor.station_id != self.station_id
            || snapshot.descriptor.worker_id != binding.worker_id()
            || snapshot.descriptor.station_id != binding.station_id()
            || snapshot.descriptor.driver_instance_id != binding.driver_instance_id()
            || snapshot.descriptor.artifact_id != binding.artifact_id()
            || snapshot.descriptor.lease_id != binding.lease_id()
            || snapshot.descriptor.generation != binding.generation()
            || snapshot.descriptor.epoch != binding.epoch()
            || snapshot.process_identity.as_ref() != Some(binding.process_identity())
            || snapshot.authenticated_key_id.is_none()
        {
            return false;
        }
        self.control_bindings.admits(
            binding.session_id(),
            binding.worker_id(),
            binding.generation(),
            binding.epoch(),
            now_monotonic_ms,
        )
    }

    /// Mutable access is intended only for the single Station Runtime control
    /// owner. It is not exposed through telemetry IPC or Python Core.
    pub fn control_bindings_mut(&mut self) -> &mut ControlBindingRegistry {
        &mut self.control_bindings
    }

    /// Register a session key only after the pre-session mutual handshake has
    /// completed and the caller has supplied the capability digest from the
    /// trusted Artifact/Binding manifest.
    pub fn register_control_session_key(
        &mut self,
        key: SessionKeyMaterial,
        expected_context: &SessionContext,
        expected_capability_digest: [u8; 32],
    ) -> Result<(), RuntimeControlError> {
        if !matches!(
            self.state,
            StationRuntimeState::Prepared | StationRuntimeState::Running
        ) {
            return Err(RuntimeControlError::InvalidRuntimeState(self.state));
        }
        expected_context
            .validate()
            .map_err(|_| RuntimeControlError::InvalidSessionContext)?;
        if key.context() != expected_context
            || expected_context.station_id != self.station_id
            || expected_context.generation != self.generation
        {
            return Err(RuntimeControlError::InvalidSessionContext);
        }
        if expected_capability_digest.iter().all(|byte| *byte == 0) {
            return Err(RuntimeControlError::CapabilityDigestMismatch);
        }
        let session_id = expected_context.session_id.clone();
        if self.control_session_keys.contains_key(&session_id) {
            return Err(RuntimeControlError::InvalidSessionContext);
        }
        let guard = ControlMessageReplayGuard::new(4096)?;
        self.control_session_keys.insert(session_id.clone(), key);
        self.control_capability_digests
            .insert(session_id.clone(), expected_capability_digest);
        self.control_replay_guards.insert(session_id.clone(), guard);
        self.control_outbound_sequences.insert(session_id, 0);
        Ok(())
    }

    /// Close a one-request authenticated transport session after its reply has
    /// been produced. The Worker binding/lease remains owned by ControlBindingRegistry;
    /// only the connection-scoped MAC key and replay state are discarded.
    pub fn unregister_control_session_key(
        &mut self,
        session_id: &str,
    ) -> Result<(), RuntimeControlError> {
        // BindingRevoked already moved the key into a bounded idempotency tombstone.
        if self.revoked_control_tombstones.contains_key(session_id) {
            return Ok(());
        }
        if !self.control_session_keys.contains_key(session_id)
            || !self.control_capability_digests.contains_key(session_id)
            || !self.control_replay_guards.contains_key(session_id)
            || !self.control_outbound_sequences.contains_key(session_id)
        {
            return Err(RuntimeControlError::UnknownSession(session_id.to_owned()));
        }
        self.control_session_keys.remove(session_id);
        self.control_capability_digests.remove(session_id);
        self.control_replay_guards.remove(session_id);
        self.control_outbound_sequences.remove(session_id);
        Ok(())
    }

    /// Apply one Supervisor → Station Runtime lifecycle frame. The channel is
    /// control-plane only: telemetry and physical commands never pass through it.
    pub fn apply_supervisor_control_frame(
        &mut self,
        session_id: &str,
        frame: &[u8],
        now_monotonic_ms: u64,
    ) -> Result<RuntimeControlOutcome, RuntimeControlError> {
        if self.state != StationRuntimeState::Running {
            return Err(RuntimeControlError::InvalidRuntimeState(self.state));
        }
        let now_monotonic_ns = now_monotonic_ms
            .checked_mul(1_000_000)
            .ok_or(RuntimeControlError::MonotonicOverflow)?;
        if let Some(tombstone) = self.revoked_control_tombstones.get(session_id) {
            let envelope =
                ControlEnvelope::decode_authenticated(frame, &tombstone.key, now_monotonic_ns)?;
            let canonical_digest: [u8; 32] = Sha256::digest(frame).into();
            if envelope.message_type == ControlMessageType::BindingRevoked
                && envelope.sequence == tombstone.sequence
                && envelope.message_id == tombstone.message_id
                && canonical_digest == tombstone.canonical_digest
            {
                return Ok(RuntimeControlOutcome::Duplicate);
            }
            return Err(RuntimeControlError::UnknownSession(session_id.to_owned()));
        }
        let envelope = {
            let key = self
                .control_session_keys
                .get(session_id)
                .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?;
            ControlEnvelope::decode_authenticated(frame, key, now_monotonic_ns)?
        };
        if envelope.session_id != session_id {
            return Err(RuntimeControlError::InvalidSessionContext);
        }
        if envelope.station_id != self.station_id {
            return Err(RuntimeControlError::WrongStation);
        }
        if envelope.generation != self.generation {
            return Err(RuntimeControlError::WrongGeneration);
        }
        let expected_capability_digest = self
            .control_capability_digests
            .get(session_id)
            .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?;
        if &envelope.capability_digest != expected_capability_digest {
            return Err(RuntimeControlError::CapabilityDigestMismatch);
        }

        let canonical_digest: [u8; 32] = Sha256::digest(frame).into();
        let classification = self
            .control_replay_guards
            .get(session_id)
            .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?
            .classify(envelope.sequence, envelope.message_id, canonical_digest)?;
        if classification == ControlMessageAcceptance::Duplicate {
            return Ok(RuntimeControlOutcome::Duplicate);
        }

        let mut remove_session = false;
        let outcome = match envelope.message_type {
            ControlMessageType::PrepareBinding => {
                if envelope.payload.len() != 8 {
                    return Err(RuntimeControlError::InvalidPayload);
                }
                let lease_duration_ms = u64::from_be_bytes(
                    envelope.payload[..8]
                        .try_into()
                        .map_err(|_| RuntimeControlError::InvalidPayload)?,
                );
                // The authenticated pre-session handshake binds the lease ID to
                // this session key. Recover it from that verified context; never
                // infer it from session_id or accept it from the lifecycle frame.
                let lease_id = self
                    .control_session_keys
                    .get(session_id)
                    .map(|key| key.context().lease_id.clone())
                    .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?;
                let descriptor = BindingDescriptor {
                    station_id: envelope.station_id.clone(),
                    worker_id: envelope.worker_id.clone(),
                    driver_instance_id: envelope.driver_instance_id.clone(),
                    artifact_id: envelope.artifact_id.clone(),
                    capability_digest: envelope.capability_digest,
                    generation: envelope.generation,
                    epoch: envelope.epoch,
                    session_id: envelope.session_id.clone(),
                    lease_id,
                    control_revision: envelope.control_revision,
                    protocol_version: CONTROL_PROTOCOL_VERSION,
                    lease_duration_ms,
                };
                self.control_bindings.prepare(descriptor)?;
                let key = self
                    .control_session_keys
                    .get(session_id)
                    .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?;
                self.control_bindings
                    .authenticate_session_key(session_id, key)?;
                RuntimeControlOutcome::BindingPrepared
            }
            ControlMessageType::WorkerReady => {
                let identity = decode_process_identity(&envelope.payload)?;
                self.control_bindings
                    .process_started(session_id, identity.clone())?;
                self.control_bindings.worker_ready(session_id, &identity)?;
                RuntimeControlOutcome::WorkerReady
            }
            ControlMessageType::ActivateBinding => {
                if !envelope.payload.is_empty() {
                    return Err(RuntimeControlError::InvalidPayload);
                }
                self.control_bindings
                    .activate(session_id, now_monotonic_ms)?;
                RuntimeControlOutcome::BindingActive
            }
            ControlMessageType::RenewBinding => {
                if !envelope.payload.is_empty() {
                    return Err(RuntimeControlError::InvalidPayload);
                }
                self.control_bindings.renew_lease(
                    session_id,
                    envelope.sequence,
                    now_monotonic_ms,
                )?;
                RuntimeControlOutcome::LeaseRenewed
            }
            ControlMessageType::RevokeBinding => {
                if !envelope.payload.is_empty() {
                    return Err(RuntimeControlError::InvalidPayload);
                }
                self.control_bindings.revoke(session_id)?;
                RuntimeControlOutcome::BindingRevoking
            }
            ControlMessageType::BindingRevoked => {
                let identity = decode_process_identity(&envelope.payload)?;
                self.control_bindings
                    .confirm_process_reaped(session_id, &identity)?;
                remove_session = true;
                RuntimeControlOutcome::BindingRevoked
            }
            ControlMessageType::StationRpcRequest => {
                let request =
                    crate::station_control_rpc::StationControlRpcRequest::decode(&envelope.payload)
                        .map_err(|_| RuntimeControlError::InvalidPayload)?;
                let context = self
                    .control_session_keys
                    .get(session_id)
                    .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?
                    .context();
                let now_monotonic_ns = now_monotonic_ms
                    .checked_mul(1_000_000)
                    .ok_or(RuntimeControlError::MonotonicOverflow)?;
                if request.request_id != envelope.message_id
                    || request.sequence != envelope.sequence
                    || request.deadline_monotonic_ns != envelope.deadline_monotonic_ns
                    || request.deadline_monotonic_ns <= now_monotonic_ns
                    || request.deadline_monotonic_ns - now_monotonic_ns > 30_000_000_000
                    || request.station_id != self.station_id
                    || request.generation != self.generation
                    || request.epoch != context.epoch
                {
                    return Err(RuntimeControlError::InvalidSessionContext);
                }
                RuntimeControlOutcome::StationRpc
            }
            message_type => {
                return Err(RuntimeControlError::UnexpectedMessageDirection(
                    message_type,
                ));
            }
        };

        self.control_replay_guards
            .get_mut(session_id)
            .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?
            .record(envelope.sequence, envelope.message_id, canonical_digest)?;
        if remove_session {
            let key = self
                .control_session_keys
                .remove(session_id)
                .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?;
            let capability_digest = self
                .control_capability_digests
                .remove(session_id)
                .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?;
            self.control_replay_guards.remove(session_id);
            let outbound_sequence = self
                .control_outbound_sequences
                .remove(session_id)
                .unwrap_or(0);
            if self.revoked_control_order.len() == REVOKED_CONTROL_TOMBSTONE_CAPACITY {
                if let Some(expired_session) = self.revoked_control_order.pop_front() {
                    self.revoked_control_tombstones.remove(&expired_session);
                }
            }
            self.revoked_control_order.push_back(session_id.to_owned());
            self.revoked_control_tombstones.insert(
                session_id.to_owned(),
                RevokedControlTombstone {
                    key,
                    sequence: envelope.sequence,
                    message_id: envelope.message_id,
                    canonical_digest,
                    capability_digest,
                    outbound_sequence,
                },
            );
        }
        Ok(outcome)
    }

    /// Produce a signed Runtime → Supervisor acknowledgement correlated to
    /// the exact inbound control message. The Runtime response sequence is
    /// independent from the Supervisor request sequence.
    fn encode_supervisor_control_reply<F, G>(
        &mut self,
        session_id: &str,
        request_frame: &[u8],
        now_monotonic_ns: u64,
        response_ttl_ns: u64,
        dispatch_bacnet_server_rpc: &mut F,
        dispatch_station_rpc: &mut G,
    ) -> Result<Vec<u8>, RuntimeControlError>
    where
        F: FnMut(
            &mut StationRuntime,
            &crate::bacnet_server_rpc::BacnetServerRpcRequest,
            &TrustedWorkerIngressBinding,
        ) -> crate::bacnet_server_rpc::BacnetServerRpcResponse,
        G: FnMut(
            &mut StationRuntime,
            &crate::station_control_rpc::StationControlRpcRequest,
            &crate::session_auth::SessionContext,
            u64,
        ) -> Option<(
            crate::station_control_rpc::StationControlRpcStatus,
            Option<String>,
            Vec<u8>,
        )>,
    {
        if response_ttl_ns == 0 {
            return Err(RuntimeControlError::InvalidPayload);
        }
        let (request, capability_digest) =
            if let Some(key) = self.control_session_keys.get(session_id) {
                let request =
                    ControlEnvelope::decode_authenticated(request_frame, key, now_monotonic_ns)?;
                let digest = *self
                    .control_capability_digests
                    .get(session_id)
                    .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?;
                (request, digest)
            } else if let Some(tombstone) = self.revoked_control_tombstones.get(session_id) {
                let request = ControlEnvelope::decode_authenticated(
                    request_frame,
                    &tombstone.key,
                    now_monotonic_ns,
                )?;
                (request, tombstone.capability_digest)
            } else {
                return Err(RuntimeControlError::UnknownSession(session_id.to_owned()));
            };
        if request.session_id != session_id
            || request.station_id != self.station_id
            || request.generation == 0
            || request.capability_digest != capability_digest
        {
            return Err(RuntimeControlError::InvalidSessionContext);
        }
        let response_type = match request.message_type {
            ControlMessageType::PrepareBinding => ControlMessageType::BindingPrepared,
            ControlMessageType::WorkerReady => ControlMessageType::WorkerReadyAccepted,
            ControlMessageType::ActivateBinding => ControlMessageType::BindingActive,
            ControlMessageType::RenewBinding => ControlMessageType::LeaseRenewed,
            ControlMessageType::RevokeBinding => ControlMessageType::BindingRevoking,
            ControlMessageType::BindingRevoked => ControlMessageType::BindingRevoked,
            ControlMessageType::StationRpcRequest => ControlMessageType::StationRpcResponse,
            message_type => {
                return Err(RuntimeControlError::UnexpectedMessageDirection(
                    message_type,
                ));
            }
        };
        let sequence = if self.control_session_keys.contains_key(session_id) {
            let next = self
                .control_outbound_sequences
                .get_mut(session_id)
                .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?;
            *next = next
                .checked_add(1)
                .ok_or(RuntimeControlError::MonotonicOverflow)?;
            *next
        } else {
            let tombstone = self
                .revoked_control_tombstones
                .get_mut(session_id)
                .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?;
            tombstone.outbound_sequence = tombstone
                .outbound_sequence
                .checked_add(1)
                .ok_or(RuntimeControlError::MonotonicOverflow)?;
            tombstone.outbound_sequence
        };
        let now_deadline = now_monotonic_ns
            .checked_add(response_ttl_ns)
            .ok_or(RuntimeControlError::MonotonicOverflow)?;
        let mut message_id = [0u8; 16];
        let nonce = crate::session_auth::generate_nonce()
            .map_err(|_| RuntimeControlError::InvalidSessionContext)?;
        message_id.copy_from_slice(&nonce[..16]);
        let response_payload = if request.message_type == ControlMessageType::StationRpcRequest {
            let rpc_request =
                crate::station_control_rpc::StationControlRpcRequest::decode(&request.payload)
                    .map_err(|_| RuntimeControlError::InvalidPayload)?;
            let (status, error_code, body) = match rpc_request.operation {
                crate::station_control_rpc::StationControlRpcOperation::RecordBacnetPollDuration => {
                    let measurement: crate::station_control_rpc::StationControlRecordPollDuration =
                        serde_json::from_slice(&rpc_request.body)
                            .map_err(|_| RuntimeControlError::InvalidPayload)?;
                    if measurement.duration_ms > 600_000 {
                        return Err(RuntimeControlError::InvalidPayload);
                    }
                    let frequency = match measurement.frequency.as_str() {
                        "fast" => {
                            avic_engineering_core::bacnet_manager_contract::NiagaraPollFrequency::Fast
                        }
                        "normal" => {
                            avic_engineering_core::bacnet_manager_contract::NiagaraPollFrequency::Normal
                        }
                        "slow" => {
                            avic_engineering_core::bacnet_manager_contract::NiagaraPollFrequency::Slow
                        }
                        _ => return Err(RuntimeControlError::InvalidPayload),
                    };
                    self.record_bacnet_poll_duration(frequency, measurement.duration_ms)
                        .map_err(|_| RuntimeControlError::InvalidPayload)?;
                    (
                        crate::station_control_rpc::StationControlRpcStatus::Ok,
                        None,
                        Vec::new(),
                    )
                }
                crate::station_control_rpc::StationControlRpcOperation::RuntimeIdentity => {
                    if !rpc_request.body.is_empty() {
                        return Err(RuntimeControlError::InvalidPayload);
                    }
                    let identity = crate::station_control_rpc::StationControlRuntimeIdentity {
                        schema_version:
                            crate::station_control_service::STATION_RUNTIME_IDENTITY_SCHEMA,
                        runtime_version: env!("CARGO_PKG_VERSION").to_owned(),
                        runtime_api_major:
                            crate::station_control_service::STATION_RUNTIME_API_MAJOR,
                        control_protocol_version: CONTROL_PROTOCOL_VERSION,
                        station_id: self.station_id.clone(),
                        generation: self.generation,
                        runtime_state: format!("{:?}", self.state),
                        capabilities: vec!["station-control.v1".to_owned()],
                        readiness: "NotEvaluated".to_owned(),
                    };
                    let body = serde_json::to_vec(&identity)
                        .map_err(|_| RuntimeControlError::InvalidPayload)?;
                    if body.len() > crate::station_control_rpc::MAX_STATION_CONTROL_RPC_BODY_BYTES {
                        return Err(RuntimeControlError::InvalidPayload);
                    }
                    (
                        crate::station_control_rpc::StationControlRpcStatus::Ok,
                        None,
                        body,
                    )
                }
                crate::station_control_rpc::StationControlRpcOperation::UnregisterWorkerLane
                | crate::station_control_rpc::StationControlRpcOperation::RegisterWorkerLane => {
                    let context = self
                        .control_session_keys
                        .get(session_id)
                        .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?
                        .context()
                        .clone();
                    if context.station_id != self.station_id
                        || context.generation != self.generation
                        || rpc_request.station_id != context.station_id
                        || rpc_request.generation != context.generation
                        || rpc_request.epoch != context.epoch
                        || rpc_request.deadline_monotonic_ns <= now_monotonic_ns
                        || rpc_request.deadline_monotonic_ns - now_monotonic_ns > 30_000_000_000
                    {
                        return Err(RuntimeControlError::InvalidSessionContext);
                    }
                    match dispatch_station_rpc(self, &rpc_request, &context, now_monotonic_ns) {
                        Some(result) => result,
                        None => (
                            crate::station_control_rpc::StationControlRpcStatus::Rejected,
                            Some("station_worker_lane_dispatch_unavailable".to_owned()),
                            Vec::new(),
                        ),
                    }
                }
                crate::station_control_rpc::StationControlRpcOperation::BacnetServerRequest => {
                    let mut server_request: crate::bacnet_server_rpc::BacnetServerRpcRequest =
                        serde_json::from_slice(&rpc_request.body)
                            .map_err(|_| RuntimeControlError::InvalidPayload)?;
                    server_request
                        .validate()
                        .map_err(|_| RuntimeControlError::InvalidPayload)?;
                    // The inner BACnet service budget must never outlive the
                    // authenticated outer Station Control RPC deadline.
                    server_request.deadline_budget_ms = clamp_bacnet_server_deadline_budget_ms(
                        server_request.deadline_budget_ms,
                        rpc_request.deadline_monotonic_ns,
                        request.deadline_monotonic_ns,
                        now_monotonic_ns,
                    );
                    let context = self
                        .control_session_keys
                        .get(session_id)
                        .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?
                        .context()
                        .clone();
                    if context.station_id != self.station_id
                        || context.generation != self.generation
                        || server_request.station_generation != context.generation
                        || server_request.worker_epoch != context.epoch
                    {
                        return Err(RuntimeControlError::InvalidSessionContext);
                    }
                    let binding = (server_request.deadline_budget_ms != 0)
                        .then(|| {
                            self.active_worker_ingress_binding(
                                &context.worker_id,
                                now_monotonic_ns / 1_000_000,
                            )
                        })
                        .flatten()
                        .filter(|binding| {
                            binding.session_id() == context.session_id
                                && binding.worker_id() == context.worker_id
                                && binding.station_id() == context.station_id
                                && binding.driver_instance_id() == context.driver_instance_id
                                && binding.artifact_id() == context.artifact_id
                                && binding.generation() == context.generation
                                && binding.epoch() == context.epoch
                        });
                    let response = match binding {
                        Some(binding) => {
                            let candidate =
                                dispatch_bacnet_server_rpc(self, &server_request, &binding);
                            if candidate.validate_for(&server_request).is_ok() {
                                candidate
                            } else {
                                crate::bacnet_server_rpc::BacnetServerRpcResponse {
                                    schema_version:
                                        crate::bacnet_server_rpc::BACNET_SERVER_RPC_SCHEMA_VERSION,
                                    rpc_id: server_request.rpc_id.clone(),
                                    invoke_id: server_request.invoke_id,
                                    service: server_request.service,
                                    station_generation: server_request.station_generation,
                                    worker_epoch: server_request.worker_epoch,
                                    outcome: crate::bacnet_server_rpc::BacnetServerRpcOutcome::Abort {
                                        reason: 0,
                                    },
                                }
                            }
                        }
                        None => crate::bacnet_server_rpc::BacnetServerRpcResponse {
                            schema_version:
                                crate::bacnet_server_rpc::BACNET_SERVER_RPC_SCHEMA_VERSION,
                            rpc_id: server_request.rpc_id.clone(),
                            invoke_id: server_request.invoke_id,
                            service: server_request.service,
                            station_generation: server_request.station_generation,
                            worker_epoch: server_request.worker_epoch,
                            outcome: crate::bacnet_server_rpc::BacnetServerRpcOutcome::Abort {
                                reason: 0,
                            },
                        },
                    };
                    let body = serde_json::to_vec(&response)
                        .map_err(|_| RuntimeControlError::InvalidPayload)?;
                    if body.len()
                        > crate::station_control_rpc::MAX_STATION_CONTROL_RPC_BODY_BYTES
                    {
                        (
                            crate::station_control_rpc::StationControlRpcStatus::Rejected,
                            Some("bacnet_server_response_too_large".to_owned()),
                            Vec::new(),
                        )
                    } else {
                        (
                            crate::station_control_rpc::StationControlRpcStatus::Ok,
                            None,
                            body,
                        )
                    }
                }
                _ => (
                    crate::station_control_rpc::StationControlRpcStatus::Unsupported,
                    Some("rpc_operation_not_enabled".to_owned()),
                    Vec::new(),
                ),
            };
            crate::station_control_rpc::StationControlRpcResponse {
                version: crate::station_control_rpc::STATION_CONTROL_RPC_VERSION,
                request_id: rpc_request.request_id,
                sequence: rpc_request.sequence,
                status,
                error_code,
                body,
            }
            .encode()
            .map_err(|_| RuntimeControlError::InvalidPayload)?
        } else {
            Vec::new()
        };
        let response = ControlEnvelope {
            message_type: response_type,
            message_id,
            correlation_id: request.message_id,
            control_revision: request.control_revision,
            sequence,
            deadline_monotonic_ns: now_deadline,
            station_id: request.station_id,
            worker_id: request.worker_id,
            driver_instance_id: request.driver_instance_id,
            artifact_id: request.artifact_id,
            generation: request.generation,
            epoch: request.epoch,
            session_id: request.session_id,
            key_id: if let Some(key) = self.control_session_keys.get(session_id) {
                key.key_id().to_owned()
            } else {
                self.revoked_control_tombstones
                    .get(session_id)
                    .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?
                    .key
                    .key_id()
                    .to_owned()
            },
            capability_digest,
            payload: response_payload,
        };
        if let Some(key) = self.control_session_keys.get(session_id) {
            Ok(response.encode_authenticated(key)?)
        } else {
            let tombstone = self
                .revoked_control_tombstones
                .get(session_id)
                .ok_or_else(|| RuntimeControlError::UnknownSession(session_id.to_owned()))?;
            Ok(response.encode_authenticated(&tombstone.key)?)
        }
    }

    /// Apply a Supervisor lifecycle frame and return its authenticated response
    /// in one call. The caller writes the response only after this method succeeds.
    pub fn apply_supervisor_control_frame_with_reply(
        &mut self,
        session_id: &str,
        frame: &[u8],
        now_monotonic_ms: u64,
        response_ttl_ns: u64,
    ) -> Result<(RuntimeControlOutcome, Vec<u8>), RuntimeControlError> {
        self.apply_supervisor_control_frame_with_reply_and_bacnet_server_dispatcher(
            session_id,
            frame,
            now_monotonic_ms,
            response_ttl_ns,
            |_runtime, request, _binding| crate::bacnet_server_rpc::BacnetServerRpcResponse {
                schema_version: crate::bacnet_server_rpc::BACNET_SERVER_RPC_SCHEMA_VERSION,
                rpc_id: request.rpc_id.clone(),
                invoke_id: request.invoke_id,
                service: request.service,
                station_generation: request.station_generation,
                worker_epoch: request.worker_epoch,
                outcome: crate::bacnet_server_rpc::BacnetServerRpcOutcome::Abort { reason: 0 },
            },
        )
    }

    /// Apply one authenticated frame and dispatch an inbound BACnet Server APDU
    /// while still inside the sole Station owner turn. The binding is reconstructed
    /// from the authenticated session and the live Runtime registry; callers never
    /// supply or serialize a TrustedWorkerIngressBinding.
    pub fn apply_supervisor_control_frame_with_reply_and_bacnet_server_dispatcher<F>(
        &mut self,
        session_id: &str,
        frame: &[u8],
        now_monotonic_ms: u64,
        response_ttl_ns: u64,
        dispatch_bacnet_server_rpc: F,
    ) -> Result<(RuntimeControlOutcome, Vec<u8>), RuntimeControlError>
    where
        F: FnMut(
            &mut StationRuntime,
            &crate::bacnet_server_rpc::BacnetServerRpcRequest,
            &TrustedWorkerIngressBinding,
        ) -> crate::bacnet_server_rpc::BacnetServerRpcResponse,
    {
        self.apply_supervisor_control_frame_with_reply_and_dispatchers(
            session_id,
            frame,
            now_monotonic_ms,
            response_ttl_ns,
            dispatch_bacnet_server_rpc,
            |_runtime, _request, _context, _now| None,
        )
    }

    /// The Station owner supplies both BACnet APDU dispatch and Station lane
    /// lifecycle dispatch. Both execute in the same serialized owner turn.
    pub fn apply_supervisor_control_frame_with_reply_and_dispatchers<F, G>(
        &mut self,
        session_id: &str,
        frame: &[u8],
        now_monotonic_ms: u64,
        response_ttl_ns: u64,
        mut dispatch_bacnet_server_rpc: F,
        mut dispatch_station_rpc: G,
    ) -> Result<(RuntimeControlOutcome, Vec<u8>), RuntimeControlError>
    where
        F: FnMut(
            &mut StationRuntime,
            &crate::bacnet_server_rpc::BacnetServerRpcRequest,
            &TrustedWorkerIngressBinding,
        ) -> crate::bacnet_server_rpc::BacnetServerRpcResponse,
        G: FnMut(
            &mut StationRuntime,
            &crate::station_control_rpc::StationControlRpcRequest,
            &crate::session_auth::SessionContext,
            u64,
        ) -> Option<(
            crate::station_control_rpc::StationControlRpcStatus,
            Option<String>,
            Vec<u8>,
        )>,
    {
        let outcome = self.apply_supervisor_control_frame(session_id, frame, now_monotonic_ms)?;
        let now_monotonic_ns = now_monotonic_ms
            .checked_mul(1_000_000)
            .ok_or(RuntimeControlError::MonotonicOverflow)?;
        let response = self.encode_supervisor_control_reply(
            session_id,
            frame,
            now_monotonic_ns,
            response_ttl_ns,
            &mut dispatch_bacnet_server_rpc,
            &mut dispatch_station_rpc,
        )?;
        Ok((outcome, response))
    }

    /// Publish only when the control-plane binding admits this exact Worker,
    /// Generation, Epoch and live lease. Frame sequence validation remains the
    /// responsibility of WorkerSessionGuard at the transport boundary.
    // This API intentionally carries the complete fencing tuple at the publish boundary.
    #[allow(clippy::too_many_arguments)]
    pub fn publish_point_from_binding(
        &mut self,
        session_id: &str,
        worker_id: &str,
        epoch: u64,
        now_monotonic_ms: u64,
        received_monotonic_ns: u64,
        point_id: impl Into<String>,
        mut point: PointValue,
    ) -> Result<(), PointPublishError> {
        if !self.control_bindings.admits(
            session_id,
            worker_id,
            point.generation,
            epoch,
            now_monotonic_ms,
        ) {
            return Err(PointPublishError::SessionNotAdmitted);
        }
        let point_id = point_id.into();
        // WorkerSessionGuard has already validated the authenticated frame's
        // monotonic sequence. PointValue.sequence is Station's per-Point
        // publication sequence; quality-only Station events may advance it
        // beyond the Worker-wide frame sequence, so rebase this accepted
        // live sample instead of rejecting recovery after CommLost/Bad.
        if let Some(current) = self.points.get(&point_id) {
            if point.sequence <= current.sequence {
                point.sequence = current
                    .sequence
                    .checked_add(1)
                    .ok_or(PointPublishError::PublicationPersistenceFailed)?;
            }
        }
        self.validate_point(&point_id, &point)?;
        let now_monotonic_ns = now_monotonic_ms
            .checked_mul(1_000_000)
            .ok_or(PointPublishError::StartupReadinessRejected)?;
        if received_monotonic_ns == 0
            || received_monotonic_ns > now_monotonic_ns.saturating_add(999_999)
        {
            return Err(PointPublishError::StartupReadinessRejected);
        }
        self.commit_point_value(point_id, point, received_monotonic_ns)
    }

    /// Commit an owner-authorized observation through the same readiness, FBD,
    /// WAL and snapshot path used by authenticated Worker telemetry.
    fn commit_point_value(
        &mut self,
        point_id: String,
        point: PointValue,
        received_monotonic_ns: u64,
    ) -> Result<(), PointPublishError> {
        if let Some(readiness) = self.startup_readiness.as_mut() {
            // Only dependencies explicitly declared by this Artifact participate.
            if readiness.dependency_readiness(&point_id).is_ok() {
                let quality = match point.quality {
                    PointQuality::Good => EffectiveQuality::Good,
                    PointQuality::Uncertain => EffectiveQuality::Uncertain,
                    PointQuality::Bad => EffectiveQuality::Bad,
                    PointQuality::CommLost => EffectiveQuality::CommLost,
                };
                readiness
                    .observe_sample(
                        &point_id,
                        point.generation,
                        quality,
                        received_monotonic_ns,
                        received_monotonic_ns,
                    )
                    .map_err(|_| PointPublishError::StartupReadinessRejected)?;
            }
        }
        if let Some(block_id) = self.fbd_input_bindings.get(&point_id).cloned() {
            let engine = self
                .fbd_engine
                .as_ref()
                .ok_or(PointPublishError::StartupReadinessRejected)?;
            let artifact_id = engine.artifact_id().to_owned();
            let (quality, value) = match point.quality {
                PointQuality::Good | PointQuality::Uncertain => {
                    if let Some(value) = point.value.as_bool() {
                        (
                            if point.quality == PointQuality::Good {
                                FbdQuality::Good
                            } else {
                                FbdQuality::Uncertain
                            },
                            Some(crate::fbd_runtime::FbdValue::Bool(value)),
                        )
                    } else if let Some(value) =
                        point.value.as_f64().filter(|value| value.is_finite())
                    {
                        (
                            if point.quality == PointQuality::Good {
                                FbdQuality::Good
                            } else {
                                FbdQuality::Uncertain
                            },
                            Some(crate::fbd_runtime::FbdValue::F64(value)),
                        )
                    } else {
                        (FbdQuality::Bad, None)
                    }
                }
                PointQuality::Bad => (FbdQuality::Bad, None),
                PointQuality::CommLost => (FbdQuality::CommLost, None),
            };
            let signal = FbdSignal {
                value,
                quality,
                source_timestamp_ns: point.source_timestamp_ns,
                sequence: point.sequence,
                generation: point.generation,
                artifact_id,
            };
            self.fbd_engine
                .as_mut()
                .ok_or(PointPublishError::StartupReadinessRejected)?
                .set_external_input(&block_id, signal)
                .map_err(|_| PointPublishError::StartupReadinessRejected)?;
        }
        self.record_point_publication(&point_id, &point)?;
        self.point_receive_monotonic_ns
            .insert(point_id.clone(), received_monotonic_ns);
        self.points.insert(point_id, point);
        Ok(())
    }

    /// Mark only points owned by the exact Worker lane with a BACnet quality
    /// transition. Uncertain is used when Present_Value arrived but required
    /// Status_Flags could not be established. The last value and source timestamp
    /// are retained; sequence advances and the transition is journaled.
    pub fn mark_worker_points_quality(
        &mut self,
        source_id: &str,
        point_ids: &[String],
        quality: PointQuality,
        now_unix_ns: u64,
        received_monotonic_ns: u64,
    ) -> Result<usize, PointPublishError> {
        if self.state != StationRuntimeState::Running
            || source_id.trim().is_empty()
            || now_unix_ns == 0
            || received_monotonic_ns == 0
            || point_ids.len() > 4_096
            || !matches!(
                quality,
                PointQuality::Uncertain | PointQuality::Bad | PointQuality::CommLost
            )
        {
            return Err(PointPublishError::StartupReadinessRejected);
        }
        let mut changed = 0usize;
        for point_id in point_ids {
            let Some(current) = self.points.get(point_id).cloned() else {
                continue;
            };
            if current.source_id != source_id || current.quality == quality {
                continue;
            }
            let sequence = current
                .sequence
                .checked_add(1)
                .ok_or(PointPublishError::PublicationPersistenceFailed)?;
            let updated = PointValue {
                value: current.value,
                quality,
                source_timestamp_ns: current.source_timestamp_ns,
                receive_timestamp_ns: now_unix_ns,
                server_timestamp_ns: now_unix_ns,
                source_id: current.source_id,
                generation: current.generation,
                sequence,
                status_flags: current.status_flags,
                schema_version: current.schema_version,
            };
            self.validate_point(point_id, &updated)?;
            self.commit_point_value(point_id.clone(), updated, received_monotonic_ns)?;
            changed += 1;
        }
        Ok(changed)
    }

    /// Worker lifecycle revocation uses the same Station-owned quality path.
    pub fn mark_worker_points_comm_lost(
        &mut self,
        source_id: &str,
        point_ids: &[String],
        now_unix_ns: u64,
        received_monotonic_ns: u64,
    ) -> Result<usize, PointPublishError> {
        self.mark_worker_points_quality(
            source_id,
            point_ids,
            PointQuality::CommLost,
            now_unix_ns,
            received_monotonic_ns,
        )
    }

    /// Append one accepted publication to the Runtime-owned event stream.
    /// The bounded stream reports cursor expiry instead of returning a partial history.
    fn record_point_publication(
        &mut self,
        point_id: &str,
        point: &PointValue,
    ) -> Result<(), PointPublishError> {
        let event_id = self
            .point_publication_sequence
            .checked_add(1)
            .ok_or(PointPublishError::PublicationPersistenceFailed)?;
        let payload = PointPublicationWalPayload {
            event_id,
            point_id: point_id.to_owned(),
            point: point.clone(),
        };
        if let Some(store) = self.point_publication_store.as_mut() {
            store
                .append(&payload)
                .map_err(|_| PointPublishError::PublicationPersistenceFailed)?;
        }
        self.point_publication_sequence = event_id;
        self.point_publications.push_back(PointPublicationEvent {
            event_id,
            point_id: point_id.to_owned(),
            point: point.clone(),
        });
        while self.point_publications.len() > POINT_PUBLICATION_JOURNAL_CAPACITY {
            self.point_publications.pop_front();
        }
        Ok(())
    }

    /// Latest Station-owned point publication event ID. This is a cheap
    /// in-memory watermark; consumers use it to avoid polling the WAL when idle.
    pub fn point_publication_sequence(&self) -> u64 {
        self.point_publication_sequence
    }

    /// Read events after an exclusive cursor. Returns None when the cursor has
    /// fallen behind the bounded journal; callers must fail closed and reconcile.
    pub fn point_publications_since(
        &mut self,
        after_event_id: u64,
        limit: usize,
    ) -> Option<Vec<PointPublicationEvent>> {
        if limit == 0 || limit > 4096 {
            return None;
        }
        let effective_cursor = if after_event_id == 0 {
            self.point_publication_start_cursor
        } else {
            after_event_id
        };
        if let Some(store) = self.point_publication_store.as_mut() {
            let records = store.read_after::<Value>(effective_cursor, limit).ok()?;
            let mut events = Vec::with_capacity(records.len());
            for record in records {
                let point = serde_json::from_value(record.point).ok()?;
                events.push(PointPublicationEvent {
                    event_id: record.event_id,
                    point_id: record.point_id,
                    point,
                });
            }
            return Some(events);
        }
        #[cfg(test)]
        {
            if let Some(first) = self.point_publications.front() {
                if effective_cursor.saturating_add(1) < first.event_id {
                    return None;
                }
            }
            Some(
                self.point_publications
                    .iter()
                    .filter(|event| event.event_id > effective_cursor)
                    .take(limit)
                    .cloned()
                    .collect(),
            )
        }
        #[cfg(not(test))]
        {
            // Production History must never silently fall back to a volatile ring.
            // The owner must have attached its Station-owned durable WAL first.
            None
        }
    }

    /// Test-only direct publication helper. Production telemetry must enter
    /// through the authenticated Worker ingress and Station Runtime owner queue.
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn publish_point(
        &mut self,
        point_id: impl Into<String>,
        point: PointValue,
    ) -> Result<(), PointPublishError> {
        let point_id = point_id.into();
        self.validate_point(&point_id, &point)?;
        self.record_point_publication(&point_id, &point)?;
        self.points.insert(point_id, point);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_test_point_receive_monotonic_ns(
        &mut self,
        point_id: &str,
        receive_monotonic_ns: u64,
    ) {
        self.point_receive_monotonic_ns
            .insert(point_id.to_owned(), receive_monotonic_ns);
    }

    fn validate_point(&self, point_id: &str, point: &PointValue) -> Result<(), PointPublishError> {
        if self.state != StationRuntimeState::Running {
            return Err(PointPublishError::RuntimeNotRunning);
        }
        if point_id.trim().is_empty() {
            return Err(PointPublishError::InvalidPointId);
        }
        if point.source_id.trim().is_empty() {
            return Err(PointPublishError::InvalidSourceId);
        }
        if point.schema_version != POINT_VALUE_SCHEMA_VERSION {
            return Err(PointPublishError::UnsupportedSchemaVersion);
        }
        if point.generation != self.generation {
            return Err(PointPublishError::StaleGeneration {
                expected: self.generation,
                received: point.generation,
            });
        }
        if let Some(current) = self.points.get(point_id) {
            if point.sequence <= current.sequence {
                return Err(PointPublishError::StaleSequence {
                    current: current.sequence,
                    received: point.sequence,
                });
            }
        }
        Ok(())
    }

    /// Load the signed Artifact's dependency policies before Runtime start.
    /// Policy is Generation-scoped and is discarded on every Generation change.
    pub fn configure_startup_readiness(
        &mut self,
        policies: impl IntoIterator<Item = StartupDependencyPolicy>,
        now_monotonic_ns: u64,
    ) -> Result<(), StartupReadinessError> {
        if self.state != StationRuntimeState::Prepared {
            return Err(StartupReadinessError::InvalidRuntimeState(self.state));
        }
        let coordinator = StartupGraceCoordinator::new(self.generation, now_monotonic_ns, policies)
            .map_err(StartupReadinessError::Policy)?;
        self.startup_readiness = Some(coordinator);
        Ok(())
    }

    /// Advance per-dependency startup/freshness deadlines using monotonic time.
    pub fn tick_startup_readiness(
        &mut self,
        now_monotonic_ns: u64,
    ) -> Result<(), StartupReadinessError> {
        self.startup_readiness
            .as_mut()
            .ok_or(StartupReadinessError::NotConfigured)?
            .tick(now_monotonic_ns)
            .map_err(StartupReadinessError::Policy)
    }

    pub fn dependency_readiness(
        &self,
        dependency_id: &str,
    ) -> Result<DependencyReadiness, StartupReadinessError> {
        self.startup_readiness
            .as_ref()
            .ok_or(StartupReadinessError::NotConfigured)?
            .dependency_readiness(dependency_id)
            .map_err(StartupReadinessError::Policy)
    }

    /// Command Engine integration point: every command must supply its exact
    /// dependency set; no deferred command queue is created by Startup Grace.
    pub fn command_dependency_admission(
        &mut self,
        dependency_ids: &[String],
        now_monotonic_ns: u64,
    ) -> Result<CommandAdmission, StartupReadinessError> {
        let readiness = self
            .startup_readiness
            .as_mut()
            .ok_or(StartupReadinessError::NotConfigured)?;
        readiness
            .tick(now_monotonic_ns)
            .map_err(StartupReadinessError::Policy)?;
        readiness
            .command_admission(dependency_ids)
            .map_err(StartupReadinessError::Policy)
    }

    /// Read-only canonical Station History catalog for this exact generation.
    pub fn station_history_manager(&self) -> &StationHistoryManager {
        &self.station_history_manager
    }

    /// Register one durable Station History identity. The identity is owned by
    /// Station and must exist before a BACnet TrendLog can bind to it.
    pub fn register_station_history(
        &mut self,
        descriptor: StationHistoryDescriptor,
    ) -> Result<(), StationHistoryError> {
        if !matches!(
            self.state,
            StationRuntimeState::Prepared | StationRuntimeState::Running
        ) {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        let mut next = self.station_history_manager.clone();
        next.register(descriptor)
            .map_err(StationHistoryError::Manager)?;
        self.station_history_manager = next;
        Ok(())
    }

    pub fn update_station_history_enabled(
        &mut self,
        history_id: &str,
        expected_revision: u64,
        enabled: bool,
    ) -> Result<u64, StationHistoryError> {
        if !matches!(
            self.state,
            StationRuntimeState::Prepared | StationRuntimeState::Running
        ) {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        let mut next = self.station_history_manager.clone();
        let revision = next
            .update_enabled(history_id, expected_revision, enabled)
            .map_err(StationHistoryError::Manager)?;
        self.station_history_manager = next;
        Ok(revision)
    }

    pub fn remove_station_history(
        &mut self,
        history_id: &str,
        expected_revision: u64,
    ) -> Result<StationHistoryDescriptor, StationHistoryError> {
        if !matches!(
            self.state,
            StationRuntimeState::Prepared | StationRuntimeState::Running
        ) {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        let mut next = self.station_history_manager.clone();
        let descriptor = next
            .remove(history_id, expected_revision)
            .map_err(StationHistoryError::Manager)?;
        self.station_history_manager = next;
        Ok(descriptor)
    }

    /// Configure Niagara Log Export descriptors before Station activation.
    /// Every source binding must resolve in the canonical Station History
    /// Manager and is fenced to this exact Station generation.
    pub fn configure_bacnet_history_exports(
        &mut self,
        device_instance: u32,
        exports: &BacnetHistoryExportTable,
    ) -> Result<(), StationHistoryError> {
        if self.state != StationRuntimeState::Prepared {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        exports.validate().map_err(StationHistoryError::Resource)?;
        let mut manager = self.station_history_manager.clone();
        let mut trend_logs = Vec::with_capacity(exports.descriptors.len());
        for descriptor in exports.descriptors.values() {
            if descriptor.histories.iter().any(|binding| {
                binding.station_id != self.station_id || binding.generation != self.generation
            }) {
                return Err(StationHistoryError::InvalidStationBinding);
            }
            manager
                .validate_bindings(&descriptor.histories)
                .map_err(StationHistoryError::Manager)?;
            trend_logs.push((
                device_instance,
                descriptor.object_instance,
                descriptor
                    .histories
                    .iter()
                    .map(|binding| binding.history_id.clone())
                    .collect(),
            ));
        }
        manager
            .synchronize_trend_logs(&trend_logs)
            .map_err(StationHistoryError::Manager)?;
        let mut next = BacnetHistoryRuntimeTable::default();
        next.insert_export_table_with_station_manager(exports, &manager)
            .map_err(StationHistoryError::History)?;
        self.station_history_manager = manager;
        self.bacnet_history = next;
        Ok(())
    }

    /// Register a TrendLog object created while Station is running. Both the
    /// History dependency edge and runtime buffer are prepared on cloned state
    /// and swapped only after all validation succeeds.
    pub fn register_bacnet_history_export(
        &mut self,
        device_instance: u32,
        descriptor: &BacnetHistoryExportDescriptor,
    ) -> Result<(), StationHistoryError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        descriptor
            .validate()
            .map_err(StationHistoryError::Resource)?;
        if descriptor.log_kind != BacnetTrendLogKind::TrendLog {
            return Err(StationHistoryError::UnsupportedLogKind);
        }
        if descriptor.histories.iter().any(|binding| {
            binding.station_id != self.station_id || binding.generation != self.generation
        }) {
            return Err(StationHistoryError::InvalidStationBinding);
        }
        let history_ids = descriptor
            .histories
            .iter()
            .map(|binding| binding.history_id.clone())
            .collect::<Vec<_>>();
        let mut manager = self.station_history_manager.clone();
        let resolved = manager
            .attach_trend_log(device_instance, descriptor.object_instance, &history_ids)
            .map_err(StationHistoryError::Manager)?;
        if resolved != descriptor.histories {
            return Err(StationHistoryError::InvalidStationBinding);
        }
        let mut history = self.bacnet_history.clone();
        history
            .insert_descriptor_with_station_manager(descriptor, &manager)
            .map_err(StationHistoryError::History)?;
        self.station_history_manager = manager;
        self.bacnet_history = history;
        Ok(())
    }

    pub fn replace_bacnet_history_export(
        &mut self,
        device_instance: u32,
        old_object_type: u16,
        object_instance: u32,
        descriptor: &BacnetHistoryExportDescriptor,
    ) -> Result<(), StationHistoryError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        if descriptor.object_instance != object_instance
            || descriptor.log_kind != BacnetTrendLogKind::TrendLog
            || old_object_type != 20
            || descriptor.histories.iter().any(|binding| {
                binding.station_id != self.station_id || binding.generation != self.generation
            })
        {
            return Err(StationHistoryError::InvalidStationBinding);
        }
        descriptor
            .validate()
            .map_err(StationHistoryError::Resource)?;
        let history_ids = descriptor
            .histories
            .iter()
            .map(|binding| binding.history_id.clone())
            .collect::<Vec<_>>();
        let mut manager = self.station_history_manager.clone();
        manager
            .detach_trend_log(device_instance, object_instance)
            .map_err(StationHistoryError::Manager)?;
        let resolved = manager
            .attach_trend_log(device_instance, object_instance, &history_ids)
            .map_err(StationHistoryError::Manager)?;
        if resolved != descriptor.histories {
            return Err(StationHistoryError::InvalidStationBinding);
        }
        let old_kind = if old_object_type == 20 {
            BacnetTrendLogKind::TrendLog
        } else {
            return Err(StationHistoryError::UnsupportedLogKind);
        };
        let mut history = self.bacnet_history.clone();
        history
            .remove(old_kind, object_instance)
            .map_err(StationHistoryError::History)?;
        history
            .insert_descriptor_with_station_manager(descriptor, &manager)
            .map_err(StationHistoryError::History)?;
        self.station_history_manager = manager;
        self.bacnet_history = history;
        Ok(())
    }

    pub fn set_bacnet_history_export_enabled(
        &mut self,
        object_type: u16,
        object_instance: u32,
        enabled: bool,
    ) -> Result<(), StationHistoryError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        let kind = match object_type {
            20 => BacnetTrendLogKind::TrendLog,
            27 => BacnetTrendLogKind::TrendLogMultiple,
            _ => return Err(StationHistoryError::UnsupportedLogKind),
        };
        self.bacnet_history
            .get_mut(kind, object_instance)
            .ok_or(StationHistoryError::History(
                BacnetHistoryError::UnknownBuffer,
            ))?
            .set_enabled(enabled)
            .map_err(StationHistoryError::History)
    }

    pub fn clear_bacnet_history_export(
        &mut self,
        object_type: u16,
        object_instance: u32,
    ) -> Result<(), StationHistoryError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        let kind = match object_type {
            20 => BacnetTrendLogKind::TrendLog,
            27 => BacnetTrendLogKind::TrendLogMultiple,
            _ => return Err(StationHistoryError::UnsupportedLogKind),
        };
        self.bacnet_history
            .get_mut(kind, object_instance)
            .ok_or(StationHistoryError::History(
                BacnetHistoryError::UnknownBuffer,
            ))?
            .clear()
            .map_err(StationHistoryError::History)
    }

    pub fn stop_bacnet_history_export(
        &mut self,
        object_type: u16,
        object_instance: u32,
    ) -> Result<(), StationHistoryError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        let kind = match object_type {
            20 => BacnetTrendLogKind::TrendLog,
            27 => BacnetTrendLogKind::TrendLogMultiple,
            _ => return Err(StationHistoryError::UnsupportedLogKind),
        };
        self.bacnet_history
            .get_mut(kind, object_instance)
            .ok_or(StationHistoryError::History(
                BacnetHistoryError::UnknownBuffer,
            ))?
            .stop()
            .map_err(StationHistoryError::History)
    }

    pub fn resume_bacnet_history_export(
        &mut self,
        object_type: u16,
        object_instance: u32,
    ) -> Result<(), StationHistoryError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        let kind = match object_type {
            20 => BacnetTrendLogKind::TrendLog,
            27 => BacnetTrendLogKind::TrendLogMultiple,
            _ => return Err(StationHistoryError::UnsupportedLogKind),
        };
        self.bacnet_history
            .get_mut(kind, object_instance)
            .ok_or(StationHistoryError::History(
                BacnetHistoryError::UnknownBuffer,
            ))?
            .resume()
            .map_err(StationHistoryError::History)
    }

    pub fn remove_bacnet_history_export(
        &mut self,
        device_instance: u32,
        object_type: u16,
        object_instance: u32,
    ) -> Result<(), StationHistoryError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        let kind = if object_type == 20 {
            BacnetTrendLogKind::TrendLog
        } else {
            return Err(StationHistoryError::UnsupportedLogKind);
        };
        let mut manager = self.station_history_manager.clone();
        manager
            .detach_trend_log(device_instance, object_instance)
            .map_err(StationHistoryError::Manager)?;
        let mut history = self.bacnet_history.clone();
        history
            .remove(kind, object_instance)
            .map_err(StationHistoryError::History)?;
        self.station_history_manager = manager;
        self.bacnet_history = history;
        Ok(())
    }

    /// Append one Station-approved history sample set to its Niagara Log Export
    /// object. The caller is the Station history sampler, not the BACnet Worker.
    pub fn append_bacnet_history_record(
        &mut self,
        object_type: u16,
        object_instance: u32,
        timestamp: BacnetLogTimestamp,
        samples: &[BacnetHistorySample],
        status_flags: u8,
        sequence_number: u64,
    ) -> Result<(), StationHistoryError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        if samples.iter().any(|sample| {
            sample.station_id != self.station_id || sample.generation != self.generation
        }) {
            return Err(StationHistoryError::InvalidStationBinding);
        }
        let kind = match object_type {
            20 => BacnetTrendLogKind::TrendLog,
            27 => BacnetTrendLogKind::TrendLogMultiple,
            _ => {
                return Err(StationHistoryError::History(
                    BacnetHistoryError::UnknownBuffer,
                ))
            }
        };
        let buffer = self.bacnet_history.get_mut(kind, object_instance).ok_or(
            StationHistoryError::History(BacnetHistoryError::UnknownBuffer),
        )?;
        buffer
            .append_from_station(timestamp, samples, status_flags, sequence_number)
            .map_err(StationHistoryError::History)
    }

    /// Return live counters/configuration from the Station-owned TrendLog
    /// buffer. ReadProperty uses this snapshot for Buffer_Size, Record_Count
    /// and Total_Record_Count rather than stale export metadata. Niagara's
    /// local-history descriptor reports Enable as Property Not Supported.
    pub fn bacnet_history_status(
        &self,
        object_type: u16,
        object_instance: u32,
    ) -> Result<BacnetHistoryBufferStatus, StationHistoryError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        let kind = match object_type {
            20 => BacnetTrendLogKind::TrendLog,
            27 => BacnetTrendLogKind::TrendLogMultiple,
            _ => return Err(StationHistoryError::UnsupportedLogKind),
        };
        self.bacnet_history
            .get(kind, object_instance)
            .map(|buffer| buffer.status())
            .ok_or(StationHistoryError::History(
                BacnetHistoryError::UnknownBuffer,
            ))
    }

    /// ReadRange resolves only against the live Station-owned history buffers.
    pub fn read_bacnet_history_range(
        &self,
        request: BacnetHistoryReadRangeRequest,
    ) -> Result<BacnetHistoryReadRangeAck, StationHistoryError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationHistoryError::InvalidRuntimeState(self.state));
        }
        self.bacnet_history
            .read_range(request)
            .map_err(StationHistoryError::History)
    }

    fn clear_bacnet_cov_state(&mut self) {
        self.bacnet_cov_subscriptions = BacnetCovSubscriptionTable::default();
        self.bacnet_cov_publisher_state = BacnetCovPublisherStateTable::default();
        self.bacnet_cov_delivery_queue = BacnetCovDeliveryQueue::default();
    }

    /// Register or renew a Niagara-style COV subscription under Station ownership.
    /// The BACnet service dispatcher must first validate the monitored export and
    /// Property_List; this method owns the accepted subscription lifecycle.
    pub fn subscribe_bacnet_cov(
        &mut self,
        request: BacnetCovSubscribeRequest,
        now_monotonic_ms: u64,
    ) -> Result<(String, u64), StationCovError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationCovError::InvalidRuntimeState(self.state));
        }
        let previous_monotonic_ms = self.bacnet_cov_last_monotonic_ms;
        let previous_subscriptions = self.bacnet_cov_subscriptions.clone();
        let previous_publisher_state = self.bacnet_cov_publisher_state.clone();
        let previous_queue = self.bacnet_cov_delivery_queue.clone();
        let proposed = BacnetCovSubscription::new(request, now_monotonic_ms, self.generation)?;
        let key = proposed.key();
        if let Some(current) = self.bacnet_cov_subscriptions.get_mut(&key) {
            let revision = current.renew(
                current.revision,
                now_monotonic_ms,
                proposed.lifetime_seconds,
                proposed.confirmed_notifications,
                proposed.cov_increment,
                self.generation,
            )?;
            if let Some(state) = self.bacnet_cov_publisher_state.states.get_mut(&key) {
                state.subscription_revision = revision;
            }
            self.bacnet_cov_delivery_queue.remove_subscription(&key);
            self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
            if let Err(error) = self.persist_bacnet_cov_delivery_state() {
                self.bacnet_cov_subscriptions = previous_subscriptions;
                self.bacnet_cov_publisher_state = previous_publisher_state;
                self.bacnet_cov_delivery_queue = previous_queue;
                self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
                return Err(error);
            }
            return Ok((key, revision));
        }
        self.bacnet_cov_subscriptions.insert(proposed)?;
        self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
        if let Err(error) = self.persist_bacnet_cov_delivery_state() {
            self.bacnet_cov_subscriptions = previous_subscriptions;
            self.bacnet_cov_publisher_state = previous_publisher_state;
            self.bacnet_cov_delivery_queue = previous_queue;
            self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
            return Err(error);
        }
        Ok((key, 1))
    }

    /// Niagara cancellation returns SimpleACK even if no matching subscription
    /// exists. The bool reports whether an existing record was removed.
    pub fn cancel_bacnet_cov(
        &mut self,
        subscriber: BacnetCovSubscriber,
        monitored_object: avic_engineering_core::bacnet_server_contract::BacnetObjectId,
        monitored_property: avic_engineering_core::bacnet_server_cov::BacnetCovPropertyReference,
        now_monotonic_ms: u64,
    ) -> Result<bool, StationCovError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationCovError::InvalidRuntimeState(self.state));
        }
        let probe = BacnetCovSubscription::new(
            BacnetCovSubscribeRequest {
                subscriber,
                monitored_object,
                monitored_property,
                confirmed_notifications: false,
                lifetime_seconds: 0,
                cov_increment: None,
            },
            now_monotonic_ms,
            self.generation,
        )?;
        let key = probe.key();
        let Some(expected_revision) = self
            .bacnet_cov_subscriptions
            .get(&key)
            .map(|subscription| subscription.revision)
        else {
            return Ok(false);
        };
        let previous_monotonic_ms = self.bacnet_cov_last_monotonic_ms;
        let previous_subscriptions = self.bacnet_cov_subscriptions.clone();
        let previous_publisher_state = self.bacnet_cov_publisher_state.clone();
        let previous_queue = self.bacnet_cov_delivery_queue.clone();
        self.bacnet_cov_subscriptions
            .cancel(&key, expected_revision, self.generation)?;
        self.bacnet_cov_publisher_state.states.remove(&key);
        self.bacnet_cov_delivery_queue.remove_subscription(&key);
        self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
        if let Err(error) = self.persist_bacnet_cov_delivery_state() {
            self.bacnet_cov_subscriptions = previous_subscriptions;
            self.bacnet_cov_publisher_state = previous_publisher_state;
            self.bacnet_cov_delivery_queue = previous_queue;
            self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
            return Err(error);
        }
        Ok(true)
    }

    /// Expire finite COV subscriptions using the Station monotonic clock and
    /// purge all pending notifications/baselines for each expired subscription.
    pub fn expire_bacnet_cov_subscriptions(
        &mut self,
        now_monotonic_ms: u64,
    ) -> Result<usize, StationCovError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationCovError::InvalidRuntimeState(self.state));
        }
        let previous_monotonic_ms = self.bacnet_cov_last_monotonic_ms;
        let previous_subscriptions = self.bacnet_cov_subscriptions.clone();
        let previous_publisher_state = self.bacnet_cov_publisher_state.clone();
        let previous_queue = self.bacnet_cov_delivery_queue.clone();
        let expired = self.bacnet_cov_subscriptions.expire_due(now_monotonic_ms);
        let count = expired.len();
        for subscription in expired {
            let key = subscription.key();
            self.bacnet_cov_publisher_state.states.remove(&key);
            self.bacnet_cov_delivery_queue.remove_subscription(&key);
        }
        self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
        if count > 0 {
            if let Err(error) = self.persist_bacnet_cov_delivery_state() {
                self.bacnet_cov_subscriptions = previous_subscriptions;
                self.bacnet_cov_publisher_state = previous_publisher_state;
                self.bacnet_cov_delivery_queue = previous_queue;
                self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
                return Err(error);
            }
        }
        Ok(count)
    }

    /// Evaluate a committed BACnet source snapshot and queue eligible COV
    /// notifications. The caller must pass the post-commit source revision.
    pub fn publish_bacnet_cov_source(
        &mut self,
        source: &BacnetCovSourceSnapshot,
        now_monotonic_ms: u64,
    ) -> Result<usize, StationCovError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationCovError::InvalidRuntimeState(self.state));
        }
        if source.station_generation != self.generation {
            return Err(StationCovError::GenerationMismatch {
                expected: self.generation,
                received: source.station_generation,
            });
        }
        let candidates = evaluate_cov_change(
            &self.bacnet_cov_subscriptions,
            &self.bacnet_cov_publisher_state,
            source,
            self.generation,
            now_monotonic_ms,
        )?;
        let previous_monotonic_ms = self.bacnet_cov_last_monotonic_ms;
        let previous_queue = self.bacnet_cov_delivery_queue.clone();
        self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
        let mut queued = 0usize;
        for candidate in candidates {
            if let Err(error) = self.bacnet_cov_delivery_queue.enqueue(candidate) {
                self.bacnet_cov_delivery_queue = previous_queue;
                self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
                return Err(StationCovError::Queue(error));
            }
            queued += 1;
        }
        if queued > 0 {
            if let Err(error) = self.persist_bacnet_cov_delivery_state() {
                // A failed WAL commit must not leave an in-memory delivery
                // that can be claimed and sent without durable Station state.
                self.bacnet_cov_delivery_queue = previous_queue;
                self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
                return Err(error);
            }
        }
        Ok(queued)
    }

    /// Claim a COV notification for the authenticated Worker. A claimed item
    /// stays in Station-owned in-flight state until completion or lease expiry.
    pub fn claim_next_bacnet_cov_delivery(
        &mut self,
        subscriber: &BacnetCovSubscriber,
        now_monotonic_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<BacnetCovDeliveryLease>, StationCovError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationCovError::InvalidRuntimeState(self.state));
        }
        if !self.bacnet_device_communication.permits_initiation() {
            return Ok(None);
        }
        let previous_monotonic_ms = self.bacnet_cov_last_monotonic_ms;
        let previous_queue = self.bacnet_cov_delivery_queue.clone();
        while let Some(mut lease) =
            self.bacnet_cov_delivery_queue
                .claim_next(subscriber, now_monotonic_ms, lease_ms)
        {
            let current = self
                .bacnet_cov_subscriptions
                .get(&lease.candidate.subscription_key);
            if let Some(subscription) = current.filter(|subscription| {
                subscription.revision == lease.candidate.subscription_revision
                    && subscription.station_generation == self.generation
                    && !subscription.is_expired_at(now_monotonic_ms)
            }) {
                lease.candidate.time_remaining_seconds = subscription
                    .expires_at_monotonic_ms
                    .map(|deadline| {
                        deadline
                            .saturating_sub(now_monotonic_ms)
                            .saturating_add(999)
                            / 1_000
                    })
                    .unwrap_or(0)
                    .min(u32::MAX as u64)
                    as u32;
                self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
                if let Err(error) = self.persist_bacnet_cov_delivery_state() {
                    self.bacnet_cov_delivery_queue = previous_queue;
                    self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
                    return Err(error);
                }
                return Ok(Some(lease));
            }
            // Stale subscriptions must never reach the network.
            let _ = self.bacnet_cov_delivery_queue.complete(lease.delivery_id);
        }
        self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
        if let Err(error) = self.persist_bacnet_cov_delivery_state() {
            self.bacnet_cov_delivery_queue = previous_queue;
            self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
            return Err(error);
        }
        Ok(None)
    }

    /// Claim the next due COV notification regardless of subscriber.
    /// This is used by the single admitted BACnet Worker; destination identity
    /// remains part of the immutable Station-issued lease candidate.
    pub fn claim_next_bacnet_cov_delivery_any(
        &mut self,
        now_monotonic_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<BacnetCovDeliveryLease>, StationCovError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationCovError::InvalidRuntimeState(self.state));
        }
        if !self.bacnet_device_communication.permits_initiation() {
            return Ok(None);
        }
        // A claim request can arrive before the owner's periodic maintenance
        // timeout runs. Recover here as well; the queue still enforces its
        // bounded retry backoff before the replacement Worker can claim it.
        self.recover_expired_bacnet_cov_deliveries(now_monotonic_ms)?;
        // Recovery may itself have committed a newer clock checkpoint. A later
        // failed claim must roll back only to that committed state.
        let previous_monotonic_ms = self.bacnet_cov_last_monotonic_ms;
        let previous_queue = self.bacnet_cov_delivery_queue.clone();
        while let Some(mut lease) = self
            .bacnet_cov_delivery_queue
            .claim_next_any(now_monotonic_ms, lease_ms)
        {
            let current = self
                .bacnet_cov_subscriptions
                .get(&lease.candidate.subscription_key);
            if let Some(subscription) = current.filter(|subscription| {
                subscription.revision == lease.candidate.subscription_revision
                    && subscription.station_generation == self.generation
                    && !subscription.is_expired_at(now_monotonic_ms)
            }) {
                lease.candidate.time_remaining_seconds = subscription
                    .expires_at_monotonic_ms
                    .map(|deadline| {
                        deadline
                            .saturating_sub(now_monotonic_ms)
                            .saturating_add(999)
                            / 1_000
                    })
                    .unwrap_or(0)
                    .min(u32::MAX as u64)
                    as u32;
                self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
                if let Err(error) = self.persist_bacnet_cov_delivery_state() {
                    self.bacnet_cov_delivery_queue = previous_queue;
                    self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
                    return Err(error);
                }
                return Ok(Some(lease));
            }
            let _ = self.bacnet_cov_delivery_queue.complete(lease.delivery_id);
        }
        self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
        if let Err(error) = self.persist_bacnet_cov_delivery_state() {
            self.bacnet_cov_delivery_queue = previous_queue;
            self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
            return Err(error);
        }
        Ok(None)
    }

    /// Complete a delivery by its Station-issued ID. Only this transition
    /// advances the last-delivered baseline; unknown/duplicate IDs are rejected.
    pub fn complete_bacnet_cov_delivery(
        &mut self,
        delivery_id: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), StationCovError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationCovError::InvalidRuntimeState(self.state));
        }
        let previous_monotonic_ms = self.bacnet_cov_last_monotonic_ms;
        if let Some((generation, settlement)) =
            self.bacnet_cov_delivery_queue.terminal_outcome(delivery_id)
        {
            if generation != self.generation || settlement != BacnetCovSettlement::Complete {
                return Err(StationCovError::Queue(BacnetCovQueueError::StaleCandidate));
            }
            // A repeated settlement may arrive after the previous durable commit
            // succeeded but its RPC response was lost. Re-persist the terminal
            // receipt and publisher baseline before acknowledging the retry.
            // A persistence error faults this Runtime; recovery then replays the
            // last durable snapshot and lets the delivery lease expire/reclaim.
            self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
            if let Err(error) = self.persist_bacnet_cov_delivery_state() {
                self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
                return Err(error);
            }
            return Ok(());
        }
        let candidate = self
            .bacnet_cov_delivery_queue
            .candidate_for_delivery(delivery_id)
            .cloned()
            .ok_or(StationCovError::Queue(BacnetCovQueueError::StaleCandidate))?;
        // Commit the publisher baseline first. If validation fails, retain the
        // lease so timeout recovery can make the delivery visible again.
        let previous_subscriptions = self.bacnet_cov_subscriptions.clone();
        let previous_publisher_state = self.bacnet_cov_publisher_state.clone();
        let previous_queue = self.bacnet_cov_delivery_queue.clone();
        acknowledge_cov_delivery(
            &mut self.bacnet_cov_subscriptions,
            &mut self.bacnet_cov_publisher_state,
            &candidate,
            self.generation,
        )?;
        self.bacnet_cov_delivery_queue
            .complete(delivery_id)
            .ok_or(StationCovError::Queue(BacnetCovQueueError::StaleCandidate))?;
        self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
        if let Err(error) = self.persist_bacnet_cov_delivery_state() {
            self.bacnet_cov_subscriptions = previous_subscriptions;
            self.bacnet_cov_publisher_state = previous_publisher_state;
            self.bacnet_cov_delivery_queue = previous_queue;
            self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
            return Err(error);
        }
        Ok(())
    }

    /// Failed transport returns the same source revision to pending delivery
    /// and applies the Station-owned retry backoff.
    pub fn fail_bacnet_cov_delivery(
        &mut self,
        delivery_id: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), StationCovError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationCovError::InvalidRuntimeState(self.state));
        }
        let previous_monotonic_ms = self.bacnet_cov_last_monotonic_ms;
        if let Some((generation, settlement)) =
            self.bacnet_cov_delivery_queue.terminal_outcome(delivery_id)
        {
            if generation != self.generation || settlement != BacnetCovSettlement::Failed {
                return Err(StationCovError::Queue(BacnetCovQueueError::StaleCandidate));
            }
            // A repeated failed-settlement RPC may arrive after the prior durable
            // commit succeeded but its response was lost. Re-persist the terminal
            // receipt before acknowledging it. Persistence errors fault this
            // Runtime; restart recovery reclaims the still-durable lease.
            self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
            if let Err(error) = self.persist_bacnet_cov_delivery_state() {
                self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
                return Err(error);
            }
            return Ok(());
        }
        // Distinguish an unknown/late delivery ID from a bounded retry queue
        // that cannot accept a still-live in-flight candidate. The queue's
        // return_failed() uses None for both cases, so validate identity first.
        if self
            .bacnet_cov_delivery_queue
            .candidate_for_delivery(delivery_id)
            .is_none()
        {
            return Err(StationCovError::Queue(BacnetCovQueueError::StaleCandidate));
        }
        let previous_queue = self.bacnet_cov_delivery_queue.clone();
        self.bacnet_cov_delivery_queue
            .return_failed(delivery_id, now_monotonic_ms)
            .ok_or(StationCovError::Queue(BacnetCovQueueError::Full))?;
        self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
        if let Err(error) = self.persist_bacnet_cov_delivery_state() {
            self.bacnet_cov_delivery_queue = previous_queue;
            self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
            return Err(error);
        }
        Ok(())
    }

    /// Recover leases after timeout/Worker loss. Rust owns this timer and queue;
    /// the C Worker never owns the authoritative pending notification.
    pub fn recover_expired_bacnet_cov_deliveries(
        &mut self,
        now_monotonic_ms: u64,
    ) -> Result<usize, StationCovError> {
        if self.state != StationRuntimeState::Running {
            return Err(StationCovError::InvalidRuntimeState(self.state));
        }
        let previous_monotonic_ms = self.bacnet_cov_last_monotonic_ms;
        let previous_queue = self.bacnet_cov_delivery_queue.clone();
        let recovered = self
            .bacnet_cov_delivery_queue
            .requeue_expired(now_monotonic_ms);
        if recovered > 0 {
            self.bacnet_cov_last_monotonic_ms = now_monotonic_ms;
            if let Err(error) = self.persist_bacnet_cov_delivery_state() {
                self.bacnet_cov_delivery_queue = previous_queue;
                self.bacnet_cov_last_monotonic_ms = previous_monotonic_ms;
                return Err(error);
            }
        }
        Ok(recovered)
    }

    /// Monotonic receive time of the latest live sample, if one was accepted.
    /// This is ephemeral runtime metadata and is intentionally not restored from WAL.
    pub fn point_receive_monotonic_ns(&self, point_id: &str) -> Option<u64> {
        self.point_receive_monotonic_ns.get(point_id).copied()
    }

    pub fn point_snapshot(&self, point_id: &str) -> Option<PointValue> {
        self.points.get(point_id).cloned()
    }

    /// Evaluate the signed Station interlock rule against current-generation
    /// Point Runtime observations. Missing rules, stale samples, bad quality,
    /// wrong types or mismatched values are all non-permissive.
    fn interlocks_permissive_for_point(&self, target_point_id: &str, now_ns: u64) -> bool {
        let Some(station) = self.station_model.as_ref() else {
            return false;
        };
        // A configured physical point with no Station interlock rule has no
        // additional interlock requirement. An unknown point still fails
        // closed; an explicitly configured but incomplete rule also fails.
        if !station
            .points
            .iter()
            .any(|point| point.id == target_point_id)
        {
            return false;
        }
        let Some(rule) = station
            .interlocks
            .iter()
            .find(|rule| rule.target_point_id == target_point_id)
        else {
            return true;
        };
        let max_age_ns = u64::from(rule.max_age_ms).saturating_mul(1_000_000);
        if max_age_ns == 0 || rule.conditions.is_empty() {
            return false;
        }
        rule.conditions.iter().all(|condition| {
            let Some(point) = self.points.get(&condition.point_id) else {
                return false;
            };
            if point.quality != PointQuality::Good || point.generation != self.generation {
                return false;
            }
            let Some(received_ns) = self.point_receive_monotonic_ns.get(&condition.point_id) else {
                return false;
            };
            if now_ns < *received_ns || now_ns.saturating_sub(*received_ns) > max_age_ns {
                return false;
            }
            point.value.as_bool() == Some(condition.expected)
        })
    }

    /// Install the Station command-source registry before Runtime activation.
    /// Durable leases and point owners remain exclusively in CommandAuthorityStore.
    pub fn install_station_command_ownership(
        &mut self,
        fencing_epoch: u64,
    ) -> Result<(), crate::station_command_ownership::StationCommandSourceError> {
        if !matches!(
            self.state,
            StationRuntimeState::Prepared | StationRuntimeState::Running
        ) {
            return Err(
                crate::station_command_ownership::StationCommandSourceError::InvalidConfiguration,
            );
        }
        if let Some(existing) = self.station_command_ownership.as_ref() {
            return if existing.matches_fence(self.generation, fencing_epoch) {
                Ok(())
            } else {
                Err(crate::station_command_ownership::StationCommandSourceError::FencingMismatch)
            };
        }
        self.station_command_ownership = Some(
            crate::station_command_ownership::StationCommandSourceRegistry::new(
                self.generation,
                fencing_epoch,
            )?,
        );
        Ok(())
    }

    /// Register a trusted Station-internal command source during composition.
    /// This must never be exposed as a browser/API operation.
    pub fn register_station_command_source(
        &mut self,
        source: crate::station_command_ownership::StationCommandSource,
        source_id: String,
    ) -> Result<(), crate::station_command_ownership::StationCommandSourceError> {
        self.station_command_ownership
            .as_mut()
            .ok_or(
                crate::station_command_ownership::StationCommandSourceError::InvalidConfiguration,
            )?
            .register_source(source, source_id)
    }

    pub fn station_command_sources_ready_for_operation(
        &self,
        operation: &str,
        generation: u64,
        fencing_epoch: u64,
    ) -> bool {
        self.station_command_ownership
            .as_ref()
            .is_some_and(|registry| {
                registry.matches_fence(generation, fencing_epoch)
                    && match operation {
                        "write" => registry.ready_for_operator_write(),
                        "relinquish" => registry.has_source(
                            crate::station_command_ownership::StationCommandSource::Operator,
                        ),
                        _ => false,
                    }
            })
    }

    pub fn station_command_source_priority(
        &self,
        source: crate::station_command_ownership::StationCommandSource,
        source_id: &str,
    ) -> Result<
        crate::command_authority::CommandPriority,
        crate::station_command_ownership::StationCommandSourceError,
    > {
        self.station_command_ownership
            .as_ref()
            .ok_or(
                crate::station_command_ownership::StationCommandSourceError::InvalidConfiguration,
            )?
            .priority_for(source, source_id)
    }

    pub fn bacnet_point_command_snapshot(
        &self,
        point_id: &str,
        now_ns: u64,
        max_age_ns: u64,
    ) -> Option<StationPointCommandSnapshot> {
        if self.state != StationRuntimeState::Running
            || max_age_ns == 0
            || point_id.trim().is_empty()
        {
            return None;
        }
        let configured = self
            .station_model
            .as_ref()?
            .points
            .iter()
            .find(|point| point.id == point_id)?;
        let proxy = configured.bacnet_proxy.clone()?;
        let (network_id, driver_id, device_id) = match &configured.owner {
            avic_engineering_core::station_model::PointOwner::Physical {
                network_id,
                driver_id,
                device_id,
                ..
            } => (network_id.clone(), driver_id.clone(), device_id.clone()),
            _ => return None,
        };
        let runtime = self.points.get(point_id)?;
        if runtime.generation != self.generation {
            return None;
        }
        let mut contract = point_contract_from_station(
            configured,
            runtime.quality == PointQuality::Good,
            runtime.generation,
            *self.point_receive_monotonic_ns.get(point_id)?,
            now_ns,
            max_age_ns,
        )?;
        contract.interlocks_permissive = self.interlocks_permissive_for_point(point_id, now_ns);
        Some(StationPointCommandSnapshot {
            station_id: self.station_id.clone(),
            point_id: point_id.to_owned(),
            point_revision: configured.revision,
            generation: self.generation,
            network_id,
            driver_id,
            device_id,
            proxy,
            contract,
        })
    }

    pub fn snapshot(&self) -> BTreeMap<String, PointValue> {
        self.points.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn station_owned_interlock_requires_good_fresh_current_generation_boolean_inputs() {
        let mut runtime = StationRuntime::new("station-interlocks", 7).unwrap();
        let mut station = canonical_station_model("station-interlocks");
        station
            .points
            .push(avic_engineering_core::station_model::Point {
                id: "ahu.supply_fan.enable".into(),
                name: "Supply Fan Enable".into(),
                revision: 1,
                value_type: avic_engineering_core::station_model::PointValueType {
                    scalar: avic_engineering_core::station_model::ScalarType::Bool,
                    dimension: avic_engineering_core::station_model::UnitDimension::Dimensionless,
                    unit_code: "none".into(),
                },
                direction: avic_engineering_core::station_model::PointDirection::Output,
                access: avic_engineering_core::station_model::PointAccess::ReadWrite,
                owner: avic_engineering_core::station_model::PointOwner::Physical {
                    network_id: "network-1".into(),
                    driver_id: "bacnet-driver".into(),
                    device_id: "ahu-1".into(),
                    source_binding: "binary-value:1/present-value".into(),
                },
                quality_semantics:
                    avic_engineering_core::station_model::QualitySemantics::ReportedBySource,
                bacnet_proxy: Some(crate::test_support::bacnet_proxy_ext(
                    1001, 5, 1, 85, None, 16,
                )),
            });
        station
            .interlocks
            .push(avic_engineering_core::station_model::StationInterlock {
                id: "supply-fan-safety".into(),
                target_point_id: "ahu.supply_fan.enable".into(),
                max_age_ms: 1,
                conditions: vec![
                    avic_engineering_core::station_model::StationInterlockCondition {
                        point_id: "safety.chain_ok".into(),
                        expected: true,
                    },
                    avic_engineering_core::station_model::StationInterlockCondition {
                        point_id: "smoke.detector_clear".into(),
                        expected: true,
                    },
                ],
            });
        runtime.station_model = Some(station);
        runtime.state = StationRuntimeState::Running;
        let point = |value: bool, quality: PointQuality, generation: u64| PointValue {
            value: Value::Bool(value),
            quality,
            source_timestamp_ns: None,
            receive_timestamp_ns: 1,
            server_timestamp_ns: 1,
            source_id: "station-test".into(),
            generation,
            sequence: 1,
            status_flags: 0,
            schema_version: POINT_VALUE_SCHEMA_VERSION,
        };
        runtime.points.insert(
            "ahu.supply_fan.enable".into(),
            point(false, PointQuality::Good, 7),
        );
        runtime
            .point_receive_monotonic_ns
            .insert("ahu.supply_fan.enable".into(), 500);
        runtime
            .points
            .insert("safety.chain_ok".into(), point(true, PointQuality::Good, 7));
        runtime.points.insert(
            "smoke.detector_clear".into(),
            point(true, PointQuality::Good, 7),
        );
        runtime
            .point_receive_monotonic_ns
            .insert("safety.chain_ok".into(), 500);
        runtime
            .point_receive_monotonic_ns
            .insert("smoke.detector_clear".into(), 500);

        assert!(runtime.interlocks_permissive_for_point("ahu.supply_fan.enable", 600));
        let configured_interlocks = runtime.station_model.as_ref().unwrap().interlocks.clone();
        runtime.station_model.as_mut().unwrap().interlocks.clear();
        assert!(runtime.interlocks_permissive_for_point("ahu.supply_fan.enable", 600));
        runtime.station_model.as_mut().unwrap().interlocks = configured_interlocks;
        let snapshot = runtime
            .bacnet_point_command_snapshot("ahu.supply_fan.enable", 600, 1_000_000)
            .unwrap();
        assert!(snapshot.contract.interlocks_permissive);
        assert!(!runtime.interlocks_permissive_for_point("unconfigured.point", 600));

        runtime.points.insert(
            "smoke.detector_clear".into(),
            point(false, PointQuality::Good, 7),
        );
        assert!(!runtime.interlocks_permissive_for_point("ahu.supply_fan.enable", 600));
        runtime.points.insert(
            "smoke.detector_clear".into(),
            point(true, PointQuality::Uncertain, 7),
        );
        assert!(!runtime.interlocks_permissive_for_point("ahu.supply_fan.enable", 600));
        runtime.points.insert(
            "smoke.detector_clear".into(),
            point(true, PointQuality::Good, 6),
        );
        assert!(!runtime.interlocks_permissive_for_point("ahu.supply_fan.enable", 600));
        runtime.points.insert(
            "smoke.detector_clear".into(),
            point(true, PointQuality::Good, 7),
        );
        assert!(!runtime.interlocks_permissive_for_point("ahu.supply_fan.enable", 1_000_501));
    }

    #[test]
    fn station_command_snapshot_cannot_redirect_proxy_or_write_array_element() {
        let snapshot = StationPointCommandSnapshot {
            station_id: "station-a".into(),
            point_id: "ahu.supply_fan.enable".into(),
            point_revision: 3,
            generation: 9,
            network_id: "bacnet-net".into(),
            driver_id: "bacnet-driver".into(),
            device_id: "ahu-1".into(),
            proxy: crate::test_support::bacnet_proxy_ext(1001, 1, 1, 85, None, 16),
            contract: PointContract {
                data_type: crate::command_admission::PointDataType::Boolean,
                writable: true,
                quality_good: true,
                fresh: true,
                interlocks_permissive: false,
                minimum: None,
                maximum: None,
            },
        };
        assert!(snapshot.matches_bacnet_target(1001, 1, 1, 85, 16));
        // Active write priority is carried by the Niagara write context and
        // is authorized by the Station lease, not frozen to ProxyExt default.
        assert!(snapshot.matches_bacnet_target(1001, 1, 1, 85, 8));
        assert!(!snapshot.matches_bacnet_target(1001, 1, 1, 85, 17));
        assert!(!snapshot.matches_bacnet_target(1002, 1, 1, 85, 16));
        assert!(!snapshot.matches_bacnet_target(1001, 1, 2, 85, 16));
        let mut array_proxy = snapshot;
        array_proxy.proxy.array_index = Some(1);
        assert!(!array_proxy.matches_bacnet_target(1001, 1, 1, 85, 16));
    }

    #[test]
    fn bacnet_server_deadline_budget_never_exceeds_outer_station_rpc_deadline() {
        assert_eq!(
            clamp_bacnet_server_deadline_budget_ms(
                5_000,
                3_500_000_000,
                10_000_000_000,
                1_000_000_000
            ),
            2_500
        );
        assert_eq!(
            clamp_bacnet_server_deadline_budget_ms(
                2_000,
                9_000_000_000,
                8_000_000_000,
                1_000_000_000
            ),
            2_000
        );
        assert_eq!(
            clamp_bacnet_server_deadline_budget_ms(
                2_000,
                9_000_000_000,
                2_500_000_000,
                1_000_000_000
            ),
            1_500
        );
        assert_eq!(
            clamp_bacnet_server_deadline_budget_ms(
                2_000,
                1_000_000_000,
                1_000_000_000,
                1_000_000_001
            ),
            0
        );
        assert_eq!(
            clamp_bacnet_server_deadline_budget_ms(
                2_000,
                1_000_500_000,
                2_000_000_000,
                1_000_000_000
            ),
            0
        );
    }

    fn bacnet_poll_list(device_instance: u32, point_id: &str) -> NiagaraPollList {
        NiagaraPollList {
            device_instance,
            network_number: 7,
            entries: vec![
                avic_engineering_core::bacnet_manager_contract::NiagaraPollEntry {
                    point_id: point_id.into(),
                    device_instance,
                    network_number: 7,
                    estimated_data_size: 20,
                },
            ],
            estimated_data_size: 20,
        }
    }

    #[test]
    fn point_publication_events_preserve_every_intermediate_value_and_validate_cursor_bounds() {
        let mut runtime = StationRuntime::new("station-history-events", 1).unwrap();
        let make_point = |sequence, value| PointValue {
            value: Value::from(value),
            quality: PointQuality::Good,
            source_timestamp_ns: Some(sequence * 10),
            receive_timestamp_ns: sequence * 10 + 1,
            server_timestamp_ns: sequence * 10 + 2,
            source_id: "worker-test".into(),
            generation: 1,
            sequence,
            status_flags: 0,
            schema_version: POINT_VALUE_SCHEMA_VERSION,
        };
        runtime
            .record_point_publication("zone.temperature", &make_point(1, 20))
            .unwrap();
        runtime
            .record_point_publication("zone.temperature", &make_point(2, 21))
            .unwrap();
        runtime
            .record_point_publication("zone.temperature", &make_point(3, 22))
            .unwrap();

        let events = runtime.point_publications_since(0, 10).unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(
            events
                .iter()
                .map(|event| event.point.sequence)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(
            events
                .iter()
                .map(|event| event.point.value.as_i64().unwrap())
                .collect::<Vec<_>>(),
            vec![20, 21, 22]
        );
        let last_event_id = events.last().unwrap().event_id;
        assert!(runtime
            .point_publications_since(last_event_id, 10)
            .unwrap()
            .is_empty());
        assert!(runtime.point_publications_since(0, 0).is_none());

        for sequence in 4..=(POINT_PUBLICATION_JOURNAL_CAPACITY as u64 + 4) {
            runtime
                .record_point_publication("zone.temperature", &make_point(sequence, 22))
                .unwrap();
        }
        assert!(
            runtime.point_publications_since(0, 1).is_none(),
            "expired consumers must be told about journal overflow"
        );
    }

    #[test]
    fn point_publication_wal_recovers_events_after_runtime_restart() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "avic-point-runtime-recovery-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let ledger_path = directory.join("command-ledger.log");
        let make_point = |sequence, value| PointValue {
            value: Value::from(value),
            quality: PointQuality::Good,
            source_timestamp_ns: Some(sequence * 10),
            receive_timestamp_ns: sequence * 10 + 1,
            server_timestamp_ns: sequence * 10 + 2,
            source_id: "worker-test".into(),
            generation: 1,
            sequence,
            status_flags: 0,
            schema_version: POINT_VALUE_SCHEMA_VERSION,
        };
        {
            let mut runtime = StationRuntime::new("station-history-wal", 1).unwrap();
            runtime.attach_command_ledger(&ledger_path).unwrap();
            runtime.start().unwrap();
            runtime
                .publish_point("zone.temperature", make_point(1, 20))
                .unwrap();
            runtime
                .publish_point("zone.temperature", make_point(2, 21))
                .unwrap();
            runtime
                .publish_point("zone.temperature", make_point(3, 22))
                .unwrap();
        }
        {
            let mut recovered = StationRuntime::new("station-history-wal", 1).unwrap();
            recovered.attach_command_ledger(&ledger_path).unwrap();
            let events = recovered.point_publications_since(0, 10).unwrap();
            assert_eq!(
                events
                    .iter()
                    .map(|event| event.point.sequence)
                    .collect::<Vec<_>>(),
                vec![1, 2, 3]
            );
            assert_eq!(
                events
                    .iter()
                    .map(|event| event.point.value.as_i64().unwrap())
                    .collect::<Vec<_>>(),
                vec![20, 21, 22]
            );
            assert_eq!(
                recovered.point_snapshot("zone.temperature").unwrap().value,
                Value::from(22)
            );
            // Recovered values are visible for server projection, but the
            // old process's monotonic freshness is never restored for commands.
            assert_eq!(
                recovered.point_receive_monotonic_ns("zone.temperature"),
                None
            );
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn station_cov_journal_recovers_subscription_baseline_and_in_flight_delivery() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "avic-station-cov-{}-{nonce}.wal",
            std::process::id()
        ));
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.90".into(),
            port: 47_808,
            process_id: 90,
        };
        let object = avic_engineering_core::bacnet_server_contract::BacnetObjectId {
            object_type: 2,
            instance: 90,
        };
        let property =
            avic_engineering_core::bacnet_server_cov::BacnetCovPropertyReference::PRESENT_VALUE;

        {
            let mut runtime = StationRuntime::new("station-cov-durable", 1).unwrap();
            assert_eq!(
                runtime.attach_bacnet_cov_delivery_journal(&path, 1_000),
                Ok(0)
            );
            runtime.start().unwrap();
            runtime
                .subscribe_bacnet_cov(
                    BacnetCovSubscribeRequest {
                        subscriber: subscriber.clone(),
                        monitored_object: object,
                        monitored_property: property,
                        confirmed_notifications: true,
                        lifetime_seconds: 120,
                        cov_increment: None,
                    },
                    1_000,
                )
                .unwrap();
            runtime
                .publish_bacnet_cov_source(
                    &BacnetCovSourceSnapshot {
                        object,
                        property,
                        value:
                            avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(
                                23.0,
                            ),
                        source_revision: 1,
                        station_generation: 1,
                    },
                    1_001,
                )
                .unwrap();
            let lease = runtime
                .claim_next_bacnet_cov_delivery(&subscriber, 1_002, 50)
                .unwrap()
                .unwrap();
            assert_eq!(lease.attempt, 1);
        }

        {
            let mut recovered = StationRuntime::new("station-cov-durable", 1).unwrap();
            assert_eq!(
                recovered.attach_bacnet_cov_delivery_journal(&path, 5_000),
                Ok(1)
            );
            recovered.start().unwrap();
            assert_eq!(recovered.bacnet_cov_subscriptions.subscriptions.len(), 1);
            assert!(recovered
                .claim_next_bacnet_cov_delivery(&subscriber, 5_024, 50)
                .unwrap()
                .is_none());
            let retry = recovered
                .claim_next_bacnet_cov_delivery(&subscriber, 61_025, 50)
                .unwrap()
                .unwrap();
            assert_eq!(retry.attempt, 2);
            let expected_remaining_seconds = recovered
                .bacnet_cov_subscriptions
                .get(&retry.candidate.subscription_key)
                .and_then(|subscription| subscription.expires_at_monotonic_ms)
                .map(|deadline| deadline.saturating_sub(61_025).saturating_add(999) / 1_000)
                .unwrap_or(0) as u32;
            assert_eq!(
                retry.candidate.time_remaining_seconds,
                expected_remaining_seconds
            );
            assert!(retry.candidate.time_remaining_seconds < 120);
            assert_eq!(retry.candidate.source_revision, 1);
            assert!(retry.candidate.confirmed_notifications);
        }

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejected_cov_source_does_not_advance_station_monotonic_checkpoint() {
        let mut runtime = StationRuntime::new("station-cov-clock", 1).unwrap();
        runtime.start().unwrap();
        runtime.bacnet_cov_last_monotonic_ms = 42;

        let source = BacnetCovSourceSnapshot {
            object: avic_engineering_core::bacnet_server_contract::BacnetObjectId {
                object_type: 2,
                instance: 7,
            },
            property:
                avic_engineering_core::bacnet_server_cov::BacnetCovPropertyReference::PRESENT_VALUE,
            value: avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(20.0),
            source_revision: 1,
            station_generation: 2,
        };

        assert_eq!(
            runtime.publish_bacnet_cov_source(&source, 100),
            Err(StationCovError::GenerationMismatch {
                expected: 1,
                received: 2,
            })
        );
        assert_eq!(runtime.bacnet_cov_last_monotonic_ms, 42);
    }

    #[test]
    fn rejected_cov_settlement_does_not_advance_station_clock() {
        let mut runtime = StationRuntime::new("station-cov-settlement-clock", 1).unwrap();
        runtime.start().unwrap();
        runtime.bacnet_cov_last_monotonic_ms = 42;
        let stale = StationCovError::Queue(BacnetCovQueueError::StaleCandidate);

        assert_eq!(
            runtime.complete_bacnet_cov_delivery(999, 100),
            Err(stale.clone())
        );
        assert_eq!(runtime.bacnet_cov_last_monotonic_ms, 42);

        assert_eq!(runtime.fail_bacnet_cov_delivery(999, 101), Err(stale));
        assert_eq!(runtime.bacnet_cov_last_monotonic_ms, 42);
    }

    #[test]
    fn station_runtime_owns_cov_subscription_renewal_expiry_and_delivery_commit() {
        let mut runtime = StationRuntime::new("station-cov", 1).unwrap();
        runtime.start().unwrap();
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.10".into(),
            port: 47_808,
            process_id: 7,
        };
        let object = avic_engineering_core::bacnet_server_contract::BacnetObjectId {
            object_type: 2,
            instance: 7,
        };
        let property =
            avic_engineering_core::bacnet_server_cov::BacnetCovPropertyReference::PRESENT_VALUE;
        let request =
            |confirmed_notifications, lifetime_seconds, cov_increment| BacnetCovSubscribeRequest {
                subscriber: subscriber.clone(),
                monitored_object: object,
                monitored_property: property,
                confirmed_notifications,
                lifetime_seconds,
                cov_increment,
            };

        let (key, first_revision) = runtime
            .subscribe_bacnet_cov(request(false, 60, None), 100)
            .unwrap();
        assert_eq!(first_revision, 1);
        let (renewed_key, renewed_revision) = runtime
            .subscribe_bacnet_cov(request(true, 60, Some(0.5)), 101)
            .unwrap();
        assert_eq!(renewed_key, key);
        assert_eq!(renewed_revision, 2);

        let mut source = BacnetCovSourceSnapshot {
            object,
            property,
            value: avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(20.0),
            source_revision: 1,
            station_generation: 1,
        };
        assert_eq!(runtime.publish_bacnet_cov_source(&source, 102), Ok(1));
        let lease = runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 102, 1_000)
            .unwrap()
            .unwrap();
        assert!(lease.candidate.confirmed_notifications);
        assert_eq!(lease.candidate.subscription_revision, 2);
        runtime
            .complete_bacnet_cov_delivery(lease.delivery_id, 10_000)
            .unwrap();

        source.source_revision = 2;
        source.value =
            avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(20.25);
        assert_eq!(runtime.publish_bacnet_cov_source(&source, 103), Ok(0));
        source.source_revision = 3;
        source.value = avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(20.5);
        assert_eq!(runtime.publish_bacnet_cov_source(&source, 104), Ok(1));
        assert!(runtime
            .cancel_bacnet_cov(subscriber.clone(), object, property, 105)
            .unwrap());
        assert!(!runtime
            .cancel_bacnet_cov(subscriber.clone(), object, property, 106)
            .unwrap());
        assert!(runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 106, 1_000)
            .unwrap()
            .is_none());

        runtime
            .subscribe_bacnet_cov(request(false, 1, None), 5_000)
            .unwrap();
        assert_eq!(runtime.expire_bacnet_cov_subscriptions(5_999), Ok(0));
        assert_eq!(runtime.expire_bacnet_cov_subscriptions(6_000), Ok(1));
        assert!(runtime.bacnet_cov_subscriptions.subscriptions.is_empty());
    }

    #[test]
    fn failed_cov_ack_validation_keeps_delivery_lease_recoverable() {
        let mut runtime = StationRuntime::new("station-cov-lease", 3).unwrap();
        runtime.start().unwrap();
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.31".into(),
            port: 47_808,
            process_id: 12,
        };
        let object = avic_engineering_core::bacnet_server_contract::BacnetObjectId {
            object_type: 2,
            instance: 31,
        };
        let property =
            avic_engineering_core::bacnet_server_cov::BacnetCovPropertyReference::PRESENT_VALUE;
        let (key, _) = runtime
            .subscribe_bacnet_cov(
                BacnetCovSubscribeRequest {
                    subscriber: subscriber.clone(),
                    monitored_object: object,
                    monitored_property: property,
                    confirmed_notifications: true,
                    lifetime_seconds: 120,
                    cov_increment: None,
                },
                1_000,
            )
            .unwrap();
        runtime
            .publish_bacnet_cov_source(
                &BacnetCovSourceSnapshot {
                    object,
                    property,
                    value: avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(
                        22.0,
                    ),
                    source_revision: 7,
                    station_generation: 3,
                },
                1_001,
            )
            .unwrap();
        let lease = runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 1_002, 50)
            .unwrap()
            .unwrap();
        assert_eq!(lease.delivery_id, 1);
        assert_eq!(runtime.bacnet_cov_delivery_queue.in_flight_len(), 1);

        // Simulate a competing/stale baseline update: ACK validation must fail
        // without dropping the only Station-owned copy of this delivery.
        runtime
            .bacnet_cov_subscriptions
            .get_mut(&key)
            .unwrap()
            .last_delivered_source_revision = Some(7);
        assert_eq!(
            runtime.complete_bacnet_cov_delivery(lease.delivery_id, 10_000),
            Err(StationCovError::Publish(
                avic_engineering_core::bacnet_server_cov_publish::BacnetCovPublishError::StaleSourceRevision
            ))
        );
        assert_eq!(runtime.bacnet_cov_delivery_queue.in_flight_len(), 1);
        assert_eq!(runtime.recover_expired_bacnet_cov_deliveries(1_052), Ok(1));
        assert_eq!(runtime.bacnet_cov_delivery_queue.in_flight_len(), 0);
        assert_eq!(runtime.bacnet_cov_delivery_queue.queued_for(&subscriber), 1);
    }

    #[test]
    fn station_cov_transport_failure_uses_retry_backoff_and_preserves_lease_payload() {
        let mut runtime = StationRuntime::new("station-cov-retry", 2).unwrap();
        runtime.start().unwrap();
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.52".into(),
            port: 47_808,
            process_id: 15,
        };
        let object = avic_engineering_core::bacnet_server_contract::BacnetObjectId {
            object_type: 2,
            instance: 52,
        };
        let property =
            avic_engineering_core::bacnet_server_cov::BacnetCovPropertyReference::PRESENT_VALUE;
        runtime
            .subscribe_bacnet_cov(
                BacnetCovSubscribeRequest {
                    subscriber: subscriber.clone(),
                    monitored_object: object,
                    monitored_property: property,
                    confirmed_notifications: true,
                    lifetime_seconds: 120,
                    cov_increment: None,
                },
                1_000,
            )
            .unwrap();
        runtime
            .publish_bacnet_cov_source(
                &BacnetCovSourceSnapshot {
                    object,
                    property,
                    value: avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(
                        23.5,
                    ),
                    source_revision: 1,
                    station_generation: 2,
                },
                1_001,
            )
            .unwrap();

        let first = runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 1_002, 50)
            .unwrap()
            .unwrap();
        assert_eq!(first.attempt, 1);
        runtime
            .fail_bacnet_cov_delivery(first.delivery_id, 1_003)
            .unwrap();

        assert!(runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 1_027, 50)
            .unwrap()
            .is_none());
        let retry = runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 1_028, 50)
            .unwrap()
            .unwrap();
        assert_eq!(retry.attempt, 2);
        assert_eq!(retry.candidate, first.candidate);
        runtime
            .complete_bacnet_cov_delivery(retry.delivery_id, 10_000)
            .unwrap();
    }

    #[test]
    fn station_cov_settlement_retries_are_idempotent_and_conflicts_are_rejected() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let journal_path = std::env::temp_dir().join(format!(
            "avic-station-cov-settlement-{}-{nonce}.wal",
            std::process::id()
        ));
        let mut runtime = StationRuntime::new("station-cov-settlement", 2).unwrap();
        assert_eq!(
            runtime.attach_bacnet_cov_delivery_journal(&journal_path, 1_000),
            Ok(0)
        );
        runtime.start().unwrap();
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.83".into(),
            port: 47_808,
            process_id: 15,
        };
        let object = avic_engineering_core::bacnet_server_contract::BacnetObjectId {
            object_type: 2,
            instance: 83,
        };
        let property =
            avic_engineering_core::bacnet_server_cov::BacnetCovPropertyReference::PRESENT_VALUE;
        runtime
            .subscribe_bacnet_cov(
                BacnetCovSubscribeRequest {
                    subscriber: subscriber.clone(),
                    monitored_object: object,
                    monitored_property: property,
                    confirmed_notifications: true,
                    lifetime_seconds: 120,
                    cov_increment: None,
                },
                1_000,
            )
            .unwrap();
        let mut source = BacnetCovSourceSnapshot {
            object,
            property,
            value: avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(24.0),
            source_revision: 1,
            station_generation: 2,
        };
        runtime.publish_bacnet_cov_source(&source, 1_001).unwrap();
        let completed = runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 1_002, 50)
            .unwrap()
            .unwrap();
        runtime
            .complete_bacnet_cov_delivery(completed.delivery_id, 1_003)
            .unwrap();
        let completed_snapshot_len = std::fs::metadata(&journal_path).unwrap().len();
        runtime
            .complete_bacnet_cov_delivery(completed.delivery_id, 1_004)
            .unwrap();
        assert!(
            std::fs::metadata(&journal_path).unwrap().len() > completed_snapshot_len,
            "idempotent complete must persist its terminal receipt again"
        );
        assert_eq!(
            runtime.fail_bacnet_cov_delivery(completed.delivery_id, 1_004),
            Err(StationCovError::Queue(BacnetCovQueueError::StaleCandidate))
        );
        source.source_revision = 2;
        source.value = avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(24.5);
        runtime.publish_bacnet_cov_source(&source, 1_005).unwrap();
        let failed = runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 1_006, 50)
            .unwrap()
            .unwrap();
        runtime
            .fail_bacnet_cov_delivery(failed.delivery_id, 1_007)
            .unwrap();
        let failed_snapshot_len = std::fs::metadata(&journal_path).unwrap().len();
        runtime
            .fail_bacnet_cov_delivery(failed.delivery_id, 1_008)
            .unwrap();
        assert!(
            std::fs::metadata(&journal_path).unwrap().len() > failed_snapshot_len,
            "idempotent fail must persist its terminal receipt again"
        );
        assert_eq!(
            runtime.complete_bacnet_cov_delivery(failed.delivery_id, 1_008),
            Err(StationCovError::Queue(BacnetCovQueueError::StaleCandidate))
        );
        let retry = runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 1_032, 50)
            .unwrap()
            .unwrap();
        assert_eq!(retry.attempt, 2);
        runtime
            .complete_bacnet_cov_delivery(retry.delivery_id, 1_033)
            .unwrap();
        runtime
            .complete_bacnet_cov_delivery(retry.delivery_id, 1_034)
            .unwrap();
        drop(runtime);
        let _ = std::fs::remove_file(journal_path);
    }

    #[test]
    fn station_cov_station_wide_claim_preserves_subscriber_destination() {
        let mut runtime = StationRuntime::new("station-cov-any", 4).unwrap();
        runtime.start().unwrap();
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.77".into(),
            port: 47_809,
            process_id: 21,
        };
        let object = avic_engineering_core::bacnet_server_contract::BacnetObjectId {
            object_type: 2,
            instance: 77,
        };
        let property =
            avic_engineering_core::bacnet_server_cov::BacnetCovPropertyReference::PRESENT_VALUE;
        runtime
            .subscribe_bacnet_cov(
                BacnetCovSubscribeRequest {
                    subscriber: subscriber.clone(),
                    monitored_object: object,
                    monitored_property: property,
                    confirmed_notifications: false,
                    lifetime_seconds: 120,
                    cov_increment: None,
                },
                10,
            )
            .unwrap();
        runtime
            .publish_bacnet_cov_source(
                &BacnetCovSourceSnapshot {
                    object,
                    property,
                    value: avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(
                        19.75,
                    ),
                    source_revision: 1,
                    station_generation: 4,
                },
                11,
            )
            .unwrap();

        let lease = runtime
            .claim_next_bacnet_cov_delivery_any(12, 1_000)
            .unwrap()
            .unwrap();
        assert_eq!(lease.candidate.subscriber, subscriber);
        assert!(!lease.candidate.confirmed_notifications);
        assert_eq!(lease.attempt, 1);

        // A replacement Worker may claim before periodic Station maintenance.
        // The claim path itself must recover the expired lease and redeliver it.
        // Recovery applies backoff from the time the expired lease is
        // observed, not retroactively from its deadline.
        assert!(runtime
            .claim_next_bacnet_cov_delivery_any(1_062, 1_000)
            .unwrap()
            .is_none());
        let retry = runtime
            .claim_next_bacnet_cov_delivery_any(1_087, 1_000)
            .unwrap()
            .expect("recovered COV lease must be claimable after bounded backoff");
        // Retry gets a fresh one-use delivery token; the subscriber and
        // source revision remain identical, while a late ACK for the expired
        // lease cannot complete the replacement attempt.
        assert_ne!(retry.delivery_id, lease.delivery_id);
        assert_eq!(retry.candidate.subscriber, lease.candidate.subscriber);
        assert_eq!(
            retry.candidate.source_revision,
            lease.candidate.source_revision
        );
        assert_eq!(retry.attempt, 2);
        assert!(
            runtime
                .complete_bacnet_cov_delivery(lease.delivery_id, 1_087)
                .is_err(),
            "a late ACK for the expired lease must not settle its replacement"
        );
        runtime
            .complete_bacnet_cov_delivery(retry.delivery_id, 1_088)
            .unwrap();
    }

    #[test]
    fn station_runtime_owns_niagara_bacnet_poll_queues_and_dibs_priority() {
        let mut runtime = StationRuntime::new("station-a", 3).unwrap();
        runtime
            .configure_bacnet_poll_bucket(
                NiagaraPollFrequency::Normal,
                vec![bacnet_poll_list(1001, "normal-point")],
            )
            .unwrap();
        runtime.start().unwrap();
        for index in 0..7 {
            runtime
                .queue_bacnet_poll_now(bacnet_poll_list(
                    1002 + index,
                    &format!("forced-point-{index}"),
                ))
                .unwrap();
        }

        let due = runtime.take_due_bacnet_poll_lists(0).unwrap();
        assert_eq!(due.len(), 6);
        assert_eq!(due[0].0, None);
        assert_eq!(due[0].1.entries[0].point_id, "forced-point-6");
        assert_eq!(due[4].0, None);
        assert_eq!(due[4].1.entries[0].point_id, "forced-point-2");
        assert_eq!(due[5].0, Some(NiagaraPollFrequency::Normal));
        assert_eq!(due[5].1.device_instance, 1001);
        assert_eq!(due[5].1.entries[0].point_id, "normal-point");

        // Two DIBS entries remain queued for the next Station Runtime pass.
        let remaining = runtime.take_due_bacnet_poll_lists(0).unwrap();
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining[0].1.entries[0].point_id, "forced-point-1");
        assert_eq!(remaining[1].1.entries[0].point_id, "forced-point-0");

        runtime
            .record_bacnet_poll_duration(NiagaraPollFrequency::Normal, 125)
            .unwrap();
    }

    #[test]
    fn bacnet_rpm_reject_nine_disables_only_the_station_device() {
        let mut runtime = StationRuntime::new("rpm-device-scope", 1).unwrap();
        runtime.start().unwrap();
        let first = runtime.bacnet_rpm_capability(7, 1001, 1_476).unwrap();
        assert!(first.enabled);
        assert_eq!(first.max_apdu, 1_476);
        assert_eq!(
            runtime
                .record_bacnet_rpm_reject(7, 1001, NiagaraRpmReject::UnrecognizedService)
                .unwrap(),
            NiagaraRpmRecovery::UseReadPropertyFallback
        );
        assert!(
            !runtime
                .bacnet_rpm_capability(7, 1001, 1_476)
                .unwrap()
                .enabled
        );
        assert!(
            runtime
                .bacnet_rpm_capability(7, 1002, 1_476)
                .unwrap()
                .enabled
        );
        assert!(
            runtime
                .bacnet_rpm_capability(8, 1001, 1_476)
                .unwrap()
                .enabled
        );
    }

    #[test]
    fn bacnet_rpm_reject_one_reduces_station_device_apdu_by_five_until_fallback() {
        let mut runtime = StationRuntime::new("rpm-apdu-adaptation", 1).unwrap();
        runtime.start().unwrap();
        assert_eq!(
            runtime
                .bacnet_rpm_capability(7, 1001, 1_476)
                .unwrap()
                .max_apdu,
            1_476
        );
        runtime
            .update_bacnet_rpm_remote_max_apdu(7, 1001, 480)
            .unwrap();
        assert_eq!(
            runtime
                .bacnet_rpm_capability(7, 1001, 1_476)
                .unwrap()
                .max_apdu,
            480
        );
        // A later duplicate I-Am cannot raise a ceiling already reduced by a Reject.
        runtime
            .update_bacnet_rpm_remote_max_apdu(7, 1001, 1_476)
            .unwrap();
        assert_eq!(
            runtime
                .record_bacnet_rpm_reject(7, 1001, NiagaraRpmReject::BufferOverflow)
                .unwrap(),
            NiagaraRpmRecovery::ReduceApduAndRetry
        );
        assert_eq!(
            runtime
                .bacnet_rpm_capability(7, 1001, 1_476)
                .unwrap()
                .max_apdu,
            475
        );
        for _ in 0..85 {
            runtime
                .record_bacnet_rpm_reject(7, 1001, NiagaraRpmReject::BufferOverflow)
                .unwrap();
        }
        let capability = runtime.bacnet_rpm_capability(7, 1001, 1_476).unwrap();
        assert_eq!(capability.max_apdu, 50);
        assert!(!capability.enabled);
    }

    #[test]
    fn station_runtime_rejects_mixed_device_poll_list() {
        let mut runtime = StationRuntime::new("station-a", 3).unwrap();
        let mut invalid = bacnet_poll_list(1001, "point-a");
        invalid.entries.push(
            avic_engineering_core::bacnet_manager_contract::NiagaraPollEntry {
                point_id: "point-b".into(),
                device_instance: 1002,
                network_number: 7,
                estimated_data_size: 20,
            },
        );
        assert_eq!(
            runtime.configure_bacnet_poll_bucket(NiagaraPollFrequency::Fast, vec![invalid]),
            Err(StationFbdError::InvalidOutputBinding)
        );
    }

    #[test]
    fn station_runtime_rejects_poll_list_entries_from_another_network() {
        let mut runtime = StationRuntime::new("station-a", 3).unwrap();
        let mut invalid = bacnet_poll_list(1001, "point-a");
        invalid.entries[0].network_number = 8;

        assert_eq!(
            runtime
                .configure_bacnet_poll_bucket(NiagaraPollFrequency::Fast, vec![invalid.clone()],),
            Err(StationFbdError::InvalidOutputBinding)
        );

        runtime.start().unwrap();
        assert_eq!(
            runtime.queue_bacnet_poll_now(invalid),
            Err(StationFbdError::InvalidOutputBinding)
        );
    }

    #[test]
    fn station_owns_generation_fenced_bacnet_history_and_read_range() {
        use avic_engineering_core::bacnet_server_history::{
            BacnetHistoryRangeReference, BacnetHistoryReadRangeRequest, BacnetHistorySample,
            BacnetLogTimestamp, BacnetLogValue,
        };
        use avic_engineering_core::bacnet_server_resources::{
            BacnetHistoryBinding, BacnetHistoryExportDescriptor, BacnetHistoryExportTable,
            BacnetHistoryRecordMode, BacnetTrendLogKind,
        };
        use avic_engineering_core::station_history_manager::StationHistoryDescriptor;

        let mut exports = BacnetHistoryExportTable::default();
        exports
            .insert(BacnetHistoryExportDescriptor {
                object_instance: 9,
                object_name: "zone-temp".into(),
                description: String::new(),
                log_kind: BacnetTrendLogKind::TrendLog,
                record_mode: BacnetHistoryRecordMode::TimestampedValue,
                histories: vec![BacnetHistoryBinding {
                    station_id: "station-a".into(),
                    history_id: "space.temp".into(),
                    generation: 1,
                }],
                buffer_size: 16,
                stop_when_full: false,
                enable: true,
                folder_id: None,
                property_revision: 1,
                creator_initial_properties: BTreeMap::new(),
            })
            .unwrap();

        let mut station = StationRuntime::new("station-a", 1).unwrap();
        station
            .register_station_history(StationHistoryDescriptor {
                history_id: "space.temp".into(),
                point_id: "point.space.temp".into(),
                generation: 1,
                revision: 1,
                enabled: true,
            })
            .unwrap();
        station
            .configure_bacnet_history_exports(0, &exports)
            .unwrap();
        station.start().unwrap();

        let timestamp = BacnetLogTimestamp {
            year: 2026,
            month: 12,
            day: 19,
            weekday: 6,
            hour: 14,
            minute: 30,
            second: 0,
            hundredth: 0,
        };
        let sample = BacnetHistorySample {
            station_id: "station-a".into(),
            history_id: "space.temp".into(),
            generation: 1,
            value: BacnetLogValue::Real(21.5),
        };
        station
            .append_bacnet_history_record(20, 9, timestamp, std::slice::from_ref(&sample), 0, 1)
            .unwrap();

        let request = BacnetHistoryReadRangeRequest {
            object_type: 20,
            object_instance: 9,
            reference: BacnetHistoryRangeReference::ByPosition { reference_index: 1 },
            count: 1,
        };
        let status = station.bacnet_history_status(20, 9).unwrap();
        assert_eq!(status.record_count, 1);
        assert_eq!(status.total_record_count, 1);
        assert_eq!(status.buffer_size, 16);
        assert!(status.enabled);

        let ack = station.read_bacnet_history_range(request).unwrap();
        assert_eq!(ack.item_count, 1);
        assert!(ack.first_item);
        assert!(ack.last_item);
        assert_eq!(ack.records[0].values, vec![BacnetLogValue::Real(21.5)]);

        let mut stale = sample;
        stale.history_id = "space.humidity".into();
        assert_eq!(
            station.append_bacnet_history_record(20, 9, timestamp, &[stale], 0, 2),
            Err(StationHistoryError::History(
                BacnetHistoryError::StaleSourceGeneration
            ))
        );

        station.stop().unwrap();
        station.prepare_generation(2).unwrap();
        station.start().unwrap();
        assert_eq!(
            station.read_bacnet_history_range(request),
            Err(StationHistoryError::History(
                BacnetHistoryError::UnknownBuffer
            ))
        );
    }

    fn point(generation: u64, sequence: u64) -> PointValue {
        PointValue {
            value: Value::from(21.5),
            quality: PointQuality::Good,
            source_timestamp_ns: None,
            receive_timestamp_ns: 10,
            server_timestamp_ns: 11,
            source_id: "worker:hvac-01".to_owned(),
            generation,
            sequence,
            status_flags: 0,
            schema_version: POINT_VALUE_SCHEMA_VERSION,
        }
    }

    #[test]
    fn worker_revoke_preserves_last_value_and_publishes_comm_lost() {
        let mut runtime = StationRuntime::new("station-comm-lost", 9).unwrap();
        runtime.start().unwrap();
        runtime
            .publish_point("zone.temperature", point(9, 4))
            .unwrap();

        let changed = runtime
            .mark_worker_points_comm_lost(
                "worker:hvac-01",
                &["zone.temperature".to_owned()],
                2_000,
                2_000,
            )
            .unwrap();

        assert_eq!(changed, 1);
        let snapshot = runtime.point_snapshot("zone.temperature").unwrap();
        assert_eq!(snapshot.value, Value::from(21.5));
        assert_eq!(snapshot.quality, PointQuality::CommLost);
        assert_eq!(snapshot.sequence, 5);
        assert_eq!(snapshot.source_timestamp_ns, None);
        let events = runtime.point_publications_since(0, 10).unwrap();
        assert_eq!(events.last().unwrap().point.quality, PointQuality::CommLost);
        assert_eq!(events.last().unwrap().point.sequence, 5);
    }

    #[test]
    fn bacnet_poll_quality_transitions_preserve_last_value_and_source_timestamp() {
        let mut runtime = StationRuntime::new("station-bacnet-quality", 9).unwrap();
        runtime.start().unwrap();
        let mut good = point(9, 4);
        good.source_timestamp_ns = Some(1_234_567);
        runtime.publish_point("zone.temperature", good).unwrap();

        let point_ids = vec!["zone.temperature".to_owned()];
        assert_eq!(
            runtime.mark_worker_points_quality(
                "worker:hvac-01",
                &point_ids,
                PointQuality::Uncertain,
                1_500,
                1_500,
            ),
            Ok(1)
        );
        let uncertain = runtime.point_snapshot("zone.temperature").unwrap();
        assert_eq!(uncertain.value, Value::from(21.5));
        assert_eq!(uncertain.quality, PointQuality::Uncertain);
        assert_eq!(uncertain.source_timestamp_ns, Some(1_234_567));
        assert_eq!(uncertain.sequence, 5);

        assert_eq!(
            runtime.mark_worker_points_quality(
                "worker:hvac-01",
                &point_ids,
                PointQuality::Bad,
                2_000,
                2_000,
            ),
            Ok(1)
        );
        let bad = runtime.point_snapshot("zone.temperature").unwrap();
        assert_eq!(bad.value, Value::from(21.5));
        assert_eq!(bad.quality, PointQuality::Bad);
        assert_eq!(bad.source_timestamp_ns, Some(1_234_567));
        assert_eq!(bad.sequence, 6);

        assert_eq!(
            runtime.mark_worker_points_quality(
                "worker:hvac-01",
                &point_ids,
                PointQuality::CommLost,
                3_000,
                3_000,
            ),
            Ok(1)
        );
        let lost = runtime.point_snapshot("zone.temperature").unwrap();
        assert_eq!(lost.value, Value::from(21.5));
        assert_eq!(lost.quality, PointQuality::CommLost);
        assert_eq!(lost.source_timestamp_ns, Some(1_234_567));
        assert_eq!(lost.sequence, 7);
        assert_eq!(
            runtime.mark_worker_points_quality(
                "worker:hvac-01",
                &point_ids,
                PointQuality::CommLost,
                4_000,
                4_000,
            ),
            Ok(0)
        );
        let events = runtime.point_publications_since(0, 10).unwrap();
        assert_eq!(events.last().unwrap().point.quality, PointQuality::CommLost);
        assert_eq!(events.last().unwrap().point.sequence, 7);
    }

    #[test]
    fn station_scheduler_runs_only_when_due_and_skips_missed_periods() {
        use crate::fbd_runtime::{FbdExecutionEngine, FbdSignal};
        use avic_engineering_core::{
            compile_graph, standard_logic_block_registry, FbdGraph, GraphBlock, GraphConnection,
        };
        use std::time::{Duration, Instant};

        let registry = standard_logic_block_registry().unwrap();
        let graph = FbdGraph {
            blocks: vec![
                GraphBlock {
                    id: "input".into(),
                    type_id: "avic.io.bool_input".into(),
                    type_version: 1,
                },
                GraphBlock {
                    id: "not".into(),
                    type_id: "avic.logic.not".into(),
                    type_version: 1,
                },
            ],
            connections: vec![GraphConnection {
                id: "wire-1".into(),
                source_block_id: "input".into(),
                source_port_id: "OUT".into(),
                target_block_id: "not".into(),
                target_port_id: "IN".into(),
            }],
        };
        let engine = FbdExecutionEngine::new(
            &registry,
            compile_graph(&registry, &graph).unwrap(),
            9,
            "artifact-9",
            100,
            Duration::from_secs(1),
        )
        .unwrap();

        let start = Instant::now();
        let mut station = StationRuntime::new("station-1", 9).unwrap();
        station.install_fbd_engine(engine).unwrap();
        station.bind_fbd_output("FBD/NOT", "not", "OUT").unwrap();
        station
            .configure_fbd_schedule(Duration::from_millis(10), start + Duration::from_millis(10))
            .unwrap();
        station.start().unwrap();
        station
            .set_fbd_external_input("input", FbdSignal::good(true, None, 1, 9, "artifact-9"))
            .unwrap();

        assert!(station
            .tick_fbd_scheduled(start + Duration::from_millis(9), 100, 100)
            .unwrap()
            .is_none());
        let tick = station
            .tick_fbd_scheduled(start + Duration::from_millis(45), 200, 200)
            .unwrap()
            .unwrap();
        assert_eq!(tick.0, 3);
        assert_eq!(tick.1.tick_sequence, 1);
        assert!(station
            .tick_fbd_scheduled(start + Duration::from_millis(45), 300, 300)
            .unwrap()
            .is_none());
        assert_eq!(
            station.point_snapshot("FBD/NOT").unwrap().value,
            Value::Bool(false)
        );
    }

    #[test]
    fn fbd_scan_is_owned_by_station_runtime_and_publishes_canonical_points() {
        use crate::fbd_runtime::{FbdExecutionEngine, FbdSignal};
        use avic_engineering_core::{
            compile_graph, standard_logic_block_registry, FbdGraph, GraphBlock, GraphConnection,
        };
        use std::time::{Duration, Instant};

        let registry = standard_logic_block_registry().unwrap();
        let graph = FbdGraph {
            blocks: vec![
                GraphBlock {
                    id: "input".into(),
                    type_id: "avic.io.bool_input".into(),
                    type_version: 1,
                },
                GraphBlock {
                    id: "not".into(),
                    type_id: "avic.logic.not".into(),
                    type_version: 1,
                },
            ],
            connections: vec![GraphConnection {
                id: "wire-1".into(),
                source_block_id: "input".into(),
                source_port_id: "OUT".into(),
                target_block_id: "not".into(),
                target_port_id: "IN".into(),
            }],
        };
        let ir = compile_graph(&registry, &graph).unwrap();
        let engine =
            FbdExecutionEngine::new(&registry, ir, 9, "artifact-9", 100, Duration::from_secs(1))
                .unwrap();

        let start = Instant::now();
        let mut station = StationRuntime::new("station-1", 9).unwrap();
        station.install_fbd_engine(engine).unwrap();
        station.bind_fbd_output("FBD/NOT", "not", "OUT").unwrap();
        station
            .configure_fbd_schedule(Duration::from_millis(10), start + Duration::from_millis(10))
            .unwrap();
        station.start().unwrap();
        station
            .set_fbd_external_input(
                "input",
                FbdSignal::good(true, Some(100), 1, 9, "artifact-9"),
            )
            .unwrap();
        let result = station
            .tick_fbd_scheduled(start + Duration::from_millis(10), 200, 200)
            .unwrap()
            .unwrap()
            .1;

        assert_eq!(result.tick_sequence, 1);
        let point = station.point_snapshot("FBD/NOT").unwrap();
        assert_eq!(point.value, Value::Bool(false));
        assert_eq!(point.quality, PointQuality::Good);
        assert_eq!(point.generation, 9);
        assert_eq!(point.sequence, 1);
        assert_eq!(
            station.point_receive_monotonic_ns.get("FBD/NOT"),
            Some(&200)
        );
        assert_eq!(point.source_id, "fbd:artifact-9:not:OUT");
    }

    #[test]
    fn fbd_output_binding_rejects_canonical_physical_station_point() {
        use crate::fbd_runtime::FbdExecutionEngine;
        use avic_engineering_core::station_model::{
            Point, PointAccess, PointDirection, PointOwner, PointValueType, ScalarType,
            UnitDimension,
        };
        use avic_engineering_core::{
            standard_logic_block_registry, FbdGraph, GraphBlock, GraphConnection,
        };
        use std::time::Duration;

        let registry = standard_logic_block_registry().unwrap();
        let graph = FbdGraph {
            blocks: vec![
                GraphBlock {
                    id: "input".into(),
                    type_id: "avic.io.bool_input".into(),
                    type_version: 1,
                },
                GraphBlock {
                    id: "not".into(),
                    type_id: "avic.logic.not".into(),
                    type_version: 1,
                },
            ],
            connections: vec![GraphConnection {
                id: "wire-1".into(),
                source_block_id: "input".into(),
                source_port_id: "OUT".into(),
                target_block_id: "not".into(),
                target_port_id: "IN".into(),
            }],
        };
        let ir = avic_engineering_core::compile_graph(&registry, &graph).unwrap();
        let engine =
            FbdExecutionEngine::new(&registry, ir, 9, "artifact-9", 100, Duration::from_secs(1))
                .unwrap();

        let mut station = StationRuntime::new("station-1", 9).unwrap();
        let mut model = canonical_station_model("station-1");
        model.points.push(Point {
            id: "ahu.supply_fan.enable".into(),
            name: "Supply Fan Enable".into(),
            revision: 1,
            value_type: PointValueType {
                scalar: ScalarType::Bool,
                dimension: UnitDimension::Dimensionless,
                unit_code: "none".into(),
            },
            direction: PointDirection::Output,
            access: PointAccess::ReadWrite,
            owner: PointOwner::Physical {
                network_id: "network-1".into(),
                driver_id: "bacnet-driver".into(),
                device_id: "ahu-1".into(),
                source_binding: "binary-value:1/present-value".into(),
            },
            quality_semantics:
                avic_engineering_core::station_model::QualitySemantics::ReportedBySource,
            bacnet_proxy: None,
        });
        // The test installs the already-validated canonical model directly to
        // isolate the output-binding guard from deployment-manifest fixtures.
        station.station_model = Some(model);
        station.install_fbd_engine(engine).unwrap();

        assert_eq!(
            station.bind_fbd_output("ahu.supply_fan.enable", "not", "OUT"),
            Err(StationFbdError::InvalidOutputBinding)
        );
    }

    #[test]
    fn fbd_engine_is_generation_fenced_and_cannot_tick_before_station_start() {
        use crate::fbd_runtime::FbdExecutionEngine;
        use avic_engineering_core::{standard_logic_block_registry, FbdGraph};
        use std::time::Duration;

        let registry = standard_logic_block_registry().unwrap();
        let ir = avic_engineering_core::compile_graph(&registry, &FbdGraph::default());
        assert!(ir.is_ok());
        let wrong_generation = FbdExecutionEngine::new(
            &registry,
            ir.unwrap(),
            10,
            "artifact-10",
            10,
            Duration::from_secs(1),
        )
        .unwrap();
        let mut station = StationRuntime::new("station-1", 9).unwrap();
        assert_eq!(
            station.install_fbd_engine(wrong_generation),
            Err(StationFbdError::GenerationMismatch {
                expected: 9,
                received: 10
            })
        );
        let engine = FbdExecutionEngine::new(
            &registry,
            avic_engineering_core::compile_graph(&registry, &FbdGraph::default()).unwrap(),
            9,
            "artifact-9",
            10,
            Duration::from_secs(1),
        )
        .unwrap();
        station.install_fbd_engine(engine).unwrap();
        assert_eq!(
            station.start(),
            Err(RuntimeTransitionError::FbdScheduleNotConfigured)
        );
    }

    #[test]
    fn point_values_are_accepted_only_while_runtime_is_running() {
        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        assert_eq!(
            runtime.publish_point("space.temp", point(1, 1)),
            Err(PointPublishError::RuntimeNotRunning)
        );
        runtime.start().unwrap();
        assert_eq!(runtime.publish_point("space.temp", point(1, 1)), Ok(()));
    }

    #[test]
    fn stale_generation_and_sequence_are_rejected() {
        let mut runtime = StationRuntime::new("station-a", 4).unwrap();
        runtime.start().unwrap();
        assert_eq!(
            runtime.publish_point("space.temp", point(3, 99)),
            Err(PointPublishError::StaleGeneration {
                expected: 4,
                received: 3
            })
        );
        runtime.publish_point("space.temp", point(4, 7)).unwrap();
        assert_eq!(
            runtime.publish_point("space.temp", point(4, 6)),
            Err(PointPublishError::StaleSequence {
                current: 7,
                received: 6
            })
        );
    }

    #[test]
    fn generation_change_requires_stop_and_clears_old_snapshot() {
        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        runtime.start().unwrap();
        runtime.publish_point("space.temp", point(1, 1)).unwrap();
        runtime
            .point_receive_monotonic_ns
            .insert("space.temp".into(), 50_000_000);
        assert!(matches!(
            runtime.prepare_generation(2),
            Err(RuntimeTransitionError::InvalidState { .. })
        ));
        runtime.stop().unwrap();
        runtime.prepare_generation(2).unwrap();
        assert_eq!(runtime.generation(), 2);
        assert!(runtime.snapshot().is_empty());
        assert!(runtime.point_receive_monotonic_ns.is_empty());
        assert_eq!(runtime.state(), StationRuntimeState::Prepared);
    }

    #[test]
    fn faulted_runtime_rejects_publication_and_requires_new_generation_for_recovery() {
        let mut runtime = StationRuntime::new("station-a", 5).unwrap();
        runtime.start().unwrap();
        runtime.publish_point("space.temp", point(5, 1)).unwrap();

        runtime.fault().unwrap();
        assert_eq!(runtime.state(), StationRuntimeState::Faulted);
        assert_eq!(
            runtime.publish_point("space.temp", point(5, 2)),
            Err(PointPublishError::RuntimeNotRunning)
        );
        assert!(matches!(
            runtime.prepare_generation(5),
            Err(RuntimeTransitionError::GenerationMustIncrease {
                current: 5,
                requested: 5
            })
        ));

        runtime.prepare_generation(6).unwrap();
        assert_eq!(runtime.state(), StationRuntimeState::Prepared);
        assert_eq!(runtime.generation(), 6);
        assert!(runtime.snapshot().is_empty());
    }

    #[test]
    fn generation_switch_waits_for_worker_binding_revoke_and_process_reap() {
        use crate::control_sync::{BindingDescriptor, ProcessIdentity};
        use crate::session_auth::{
            create_supervisor_proof, verify_supervisor_proof, SessionContext,
        };

        let mut runtime = StationRuntime::new("station-a", 42).unwrap();
        runtime.start().unwrap();
        let descriptor = BindingDescriptor {
            station_id: "station-a".into(),
            worker_id: "worker-a".into(),
            driver_instance_id: "bacnet-segment-a".into(),
            artifact_id: "artifact-42".into(),
            capability_digest: [0x33; 32],
            generation: 42,
            epoch: 7,
            session_id: "session-7".into(),
            lease_id: "lease-7".into(),
            control_revision: 1,
            protocol_version: 1,
            lease_duration_ms: 1_000,
        };
        let identity = ProcessIdentity {
            pid: 1234,
            start_token: 88,
            executable_sha256: "b".repeat(64),
        };
        let context = SessionContext {
            station_id: descriptor.station_id.clone(),
            worker_id: descriptor.worker_id.clone(),
            driver_instance_id: descriptor.driver_instance_id.clone(),
            artifact_id: descriptor.artifact_id.clone(),
            generation: descriptor.generation,
            epoch: descriptor.epoch,
            session_id: descriptor.session_id.clone(),
            lease_id: descriptor.lease_id.clone(),
            control_revision: descriptor.control_revision,
            protocol_version: descriptor.protocol_version,
        };
        let secret = [0x5a; 32];
        let supervisor_nonce = [0x11; 32];
        let runtime_nonce = [0x22; 32];
        let proof = create_supervisor_proof(
            "runtime-test-key-v1",
            &secret,
            &context,
            &supervisor_nonce,
            &runtime_nonce,
        )
        .unwrap();
        let verified = verify_supervisor_proof(
            "runtime-test-key-v1",
            &secret,
            &context,
            &supervisor_nonce,
            &runtime_nonce,
            &proof,
        )
        .unwrap();
        let bindings = runtime.control_bindings_mut();
        bindings.prepare(descriptor).unwrap();
        bindings
            .authenticate_session("session-7", verified)
            .unwrap();
        bindings
            .process_started("session-7", identity.clone())
            .unwrap();
        bindings.worker_ready("session-7", &identity).unwrap();
        bindings.activate("session-7", 100).unwrap();

        runtime.stop().unwrap();
        assert_eq!(
            runtime.prepare_generation(43),
            Err(RuntimeTransitionError::BindingsStillOwned)
        );
        let bindings = runtime.control_bindings_mut();
        bindings.revoke("session-7").unwrap();
        bindings
            .confirm_process_reaped("session-7", &identity)
            .unwrap();
        runtime.prepare_generation(43).unwrap();
        assert_eq!(runtime.generation(), 43);
    }

    #[test]
    fn fault_transition_is_rejected_outside_running_state() {
        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        assert!(matches!(
            runtime.fault(),
            Err(RuntimeTransitionError::InvalidState {
                current: StationRuntimeState::Prepared,
                operation: "fault"
            })
        ));
    }

    #[test]
    fn admitted_worker_point_flows_through_fbd_and_preserves_bad_quality() {
        use crate::control_sync::{BindingDescriptor, ProcessIdentity};
        use crate::fbd_runtime::FbdExecutionEngine;
        use crate::session_auth::{
            create_supervisor_proof, verify_supervisor_proof, SessionContext,
        };
        use avic_engineering_core::{
            compile_graph, standard_logic_block_registry, FbdGraph, GraphBlock, GraphConnection,
        };
        use std::time::{Duration, Instant};

        let registry = standard_logic_block_registry().unwrap();
        let graph = FbdGraph {
            blocks: vec![
                GraphBlock {
                    id: "worker-input".into(),
                    type_id: "avic.io.bool_input".into(),
                    type_version: 1,
                },
                GraphBlock {
                    id: "invert".into(),
                    type_id: "avic.logic.not".into(),
                    type_version: 1,
                },
            ],
            connections: vec![GraphConnection {
                id: "wire-1".into(),
                source_block_id: "worker-input".into(),
                source_port_id: "OUT".into(),
                target_block_id: "invert".into(),
                target_port_id: "IN".into(),
            }],
        };
        let engine = FbdExecutionEngine::new(
            &registry,
            compile_graph(&registry, &graph).unwrap(),
            42,
            "artifact-42",
            100,
            Duration::from_secs(1),
        )
        .unwrap();

        let mut runtime = StationRuntime::new("station-a", 42).unwrap();
        runtime.install_fbd_engine(engine).unwrap();
        runtime
            .bind_fbd_input("field.binary", "worker-input")
            .unwrap();
        runtime
            .bind_fbd_output("logic.inverted", "invert", "OUT")
            .unwrap();
        runtime
            .configure_fbd_schedule(Duration::from_millis(10), Instant::now())
            .unwrap();
        runtime.start().unwrap();

        let descriptor = BindingDescriptor {
            station_id: "station-a".into(),
            worker_id: "worker-a".into(),
            driver_instance_id: "bacnet-segment-a".into(),
            artifact_id: "artifact-42".into(),
            capability_digest: [0x33; 32],
            generation: 42,
            epoch: 7,
            session_id: "session-fbd".into(),
            lease_id: "lease-fbd".into(),
            control_revision: 1,
            protocol_version: 1,
            lease_duration_ms: 1_000,
        };
        let identity = ProcessIdentity {
            pid: 1234,
            start_token: 88,
            executable_sha256: "b".repeat(64),
        };
        let context = SessionContext {
            station_id: descriptor.station_id.clone(),
            worker_id: descriptor.worker_id.clone(),
            driver_instance_id: descriptor.driver_instance_id.clone(),
            artifact_id: descriptor.artifact_id.clone(),
            generation: descriptor.generation,
            epoch: descriptor.epoch,
            session_id: descriptor.session_id.clone(),
            lease_id: descriptor.lease_id.clone(),
            control_revision: descriptor.control_revision,
            protocol_version: descriptor.protocol_version,
        };
        let secret = [0x5a; 32];
        let supervisor_nonce = [0x11; 32];
        let runtime_nonce = [0x22; 32];
        let proof = create_supervisor_proof(
            "runtime-test-key-v1",
            &secret,
            &context,
            &supervisor_nonce,
            &runtime_nonce,
        )
        .unwrap();
        let verified = verify_supervisor_proof(
            "runtime-test-key-v1",
            &secret,
            &context,
            &supervisor_nonce,
            &runtime_nonce,
            &proof,
        )
        .unwrap();
        let bindings = runtime.control_bindings_mut();
        bindings.prepare(descriptor).unwrap();
        bindings
            .authenticate_session("session-fbd", verified)
            .unwrap();
        bindings
            .process_started("session-fbd", identity.clone())
            .unwrap();
        bindings.worker_ready("session-fbd", &identity).unwrap();
        bindings.activate("session-fbd", 100).unwrap();

        let mut good = point(42, 1);
        good.value = Value::Bool(true);
        good.source_timestamp_ns = Some(900);
        runtime
            .publish_point_from_binding(
                "session-fbd",
                "worker-a",
                7,
                101,
                101_000_000,
                "field.binary",
                good,
            )
            .unwrap();
        assert_eq!(
            runtime.point_receive_monotonic_ns.get("field.binary"),
            Some(&101_000_000)
        );
        assert_ne!(
            runtime.point_receive_monotonic_ns.get("field.binary"),
            Some(
                &runtime
                    .point_snapshot("field.binary")
                    .unwrap()
                    .receive_timestamp_ns
            )
        );
        runtime.execute_fbd_tick(1_000, 1_000).unwrap();
        let output = runtime.point_snapshot("logic.inverted").unwrap();
        assert_eq!(output.value, Value::Bool(false));
        assert_eq!(output.quality, PointQuality::Good);
        assert_eq!(output.generation, 42);
        assert_eq!(output.sequence, 1);
        assert_eq!(output.source_timestamp_ns, Some(900));

        let point_ids = vec!["field.binary".to_owned()];
        assert_eq!(
            runtime.mark_worker_points_quality(
                "worker:hvac-01",
                &point_ids,
                PointQuality::CommLost,
                2_000,
                102_000_000,
            ),
            Ok(1)
        );
        runtime.execute_fbd_tick(1_100, 1_100).unwrap();
        let output = runtime.point_snapshot("logic.inverted").unwrap();
        assert_eq!(output.value, Value::Null);
        assert_eq!(output.quality, PointQuality::CommLost);
        assert_eq!(output.generation, 42);
        assert_eq!(output.sequence, 2);

        // Worker frame sequence is 2 after one failed read. Station's
        // quality event used per-Point sequence 2, so the next live sample
        // is rebased to sequence 3 and restores Good.
        let mut recovered = point(42, 2);
        recovered.value = Value::Bool(true);
        recovered.source_timestamp_ns = Some(901);
        runtime
            .publish_point_from_binding(
                "session-fbd",
                "worker-a",
                7,
                103,
                103_000_000,
                "field.binary",
                recovered,
            )
            .unwrap();
        runtime.execute_fbd_tick(1_200, 1_200).unwrap();
        let output = runtime.point_snapshot("logic.inverted").unwrap();
        assert_eq!(output.value, Value::Bool(false));
        assert_eq!(output.quality, PointQuality::Good);
        assert_eq!(output.generation, 42);
        assert_eq!(output.sequence, 3);
        assert_eq!(output.source_timestamp_ns, Some(901));
    }

    #[test]
    fn point_publication_requires_active_control_binding() {
        use crate::control_sync::{BindingDescriptor, ProcessIdentity};
        use crate::session_auth::{
            create_supervisor_proof, verify_supervisor_proof, SessionContext,
        };

        let mut runtime = StationRuntime::new("station-a", 42).unwrap();
        runtime.start().unwrap();
        let descriptor = BindingDescriptor {
            station_id: "station-a".into(),
            worker_id: "worker-a".into(),
            driver_instance_id: "bacnet-segment-a".into(),
            artifact_id: "artifact-42".into(),
            capability_digest: [0x33; 32],
            generation: 42,
            epoch: 7,
            session_id: "session-7".into(),
            lease_id: "lease-7".into(),
            control_revision: 1,
            protocol_version: 1,
            lease_duration_ms: 1_000,
        };
        let identity = ProcessIdentity {
            pid: 1234,
            start_token: 88,
            executable_sha256: "b".repeat(64),
        };
        let context = SessionContext {
            station_id: descriptor.station_id.clone(),
            worker_id: descriptor.worker_id.clone(),
            driver_instance_id: descriptor.driver_instance_id.clone(),
            artifact_id: descriptor.artifact_id.clone(),
            generation: descriptor.generation,
            epoch: descriptor.epoch,
            session_id: descriptor.session_id.clone(),
            lease_id: descriptor.lease_id.clone(),
            control_revision: descriptor.control_revision,
            protocol_version: descriptor.protocol_version,
        };
        let secret = [0x5a; 32];
        let supervisor_nonce = [0x11; 32];
        let runtime_nonce = [0x22; 32];
        let proof = create_supervisor_proof(
            "runtime-test-key-v1",
            &secret,
            &context,
            &supervisor_nonce,
            &runtime_nonce,
        )
        .unwrap();
        let verified = verify_supervisor_proof(
            "runtime-test-key-v1",
            &secret,
            &context,
            &supervisor_nonce,
            &runtime_nonce,
            &proof,
        )
        .unwrap();
        let bindings = runtime.control_bindings_mut();
        bindings.prepare(descriptor).unwrap();
        bindings
            .authenticate_session("session-7", verified)
            .unwrap();
        bindings
            .process_started("session-7", identity.clone())
            .unwrap();
        bindings.worker_ready("session-7", &identity).unwrap();
        bindings.activate("session-7", 100).unwrap();

        assert_eq!(
            runtime.publish_point_from_binding(
                "old-session",
                "worker-a",
                7,
                101,
                101_000_000,
                "space.temp",
                point(42, 1)
            ),
            Err(PointPublishError::SessionNotAdmitted)
        );
        assert_eq!(
            runtime.publish_point_from_binding(
                "session-7",
                "worker-a",
                6,
                101,
                101_000_000,
                "space.temp",
                point(42, 1)
            ),
            Err(PointPublishError::SessionNotAdmitted)
        );
        runtime
            .publish_point_from_binding(
                "session-7",
                "worker-a",
                7,
                101,
                101_000_000,
                "space.temp",
                point(42, 1),
            )
            .unwrap();
        assert_eq!(runtime.point_snapshot("space.temp").unwrap().generation, 42);
    }

    #[test]
    fn startup_readiness_is_driven_only_by_active_binding_samples() {
        use crate::control_sync::{BindingDescriptor, ProcessIdentity};
        use crate::session_auth::{
            create_supervisor_proof, verify_supervisor_proof, SessionContext,
        };
        use std::collections::BTreeSet;

        let mut runtime = StationRuntime::new("station-a", 42).unwrap();
        runtime
            .configure_startup_readiness(
                [StartupDependencyPolicy {
                    dependency_id: "space.temp".into(),
                    required: true,
                    freshness_limit_ns: 100_000_000,
                    grace_period_ns: 10_000_000_000,
                    suppressible_transient_codes: BTreeSet::new(),
                }],
                0,
            )
            .unwrap();
        runtime.start().unwrap();

        let descriptor = BindingDescriptor {
            station_id: "station-a".into(),
            worker_id: "worker-a".into(),
            driver_instance_id: "bacnet-segment-a".into(),
            artifact_id: "artifact-42".into(),
            capability_digest: [0x33; 32],
            generation: 42,
            epoch: 7,
            session_id: "session-readiness".into(),
            lease_id: "lease-readiness".into(),
            control_revision: 1,
            protocol_version: 1,
            lease_duration_ms: 1_000,
        };
        let identity = ProcessIdentity {
            pid: 1234,
            start_token: 88,
            executable_sha256: "b".repeat(64),
        };
        let context = SessionContext {
            station_id: descriptor.station_id.clone(),
            worker_id: descriptor.worker_id.clone(),
            driver_instance_id: descriptor.driver_instance_id.clone(),
            artifact_id: descriptor.artifact_id.clone(),
            generation: descriptor.generation,
            epoch: descriptor.epoch,
            session_id: descriptor.session_id.clone(),
            lease_id: descriptor.lease_id.clone(),
            control_revision: descriptor.control_revision,
            protocol_version: descriptor.protocol_version,
        };
        let secret = [0x5a; 32];
        let supervisor_nonce = [0x11; 32];
        let runtime_nonce = [0x22; 32];
        let proof = create_supervisor_proof(
            "runtime-test-key-v1",
            &secret,
            &context,
            &supervisor_nonce,
            &runtime_nonce,
        )
        .unwrap();
        let verified = verify_supervisor_proof(
            "runtime-test-key-v1",
            &secret,
            &context,
            &supervisor_nonce,
            &runtime_nonce,
            &proof,
        )
        .unwrap();
        let bindings = runtime.control_bindings_mut();
        bindings.prepare(descriptor).unwrap();
        bindings
            .authenticate_session("session-readiness", verified)
            .unwrap();
        bindings
            .process_started("session-readiness", identity.clone())
            .unwrap();
        bindings
            .worker_ready("session-readiness", &identity)
            .unwrap();
        bindings.activate("session-readiness", 100).unwrap();

        let mut uncertain = point(42, 1);
        uncertain.quality = PointQuality::Uncertain;
        runtime
            .publish_point_from_binding(
                "session-readiness",
                "worker-a",
                7,
                101,
                101_000_000,
                "space.temp",
                uncertain,
            )
            .unwrap();
        assert_eq!(
            runtime.dependency_readiness("space.temp").unwrap(),
            DependencyReadiness::Uncertain
        );
        assert!(
            !runtime
                .command_dependency_admission(&["space.temp".into()], 101_000_000)
                .unwrap()
                .allowed
        );

        runtime
            .publish_point_from_binding(
                "session-readiness",
                "worker-a",
                7,
                102,
                102_000_000,
                "space.temp",
                point(42, 2),
            )
            .unwrap();
        assert_eq!(
            runtime.dependency_readiness("space.temp").unwrap(),
            DependencyReadiness::Ready
        );
        assert!(
            runtime
                .command_dependency_admission(&["space.temp".into()], 102_000_000)
                .unwrap()
                .allowed
        );
        assert!(
            !runtime
                .command_dependency_admission(&["space.temp".into()], 203_000_000)
                .unwrap()
                .allowed
        );
        assert_eq!(
            runtime.dependency_readiness("space.temp").unwrap(),
            DependencyReadiness::Stale
        );
    }

    #[test]
    fn startup_readiness_policy_is_not_carried_into_a_new_generation() {
        use std::collections::BTreeSet;

        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        runtime
            .configure_startup_readiness(
                [StartupDependencyPolicy {
                    dependency_id: "space.temp".into(),
                    required: true,
                    freshness_limit_ns: 1_000_000_000,
                    grace_period_ns: 1_000_000_000,
                    suppressible_transient_codes: BTreeSet::new(),
                }],
                0,
            )
            .unwrap();
        runtime.start().unwrap();
        runtime.stop().unwrap();
        runtime.prepare_generation(2).unwrap();

        assert_eq!(
            runtime.command_dependency_admission(&["space.temp".into()], 1_000_000_000),
            Err(StartupReadinessError::NotConfigured)
        );
    }

    fn control_session_context(session_id: &str) -> SessionContext {
        SessionContext {
            station_id: "station-a".into(),
            worker_id: "worker-a".into(),
            driver_instance_id: "bacnet-segment-a".into(),
            artifact_id: "artifact-42".into(),
            generation: 42,
            epoch: 7,
            session_id: session_id.into(),
            lease_id: "lease-control-test".into(),
            control_revision: 1,
            protocol_version: CONTROL_PROTOCOL_VERSION,
        }
    }

    fn control_session_key(context: &SessionContext) -> SessionKeyMaterial {
        crate::session_auth::derive_session_key(
            "runtime-control-key-v1",
            &[0x5a; 32],
            context,
            &[0x11; 32],
            &[0x22; 32],
        )
        .unwrap()
    }

    fn control_frame(
        context: &SessionContext,
        message_type: ControlMessageType,
        sequence: u64,
        payload: Vec<u8>,
        capability_digest: [u8; 32],
        key: &SessionKeyMaterial,
    ) -> Vec<u8> {
        ControlEnvelope {
            message_type,
            message_id: [sequence as u8; 16],
            correlation_id: [0xa5; 16],
            control_revision: context.control_revision,
            sequence,
            deadline_monotonic_ns: 1_000_000_000_000,
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            key_id: key.key_id().to_owned(),
            capability_digest,
            payload,
        }
        .encode_authenticated(key)
        .unwrap()
    }

    fn process_identity_payload(
        pid: u32,
        start_token: u64,
        executable_digest: [u8; 32],
    ) -> Vec<u8> {
        let mut payload = Vec::with_capacity(44);
        payload.extend_from_slice(&pid.to_be_bytes());
        payload.extend_from_slice(&start_token.to_be_bytes());
        payload.extend_from_slice(&executable_digest);
        payload
    }

    fn assert_runtime_reply(
        runtime: &StationRuntime,
        session_id: &str,
        frame: &[u8],
        now_monotonic_ns: u64,
        expected_type: ControlMessageType,
        expected_correlation_id: [u8; 16],
        expected_sequence: u64,
    ) {
        let key = runtime
            .control_session_keys
            .get(session_id)
            .or_else(|| {
                runtime
                    .revoked_control_tombstones
                    .get(session_id)
                    .map(|tombstone| &tombstone.key)
            })
            .unwrap();
        let reply = ControlEnvelope::decode_authenticated(frame, key, now_monotonic_ns).unwrap();
        assert_eq!(reply.message_type, expected_type);
        assert_eq!(reply.correlation_id, expected_correlation_id);
        assert_eq!(reply.sequence, expected_sequence);
    }

    #[test]
    fn authenticated_station_rpc_records_bacnet_poll_duration_in_station_owner() {
        let session_id = "station-rpc-poll-duration";
        let context = control_session_context(session_id);
        let key = control_session_key(&context);
        let mut runtime = StationRuntime::new("station-a", 42).unwrap();
        runtime
            .register_control_session_key(key, &context, [0x33; 32])
            .unwrap();
        runtime.start().unwrap();

        let rpc = crate::station_control_rpc::StationControlRpcRequest {
            version: crate::station_control_rpc::STATION_CONTROL_RPC_VERSION,
            request_id: [1; 16],
            sequence: 1,
            deadline_monotonic_ns: 2_000_000_000,
            station_id: context.station_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            operation:
                crate::station_control_rpc::StationControlRpcOperation::RecordBacnetPollDuration,
            body: serde_json::to_vec(
                &crate::station_control_rpc::StationControlRecordPollDuration {
                    frequency: "normal".to_owned(),
                    duration_ms: 125,
                },
            )
            .unwrap(),
        };
        let frame = ControlEnvelope {
            message_type: ControlMessageType::StationRpcRequest,
            message_id: rpc.request_id,
            correlation_id: rpc.request_id,
            control_revision: context.control_revision,
            sequence: rpc.sequence,
            deadline_monotonic_ns: rpc.deadline_monotonic_ns,
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            key_id: runtime
                .control_session_keys
                .get(session_id)
                .unwrap()
                .key_id()
                .to_owned(),
            capability_digest: [0x33; 32],
            payload: rpc.encode().unwrap(),
        }
        .encode_authenticated(runtime.control_session_keys.get(session_id).unwrap())
        .unwrap();
        let (outcome, reply) = runtime
            .apply_supervisor_control_frame_with_reply(session_id, &frame, 1_000, 1_000_000_000)
            .unwrap();
        assert_eq!(outcome, RuntimeControlOutcome::StationRpc);
        let decoded = ControlEnvelope::decode_authenticated(
            &reply,
            runtime.control_session_keys.get(session_id).unwrap(),
            1_000_000_000,
        )
        .unwrap();
        let response =
            crate::station_control_rpc::StationControlRpcResponse::decode(&decoded.payload)
                .unwrap();
        assert_eq!(
            response.status,
            crate::station_control_rpc::StationControlRpcStatus::Ok
        );
        assert!(response.body.is_empty());
    }

    #[test]
    fn authenticated_supervisor_control_dispatch_runs_fenced_binding_lifecycle() {
        use crate::control_sync::BindingState;

        let session_id = "control-session-42-7";
        let context = control_session_context(session_id);
        let key = control_session_key(&context);
        let mut runtime = StationRuntime::new("station-a", 42).unwrap();
        runtime
            .register_control_session_key(key, &context, [0x33; 32])
            .unwrap();
        runtime.start().unwrap();

        let prepare = control_frame(
            &context,
            ControlMessageType::PrepareBinding,
            1,
            1_000u64.to_be_bytes().to_vec(),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        let (prepare_outcome, prepare_reply) = runtime
            .apply_supervisor_control_frame_with_reply(session_id, &prepare, 100, 1_000_000_000)
            .unwrap();
        assert_eq!(prepare_outcome, RuntimeControlOutcome::BindingPrepared);
        assert_runtime_reply(
            &runtime,
            session_id,
            &prepare_reply,
            100_000_000,
            ControlMessageType::BindingPrepared,
            [1u8; 16],
            1,
        );
        assert_eq!(
            runtime
                .apply_supervisor_control_frame(session_id, &prepare, 100)
                .unwrap(),
            RuntimeControlOutcome::Duplicate
        );
        assert_eq!(
            runtime.control_bindings.snapshot(session_id).unwrap().state,
            BindingState::Prepared
        );

        let worker_ready = control_frame(
            &context,
            ControlMessageType::WorkerReady,
            2,
            process_identity_payload(1234, 88, [0xbb; 32]),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        let (ready_outcome, ready_reply) = runtime
            .apply_supervisor_control_frame_with_reply(
                session_id,
                &worker_ready,
                101,
                1_000_000_000,
            )
            .unwrap();
        assert_eq!(ready_outcome, RuntimeControlOutcome::WorkerReady);
        assert_runtime_reply(
            &runtime,
            session_id,
            &ready_reply,
            101_000_000,
            ControlMessageType::WorkerReadyAccepted,
            [2u8; 16],
            2,
        );
        assert_eq!(
            runtime.control_bindings.snapshot(session_id).unwrap().state,
            BindingState::Ready
        );

        let activate = control_frame(
            &context,
            ControlMessageType::ActivateBinding,
            3,
            Vec::new(),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        let (active_outcome, active_reply) = runtime
            .apply_supervisor_control_frame_with_reply(session_id, &activate, 102, 1_000_000_000)
            .unwrap();
        assert_eq!(active_outcome, RuntimeControlOutcome::BindingActive);
        assert_runtime_reply(
            &runtime,
            session_id,
            &active_reply,
            102_000_000,
            ControlMessageType::BindingActive,
            [3u8; 16],
            3,
        );
        assert_eq!(
            runtime.control_bindings.snapshot(session_id).unwrap().state,
            BindingState::Active
        );

        let renew = control_frame(
            &context,
            ControlMessageType::RenewBinding,
            4,
            Vec::new(),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        let (renew_outcome, renew_reply) = runtime
            .apply_supervisor_control_frame_with_reply(session_id, &renew, 200, 1_000_000_000)
            .unwrap();
        assert_eq!(renew_outcome, RuntimeControlOutcome::LeaseRenewed);
        assert_runtime_reply(
            &runtime,
            session_id,
            &renew_reply,
            200_000_000,
            ControlMessageType::LeaseRenewed,
            [4u8; 16],
            4,
        );

        let revoke = control_frame(
            &context,
            ControlMessageType::RevokeBinding,
            5,
            Vec::new(),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        let (revoke_outcome, revoke_reply) = runtime
            .apply_supervisor_control_frame_with_reply(session_id, &revoke, 201, 1_000_000_000)
            .unwrap();
        assert_eq!(revoke_outcome, RuntimeControlOutcome::BindingRevoking);
        assert_runtime_reply(
            &runtime,
            session_id,
            &revoke_reply,
            201_000_000,
            ControlMessageType::BindingRevoking,
            [5u8; 16],
            5,
        );
        assert_eq!(
            runtime.control_bindings.snapshot(session_id).unwrap().state,
            BindingState::Revoking
        );

        let reaped = control_frame(
            &context,
            ControlMessageType::BindingRevoked,
            6,
            process_identity_payload(1234, 88, [0xbb; 32]),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        let (revoke_outcome, runtime_reply) = runtime
            .apply_supervisor_control_frame_with_reply(session_id, &reaped, 202, 1_000_000_000)
            .unwrap();
        assert_eq!(revoke_outcome, RuntimeControlOutcome::BindingRevoked);
        let tombstone = runtime.revoked_control_tombstones.get(session_id).unwrap();
        let decoded_reply =
            ControlEnvelope::decode_authenticated(&runtime_reply, &tombstone.key, 202_000_000)
                .unwrap();
        assert_eq!(
            decoded_reply.message_type,
            ControlMessageType::BindingRevoked
        );
        assert_eq!(decoded_reply.correlation_id, [6u8; 16]);
        assert_eq!(decoded_reply.sequence, 6);
        assert_eq!(
            runtime.control_bindings.snapshot(session_id).unwrap().state,
            BindingState::Revoked
        );
        assert!(!runtime.control_session_keys.contains_key(session_id));
        assert!(!runtime.control_capability_digests.contains_key(session_id));
        assert!(!runtime.control_replay_guards.contains_key(session_id));
    }

    #[test]
    fn control_frame_capability_mismatch_fails_before_binding_mutation() {
        let session_id = "control-capability-mismatch";
        let context = control_session_context(session_id);
        let key = control_session_key(&context);
        let mut runtime = StationRuntime::new("station-a", 42).unwrap();
        runtime
            .register_control_session_key(key, &context, [0x33; 32])
            .unwrap();
        runtime.start().unwrap();

        let bad = control_frame(
            &context,
            ControlMessageType::PrepareBinding,
            1,
            1_000u64.to_be_bytes().to_vec(),
            [0x44; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        assert_eq!(
            runtime.apply_supervisor_control_frame(session_id, &bad, 100),
            Err(RuntimeControlError::CapabilityDigestMismatch)
        );
        assert!(runtime.control_bindings.snapshot(session_id).is_none());

        let corrected = control_frame(
            &context,
            ControlMessageType::PrepareBinding,
            1,
            1_000u64.to_be_bytes().to_vec(),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        assert_eq!(
            runtime
                .apply_supervisor_control_frame(session_id, &corrected, 100)
                .unwrap(),
            RuntimeControlOutcome::BindingPrepared
        );
    }

    #[test]
    fn control_session_key_must_match_trusted_artifact_context() {
        let expected = control_session_context("control-trusted-context");
        let mut foreign = expected.clone();
        foreign.worker_id = "other-worker".into();
        let key = control_session_key(&foreign);
        let mut runtime = StationRuntime::new("station-a", 42).unwrap();
        assert_eq!(
            runtime.register_control_session_key(key, &expected, [0x33; 32]),
            Err(RuntimeControlError::InvalidSessionContext)
        );
    }

    #[test]
    fn control_sequence_gap_does_not_consume_message_or_mutate_binding() {
        let session_id = "control-sequence-gap";
        let context = control_session_context(session_id);
        let key = control_session_key(&context);
        let mut runtime = StationRuntime::new("station-a", 42).unwrap();
        runtime
            .register_control_session_key(key, &context, [0x33; 32])
            .unwrap();
        runtime.start().unwrap();

        let skipped = control_frame(
            &context,
            ControlMessageType::PrepareBinding,
            2,
            1_000u64.to_be_bytes().to_vec(),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        assert_eq!(
            runtime.apply_supervisor_control_frame(session_id, &skipped, 100),
            Err(RuntimeControlError::Binding(
                ControlSyncError::ControlSequenceGap {
                    expected: 1,
                    received: 2
                }
            ))
        );
        assert!(runtime.control_bindings.snapshot(session_id).is_none());

        let first = control_frame(
            &context,
            ControlMessageType::PrepareBinding,
            1,
            1_000u64.to_be_bytes().to_vec(),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        assert_eq!(
            runtime
                .apply_supervisor_control_frame(session_id, &first, 100)
                .unwrap(),
            RuntimeControlOutcome::BindingPrepared
        );
    }

    #[test]
    fn revoked_control_frame_can_be_retried_but_old_session_cannot_mutate() {
        let session_id = "control-revoked-tombstone";
        let context = control_session_context(session_id);
        let key = control_session_key(&context);
        let mut runtime = StationRuntime::new("station-a", 42).unwrap();
        runtime
            .register_control_session_key(key, &context, [0x33; 32])
            .unwrap();
        runtime.start().unwrap();

        let prepare = control_frame(
            &context,
            ControlMessageType::PrepareBinding,
            1,
            1_000u64.to_be_bytes().to_vec(),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        runtime
            .apply_supervisor_control_frame(session_id, &prepare, 100)
            .unwrap();
        let ready = control_frame(
            &context,
            ControlMessageType::WorkerReady,
            2,
            process_identity_payload(1234, 88, [0xbb; 32]),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        runtime
            .apply_supervisor_control_frame(session_id, &ready, 101)
            .unwrap();
        let activate = control_frame(
            &context,
            ControlMessageType::ActivateBinding,
            3,
            Vec::new(),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        runtime
            .apply_supervisor_control_frame(session_id, &activate, 102)
            .unwrap();
        let revoke = control_frame(
            &context,
            ControlMessageType::RevokeBinding,
            4,
            Vec::new(),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        runtime
            .apply_supervisor_control_frame(session_id, &revoke, 103)
            .unwrap();
        let final_receipt = control_frame(
            &context,
            ControlMessageType::BindingRevoked,
            5,
            process_identity_payload(1234, 88, [0xbb; 32]),
            [0x33; 32],
            runtime.control_session_keys.get(session_id).unwrap(),
        );
        assert_eq!(
            runtime
                .apply_supervisor_control_frame(session_id, &final_receipt, 104)
                .unwrap(),
            RuntimeControlOutcome::BindingRevoked
        );
        let (duplicate_outcome, duplicate_reply) = runtime
            .apply_supervisor_control_frame_with_reply(
                session_id,
                &final_receipt,
                104,
                1_000_000_000,
            )
            .unwrap();
        assert_eq!(duplicate_outcome, RuntimeControlOutcome::Duplicate);
        let duplicate_response = {
            let tombstone = runtime.revoked_control_tombstones.get(session_id).unwrap();
            ControlEnvelope::decode_authenticated(&duplicate_reply, &tombstone.key, 104_000_000)
                .unwrap()
        };
        assert_eq!(
            duplicate_response.message_type,
            ControlMessageType::BindingRevoked
        );
        assert_eq!(duplicate_response.correlation_id, [5u8; 16]);
        assert_eq!(duplicate_response.sequence, 1);

        let stale_revoke = control_frame(
            &context,
            ControlMessageType::RevokeBinding,
            4,
            Vec::new(),
            [0x33; 32],
            &runtime
                .revoked_control_tombstones
                .get(session_id)
                .unwrap()
                .key,
        );
        assert_eq!(
            runtime.apply_supervisor_control_frame(session_id, &stale_revoke, 104),
            Err(RuntimeControlError::UnknownSession(session_id.to_owned()))
        );
    }

    #[test]
    fn station_runtime_durably_reserves_command_before_dispatch() {
        use crate::command_channel::{ProtocolWrite, COMMAND_CHANNEL_MAJOR};
        use std::fs;

        let path = std::env::temp_dir().join(format!(
            "avic-station-command-ledger-{}-{}.jsonl",
            std::process::id(),
            901
        ));
        let _ = fs::remove_file(&path);
        let mut runtime = StationRuntime::new("station-a", 7).unwrap();
        let recovery = runtime.attach_command_ledger(&path).unwrap();
        assert_eq!(recovery.reservation_count, 0);
        assert_eq!(
            runtime.reserve_command_before_dispatch(
                &CommandDispatchFrame {
                    protocol_major: COMMAND_CHANNEL_MAJOR,
                    protocol_minor: 0,
                    command_id: "cmd-runtime-1".into(),
                    correlation_id: "corr-runtime-1".into(),
                    worker_id: "worker-1".into(),
                    driver_instance_id: "driver-1".into(),
                    station_id: "station-a".into(),
                    artifact_id: "artifact-1".into(),
                    lease_id: "lease-1".into(),
                    point_id: "ahu.sat".into(),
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
                },
                &TrustedCommandBinding {
                    worker_id: "worker-1".into(),
                    driver_instance_id: "driver-1".into(),
                    station_id: "station-a".into(),
                    artifact_id: "artifact-1".into(),
                    lease_id: "lease-1".into(),
                    generation: 7,
                    fencing_epoch: 3,
                },
                1,
            ),
            Err(RuntimeCommandLedgerError::InvalidRuntimeState(
                StationRuntimeState::Prepared
            ))
        );
        runtime.start().unwrap();
        let frame = CommandDispatchFrame {
            protocol_major: COMMAND_CHANNEL_MAJOR,
            protocol_minor: 0,
            command_id: "cmd-runtime-1".into(),
            correlation_id: "corr-runtime-1".into(),
            worker_id: "worker-1".into(),
            driver_instance_id: "driver-1".into(),
            station_id: "station-a".into(),
            artifact_id: "artifact-1".into(),
            lease_id: "lease-1".into(),
            point_id: "ahu.sat".into(),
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
        };
        let binding = TrustedCommandBinding {
            worker_id: "worker-1".into(),
            driver_instance_id: "driver-1".into(),
            station_id: "station-a".into(),
            artifact_id: "artifact-1".into(),
            lease_id: "lease-1".into(),
            generation: 7,
            fencing_epoch: 3,
        };
        assert_eq!(
            runtime.reserve_command_before_dispatch(&frame, &binding, 1),
            Ok(1)
        );
        assert!(runtime.command_ledger_ready());
        assert_eq!(runtime.command_reservation_count(), Some(1));
        assert_eq!(
            runtime.reserve_command_before_dispatch(&frame, &binding, 1),
            Err(RuntimeCommandLedgerError::Ledger(
                CommandLedgerError::DuplicateCommand
            ))
        );
        drop(runtime);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn source_timestamp_is_not_fabricated() {
        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        runtime.start().unwrap();
        runtime.publish_point("space.temp", point(1, 1)).unwrap();
        assert_eq!(
            runtime
                .point_snapshot("space.temp")
                .unwrap()
                .source_timestamp_ns,
            None
        );
    }

    fn deployment_identity(station_id: &str, generation: u64) -> StationDeploymentIdentity {
        let points = vec!["ahu.sat".to_owned()];
        let digest = "a".repeat(64);
        StationDeploymentIdentity::from_verified_manifest_set(
            "install-a",
            "project-a",
            station_id,
            generation,
            [(
                "bacnet-1",
                "manifest-a",
                digest.as_str(),
                "worker:bacnet-1",
                points.as_slice(),
            )],
            1,
            1,
        )
    }

    #[test]
    fn deployment_identity_is_bound_once_before_runtime_activation() {
        let identity = deployment_identity("station-a", 7);
        let mut runtime = StationRuntime::new("station-a", 7).unwrap();
        runtime.bind_deployment_identity(identity.clone()).unwrap();
        runtime.bind_deployment_identity(identity.clone()).unwrap();
        assert_eq!(runtime.deployment_identity(), Some(&identity));
        runtime.start().unwrap();
        assert_eq!(
            runtime.bind_deployment_identity(identity),
            Err(RuntimeTransitionError::DeploymentIdentityMismatch)
        );
    }

    #[test]
    fn deployment_identity_rejects_wrong_station_or_generation() {
        let mut runtime = StationRuntime::new("station-a", 7).unwrap();
        assert_eq!(
            runtime.bind_deployment_identity(deployment_identity("station-b", 7)),
            Err(RuntimeTransitionError::DeploymentIdentityMismatch)
        );
        assert_eq!(
            runtime.bind_deployment_identity(deployment_identity("station-a", 8)),
            Err(RuntimeTransitionError::DeploymentIdentityMismatch)
        );
        assert!(runtime.deployment_identity().is_none());
    }

    fn canonical_station_model(station_id: &str) -> Station {
        Station {
            id: station_id.to_owned(),
            name: "Station".to_owned(),
            revision: 1,
            networks: vec![],
            points: vec![],
            interlocks: vec![],
            bacnet_schedules: vec![],
            bacnet_calendars: vec![],
            bacnet_notification_classes: vec![],
            bacnet_event_enrollments: vec![],
            bacnet_trend_logs: vec![],
        }
    }

    #[test]
    fn station_model_proxy_ext_builds_live_niagara_poll_lists_automatically() {
        use avic_engineering_core::bacnet_port_contract::{
            BacnetNetworkPort, BacnetPortIdentity, BacnetPortTransport,
        };
        use avic_engineering_core::station_model::{
            Device, DeviceOrigin, DriverInstance, Network, NetworkConfiguration, NetworkKind,
            Point, PointAccess, PointDirection, PointValueType, ProtocolId, QualitySemantics,
            ScalarType, TransportBinding, TransportKind, UnitDimension,
        };

        let port = BacnetNetworkPort {
            identity: BacnetPortIdentity {
                network_id: "network-a".into(),
                port_id: "ip/uplink".into(),
                network_number: 100,
            },
            transport: BacnetPortTransport::Ip,
            enabled: true,
            mstp: None,
        };
        let station = Station {
            id: "station-a".into(),
            name: "Station".into(),
            revision: 1,
            networks: vec![Network {
                id: "network-a".into(),
                name: "BACnet Network".into(),
                revision: 1,
                kind: NetworkKind::Bacnet,
                configuration: Some(NetworkConfiguration::Bacnet),
                drivers: vec![DriverInstance {
                    id: "driver-a".into(),
                    name: "BACnet/IP".into(),
                    revision: 1,
                    manifest_id: "bacnet-ip".into(),
                    manifest_version: 1,
                    transport: TransportBinding::Ip {
                        host: "0.0.0.0".into(),
                        port: 47808,
                    },
                    protocol_configuration: Some(
                        avic_engineering_core::driver_protocol_config::DriverProtocolConfiguration::Unconfigured {
                            protocol_id: "bacnet".into(),
                            transport: TransportKind::Ip,
                        },
                    ),
                    bacnet_ports: vec![port],
                    devices: vec![Device {
                        id: "device-a".into(),
                        name: "AHU".into(),
                        revision: 1,
                        protocol_address: "device:1001".into(),
                        port_id: Some("ip/uplink".into()),
                        origin: DeviceOrigin::RealDevice,
                        verified_identity: None,
                    }],
                }],
            }],
            points: vec![Point {
                id: "ahu.supply_temp".into(),
                name: "Supply Temperature".into(),
                revision: 1,
                value_type: PointValueType {
                    scalar: ScalarType::F64,
                    dimension: UnitDimension::Temperature,
                    unit_code: "degC".into(),
                },
                direction: PointDirection::Input,
                access: PointAccess::ReadOnly,
                owner: PointOwner::Physical {
                    network_id: "network-a".into(),
                    driver_id: "driver-a".into(),
                    device_id: "device-a".into(),
                    source_binding: "analog-input:1/present-value".into(),
                },
                quality_semantics: QualitySemantics::ReportedBySource,
                bacnet_proxy: Some(crate::test_support::bacnet_proxy_ext(
                1001, 0, 1, 85, None, 16,
            )),
            }],
            interlocks: vec![],
            bacnet_schedules: vec![],
            bacnet_calendars: vec![],
            bacnet_notification_classes: vec![],
            bacnet_event_enrollments: vec![],
            bacnet_trend_logs: vec![],
        };
        let catalog = vec![DriverManifest {
            id: "bacnet-ip".into(),
            version: 1,
            protocol: ProtocolId("bacnet".into()),
            supported_transports: vec![TransportKind::Ip],
        }];
        let mut runtime = StationRuntime::new("station-a", 7).unwrap();
        runtime
            .bind_deployment_identity(deployment_identity("station-a", 7))
            .unwrap();
        runtime.install_station_model(station, catalog).unwrap();
        runtime.start().unwrap();

        let due = runtime.take_due_bacnet_poll_lists(0).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].0, Some(NiagaraPollFrequency::Normal));
        assert_eq!(due[0].1.device_instance, 1001);
        assert_eq!(due[0].1.network_number, 100);
        assert_eq!(due[0].1.entries.len(), 1);
        assert_eq!(due[0].1.entries[0].point_id, "ahu.supply_temp");
    }

    #[test]
    fn canonical_station_model_requires_matching_verified_identity_and_is_installed_once() {
        let mut runtime = StationRuntime::new("station-a", 7).unwrap();
        assert_eq!(
            runtime.install_station_model(canonical_station_model("station-a"), vec![]),
            Err(RuntimeTransitionError::DeploymentIdentityMismatch)
        );
        runtime
            .bind_deployment_identity(deployment_identity("station-a", 7))
            .unwrap();
        assert_eq!(
            runtime.install_station_model(canonical_station_model("station-b"), vec![]),
            Err(RuntimeTransitionError::StationModelMismatch)
        );
        runtime
            .install_station_model(canonical_station_model("station-a"), vec![])
            .unwrap();
        assert_eq!(runtime.station_model().unwrap().id, "station-a");
        assert_eq!(
            runtime.install_station_model(canonical_station_model("station-a"), vec![]),
            Err(RuntimeTransitionError::StationModelMismatch)
        );
    }

    #[test]
    fn dcc_disable_initiation_pauses_station_poll_lists_until_reenabled() {
        let mut runtime = StationRuntime::new("station-a", 5).unwrap();
        runtime
            .configure_bacnet_poll_bucket(
                NiagaraPollFrequency::Normal,
                vec![bacnet_poll_list(1001, "normal-point")],
            )
            .unwrap();
        runtime.start().unwrap();

        runtime.set_bacnet_device_communication_state(
            BacnetDeviceCommunicationState::DisableInitiation {
                until_unix_ms: Some(60_000),
            },
        );
        assert!(runtime
            .bacnet_device_communication_state()
            .permits_communication());
        assert!(!runtime
            .bacnet_device_communication_state()
            .permits_initiation());
        assert!(runtime.take_due_bacnet_poll_lists(0).unwrap().is_empty());

        runtime.set_bacnet_device_communication_state(BacnetDeviceCommunicationState::Enabled);
        let due = runtime.take_due_bacnet_poll_lists(0).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].1.entries[0].point_id, "normal-point");
    }
}

#[cfg(test)]
mod bacnet_priority_station_wal_tests {
    use super::*;
    use crate::bacnet_priority::PriorityTransitionError;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn ledger_path() -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "avic-station-command-ledger-{}-{nonce}.wal",
            std::process::id()
        ))
    }

    #[test]
    fn last_write_level_and_uncertain_transition_survive_station_restart() {
        let ledger_path = ledger_path();
        let priority_path = ledger_path.with_extension("bacnet-priority.wal");

        let mut runtime = StationRuntime::new("station-priority-wal", 1).unwrap();
        runtime.attach_command_ledger(&ledger_path).unwrap();
        runtime.start().unwrap();

        let first = runtime
            .begin_bacnet_priority_write(
                "ahu.supply",
                "station-first-command",
                8,
                BacnetPriorityWriteValue {
                    kind: "real".to_owned(),
                    value: serde_json::json!(20.0),
                },
            )
            .unwrap();
        let completed = runtime
            .confirm_bacnet_priority_new_slot(first.token)
            .unwrap();
        assert_eq!(
            completed.phase,
            crate::bacnet_priority::TransitionPhase::Complete
        );
        assert_eq!(runtime.bacnet_last_write_level("ahu.supply"), Some(8));

        let uncertain = runtime
            .begin_bacnet_priority_write(
                "ahu.supply",
                "station-second-command",
                10,
                BacnetPriorityWriteValue {
                    kind: "real".to_owned(),
                    value: serde_json::json!(27.5),
                },
            )
            .unwrap();
        runtime
            .mark_bacnet_priority_uncertain(uncertain.token)
            .unwrap();
        drop(runtime);

        let mut recovered = StationRuntime::new("station-priority-wal", 2).unwrap();
        recovered.attach_command_ledger(&ledger_path).unwrap();
        assert_eq!(recovered.bacnet_last_write_level("ahu.supply"), Some(8));
        recovered.start().unwrap();
        let recovered_transition = recovered
            .pending_bacnet_priority_transition("ahu.supply")
            .unwrap();
        assert_eq!(recovered_transition.command_id, "station-second-command");
        assert_eq!(
            recovered.begin_bacnet_priority_write(
                "ahu.supply",
                "station-third-command",
                11,
                BacnetPriorityWriteValue {
                    kind: "real".to_owned(),
                    value: serde_json::json!(30.0),
                },
            ),
            Err(PriorityTransitionError::PointNeedsReconciliation)
        );
        let release = recovered
            .reconcile_bacnet_priority(
                "ahu.supply",
                &[
                    PrioritySlotObservation {
                        priority: 8,
                        typed_value: serde_json::json!({"value_type": "real", "value": 20.0}),
                    },
                    PrioritySlotObservation {
                        priority: 10,
                        typed_value: serde_json::json!({"value_type": "real", "value": 27.5}),
                    },
                ],
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            release.phase,
            crate::bacnet_priority::TransitionPhase::RelinquishPreviousSlot
        );
        recovered
            .confirm_bacnet_priority_previous_relinquished(release.token)
            .unwrap();
        assert_eq!(recovered.bacnet_last_write_level("ahu.supply"), Some(10));
        drop(recovered);

        let _ = std::fs::remove_file(ledger_path);
        let _ = std::fs::remove_file(priority_path);
    }
    #[test]
    fn station_client_cov_increment_is_durable_and_immutable_on_renew() {
        let mut runtime = StationRuntime::new("station-client-cov-increment", 4).unwrap();
        let key = CovKey {
            driver_instance_id: "driver-cov".to_owned(),
            device_instance: 123,
            object_type: 0,
            object_instance: 9,
            process_identifier: 77,
            property_identifier: Some(85),
            array_index: None,
        };
        let increment = crate::bacnet_client_cov::CovIncrement::new(0.25).unwrap();
        let subscribe = runtime
            .begin_bacnet_client_cov_with_increment(
                key.clone(),
                CovOperation::Subscribe,
                true,
                300,
                Some(increment),
                10,
                7,
            )
            .unwrap();
        assert_eq!(subscribe.cov_increment, Some(increment));
        runtime
            .acknowledge_bacnet_client_cov("driver-cov", subscribe.request_id, 20, 7)
            .unwrap();
        assert_eq!(
            runtime
                .bacnet_client_cov_snapshot(&key)
                .unwrap()
                .cov_increment,
            Some(increment)
        );

        let different = crate::bacnet_client_cov::CovIncrement::new(0.5).unwrap();
        assert_eq!(
            runtime.begin_bacnet_client_cov_with_increment(
                key.clone(),
                CovOperation::Renew,
                true,
                300,
                Some(different),
                30,
                7,
            ),
            Err(CovError::ConfigurationMismatch)
        );
        let renew = runtime
            .begin_bacnet_client_cov_with_increment(
                key,
                CovOperation::Renew,
                true,
                300,
                Some(increment),
                40,
                7,
            )
            .unwrap();
        assert_eq!(renew.cov_increment, Some(increment));
    }
    #[test]
    fn station_client_cov_completion_preserves_driver_scope() {
        let mut runtime = StationRuntime::new("station-client-cov", 4).unwrap();
        let key = CovKey {
            driver_instance_id: "driver-b".to_owned(),
            device_instance: 123,
            object_type: 0,
            object_instance: 9,
            process_identifier: 1,
            property_identifier: None,
            array_index: None,
        };
        let subscribe = runtime
            .begin_bacnet_client_cov(key.clone(), CovOperation::Subscribe, true, 300, 10, 7)
            .unwrap();

        assert_eq!(
            runtime.acknowledge_bacnet_client_cov("driver-a", subscribe.request_id, 20, 7),
            Err(CovError::DriverMismatch)
        );
        runtime
            .acknowledge_bacnet_client_cov("driver-b", subscribe.request_id, 20, 7)
            .unwrap();
        assert_eq!(
            runtime.bacnet_client_cov_snapshot(&key).unwrap().state,
            crate::bacnet_client_cov::CovState::Active
        );

        let mut failed_key = key.clone();
        failed_key.object_instance = 10;
        let failed = runtime
            .begin_bacnet_client_cov(
                failed_key.clone(),
                CovOperation::Subscribe,
                false,
                300,
                30,
                7,
            )
            .unwrap();
        runtime
            .fail_bacnet_client_cov("driver-b", failed.request_id, "remote_reject", 7)
            .unwrap();
        let failed_snapshot = runtime.bacnet_client_cov_snapshot(&failed_key).unwrap();
        assert_eq!(
            failed_snapshot.state,
            crate::bacnet_client_cov::CovState::Failed
        );
        assert_eq!(failed_snapshot.last_error.as_deref(), Some("remote_reject"));
    }
}

#[cfg(test)]
mod bacnet_client_cov_station_wal_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn wal_path() -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "avic-station-client-cov-{}-{nonce}.wal",
            std::process::id()
        ))
    }

    fn key() -> CovKey {
        CovKey {
            driver_instance_id: "driver-1".into(),
            device_instance: 1200,
            object_type: 0,
            object_instance: 7,
            process_identifier: 9,
            property_identifier: Some(85),
            array_index: None,
        }
    }

    fn cleanup(path: &std::path::Path) {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(path.with_extension("client-cov.lock"));
    }

    #[test]
    fn station_client_cov_desired_state_survives_runtime_reopen_and_replays_with_new_fence() {
        let path = wal_path();
        {
            let mut runtime = StationRuntime::new("station-client-cov-wal", 3).unwrap();
            assert_eq!(runtime.attach_bacnet_client_cov_journal(&path).unwrap(), 0);
            runtime
                .begin_bacnet_client_cov(key(), CovOperation::Subscribe, true, 300, 10, 4)
                .unwrap();
        }
        let mut recovered = StationRuntime::new("station-client-cov-wal", 8).unwrap();
        assert_eq!(
            recovered.attach_bacnet_client_cov_journal(&path).unwrap(),
            1
        );
        let snapshot = recovered.bacnet_client_cov_snapshot(&key()).unwrap();
        assert_eq!(snapshot.state, crate::bacnet_client_cov::CovState::Failed);
        let commands = recovered
            .restart_bacnet_client_cov("driver-1", 20, 11)
            .unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].operation, CovOperation::Subscribe);
        assert_eq!(commands[0].station_generation, 8);
        assert_eq!(commands[0].worker_epoch, 11);
        cleanup(&path);
    }

    #[test]
    fn station_client_cov_restart_preserves_pending_unsubscribe_intent() {
        let path = wal_path();
        {
            let mut runtime = StationRuntime::new("station-client-cov-cancel", 3).unwrap();
            runtime.attach_bacnet_client_cov_journal(&path).unwrap();
            let increment = crate::bacnet_client_cov::CovIncrement::new(0.25).unwrap();
            let subscribe = runtime
                .begin_bacnet_client_cov_with_increment(
                    key(),
                    CovOperation::Subscribe,
                    true,
                    300,
                    Some(increment),
                    10,
                    4,
                )
                .unwrap();
            runtime
                .acknowledge_bacnet_client_cov("driver-1", subscribe.request_id, 20, 4)
                .unwrap();
            runtime
                .begin_bacnet_client_cov(key(), CovOperation::Unsubscribe, true, 0, 30, 4)
                .unwrap();
        }
        let mut recovered = StationRuntime::new("station-client-cov-cancel", 8).unwrap();
        recovered.attach_bacnet_client_cov_journal(&path).unwrap();
        let commands = recovered
            .restart_bacnet_client_cov("driver-1", 40, 11)
            .unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].operation, CovOperation::Unsubscribe);
        assert_eq!(commands[0].cov_increment, None);
        assert_eq!(commands[0].station_generation, 8);
        assert_eq!(commands[0].worker_epoch, 11);
        cleanup(&path);
    }
}

#[cfg(test)]
mod bacnet_network_port_runtime_tests {
    use super::*;
    use avic_engineering_core::bacnet_port_contract::{
        BacnetNetworkPort, BacnetPortIdentity, BacnetPortTransport, BacnetPortWorkerBackend,
        MstpNodeRole, MstpPortConfig, Rs485DirectionControl,
    };

    fn ip_port(network_id: &str, port_id: &str, network_number: u16) -> BacnetNetworkPort {
        BacnetNetworkPort {
            identity: BacnetPortIdentity {
                network_id: network_id.into(),
                port_id: port_id.into(),
                network_number,
            },
            transport: BacnetPortTransport::Ip,
            enabled: true,
            mstp: None,
        }
    }

    fn mstp_port(network_id: &str, port_id: &str, network_number: u16) -> BacnetNetworkPort {
        BacnetNetworkPort {
            identity: BacnetPortIdentity {
                network_id: network_id.into(),
                port_id: port_id.into(),
                network_number,
            },
            transport: BacnetPortTransport::Mstp,
            enabled: true,
            mstp: Some(MstpPortConfig {
                serial_port: "/dev/ttyUSB0".into(),
                baud_rate: 38_400,
                node_role: MstpNodeRole::Master,
                station_mac: 10,
                max_master: 127,
                max_info_frames: 1,
                direction_control: Rs485DirectionControl::KernelManaged,
            }),
        }
    }

    #[test]
    fn one_station_network_indexes_two_rj45_and_two_rs485_links_to_one_worker() {
        let id = "site-a/bacnet";
        let mut second_mstp = mstp_port(id, "mstp/floor-2", 201);
        second_mstp.mstp.as_mut().unwrap().serial_port = "/dev/ttyUSB1".into();
        let ports = vec![
            ip_port(id, "ip/eth0", 100),
            ip_port(id, "ip/eth1", 101),
            mstp_port(id, "mstp/floor-1", 200),
            second_mstp,
        ];
        let index = build_bacnet_network_port_dispatch_index([(id.into(), ports)]).unwrap();

        assert_eq!(index.len(), 4);
        for port_id in ["ip/eth0", "ip/eth1", "mstp/floor-1", "mstp/floor-2"] {
            assert_eq!(
                index.get(&(id.into(), port_id.into())).unwrap().backend,
                BacnetPortWorkerBackend::BacnetCWorker
            );
        }
        assert!(index.values().all(|entry| entry.network_id == id));
    }

    #[test]
    fn disabled_port_is_not_exposed_to_manager_dispatch() {
        let id = "site-a/bacnet";
        let mut port = ip_port(id, "ip/standby", 101);
        port.enabled = false;

        assert!(
            build_bacnet_network_port_dispatch_index([(id.into(), vec![port])])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn duplicate_port_identity_across_network_contributions_fails_closed() {
        let id = "site-a/bacnet";
        let result = build_bacnet_network_port_dispatch_index([
            (id.into(), vec![ip_port(id, "ip/uplink", 100)]),
            (id.into(), vec![ip_port(id, "ip/uplink", 101)]),
        ]);

        assert!(matches!(
            result,
            Err(RuntimeTransitionError::StationModelMismatch)
        ));
    }

    #[test]
    fn identical_port_ids_in_different_networks_do_not_cross_route() {
        let a = "site-a/bacnet";
        let b = "site-b/bacnet";
        let index = build_bacnet_network_port_dispatch_index([
            (a.into(), vec![ip_port(a, "ip/uplink", 100)]),
            (b.into(), vec![ip_port(b, "ip/uplink", 200)]),
        ])
        .unwrap();

        assert!(index.contains_key(&(a.into(), "ip/uplink".into())));
        assert!(index.contains_key(&(b.into(), "ip/uplink".into())));
        assert_eq!(index.len(), 2);
    }
}

#[cfg(test)]
mod bacnet_cov_poll_transition_tests {
    use super::*;
    use avic_engineering_core::bacnet_manager_contract::NiagaraPollEntry;

    fn poll_list() -> NiagaraPollList {
        NiagaraPollList {
            device_instance: 1001,
            network_number: 7,
            entries: vec![
                NiagaraPollEntry {
                    point_id: "cov-point".into(),
                    device_instance: 1001,
                    network_number: 7,
                    estimated_data_size: 12,
                },
                NiagaraPollEntry {
                    point_id: "polled-point".into(),
                    device_instance: 1001,
                    network_number: 7,
                    estimated_data_size: 20,
                },
            ],
            estimated_data_size: 32,
        }
    }

    #[test]
    fn only_acknowledged_cov_points_leave_periodic_poll_lists() {
        let active = ["cov-point".to_owned()].into_iter().collect();
        let filtered = filter_acknowledged_cov_points(poll_list(), &active).unwrap();
        assert_eq!(filtered.entries.len(), 1);
        assert_eq!(filtered.entries[0].point_id, "polled-point");
        assert_eq!(filtered.estimated_data_size, 20);
    }

    #[test]
    fn a_poll_list_with_only_active_cov_points_is_not_dispatched() {
        let active = ["cov-point".to_owned(), "polled-point".to_owned()]
            .into_iter()
            .collect();
        assert!(filter_acknowledged_cov_points(poll_list(), &active).is_none());
    }

    #[test]
    fn failed_or_unacknowledged_points_remain_in_poll_lists() {
        let active = std::collections::BTreeSet::new();
        let filtered = filter_acknowledged_cov_points(poll_list(), &active).unwrap();
        assert_eq!(filtered.entries.len(), 2);
        assert_eq!(filtered.estimated_data_size, 32);
    }

    fn station_with_cov_point(duplicate_point: bool) -> Station {
        use avic_engineering_core::station_model::{
            Device, DeviceOrigin, DriverInstance, Network, NetworkKind, Point, PointAccess,
            PointDirection, PointValueType, QualitySemantics, ScalarType, TransportBinding,
            UnitDimension,
        };
        let device = Device {
            id: "ahu-1".into(),
            name: "AHU".into(),
            revision: 1,
            protocol_address: "device:1001".into(),
            port_id: None,
            origin: DeviceOrigin::Unknown,
            verified_identity: None,
        };
        let driver = DriverInstance {
            id: "bacnet-driver".into(),
            name: "BACnet".into(),
            revision: 1,
            manifest_id: "bacnet".into(),
            manifest_version: 1,
            transport: TransportBinding::Ip {
                host: "127.0.0.1".into(),
                port: 47808,
            },
            protocol_configuration: None,
            bacnet_ports: vec![],
            devices: vec![device],
        };
        let mut station = Station {
            id: "station-cov-poll".into(),
            name: "Station".into(),
            revision: 1,
            networks: vec![Network {
                id: "network-1".into(),
                name: "BACnet".into(),
                revision: 1,
                kind: NetworkKind::Bacnet,
                configuration: None,
                drivers: vec![driver],
            }],
            points: vec![],
            interlocks: vec![],
            bacnet_schedules: vec![],
            bacnet_calendars: vec![],
            bacnet_notification_classes: vec![],
            bacnet_event_enrollments: vec![],
            bacnet_trend_logs: vec![],
        };
        let point = Point {
            id: "ahu.supply_temp".into(),
            name: "Supply Temperature".into(),
            revision: 1,
            value_type: PointValueType {
                scalar: ScalarType::F64,
                dimension: UnitDimension::Temperature,
                unit_code: "degC".into(),
            },
            direction: PointDirection::Input,
            access: PointAccess::ReadOnly,
            owner: PointOwner::Physical {
                network_id: "network-1".into(),
                driver_id: "bacnet-driver".into(),
                device_id: "ahu-1".into(),
                source_binding: "analog-input:1/present-value".into(),
            },
            quality_semantics: QualitySemantics::ReportedBySource,
            bacnet_proxy: Some(crate::test_support::bacnet_proxy_ext(
                1001, 0, 1, 85, None, 16,
            )),
        };
        station.points.push(point.clone());
        if duplicate_point {
            let mut duplicate = point;
            duplicate.id = "ahu.supply_temp_alias".into();
            duplicate.name = "Supply Temperature Alias".into();
            station.points.push(duplicate);
        }
        station
    }

    fn cov_key() -> CovKey {
        CovKey {
            driver_instance_id: "bacnet-driver".into(),
            device_instance: 1001,
            object_type: 0,
            object_instance: 1,
            process_identifier: 77,
            property_identifier: Some(85),
            array_index: None,
        }
    }

    #[test]
    fn only_simpleack_for_unique_signed_proxy_ext_suppresses_cyclic_polling() {
        let mut runtime = StationRuntime::new("station-cov-poll", 3).unwrap();
        runtime.station_model = Some(station_with_cov_point(false));
        let key = cov_key();
        let subscribe = runtime
            .begin_bacnet_client_cov(key.clone(), CovOperation::Subscribe, true, 300, 10, 4)
            .unwrap();
        assert!(runtime.bacnet_cov_poll_suppressed_points.is_empty());

        runtime
            .acknowledge_bacnet_client_cov("bacnet-driver", subscribe.request_id, 20, 4)
            .unwrap();
        assert_eq!(
            runtime
                .bacnet_cov_poll_suppressed_points
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["ahu.supply_temp".to_owned()]
        );

        let renew = runtime
            .begin_bacnet_client_cov(key, CovOperation::Renew, true, 300, 30, 4)
            .unwrap();
        runtime
            .fail_bacnet_client_cov("bacnet-driver", renew.request_id, "timeout", 4)
            .unwrap();
        assert!(runtime.bacnet_cov_poll_suppressed_points.is_empty());
    }

    #[test]
    fn ambiguous_station_proxy_aliases_keep_polling_enabled() {
        let mut runtime = StationRuntime::new("station-cov-poll", 3).unwrap();
        runtime.station_model = Some(station_with_cov_point(true));
        let subscribe = runtime
            .begin_bacnet_client_cov(cov_key(), CovOperation::Subscribe, true, 300, 10, 4)
            .unwrap();
        runtime
            .acknowledge_bacnet_client_cov("bacnet-driver", subscribe.request_id, 20, 4)
            .unwrap();
        assert!(runtime.bacnet_cov_poll_suppressed_points.is_empty());
    }
}

#![allow(
    clippy::enum_variant_names,
    clippy::type_complexity,
    clippy::too_many_arguments
)]

//! Bounded in-process owner queue for the Station Runtime Control Plane.
//!
//! This service is intentionally separate from HostControlRuntime. It is the
//! sole mutable owner of StationRuntime and WorkerIngressHub; it never starts or
//! stops C Workers, performs socket I/O, proxies telemetry through Supervisor,
//! or accepts physical command payloads. Platform endpoint threads must submit
//! bounded decoded telemetry events through this owner's client.

use crate::bacnet_priority::{
    BacnetPriorityWriteValue, PrioritySlotObservation, PriorityTransition,
};
use crate::bacnet_server_rpc::{
    BacnetServerRpcOutcome, BacnetServerRpcRequest, BacnetServerRpcResponse,
    BACNET_SERVER_RPC_SCHEMA_VERSION,
};
use crate::command_authority::{AuthorityError, CommandAuthorityStore};
use crate::command_channel::{CommandDispatchFrame, ProtocolWrite, TrustedCommandBinding};
use crate::control_protocol::{
    read_control_stream_frame, write_control_stream_frame, ControlEnvelope,
    CONTROL_PROTOCOL_VERSION, MAX_CONTROL_FRAME_BYTES,
};
use crate::control_sync::{BindingDescriptor, ControlSyncError, ProcessIdentity};
use crate::driver_admission::DriverAdmissionApproval;
use crate::session_auth::{SessionContext, SessionKeyMaterial, VerifiedSession};
use crate::station_deployment_identity::StationDeploymentIdentity;
use crate::station_runtime::{
    PointPublicationEvent, PointQuality, PointValue, RuntimeControlError, RuntimeControlOutcome,
    StationCovError, StationRuntime, StationRuntimeState,
};
use crate::worker_ingress::{
    TrustedWorkerIngressBinding, WorkerIngressError, WorkerIngressHub, WorkerIngressLimits,
    WorkerIngressStats, WorkerPoint, WorkerPublishOutcome,
};
use avic_engineering_core::bacnet_manager_contract::{
    NiagaraPollFrequency, NiagaraPollList, NiagaraRpmCapability, NiagaraRpmRecovery,
    NiagaraRpmReject,
};
use avic_engineering_core::bacnet_server_cov_publish::BacnetCovDeliveryLease;
use std::collections::{BTreeSet, VecDeque};
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type PendingBacnetPoll = (Option<NiagaraPollFrequency>, NiagaraPollList);

fn valid_bacnet_priority_write_value(value: &BacnetPriorityWriteValue) -> bool {
    match value.kind.as_str() {
        "real" => value.value.as_f64().is_some_and(f64::is_finite),
        "boolean" => value.value.is_boolean(),
        "signed" => value.value.as_i64().is_some(),
        "unsigned" | "enumerated" => value.value.as_u64().is_some(),
        _ => false,
    }
}

/// Trusted Host-to-Station priority transition requests. Worker payloads cannot
/// directly advance lastWriteLevel; only verified protocol outcomes are submitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetPriorityRequest {
    Begin {
        point_id: String,
        command_id: String,
        requested_priority: u8,
        requested_value: BacnetPriorityWriteValue,
    },
    Inspect {
        point_id: String,
    },
    BeginRelinquish {
        point_id: String,
        command_id: String,
        priority: u8,
    },
    ConfirmNewSlot {
        token: u64,
    },
    ConfirmPreviousRelinquished {
        token: u64,
    },
    MarkUncertain {
        token: u64,
    },
    Reconcile {
        point_id: String,
        observations: Vec<PrioritySlotObservation>,
    },
}
type PendingBacnetPollQueue = Arc<Mutex<VecDeque<PendingBacnetPoll>>>;

pub const STATION_CONTROL_QUEUE_CAPACITY: usize = 128;
pub const DEFAULT_CONTROL_REPLY_TTL_NS: u64 = 2_000_000_000;
pub const MAX_TELEMETRY_DRAIN_BATCH: usize = 4_096;
pub const MAX_POINT_SNAPSHOT_BATCH: usize = 256;
/// Maximum explicitly selected IDs in one bounded multi-batch page read.
/// Larger catalogs must be paged by the caller; this is not a Station limit.
pub const MAX_POINT_SNAPSHOT_PAGE: usize = 4_096;
pub const MAX_POINT_SNAPSHOT_ID_BYTES: usize = 256;
const AUTOMATIC_TELEMETRY_DRAIN_BATCH: usize = 256;
const TELEMETRY_PUMP_INTERVAL: Duration = Duration::from_millis(10);

/// Default bounded per-Station Worker ingress budget.
pub const STATION_RUNTIME_API_MAJOR: u16 = 1;
pub const STATION_RUNTIME_IDENTITY_SCHEMA: u16 = 1;

pub const DEFAULT_WORKER_INGRESS_LIMITS: WorkerIngressLimits = WorkerIngressLimits {
    max_workers: 64,
    per_worker: crate::worker_ingress::WorkerLaneLimits {
        max_items: 4_096,
        max_bytes: 8 * 1024 * 1024,
    },
    total_items: 65_536,
    total_bytes: 64 * 1024 * 1024,
};

/// Shared monotonic time base for leases, point freshness, Startup Grace and
/// Control IPC. All Runtime subsystems in one Station must receive this handle.
#[derive(Clone, Debug)]
pub struct StationMonotonicClock {
    #[cfg(not(target_os = "linux"))]
    origin: Arc<Instant>,
}

impl StationMonotonicClock {
    pub fn new() -> Self {
        Self {
            #[cfg(not(target_os = "linux"))]
            origin: Arc::new(Instant::now()),
        }
    }

    pub fn now_ns(&self) -> u64 {
        #[cfg(target_os = "linux")]
        {
            // Linux UDS peers must share one process-independent monotonic
            // epoch. An Instant-relative-to-construction clock cannot be used
            // in authenticated cross-process AVCS deadlines.
            let mut value: libc::timespec = unsafe { std::mem::zeroed() };
            let result = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut value) };
            assert_eq!(result, 0, "CLOCK_MONOTONIC is required for Station control");
            assert!(value.tv_sec >= 0 && value.tv_nsec >= 0 && value.tv_nsec < 1_000_000_000);
            (value.tv_sec as u64)
                .checked_mul(1_000_000_000)
                .and_then(|seconds| seconds.checked_add(value.tv_nsec as u64))
                .expect("CLOCK_MONOTONIC value overflow")
        }
        #[cfg(not(target_os = "linux"))]
        {
            u64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
        }
    }

    pub fn now_ms(&self) -> u64 {
        self.now_ns() / 1_000_000
    }
}

impl Default for StationMonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

enum Command {
    CommandAuthority {
        operation: Box<dyn FnOnce(&mut CommandAuthorityStore) + Send>,
    },
    StationCommandAuthority {
        operation: Box<dyn FnOnce(&mut StationRuntime, Option<&mut CommandAuthorityStore>) + Send>,
    },
    /// Bounded synchronous mutation executed exclusively on the Station owner thread.
    StationMutation {
        operation: Box<dyn FnOnce(&mut StationRuntime) + Send>,
    },
    StationCommandArbitrationSnapshot {
        point_id: String,
        operation: String,
        now_ns: u64,
        response: SyncSender<
            Result<crate::command_admission::ArbitrationSnapshot, StationDataPlaneError>,
        >,
    },
    RegisterWorkerLane {
        approval: DriverAdmissionApproval,
        source_id: String,
        allowed_point_ids: Vec<String>,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    UnregisterWorkerLane {
        worker_id: String,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    PrepareBinding {
        descriptor: BindingDescriptor,
        verified_session: VerifiedSession,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    WorkerReady {
        session_id: String,
        process_identity: ProcessIdentity,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    ActivateBinding {
        session_id: String,
        response: SyncSender<Result<TrustedWorkerIngressBinding, StationDataPlaneError>>,
    },
    RevokeBinding {
        session_id: String,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    RenewBindingLease {
        session_id: String,
        renewal_revision: u64,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    ConfirmProcessReaped {
        session_id: String,
        process_identity: ProcessIdentity,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    GetActiveBinding {
        worker_id: String,
        response: SyncSender<Option<TrustedWorkerIngressBinding>>,
    },
    RevokeActiveBinding {
        worker_id: String,
        response: SyncSender<Result<bool, StationDataPlaneError>>,
    },
    EnqueueActiveBatch {
        worker_id: String,
        binding: TrustedWorkerIngressBinding,
        items: Vec<WorkerPoint>,
        received_monotonic_ns: u64,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    DrainTelemetry {
        max_items: usize,
        response: SyncSender<Vec<WorkerPublishOutcome>>,
    },
    IngressStats {
        response: SyncSender<WorkerIngressStats>,
    },
    PointSnapshot {
        point_id: String,
        response: SyncSender<Option<PointValue>>,
    },
    BacnetPointCommandSnapshot {
        point_id: String,
        now_ns: u64,
        max_age_ns: u64,
        response: SyncSender<Option<crate::station_runtime::StationPointCommandSnapshot>>,
    },
    PointSnapshots {
        point_ids: Vec<String>,
        response: SyncSender<StationPointSnapshotBatch>,
    },
    PointPublicationsSince {
        after_event_id: u64,
        limit: usize,
        response: SyncSender<Option<Vec<PointPublicationEvent>>>,
    },
    RegisterPointPublicationConsumer {
        consumer_id: String,
        initial_cursor: u64,
        response: SyncSender<Result<u64, StationDataPlaneError>>,
    },
    AcknowledgePointPublications {
        consumer_id: String,
        event_id: u64,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    UnregisterPointPublicationConsumer {
        consumer_id: String,
        response: SyncSender<Result<bool, StationDataPlaneError>>,
    },
    ListPointPublicationConsumers {
        response: SyncSender<Vec<(String, u64)>>,
    },
    QueueBacnetPollNow {
        list: NiagaraPollList,
        response: SyncSender<Result<(), crate::station_runtime::StationFbdError>>,
    },
    MarkBacnetPollPointsQuality {
        worker_id: String,
        point_ids: Vec<String>,
        quality: PointQuality,
        response: SyncSender<Result<usize, StationDataPlaneError>>,
    },
    RecordBacnetPollDuration {
        frequency: NiagaraPollFrequency,
        duration_ms: u64,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    GetBacnetRpmCapability {
        network_number: u16,
        device_instance: u32,
        advertised_max_apdu: u32,
        response: SyncSender<Result<NiagaraRpmCapability, StationDataPlaneError>>,
    },
    RecordBacnetRpmReject {
        network_number: u16,
        device_instance: u32,
        reject: NiagaraRpmReject,
        response: SyncSender<Result<NiagaraRpmRecovery, StationDataPlaneError>>,
    },
    UpdateBacnetRpmRemoteMaxApdu {
        network_number: u16,
        device_instance: u32,
        remote_max_apdu: u32,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    BacnetPriority {
        request: BacnetPriorityRequest,
        response: SyncSender<Result<Option<PriorityTransition>, StationDataPlaneError>>,
    },
    BacnetServerRpc {
        request: BacnetServerRpcRequest,
        binding: TrustedWorkerIngressBinding,
        response: SyncSender<Result<BacnetServerRpcResponse, StationDataPlaneError>>,
    },
    Reserve {
        frame: CommandDispatchFrame,
        binding: TrustedCommandBinding,
        response: SyncSender<Result<u64, StationDataPlaneError>>,
    },
    ClaimBacnetCovDelivery {
        binding: TrustedWorkerIngressBinding,
        lease_ms: u64,
        response: SyncSender<Result<Option<BacnetCovDeliveryLease>, StationDataPlaneError>>,
    },
    CompleteBacnetCovDelivery {
        binding: TrustedWorkerIngressBinding,
        delivery_id: u64,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    FailBacnetCovDelivery {
        binding: TrustedWorkerIngressBinding,
        delivery_id: u64,
        response: SyncSender<Result<(), StationDataPlaneError>>,
    },
    RuntimeIdentity {
        response: SyncSender<StationRuntimeIdentitySnapshot>,
    },
    #[cfg(test)]
    HoldOwnerForTest {
        entered: SyncSender<()>,
        release: Receiver<()>,
    },
    RegisterSession {
        key: SessionKeyMaterial,
        expected_context: SessionContext,
        capability_digest: [u8; 32],
        response: SyncSender<Result<(), RuntimeControlError>>,
    },
    UnregisterSessionKey {
        session_id: String,
        response: SyncSender<Result<(), RuntimeControlError>>,
    },
    Apply {
        session_id: String,
        frame: Vec<u8>,
        response: SyncSender<Result<(RuntimeControlOutcome, Vec<u8>), RuntimeControlError>>,
    },
    Shutdown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointSnapshotEntry {
    pub point_id: String,
    pub value: Option<PointValue>,
    /// Station-owned lastWriteValue, present only after confirmed Priority_Array readback.
    pub last_write_value: Option<crate::bacnet_priority::BacnetPriorityWriteValue>,
}

/// A bounded, owner-consistent read of explicitly selected points.
/// Station identity, Generation and Runtime state are captured in the same
/// owner turn as the values; no broad point dump is exposed.
#[derive(Clone, Debug, PartialEq)]
pub struct StationPointSnapshotBatch {
    pub station_id: String,
    pub generation: u64,
    pub runtime_state: StationRuntimeState,
    pub deployment_identity: Option<StationDeploymentIdentity>,
    pub points: Vec<PointSnapshotEntry>,
}

/// Snapshot read atomically by the Station Runtime owner. The control protocol
/// version is deliberately separate from the Station Runtime API major.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationRuntimeIdentitySnapshot {
    pub schema_version: u16,
    pub runtime_version: String,
    pub runtime_api_major: u16,
    pub control_protocol_version: u16,
    pub station_id: String,
    pub generation: u64,
    pub runtime_state: StationRuntimeState,
    pub deployment_identity: Option<StationDeploymentIdentity>,
    pub capabilities: Vec<String>,
    /// Runtime state is observable here; dependency readiness is evaluated
    /// separately and is never inferred from Running alone.
    pub readiness: RuntimeReadinessEvidence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeReadinessEvidence {
    NotEvaluated,
}

#[derive(Clone)]
pub struct StationRuntimeControlClient {
    sender: SyncSender<Command>,
    clock: StationMonotonicClock,
    accepting: Arc<Mutex<bool>>,
    pending_bacnet_polls: PendingBacnetPollQueue,
}

/// Adapter used by Rust Host provisioning. It exposes only bounded
/// owner-thread commands and never grants access to mutable Runtime state.
#[derive(Clone)]
pub struct HostStationRuntimeControlAdapter {
    client: StationRuntimeControlClient,
    timeout: Duration,
}

impl HostStationRuntimeControlAdapter {
    pub fn new(
        client: StationRuntimeControlClient,
        timeout: Duration,
    ) -> Result<Self, StationDataPlaneError> {
        if timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        Ok(Self { client, timeout })
    }

    /// The endpoint adapter must share this exact lease/freshness time base.
    pub fn monotonic_clock(&self) -> StationMonotonicClock {
        self.client.monotonic_clock()
    }

    /// Clone the bounded Station owner handle for the shared Worker receive pump.
    pub fn station_control_client(&self) -> StationRuntimeControlClient {
        self.client.clone()
    }
}

impl crate::host_control::StationRuntimeControlClient for HostStationRuntimeControlAdapter {
    fn begin_bacnet_client_cov(
        &self,
        key: crate::bacnet_client_cov::CovKey,
        operation: crate::bacnet_client_cov::CovOperation,
        confirmed: bool,
        lifetime_seconds: u32,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<crate::bacnet_client_cov::CovCommand, &'static str> {
        self.client
            .with_station_runtime(self.timeout, move |runtime| {
                runtime.begin_bacnet_client_cov(
                    key,
                    operation,
                    confirmed,
                    lifetime_seconds,
                    now_monotonic_ms,
                    worker_epoch,
                )
            })
            .map_err(|_| "station_runtime_bacnet_client_cov_begin_failed")?
            .map_err(|_| "station_runtime_bacnet_client_cov_begin_rejected")
    }

    fn begin_bacnet_client_cov_with_increment(
        &self,
        key: crate::bacnet_client_cov::CovKey,
        operation: crate::bacnet_client_cov::CovOperation,
        confirmed: bool,
        lifetime_seconds: u32,
        cov_increment: Option<crate::bacnet_client_cov::CovIncrement>,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<crate::bacnet_client_cov::CovCommand, &'static str> {
        self.client
            .with_station_runtime(self.timeout, move |runtime| {
                runtime.begin_bacnet_client_cov_with_increment(
                    key,
                    operation,
                    confirmed,
                    lifetime_seconds,
                    cov_increment,
                    now_monotonic_ms,
                    worker_epoch,
                )
            })
            .map_err(|_| "station_runtime_bacnet_client_cov_begin_failed")?
            .map_err(|_| "station_runtime_bacnet_client_cov_begin_rejected")
    }

    fn acknowledge_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        request_id: u8,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<(), &'static str> {
        let driver_instance_id = driver_instance_id.to_owned();
        self.client
            .with_station_runtime(self.timeout, move |runtime| {
                runtime.acknowledge_bacnet_client_cov(
                    &driver_instance_id,
                    request_id,
                    now_monotonic_ms,
                    worker_epoch,
                )
            })
            .map_err(|_| "station_runtime_bacnet_client_cov_ack_failed")?
            .map_err(|_| "station_runtime_bacnet_client_cov_ack_rejected")
    }

    fn fail_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        request_id: u8,
        reason: &str,
        worker_epoch: u64,
    ) -> Result<(), &'static str> {
        let driver_instance_id = driver_instance_id.to_owned();
        let reason = reason.to_owned();
        self.client
            .with_station_runtime(self.timeout, move |runtime| {
                runtime.fail_bacnet_client_cov(
                    &driver_instance_id,
                    request_id,
                    &reason,
                    worker_epoch,
                )
            })
            .map_err(|_| "station_runtime_bacnet_client_cov_failure_failed")?
            .map_err(|_| "station_runtime_bacnet_client_cov_failure_rejected")
    }

    fn restart_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<Vec<crate::bacnet_client_cov::CovCommand>, &'static str> {
        let driver_instance_id = driver_instance_id.to_owned();
        self.client
            .with_station_runtime(self.timeout, move |runtime| {
                runtime.restart_bacnet_client_cov(
                    &driver_instance_id,
                    now_monotonic_ms,
                    worker_epoch,
                )
            })
            .map_err(|_| "station_runtime_bacnet_client_cov_restart_failed")?
            .map_err(|_| "station_runtime_bacnet_client_cov_restart_rejected")
    }

    fn tick_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<Vec<crate::bacnet_client_cov::CovCommand>, &'static str> {
        let driver_instance_id = driver_instance_id.to_owned();
        self.client
            .with_station_runtime(self.timeout, move |runtime| {
                runtime.bacnet_client_cov_tick(&driver_instance_id, now_monotonic_ms, worker_epoch)
            })
            .map_err(|_| "station_runtime_bacnet_client_cov_tick_failed")
    }

    fn point_snapshot_page(
        &self,
        point_ids: Vec<String>,
    ) -> Result<StationPointSnapshotBatch, &'static str> {
        self.client
            .point_snapshot_page(point_ids, self.timeout)
            .map_err(|_| "station_runtime_point_snapshot_failed")
    }

    fn bacnet_point_command_snapshot(
        &self,
        point_id: &str,
        now_ns: u64,
        max_age_ns: u64,
    ) -> Result<Option<crate::station_runtime::StationPointCommandSnapshot>, &'static str> {
        self.client
            .bacnet_point_command_snapshot(point_id.to_owned(), now_ns, max_age_ns, self.timeout)
            .map_err(|_| "station_runtime_bacnet_command_snapshot_failed")
    }

    fn station_command_arbitration_snapshot(
        &self,
        point_id: &str,
        operation: &str,
        now_ns: u64,
    ) -> Result<crate::command_admission::ArbitrationSnapshot, &'static str> {
        self.client
            .station_command_arbitration_snapshot(
                point_id.to_owned(),
                operation.to_owned(),
                now_ns,
                self.timeout,
            )
            .map_err(|_| "station_runtime_command_arbitration_snapshot_failed")
    }

    fn command_authority_snapshot(
        &self,
        lease_id: &str,
        point_id: &str,
        now_ns: u64,
    ) -> Result<crate::command_authority::CommandAuthoritySnapshot, &'static str> {
        self.client
            .command_authority_snapshot(
                lease_id.to_owned(),
                point_id.to_owned(),
                now_ns,
                self.timeout,
            )
            .map_err(|_| "station_runtime_command_authority_snapshot_failed")
    }

    /// Administrative lookup preserves expired records for authorized revoke.
    /// It is not used by command admission and never returns fenced records.
    fn station_admin_lease(
        &self,
        lease_id: &str,
        point_id: &str,
    ) -> Result<Option<crate::command_authority::CommandLease>, &'static str> {
        self.client
            .station_admin_lease(lease_id.to_owned(), point_id.to_owned(), self.timeout)
            .map_err(|_| "station_runtime_station_admin_lease_lookup_failed")
    }

    fn command_authority_snapshot_for_principal(
        &self,
        principal_id: &str,
        point_id: &str,
        operation: &str,
        now_ns: u64,
    ) -> Result<crate::command_authority::CommandAuthoritySnapshot, &'static str> {
        self.client
            .command_authority_snapshot_for_principal(
                principal_id.to_owned(),
                point_id.to_owned(),
                operation.to_owned(),
                now_ns,
                self.timeout,
            )
            .map_err(|_| "station_runtime_principal_command_authority_snapshot_failed")
    }

    fn grant_command_lease(
        &self,
        lease: crate::command_authority::CommandLease,
        now_ns: u64,
        audit: Box<dyn FnOnce(&crate::command_authority::CommandLease) -> Result<(), ()> + Send>,
    ) -> Result<(), &'static str> {
        self.client
            .grant_command_lease(lease, now_ns, self.timeout, audit)
            .map_err(|_| "station_runtime_command_lease_grant_failed")
    }

    fn renew_command_lease(
        &self,
        lease_id: String,
        expires_at_ns: u64,
        now_ns: u64,
        audit: Box<dyn FnOnce(&crate::command_authority::CommandLease) -> Result<(), ()> + Send>,
    ) -> Result<(), &'static str> {
        self.client
            .renew_command_lease(lease_id, expires_at_ns, now_ns, self.timeout, audit)
            .map_err(|_| "station_runtime_command_lease_renew_failed")
    }

    fn revoke_command_lease(
        &self,
        lease_id: String,
        audit: Box<dyn FnOnce(&str) -> Result<(), ()> + Send>,
    ) -> Result<(), &'static str> {
        self.client
            .revoke_command_lease(lease_id, self.timeout, audit)
            .map_err(|_| "station_runtime_command_lease_revoke_failed")
    }

    fn acquire_command_owner(
        &self,
        owner: crate::command_authority::PointCommandOwner,
        now_ns: u64,
        audit: Box<
            dyn FnOnce(&crate::command_authority::PointCommandOwner) -> Result<(), ()> + Send,
        >,
    ) -> Result<(), &'static str> {
        self.client
            .acquire_command_owner(owner, now_ns, self.timeout, audit)
            .map_err(|_| "station_runtime_command_owner_acquire_failed")
    }

    fn release_command_owner(
        &self,
        point_id: String,
        command_id: String,
        audit: Box<
            dyn FnOnce(&crate::command_authority::PointCommandOwner) -> Result<(), ()> + Send,
        >,
    ) -> Result<(), &'static str> {
        self.client
            .release_command_owner(point_id, command_id, self.timeout, audit)
            .map_err(|_| "station_runtime_command_owner_release_failed")
    }
    fn release_command_owner_after_readback(
        &self,
        proof: crate::command_authority::BacnetOwnerReadbackProof,
        audit: Box<
            dyn FnOnce(
                    &crate::command_authority::PointCommandOwner,
                    &crate::command_authority::BacnetOwnerReadbackProof,
                ) -> Result<(), ()>
                + Send,
        >,
    ) -> Result<(), &'static str> {
        self.client
            .release_command_owner_after_readback(proof, self.timeout, audit)
            .map_err(|_| "station_runtime_command_owner_readback_release_failed")
    }
    fn release_command_owner_before_dispatch(
        &self,
        proof: crate::command_authority::PreDispatchOwnerReleaseProof,
        audit: Box<
            dyn FnOnce(
                    &crate::command_authority::PointCommandOwner,
                    &crate::command_authority::PreDispatchOwnerReleaseProof,
                ) -> Result<(), ()>
                + Send,
        >,
    ) -> Result<(), &'static str> {
        self.client
            .release_command_owner_before_dispatch(proof, self.timeout, audit)
            .map_err(|_| "station_runtime_command_owner_predispatch_release_failed")
    }
    fn transfer_command_owner(
        &self,
        previous: crate::command_authority::PointCommandOwner,
        owner: crate::command_authority::PointCommandOwner,
        now_ns: u64,
        audit: Box<
            dyn FnOnce(
                    &crate::command_authority::PointCommandOwner,
                    &crate::command_authority::PointCommandOwner,
                ) -> Result<(), ()>
                + Send,
        >,
    ) -> Result<(), &'static str> {
        self.client
            .transfer_command_owner(previous, owner, now_ns, self.timeout, audit)
            .map_err(|_| "station_runtime_command_owner_transfer_failed")
    }

    fn mark_bacnet_poll_points_quality(
        &self,
        worker_id: &str,
        point_ids: Vec<String>,
        quality: PointQuality,
    ) -> Result<usize, &'static str> {
        self.client
            .mark_bacnet_poll_points_quality(worker_id.to_owned(), point_ids, quality, self.timeout)
            .map_err(|_| "station_runtime_bacnet_poll_quality_transition_failed")
    }

    fn take_due_bacnet_poll_lists(
        &self,
        max_items: usize,
    ) -> Result<Vec<(Option<NiagaraPollFrequency>, NiagaraPollList)>, &'static str> {
        self.client
            .take_due_bacnet_poll_lists(max_items)
            .map_err(|_| "station_runtime_bacnet_poll_drain_failed")
    }

    fn requeue_bacnet_poll_list(&self, list: NiagaraPollList) -> Result<(), &'static str> {
        self.client
            .queue_bacnet_poll_now(list, self.timeout)
            .map_err(|_| "station_runtime_bacnet_poll_requeue_failed")
    }

    fn record_bacnet_poll_duration(
        &self,
        frequency: NiagaraPollFrequency,
        duration_ms: u64,
    ) -> Result<(), &'static str> {
        self.client
            .record_bacnet_poll_duration(frequency, duration_ms, self.timeout)
            .map_err(|_| "station_runtime_bacnet_poll_timing_failed")
    }

    fn bacnet_rpm_capability(
        &self,
        network_number: u16,
        device_instance: u32,
        advertised_max_apdu: u32,
    ) -> Result<NiagaraRpmCapability, &'static str> {
        self.client
            .bacnet_rpm_capability(
                network_number,
                device_instance,
                advertised_max_apdu,
                self.timeout,
            )
            .map_err(|_| "station_runtime_bacnet_rpm_capability_failed")
    }

    fn update_bacnet_rpm_remote_max_apdu(
        &self,
        network_number: u16,
        device_instance: u32,
        remote_max_apdu: u32,
    ) -> Result<(), &'static str> {
        self.client
            .update_bacnet_rpm_remote_max_apdu(
                network_number,
                device_instance,
                remote_max_apdu,
                self.timeout,
            )
            .map_err(|_| "station_runtime_bacnet_rpm_remote_apdu_failed")
    }

    fn record_bacnet_rpm_reject(
        &self,
        network_number: u16,
        device_instance: u32,
        reject: NiagaraRpmReject,
    ) -> Result<NiagaraRpmRecovery, &'static str> {
        self.client
            .record_bacnet_rpm_reject(network_number, device_instance, reject, self.timeout)
            .map_err(|_| "station_runtime_bacnet_rpm_reject_failed")
    }

    fn register_worker_lane(
        &self,
        approval: DriverAdmissionApproval,
        source_id: &str,
        allowed_point_ids: Vec<String>,
    ) -> Result<(), &'static str> {
        self.client
            .register_worker_lane(
                approval,
                source_id.to_owned(),
                allowed_point_ids,
                self.timeout,
            )
            .map_err(|_| "station_runtime_lane_register_failed")
    }

    fn unregister_worker_lane(&self, worker_id: &str) -> Result<(), &'static str> {
        self.client
            .unregister_worker_lane(worker_id.to_owned(), self.timeout)
            .map_err(|_| "station_runtime_lane_unregister_failed")
    }

    fn revoke_worker_binding(&self, worker_id: &str) -> Result<(), &'static str> {
        self.client
            .revoke_active_binding(worker_id.to_owned(), self.timeout)
            .map(|_| ())
            .map_err(|_| "station_runtime_binding_revoke_failed")
    }
    fn renew_worker_binding_lease(
        &self,
        session_id: &str,
        renewal_revision: u64,
    ) -> Result<(), &'static str> {
        self.client
            .renew_binding_lease(session_id.to_owned(), renewal_revision, self.timeout)
            .map_err(|_| "station_runtime_binding_renew_failed")
    }
    fn reserve_command_before_dispatch(
        &self,
        frame: CommandDispatchFrame,
        binding: TrustedCommandBinding,
    ) -> Result<u64, &'static str> {
        self.client
            .reserve_command_before_dispatch(frame, binding, self.timeout)
            .map_err(|_| "station_runtime_command_reservation_failed")
    }

    fn begin_bacnet_priority_write(
        &self,
        point_id: &str,
        command_id: &str,
        requested_priority: u8,
        requested_value: BacnetPriorityWriteValue,
    ) -> Result<PriorityTransition, &'static str> {
        self.client
            .apply_bacnet_priority_request(
                BacnetPriorityRequest::Begin {
                    point_id: point_id.to_owned(),
                    command_id: command_id.to_owned(),
                    requested_priority,
                    requested_value,
                },
                self.timeout,
            )
            .map_err(|_| "station_runtime_bacnet_priority_begin_failed")?
            .ok_or("station_runtime_bacnet_priority_begin_missing")
    }

    fn begin_bacnet_priority_relinquish(
        &self,
        point_id: &str,
        command_id: &str,
        priority: u8,
    ) -> Result<PriorityTransition, &'static str> {
        self.client
            .apply_bacnet_priority_request(
                BacnetPriorityRequest::BeginRelinquish {
                    point_id: point_id.to_owned(),
                    command_id: command_id.to_owned(),
                    priority,
                },
                self.timeout,
            )
            .map_err(|_| "station_runtime_bacnet_priority_relinquish_begin_failed")?
            .ok_or("station_runtime_bacnet_priority_relinquish_begin_missing")
    }
    fn pending_bacnet_priority_transition(
        &self,
        point_id: &str,
    ) -> Result<Option<PriorityTransition>, &'static str> {
        self.client
            .apply_bacnet_priority_request(
                BacnetPriorityRequest::Inspect {
                    point_id: point_id.to_owned(),
                },
                self.timeout,
            )
            .map_err(|_| "station_runtime_bacnet_priority_inspect_failed")
    }

    fn confirm_bacnet_priority_new_slot(
        &self,
        token: u64,
    ) -> Result<PriorityTransition, &'static str> {
        self.client
            .apply_bacnet_priority_request(
                BacnetPriorityRequest::ConfirmNewSlot { token },
                self.timeout,
            )
            .map_err(|_| "station_runtime_bacnet_priority_new_slot_failed")?
            .ok_or("station_runtime_bacnet_priority_new_slot_missing")
    }

    fn confirm_bacnet_priority_previous_relinquished(
        &self,
        token: u64,
    ) -> Result<PriorityTransition, &'static str> {
        self.client
            .apply_bacnet_priority_request(
                BacnetPriorityRequest::ConfirmPreviousRelinquished { token },
                self.timeout,
            )
            .map_err(|_| "station_runtime_bacnet_priority_relinquish_failed")?
            .ok_or("station_runtime_bacnet_priority_relinquish_missing")
    }

    fn mark_bacnet_priority_uncertain(
        &self,
        token: u64,
    ) -> Result<PriorityTransition, &'static str> {
        self.client
            .apply_bacnet_priority_request(
                BacnetPriorityRequest::MarkUncertain { token },
                self.timeout,
            )
            .map_err(|_| "station_runtime_bacnet_priority_uncertain_failed")?
            .ok_or("station_runtime_bacnet_priority_uncertain_missing")
    }

    fn reconcile_bacnet_priority(
        &self,
        point_id: &str,
        observations: Vec<PrioritySlotObservation>,
    ) -> Result<Option<PriorityTransition>, &'static str> {
        self.client
            .apply_bacnet_priority_request(
                BacnetPriorityRequest::Reconcile {
                    point_id: point_id.to_owned(),
                    observations,
                },
                self.timeout,
            )
            .map_err(|_| "station_runtime_bacnet_priority_reconcile_failed")
    }

    fn prepare_binding(
        &self,
        descriptor: BindingDescriptor,
        verified_session: VerifiedSession,
    ) -> Result<(), &'static str> {
        self.client
            .prepare_binding(descriptor, verified_session, self.timeout)
            .map_err(|error| match error {
                StationDataPlaneError::Timeout => "station_runtime_binding_prepare_timeout",
                _ => "station_runtime_binding_prepare_failed",
            })
    }
    fn worker_ready(
        &self,
        session_id: &str,
        process_identity: ProcessIdentity,
    ) -> Result<(), &'static str> {
        self.client
            .worker_ready(session_id.to_owned(), process_identity, self.timeout)
            .map_err(|_| "station_runtime_worker_ready_failed")
    }
    fn activate_binding(
        &self,
        session_id: &str,
    ) -> Result<TrustedWorkerIngressBinding, &'static str> {
        self.client
            .activate_binding(session_id.to_owned(), self.timeout)
            .map_err(|_| "station_runtime_binding_activate_failed")
    }
    fn revoke_binding(&self, session_id: &str) -> Result<(), &'static str> {
        self.client
            .revoke_binding(session_id.to_owned(), self.timeout)
            .map_err(|_| "station_runtime_binding_revoke_failed")
    }
    fn monotonic_now_ms(&self) -> Result<u64, &'static str> {
        Ok(self.client.monotonic_clock().now_ms())
    }
    fn confirm_process_reaped(
        &self,
        session_id: &str,
        process_identity: ProcessIdentity,
    ) -> Result<(), &'static str> {
        self.client
            .confirm_process_reaped(session_id.to_owned(), process_identity, self.timeout)
            .map_err(|_| "station_runtime_process_reap_confirmation_failed")
    }
}

/// Runs only on the Station Runtime owner thread. Implementations must
/// read/write the canonical Station BACnet model, authorize with trusted
/// Station security context, and durably commit write + audit before returning
/// an ACK outcome. A Worker packet never supplies the principal or lease.
/// A continuation is polled only by the Station owner. It must not block;
/// None means the Host-side operation is still in flight, not success.
pub trait BacnetServerRpcContinuation: Send {
    fn poll(
        &mut self,
        runtime: &mut StationRuntime,
    ) -> Option<Result<BacnetServerRpcResponse, StationDataPlaneError>>;
}

pub enum BacnetServerRpcDispatch {
    Complete(BacnetServerRpcResponse),
    Pending(Box<dyn BacnetServerRpcContinuation>),
}

struct PendingStationBacnetServerRpc {
    request: BacnetServerRpcRequest,
    binding: TrustedWorkerIngressBinding,
    deadline: Instant,
    responses: Vec<SyncSender<Result<BacnetServerRpcResponse, StationDataPlaneError>>>,
    apdu_detached: bool,
    terminal_error: Option<StationDataPlaneError>,
    continuation: Box<dyn BacnetServerRpcContinuation>,
}

struct CompletedStationBacnetServerRpc {
    request: BacnetServerRpcRequest,
    result: Result<BacnetServerRpcResponse, StationDataPlaneError>,
}

const MAX_PENDING_BACNET_SERVER_RPCS: usize = STATION_CONTROL_QUEUE_CAPACITY;
const MAX_COMPLETED_BACNET_SERVER_RPCS: usize = 256;

fn same_bacnet_server_rpc_operation(
    left: &BacnetServerRpcRequest,
    right: &BacnetServerRpcRequest,
) -> bool {
    left.rpc_id == right.rpc_id
        && left.invoke_id == right.invoke_id
        && left.transport == right.transport
        && left.source == right.source
        && left.source_port == right.source_port
        && left.station_generation == right.station_generation
        && left.worker_epoch == right.worker_epoch
        && left.service == right.service
        && left.decoded_request == right.decoded_request
}

fn cache_completed_bacnet_server_rpc(
    completed: &mut VecDeque<CompletedStationBacnetServerRpc>,
    request: BacnetServerRpcRequest,
    result: Result<BacnetServerRpcResponse, StationDataPlaneError>,
) {
    if let Some(existing) = completed
        .iter_mut()
        .find(|entry| entry.request.rpc_id == request.rpc_id)
    {
        existing.request = request;
        existing.result = result;
        return;
    }
    completed.push_back(CompletedStationBacnetServerRpc { request, result });
    while completed.len() > MAX_COMPLETED_BACNET_SERVER_RPCS {
        completed.pop_front();
    }
}

pub trait BacnetServerRpcDispatcher: Send {
    /// Install the single Host owner queue used for Station point writes.
    /// Implementations that cannot route writes through the Host must reject
    /// this binding instead of silently accepting a disconnected dispatcher.
    fn bind_host_control_client_slot(
        &mut self,
        _slot: crate::host_control_runtime::HostControlClientSlot,
    ) -> Result<(), &'static str> {
        Err("bacnet_host_point_write_slot_not_supported")
    }

    /// Periodic Station-owner maintenance for DCC expiry and related DeviceHandler timers.
    fn tick(&mut self, _runtime: &mut StationRuntime) {}

    /// Clock-aware owner tick. Implementations may consume durable Station
    /// publication events using the same monotonic clock as COV lease state.
    fn tick_with_clock(&mut self, runtime: &mut StationRuntime, _now_monotonic_ms: u64) {
        self.tick(runtime);
    }

    fn dispatch(
        &mut self,
        runtime: &mut StationRuntime,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
    ) -> BacnetServerRpcResponse;

    /// Dispatch with the Station owner's durable command authority in the same
    /// owner turn. This is deliberately required: a default implementation that
    /// forwards to `dispatch` can silently bypass LEASE/ARB/VALID and the durable
    /// command journal for WriteProperty. Implementations must reject mutations
    /// when the authority is absent and must commit/audit before returning ACK.
    fn dispatch_with_command_authority(
        &mut self,
        runtime: &mut StationRuntime,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        authority: Option<&crate::command_authority::CommandAuthorityStore>,
        now_ns: u64,
    ) -> BacnetServerRpcResponse;

    /// Async-capable entry point. The default preserves existing synchronous
    /// behavior; a Host-bridged dispatcher may return Pending after submitting
    /// bounded work, allowing the Station owner to keep servicing its queue.
    fn begin_dispatch_with_command_authority(
        &mut self,
        runtime: &mut StationRuntime,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        authority: Option<&crate::command_authority::CommandAuthorityStore>,
        now_ns: u64,
    ) -> BacnetServerRpcDispatch {
        BacnetServerRpcDispatch::Complete(
            self.dispatch_with_command_authority(runtime, request, binding, authority, now_ns),
        )
    }

    /// Finalize dispatcher-owned model state after an asynchronous operation
    /// has completed. Implementations must not publish/ACK a staged write
    /// until this durable commit hook succeeds.
    fn complete_pending(
        &mut self,
        _runtime: &mut StationRuntime,
        _request: &BacnetServerRpcRequest,
        response: BacnetServerRpcResponse,
    ) -> BacnetServerRpcResponse {
        response
    }

    /// Drop dispatcher-owned staging when a continuation terminates without a
    /// valid response. Physical Host work is never retried by this hook.
    fn abandon_pending(
        &mut self,
        _runtime: &mut StationRuntime,
        _request: &BacnetServerRpcRequest,
    ) {
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationDataPlaneError {
    InvalidRequest,
    ActiveWorker,
    QueueFull,
    Stopped,
    Timeout,
    SnapshotIdentityChanged,
    PublicationCursorExpired,
    PublicationAck(String),
    CommandOwnership(String),
    NoActiveBinding,
    ProcessIdentityMismatch,
    BindingRevokeFailed,
    PointPublicationFailed,
    Ingress(WorkerIngressError),
    Binding(ControlSyncError),
    CommandLedger(String),
    Priority(String),
}

fn map_owner_timeout(error: RecvTimeoutError) -> StationDataPlaneError {
    match error {
        RecvTimeoutError::Timeout => StationDataPlaneError::Timeout,
        RecvTimeoutError::Disconnected => StationDataPlaneError::Stopped,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum StationControlServiceError {
    InvalidFrame,
    QueueFull,
    Stopped,
    Timeout,
    Runtime(RuntimeControlError),
}

impl From<RuntimeControlError> for StationControlServiceError {
    fn from(value: RuntimeControlError) -> Self {
        Self::Runtime(value)
    }
}

/// Accepted BACnet server RPC. The response can be awaited by the endpoint
/// thread without making the Station owner wait for the caller.
pub struct StationBacnetServerRpcPending {
    receiver: Receiver<Result<BacnetServerRpcResponse, StationDataPlaneError>>,
}

impl StationBacnetServerRpcPending {
    /// Observe completion without blocking an endpoint/event-loop thread.
    /// None means the Station owner has not completed the RPC; it is never
    /// treated as an ACK or permission to retry the physical operation.
    pub fn try_wait(
        &self,
    ) -> Result<Option<Result<BacnetServerRpcResponse, StationDataPlaneError>>, StationDataPlaneError>
    {
        match self.receiver.try_recv() {
            Ok(result) => Ok(Some(result)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(StationDataPlaneError::Stopped),
        }
    }

    pub fn wait(self, timeout: Duration) -> Result<BacnetServerRpcResponse, StationDataPlaneError> {
        if timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        self.receiver
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }
}

impl StationRuntimeControlClient {
    /// Execute a bounded mutation against Station-owned state on the single owner thread.
    /// No mutable StationRuntime reference escapes this closure or the owner queue.
    pub fn with_station_runtime<T: Send + 'static>(
        &self,
        timeout: Duration,
        operation: impl FnOnce(&mut StationRuntime) -> T + Send + 'static,
    ) -> Result<T, StationDataPlaneError> {
        if timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::StationMutation {
            operation: Box::new(move |runtime| {
                let _ = response_tx.send(operation(runtime));
            }),
        })?;
        response_rx.recv_timeout(timeout).map_err(map_owner_timeout)
    }

    /// Queue one authenticated BACnet server APDU and return immediately.
    /// Queue admission is bounded; completion is delivered only by the owner.
    pub fn submit_bacnet_server_rpc(
        &self,
        request: BacnetServerRpcRequest,
        binding: TrustedWorkerIngressBinding,
    ) -> Result<StationBacnetServerRpcPending, StationDataPlaneError> {
        if request.validate().is_err()
            || request.station_generation != binding.generation()
            || request.worker_epoch != binding.epoch()
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::BacnetServerRpc {
            request,
            binding,
            response: response_tx,
        })?;
        Ok(StationBacnetServerRpcPending {
            receiver: response_rx,
        })
    }

    /// Submit one authenticated BACnet server APDU to the single Station owner.
    /// The caller cannot supply a principal; the owner rechecks the live binding.
    pub fn dispatch_bacnet_server_rpc(
        &self,
        request: BacnetServerRpcRequest,
        binding: TrustedWorkerIngressBinding,
        timeout: Duration,
    ) -> Result<BacnetServerRpcResponse, StationDataPlaneError> {
        self.submit_bacnet_server_rpc(request, binding)?
            .wait(timeout)
    }

    /// Serialize a BACnet priority ownership transition on the Station owner.
    /// Callers must already have passed the existing command admission boundary.
    pub fn apply_bacnet_priority_request(
        &self,
        request: BacnetPriorityRequest,
        timeout: Duration,
    ) -> Result<Option<PriorityTransition>, StationDataPlaneError> {
        if timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        match &request {
            BacnetPriorityRequest::Begin {
                point_id,
                command_id,
                requested_priority,
                requested_value,
            } if point_id.trim().is_empty()
                || point_id.len() > 256
                || command_id.trim().is_empty()
                || command_id.len() > 256
                || !(1..=16).contains(requested_priority)
                || !valid_bacnet_priority_write_value(requested_value) =>
            {
                return Err(StationDataPlaneError::InvalidRequest);
            }
            BacnetPriorityRequest::BeginRelinquish {
                point_id,
                command_id,
                priority,
            } if point_id.trim().is_empty()
                || point_id.len() > 256
                || command_id.trim().is_empty()
                || command_id.len() > 256
                || !(1..=16).contains(priority) =>
            {
                return Err(StationDataPlaneError::InvalidRequest);
            }
            BacnetPriorityRequest::Inspect { point_id }
                if point_id.trim().is_empty() || point_id.len() > 256 =>
            {
                return Err(StationDataPlaneError::InvalidRequest);
            }
            BacnetPriorityRequest::Reconcile {
                point_id,
                observations,
            } if point_id.trim().is_empty()
                || point_id.len() > 256
                || observations.is_empty()
                || observations.len() > 2
                || observations.iter().any(|slot| {
                    !(1..=16).contains(&slot.priority) || !slot.typed_value.is_object()
                })
                || observations
                    .iter()
                    .map(|slot| slot.priority)
                    .collect::<BTreeSet<_>>()
                    .len()
                    != observations.len() =>
            {
                return Err(StationDataPlaneError::InvalidRequest);
            }
            BacnetPriorityRequest::ConfirmNewSlot { token }
            | BacnetPriorityRequest::ConfirmPreviousRelinquished { token }
            | BacnetPriorityRequest::MarkUncertain { token }
                if *token == 0 =>
            {
                return Err(StationDataPlaneError::InvalidRequest);
            }
            _ => {}
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::BacnetPriority {
            request,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }

    /// Persist the exact command reservation on the Station owner thread before
    /// Host Control is permitted to send any command bytes to the Worker.
    pub fn reserve_command_before_dispatch(
        &self,
        frame: CommandDispatchFrame,
        binding: TrustedCommandBinding,
        timeout: Duration,
    ) -> Result<u64, StationDataPlaneError> {
        if timeout.is_zero() || frame.validate(&binding, self.clock.now_ns()).is_err() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::Reserve {
            frame,
            binding,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }

    /// Claim one Station-owned COV notification for the authenticated Worker.
    /// The destination is taken from the subscription; it is never supplied by
    /// the Worker as an authority-bearing field.
    pub fn claim_next_bacnet_cov_delivery(
        &self,
        binding: TrustedWorkerIngressBinding,
        lease_ms: u64,
        timeout: Duration,
    ) -> Result<Option<BacnetCovDeliveryLease>, StationDataPlaneError> {
        if timeout.is_zero()
            || lease_ms == 0
            || lease_ms > 60_000
            || binding.generation() == 0
            || binding.epoch() == 0
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::ClaimBacnetCovDelivery {
            binding,
            lease_ms,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }

    /// Complete a Station-issued COV lease after transport success/confirmed ACK.
    pub fn complete_bacnet_cov_delivery(
        &self,
        binding: TrustedWorkerIngressBinding,
        delivery_id: u64,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        if timeout.is_zero() || delivery_id == 0 {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::CompleteBacnetCovDelivery {
            binding,
            delivery_id,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }

    /// Return a failed COV lease to Station's bounded retry/backoff queue.
    pub fn fail_bacnet_cov_delivery(
        &self,
        binding: TrustedWorkerIngressBinding,
        delivery_id: u64,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        if timeout.is_zero() || delivery_id == 0 {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::FailBacnetCovDelivery {
            binding,
            delivery_id,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }

    /// Niagara forceRead/pollNow entry point. The Station owner validates and
    /// queues the complete device-scoped PollList on its priority DIBS stack.
    pub fn queue_bacnet_poll_now(
        &self,
        list: NiagaraPollList,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        if timeout.is_zero()
            || list.device_instance > 4_194_302
            || list.entries.is_empty()
            || list.entries.len() > 128
            || list.entries.iter().any(|entry| {
                entry.point_id.trim().is_empty()
                    || entry.point_id.len() > 128
                    || entry.device_instance != list.device_instance
                    || entry.network_number != list.network_number
            })
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::QueueBacnetPollNow {
            list,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
            .map_err(|_| StationDataPlaneError::InvalidRequest)
    }

    /// Publish a point-scoped CommLost transition for the exact active Worker lane.
    /// The owner validates the allowlist and retains the last value/timestamps.
    pub fn mark_bacnet_poll_points_quality(
        &self,
        worker_id: String,
        point_ids: Vec<String>,
        quality: PointQuality,
        timeout: Duration,
    ) -> Result<usize, StationDataPlaneError> {
        if timeout.is_zero()
            || worker_id.trim().is_empty()
            || point_ids.is_empty()
            || point_ids.len() > 128
            || point_ids
                .iter()
                .any(|id| id.trim().is_empty() || id.len() > 128)
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let mut unique = std::collections::BTreeSet::new();
        if point_ids.iter().any(|id| !unique.insert(id.clone())) {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        if !matches!(
            quality,
            PointQuality::Uncertain | PointQuality::Bad | PointQuality::CommLost
        ) {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        self.enqueue_command(Command::MarkBacnetPollPointsQuality {
            worker_id,
            point_ids,
            quality,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }

    /// Feed measured Host→Worker round-trip duration back into Niagara's
    /// adaptive polling bucket. The Station scheduler remains the sole owner.
    pub fn record_bacnet_poll_duration(
        &self,
        frequency: NiagaraPollFrequency,
        duration_ms: u64,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        if timeout.is_zero() || duration_ms > 600_000 {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::RecordBacnetPollDuration {
            frequency,
            duration_ms,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }

    /// Read/create a device-scoped RPM capability in the Station owner.
    pub fn bacnet_rpm_capability(
        &self,
        network_number: u16,
        device_instance: u32,
        advertised_max_apdu: u32,
        timeout: Duration,
    ) -> Result<NiagaraRpmCapability, StationDataPlaneError> {
        if timeout.is_zero()
            || device_instance > 4_194_302
            || !(50..=65_535).contains(&advertised_max_apdu)
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::GetBacnetRpmCapability {
            network_number,
            device_instance,
            advertised_max_apdu,
            response: tx,
        })?;
        rx.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    /// Merge the remote I-Am APDU ceiling observed by the supervised C Worker.
    pub fn update_bacnet_rpm_remote_max_apdu(
        &self,
        network_number: u16,
        device_instance: u32,
        remote_max_apdu: u32,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        if timeout.is_zero()
            || device_instance > 4_194_302
            || !(50..=65_535).contains(&remote_max_apdu)
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::UpdateBacnetRpmRemoteMaxApdu {
            network_number,
            device_instance,
            remote_max_apdu,
            response: tx,
        })?;
        rx.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    /// Apply a Reject downgrade to the exact BACnet Device's Station-owned RPM state.
    pub fn record_bacnet_rpm_reject(
        &self,
        network_number: u16,
        device_instance: u32,
        reject: NiagaraRpmReject,
        timeout: Duration,
    ) -> Result<NiagaraRpmRecovery, StationDataPlaneError> {
        if timeout.is_zero() || device_instance > 4_194_302 {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::RecordBacnetRpmReject {
            network_number,
            device_instance,
            reject,
            response: tx,
        })?;
        rx.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    /// Drain the bounded Niagara PollList outbox. The Host Control runtime
    /// dispatches these batches to the BACnet Worker using the active fenced
    /// Worker session; Station Runtime itself never performs Worker I/O.
    pub fn take_due_bacnet_poll_lists(
        &self,
        max_items: usize,
    ) -> Result<Vec<(Option<NiagaraPollFrequency>, NiagaraPollList)>, StationDataPlaneError> {
        if max_items == 0 || max_items > 64 {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let mut pending = self
            .pending_bacnet_polls
            .lock()
            .map_err(|_| StationDataPlaneError::Stopped)?;
        let count = max_items.min(pending.len());
        Ok(pending.drain(..count).collect())
    }

    fn enqueue_command(&self, command: Command) -> Result<(), StationDataPlaneError> {
        let accepting = self
            .accepting
            .lock()
            .map_err(|_| StationDataPlaneError::Stopped)?;
        if !*accepting {
            return Err(StationDataPlaneError::Stopped);
        }
        self.sender.try_send(command).map_err(|error| match error {
            TrySendError::Full(_) => StationDataPlaneError::QueueFull,
            TrySendError::Disconnected(_) => StationDataPlaneError::Stopped,
        })
    }

    #[cfg(test)]
    pub(crate) fn hold_owner_for_test(&self) -> (Receiver<()>, SyncSender<()>) {
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::HoldOwnerForTest {
            entered: entered_tx,
            release: release_rx,
        })
        .expect("test owner barrier must enqueue");
        (entered_rx, release_tx)
    }

    /// Register a Worker lane with a Station-issued admission approval and the
    /// immutable Artifact point allowlist. Protocol frames cannot self-register.
    pub(crate) fn register_worker_lane(
        &self,
        approval: DriverAdmissionApproval,
        source_id: impl Into<String>,
        allowed_point_ids: Vec<String>,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        if timeout.is_zero() || allowed_point_ids.is_empty() || allowed_point_ids.len() > 4_096 {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::RegisterWorkerLane {
            approval,
            source_id: source_id.into(),
            allowed_point_ids,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => StationDataPlaneError::Timeout,
                RecvTimeoutError::Disconnected => StationDataPlaneError::Stopped,
            })?
    }

    /// Revoke and remove an inactive Worker lane through the sole Runtime
    /// owner. The owner refuses removal while an ACTIVE binding still exists.
    pub(crate) fn unregister_worker_lane(
        &self,
        worker_id: impl Into<String>,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        let worker_id = worker_id.into();
        if worker_id.trim().is_empty() || worker_id.len() > 128 || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::UnregisterWorkerLane {
            worker_id,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => StationDataPlaneError::Timeout,
                RecvTimeoutError::Disconnected => StationDataPlaneError::Stopped,
            })?
    }

    pub(crate) fn prepare_binding(
        &self,
        descriptor: BindingDescriptor,
        verified_session: VerifiedSession,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        if timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let expected = SessionContext {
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
        if verified_session.context() != &expected {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::PrepareBinding {
            descriptor,
            verified_session,
            response: tx,
        })?;
        rx.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    pub(crate) fn worker_ready(
        &self,
        session_id: impl Into<String>,
        process_identity: ProcessIdentity,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        let session_id = session_id.into();
        if session_id.trim().is_empty()
            || timeout.is_zero()
            || process_identity.pid == 0
            || process_identity.start_token == 0
            || process_identity.executable_sha256.len() != 64
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::WorkerReady {
            session_id,
            process_identity,
            response: tx,
        })?;
        rx.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    pub(crate) fn activate_binding(
        &self,
        session_id: impl Into<String>,
        timeout: Duration,
    ) -> Result<TrustedWorkerIngressBinding, StationDataPlaneError> {
        let session_id = session_id.into();
        if session_id.trim().is_empty() || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::ActivateBinding {
            session_id,
            response: tx,
        })?;
        rx.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    /// Mark the binding Revoking; confirmation of OS process reap is separate.
    pub(crate) fn revoke_binding(
        &self,
        session_id: impl Into<String>,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        let session_id = session_id.into();
        if session_id.trim().is_empty() || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::RevokeBinding {
            session_id,
            response: tx,
        })?;
        rx.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    /// Extend the exact active Worker lease using a strictly increasing revision.
    pub(crate) fn renew_binding_lease(
        &self,
        session_id: impl Into<String>,
        renewal_revision: u64,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        let session_id = session_id.into();
        if session_id.trim().is_empty() || renewal_revision == 0 || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::RenewBindingLease {
            session_id,
            renewal_revision,
            response: tx,
        })?;
        rx.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    /// Confirm process-tree reap after Supervisor has completed STOP and OS wait/reap.
    /// Runtime checks the exact identity recorded by WorkerReady before releasing ownership.
    pub(crate) fn confirm_process_reaped(
        &self,
        session_id: impl Into<String>,
        process_identity: ProcessIdentity,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        let session_id = session_id.into();
        if session_id.trim().is_empty()
            || session_id.len() > 128
            || timeout.is_zero()
            || process_identity.pid == 0
            || process_identity.start_token == 0
            || process_identity.executable_sha256.len() != 64
            || !process_identity
                .executable_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::ConfirmProcessReaped {
            session_id,
            process_identity,
            response: tx,
        })?;
        rx.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    /// Return an opaque snapshot of the current live ACTIVE binding. The
    /// endpoint still verifies the OS peer and the enqueue command revalidates
    /// the binding, lease and process identity inside the owner.
    pub(crate) fn active_ingress_binding(
        &self,
        worker_id: impl Into<String>,
        timeout: Duration,
    ) -> Result<Option<TrustedWorkerIngressBinding>, StationDataPlaneError> {
        let worker_id = worker_id.into();
        if worker_id.trim().is_empty() || worker_id.len() > 128 || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::GetActiveBinding {
            worker_id,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => StationDataPlaneError::Timeout,
                RecvTimeoutError::Disconnected => StationDataPlaneError::Stopped,
            })
    }

    /// Revoke the current ACTIVE session before Supervisor stop/restart.
    /// The Runtime owner serializes this with telemetry enqueue and publication.
    pub(crate) fn revoke_active_binding(
        &self,
        worker_id: impl Into<String>,
        timeout: Duration,
    ) -> Result<bool, StationDataPlaneError> {
        let worker_id = worker_id.into();
        if worker_id.trim().is_empty() || worker_id.len() > 128 || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::RevokeActiveBinding {
            worker_id,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => StationDataPlaneError::Timeout,
                RecvTimeoutError::Disconnected => StationDataPlaneError::Stopped,
            })?
    }

    /// Internal transport handoff. Only the authenticated UDS/Named Pipe
    /// adapters may call this after kernel peer PID/SID verification. The
    /// claimed process identity is compared with the active Runtime binding.
    pub(crate) fn enqueue_authenticated_batch(
        &self,
        worker_id: impl Into<String>,
        binding: TrustedWorkerIngressBinding,
        items: Vec<WorkerPoint>,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        let worker_id = worker_id.into();
        if worker_id.trim().is_empty()
            || worker_id.len() > 128
            || timeout.is_zero()
            || items.is_empty()
            || items.len() > 4_096
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let received_monotonic_ns = self.clock.now_ns();
        if received_monotonic_ns == 0 {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::EnqueueActiveBatch {
            worker_id,
            binding,
            items,
            received_monotonic_ns,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => StationDataPlaneError::Timeout,
                RecvTimeoutError::Disconnected => StationDataPlaneError::Stopped,
            })?
    }

    /// Drain a bounded number of samples through StationRuntime's authoritative
    /// publish gate; WorkerIngressHub retains per-Worker round-robin fairness.
    pub fn drain_telemetry(
        &self,
        max_items: usize,
        timeout: Duration,
    ) -> Result<Vec<WorkerPublishOutcome>, StationDataPlaneError> {
        if max_items == 0 || max_items > MAX_TELEMETRY_DRAIN_BATCH || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::DrainTelemetry {
            max_items,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => StationDataPlaneError::Timeout,
                RecvTimeoutError::Disconnected => StationDataPlaneError::Stopped,
            })
    }

    /// Read a canonical Point snapshot through the sole Station Runtime owner.
    pub fn point_snapshot(
        &self,
        point_id: impl Into<String>,
        timeout: Duration,
    ) -> Result<Option<PointValue>, StationDataPlaneError> {
        let point_id = point_id.into();
        if point_id.trim().is_empty() || point_id.len() > 256 || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::PointSnapshot {
            point_id,
            response: response_tx,
        })?;
        response_rx.recv_timeout(timeout).map_err(map_owner_timeout)
    }

    /// Resolve the signed BACnet ProxyExt and live command contract in the
    /// same Station Runtime owner turn. The caller must supply trusted time,
    /// freshness policy and an interlock decision; no policy is inferred here.
    pub(crate) fn with_command_authority<T, F>(
        &self,
        timeout: Duration,
        operation: F,
    ) -> Result<T, AuthorityError>
    where
        T: Send + 'static,
        F: FnOnce(&mut CommandAuthorityStore) -> T + Send + 'static,
    {
        if timeout.is_zero() {
            return Err(AuthorityError::InvalidConfiguration);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let command = Command::CommandAuthority {
            operation: Box::new(move |store| {
                let _ = tx.send(operation(store));
            }),
        };
        {
            let accepting = self
                .accepting
                .lock()
                .map_err(|_| AuthorityError::Poisoned)?;
            if !*accepting {
                return Err(AuthorityError::Poisoned);
            }
            self.sender
                .try_send(command)
                .map_err(|_| AuthorityError::Poisoned)?;
        }
        rx.recv_timeout(timeout)
            .map_err(|_| AuthorityError::Poisoned)
    }

    pub(crate) fn station_command_arbitration_snapshot(
        &self,
        point_id: String,
        operation: String,
        now_ns: u64,
        timeout: Duration,
    ) -> Result<crate::command_admission::ArbitrationSnapshot, StationDataPlaneError> {
        if point_id.trim().is_empty()
            || point_id.len() > 256
            || !matches!(operation.as_str(), "write" | "relinquish")
            || now_ns == 0
            || timeout.is_zero()
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response, receive) = mpsc::sync_channel(1);
        self.enqueue_command(Command::StationCommandArbitrationSnapshot {
            point_id,
            operation,
            now_ns,
            response,
        })?;
        receive.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    /// Execute an operation that must observe both the Station source registry
    /// and durable command-authority WAL in the same sole-owner turn.
    pub(crate) fn with_station_command_authority<T, F>(
        &self,
        timeout: Duration,
        operation: F,
    ) -> Result<T, StationDataPlaneError>
    where
        T: Send + 'static,
        F: FnOnce(
                &mut StationRuntime,
                &mut CommandAuthorityStore,
            ) -> Result<T, StationDataPlaneError>
            + Send
            + 'static,
    {
        if timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let command = Command::StationCommandAuthority {
            operation: Box::new(move |runtime, store| {
                let result = match store {
                    Some(store) => operation(runtime, store),
                    None => Err(StationDataPlaneError::CommandOwnership(
                        "station_command_authority_not_configured".into(),
                    )),
                };
                let _ = tx.send(result);
            }),
        };
        self.enqueue_command(command)?;
        rx.recv_timeout(timeout).map_err(map_owner_timeout)?
    }

    /// Acquire a durable owner only after its source class and identity have
    /// been validated by the Station registry in the same owner turn.
    pub(crate) fn acquire_source_command_owner<F>(
        &self,
        source: crate::station_command_ownership::StationCommandSource,
        source_id: String,
        owner: crate::command_authority::PointCommandOwner,
        now_ns: u64,
        timeout: Duration,
        audit: F,
    ) -> Result<(), StationDataPlaneError>
    where
        F: FnOnce(&crate::command_authority::PointCommandOwner) -> Result<(), ()> + Send + 'static,
    {
        self.with_station_command_authority(timeout, move |runtime, store| {
            if !runtime.station_command_sources_ready_for_operation(
                &owner.operation,
                store.generation(),
                store.fencing_epoch(),
            ) {
                return Err(StationDataPlaneError::CommandOwnership(
                    "station_command_sources_not_ready_or_fenced".into(),
                ));
            }
            let priority = runtime
                .station_command_source_priority(source, &source_id)
                .map_err(|error| StationDataPlaneError::CommandOwnership(format!("{error:?}")))?;
            if owner.command_priority != priority
                || (source != crate::station_command_ownership::StationCommandSource::Operator
                    && owner.principal_id != source_id)
            {
                return Err(StationDataPlaneError::CommandOwnership(
                    "command_source_identity_or_priority_mismatch".into(),
                ));
            }
            audit(&owner).map_err(|_| {
                StationDataPlaneError::CommandOwnership("audit rejected acquire".into())
            })?;
            store
                .acquire_owner(owner, now_ns, |_| Ok(()))
                .map_err(|error| StationDataPlaneError::CommandOwnership(format!("{error:?}")))
        })
    }

    pub(crate) fn transfer_source_command_owner<F>(
        &self,
        source: crate::station_command_ownership::StationCommandSource,
        source_id: String,
        previous: crate::command_authority::PointCommandOwner,
        owner: crate::command_authority::PointCommandOwner,
        now_ns: u64,
        timeout: Duration,
        audit: F,
    ) -> Result<(), StationDataPlaneError>
    where
        F: FnOnce(
                &crate::command_authority::PointCommandOwner,
                &crate::command_authority::PointCommandOwner,
            ) -> Result<(), ()>
            + Send
            + 'static,
    {
        self.with_station_command_authority(timeout, move |runtime, store| {
            if !runtime.station_command_sources_ready_for_operation(
                &owner.operation,
                store.generation(),
                store.fencing_epoch(),
            ) {
                return Err(StationDataPlaneError::CommandOwnership(
                    "station_command_sources_not_ready_or_fenced".into(),
                ));
            }
            let priority = runtime
                .station_command_source_priority(source, &source_id)
                .map_err(|error| StationDataPlaneError::CommandOwnership(format!("{error:?}")))?;
            if owner.command_priority != priority
                || (source != crate::station_command_ownership::StationCommandSource::Operator
                    && owner.principal_id != source_id)
            {
                return Err(StationDataPlaneError::CommandOwnership(
                    "command_source_identity_or_priority_mismatch".into(),
                ));
            }
            audit(&previous, &owner).map_err(|_| {
                StationDataPlaneError::CommandOwnership("audit rejected transfer".into())
            })?;
            store
                .transfer_owner(&previous, owner, now_ns, |_, _| Ok(()))
                .map_err(|error| StationDataPlaneError::CommandOwnership(format!("{error:?}")))
        })
    }

    pub fn grant_command_lease<F>(
        &self,
        lease: crate::command_authority::CommandLease,
        now_ns: u64,
        timeout: Duration,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&crate::command_authority::CommandLease) -> Result<(), ()> + Send + 'static,
    {
        self.with_command_authority(timeout, move |store| store.grant(lease, now_ns, audit))?
    }
    pub fn renew_command_lease<F>(
        &self,
        lease_id: String,
        expires_at_ns: u64,
        now_ns: u64,
        timeout: Duration,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&crate::command_authority::CommandLease) -> Result<(), ()> + Send + 'static,
    {
        self.with_command_authority(timeout, move |store| {
            store.renew(&lease_id, expires_at_ns, now_ns, audit)
        })?
    }
    pub fn revoke_command_lease<F>(
        &self,
        lease_id: String,
        timeout: Duration,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&str) -> Result<(), ()> + Send + 'static,
    {
        self.with_command_authority(timeout, move |store| store.revoke(&lease_id, audit))?
    }
    pub fn acquire_command_owner<F>(
        &self,
        owner: crate::command_authority::PointCommandOwner,
        now_ns: u64,
        timeout: Duration,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&crate::command_authority::PointCommandOwner) -> Result<(), ()> + Send + 'static,
    {
        let source_id = owner.principal_id.clone();
        self.acquire_source_command_owner(
            crate::station_command_ownership::StationCommandSource::Operator,
            source_id,
            owner,
            now_ns,
            timeout,
            audit,
        )
        .map_err(|_| AuthorityError::Fenced)
    }
    pub fn release_command_owner<F>(
        &self,
        point_id: String,
        command_id: String,
        timeout: Duration,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&crate::command_authority::PointCommandOwner) -> Result<(), ()> + Send + 'static,
    {
        self.with_command_authority(timeout, move |store| {
            store.release_owner(&point_id, &command_id, audit)
        })?
    }
    pub fn release_command_owner_after_readback<F>(
        &self,
        proof: crate::command_authority::BacnetOwnerReadbackProof,
        timeout: Duration,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(
                &crate::command_authority::PointCommandOwner,
                &crate::command_authority::BacnetOwnerReadbackProof,
            ) -> Result<(), ()>
            + Send
            + 'static,
    {
        self.with_command_authority(timeout, move |store| {
            store.release_owner_after_readback(proof, audit)
        })?
    }
    pub fn release_command_owner_before_dispatch<F>(
        &self,
        proof: crate::command_authority::PreDispatchOwnerReleaseProof,
        timeout: Duration,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(
                &crate::command_authority::PointCommandOwner,
                &crate::command_authority::PreDispatchOwnerReleaseProof,
            ) -> Result<(), ()>
            + Send
            + 'static,
    {
        self.with_command_authority(timeout, move |store| {
            store.release_owner_before_dispatch(proof, audit)
        })?
    }
    pub fn transfer_command_owner<F>(
        &self,
        previous: crate::command_authority::PointCommandOwner,
        owner: crate::command_authority::PointCommandOwner,
        now_ns: u64,
        timeout: Duration,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(
                &crate::command_authority::PointCommandOwner,
                &crate::command_authority::PointCommandOwner,
            ) -> Result<(), ()>
            + Send
            + 'static,
    {
        let source_id = owner.principal_id.clone();
        self.transfer_source_command_owner(
            crate::station_command_ownership::StationCommandSource::Operator,
            source_id,
            previous,
            owner,
            now_ns,
            timeout,
            audit,
        )
        .map_err(|_| AuthorityError::Fenced)
    }

    pub fn command_authority_snapshot(
        &self,
        lease_id: String,
        point_id: String,
        now_ns: u64,
        timeout: Duration,
    ) -> Result<crate::command_authority::CommandAuthoritySnapshot, AuthorityError> {
        if lease_id.trim().is_empty()
            || point_id.trim().is_empty()
            || now_ns == 0
            || timeout.is_zero()
        {
            return Err(AuthorityError::InvalidConfiguration);
        }
        self.with_command_authority(timeout, move |store| {
            store.admission_snapshot(&lease_id, &point_id, now_ns)
        })
    }

    /// Resolve a current-generation lease record for Station administration,
    /// regardless of expiry. The caller must enforce Station-scoped RBAC.
    pub fn station_admin_lease(
        &self,
        lease_id: String,
        point_id: String,
        timeout: Duration,
    ) -> Result<Option<crate::command_authority::CommandLease>, AuthorityError> {
        if lease_id.trim().is_empty() || point_id.trim().is_empty() || timeout.is_zero() {
            return Err(AuthorityError::InvalidConfiguration);
        }
        self.with_command_authority(timeout, move |store| {
            store.lease_for_station_admin(&lease_id, &point_id).cloned()
        })
    }

    /// Resolve exactly one active write lease for an authenticated principal and point.
    /// Ambiguous grants return a snapshot without a lease and therefore deny admission.
    pub fn command_authority_snapshot_for_principal(
        &self,
        principal_id: String,
        point_id: String,
        operation: String,
        now_ns: u64,
        timeout: Duration,
    ) -> Result<crate::command_authority::CommandAuthoritySnapshot, AuthorityError> {
        if principal_id.trim().is_empty()
            || point_id.trim().is_empty()
            || !matches!(operation.as_str(), "write" | "relinquish")
            || now_ns == 0
            || timeout.is_zero()
        {
            return Err(AuthorityError::InvalidConfiguration);
        }
        self.with_command_authority(timeout, move |store| {
            store.admission_snapshot_for_principal(&principal_id, &point_id, &operation, now_ns)
        })
    }

    pub fn bacnet_point_command_snapshot(
        &self,
        point_id: impl Into<String>,
        now_ns: u64,
        max_age_ns: u64,
        timeout: Duration,
    ) -> Result<Option<crate::station_runtime::StationPointCommandSnapshot>, StationDataPlaneError>
    {
        let point_id = point_id.into();
        if point_id.trim().is_empty()
            || point_id.len() > MAX_POINT_SNAPSHOT_ID_BYTES
            || point_id.bytes().any(|byte| byte.is_ascii_control())
            || now_ns == 0
            || max_age_ns == 0
            || timeout.is_zero()
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::BacnetPointCommandSnapshot {
            point_id,
            now_ns,
            max_age_ns,
            response: response_tx,
        })?;
        response_rx.recv_timeout(timeout).map_err(map_owner_timeout)
    }

    /// Read an explicit bounded set of canonical Points in one owner-queue
    /// operation. The returned values share one Station/Generation snapshot.
    pub fn point_snapshots(
        &self,
        point_ids: Vec<String>,
        timeout: Duration,
    ) -> Result<StationPointSnapshotBatch, StationDataPlaneError> {
        if point_ids.is_empty() || point_ids.len() > MAX_POINT_SNAPSHOT_BATCH || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let mut unique = BTreeSet::new();
        for point_id in &point_ids {
            if point_id.trim().is_empty()
                || point_id.len() > MAX_POINT_SNAPSHOT_ID_BYTES
                || point_id.bytes().any(|byte| byte.is_ascii_control())
                || !unique.insert(point_id.as_str())
            {
                return Err(StationDataPlaneError::InvalidRequest);
            }
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::PointSnapshots {
            point_ids,
            response: response_tx,
        })?;
        response_rx.recv_timeout(timeout).map_err(map_owner_timeout)
    }

    /// Read every accepted Point publication after an exclusive Runtime event cursor.
    /// None means the bounded owner journal overflowed and the consumer must reconcile.
    pub fn point_publications_since(
        &self,
        after_event_id: u64,
        limit: usize,
        timeout: Duration,
    ) -> Result<Vec<PointPublicationEvent>, StationDataPlaneError> {
        if limit == 0 || limit > 4096 || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::PointPublicationsSince {
            after_event_id,
            limit,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
            .ok_or(StationDataPlaneError::PublicationCursorExpired)
    }

    pub fn register_point_publication_consumer(
        &self,
        consumer_id: String,
        initial_cursor: u64,
        timeout: Duration,
    ) -> Result<u64, StationDataPlaneError> {
        if consumer_id.trim().is_empty() || consumer_id.len() > 256 || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::RegisterPointPublicationConsumer {
            consumer_id,
            initial_cursor,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }

    pub fn acknowledge_point_publications(
        &self,
        consumer_id: String,
        event_id: u64,
        timeout: Duration,
    ) -> Result<(), StationDataPlaneError> {
        if consumer_id.trim().is_empty()
            || consumer_id.len() > 256
            || event_id == 0
            || timeout.is_zero()
        {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::AcknowledgePointPublications {
            consumer_id,
            event_id,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }

    pub fn unregister_point_publication_consumer(
        &self,
        consumer_id: String,
        timeout: Duration,
    ) -> Result<bool, StationDataPlaneError> {
        if consumer_id.trim().is_empty() || consumer_id.len() > 256 || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::UnregisterPointPublicationConsumer {
            consumer_id,
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(map_owner_timeout)?
    }

    pub fn point_publication_consumers(
        &self,
        timeout: Duration,
    ) -> Result<Vec<(String, u64)>, StationDataPlaneError> {
        if timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::ListPointPublicationConsumers {
            response: response_tx,
        })?;
        response_rx.recv_timeout(timeout).map_err(map_owner_timeout)
    }

    /// Read one bounded page across multiple owner-consistent batches.
    ///
    /// Each individual owner turn is capped at MAX_POINT_SNAPSHOT_BATCH.
    /// The whole page is capped separately and shares one end-to-end timeout.
    /// Station identity, Generation and Runtime state must remain unchanged
    /// across all batches or the page is rejected rather than mixed.
    /// Callers with larger catalogs must request subsequent pages themselves.
    pub fn point_snapshot_page(
        &self,
        point_ids: Vec<String>,
        timeout: Duration,
    ) -> Result<StationPointSnapshotBatch, StationDataPlaneError> {
        if point_ids.is_empty() || point_ids.len() > MAX_POINT_SNAPSHOT_PAGE || timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }

        let mut unique = BTreeSet::new();
        for point_id in &point_ids {
            if point_id.trim().is_empty()
                || point_id.len() > MAX_POINT_SNAPSHOT_ID_BYTES
                || point_id.bytes().any(|byte| byte.is_ascii_control())
                || !unique.insert(point_id.as_str())
            {
                return Err(StationDataPlaneError::InvalidRequest);
            }
        }

        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(StationDataPlaneError::InvalidRequest)?;
        let mut combined: Option<StationPointSnapshotBatch> = None;

        for chunk in point_ids.chunks(MAX_POINT_SNAPSHOT_BATCH) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(StationDataPlaneError::Timeout);
            }
            let batch = self.point_snapshots(chunk.to_vec(), remaining)?;
            match combined.as_mut() {
                None => combined = Some(batch),
                Some(snapshot) => {
                    if snapshot.station_id != batch.station_id
                        || snapshot.generation != batch.generation
                        || snapshot.runtime_state != batch.runtime_state
                        || snapshot.deployment_identity != batch.deployment_identity
                    {
                        return Err(StationDataPlaneError::SnapshotIdentityChanged);
                    }
                    snapshot.points.extend(batch.points);
                }
            }
        }

        combined.ok_or(StationDataPlaneError::InvalidRequest)
    }

    /// Read the immutable deployment identity and current lifecycle state
    /// through the single Station Runtime owner queue.
    pub fn runtime_identity(
        &self,
        timeout: Duration,
    ) -> Result<StationRuntimeIdentitySnapshot, StationDataPlaneError> {
        if timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::RuntimeIdentity {
            response: response_tx,
        })?;
        response_rx.recv_timeout(timeout).map_err(map_owner_timeout)
    }

    pub fn ingress_stats(
        &self,
        timeout: Duration,
    ) -> Result<WorkerIngressStats, StationDataPlaneError> {
        if timeout.is_zero() {
            return Err(StationDataPlaneError::InvalidRequest);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_command(Command::IngressStats {
            response: response_tx,
        })?;
        response_rx
            .recv_timeout(timeout)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => StationDataPlaneError::Timeout,
                RecvTimeoutError::Disconnected => StationDataPlaneError::Stopped,
            })
    }

    /// Obtain the exact monotonic clock shared by control, telemetry and Runtime
    /// policy consumers. Do not construct independent time origins per subsystem.
    pub fn monotonic_clock(&self) -> StationMonotonicClock {
        self.clock.clone()
    }

    /// Route directly from the frame's untrusted session hint. Authentication
    /// and full identity binding still happen inside StationRuntime before any
    /// state change; the original bytes are preserved for MAC verification.
    pub fn submit_frame(
        &self,
        frame: Vec<u8>,
        timeout: Duration,
    ) -> Result<(RuntimeControlOutcome, Vec<u8>), StationControlServiceError> {
        let session_id = ControlEnvelope::peek_session_id(&frame)
            .map_err(|_| StationControlServiceError::InvalidFrame)?;
        self.submit(session_id, frame, timeout)
    }

    /// Install a session key into the single Station Runtime owner after
    /// the platform control transport has completed the mutual handshake.
    /// Key material never leaves this owner thread after registration.
    pub fn register_session_key(
        &self,
        key: SessionKeyMaterial,
        expected_context: SessionContext,
        capability_digest: [u8; 32],
        timeout: Duration,
    ) -> Result<(), StationControlServiceError> {
        if timeout.is_zero() || capability_digest.iter().all(|byte| *byte == 0) {
            return Err(StationControlServiceError::InvalidFrame);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        let command = Command::RegisterSession {
            key,
            expected_context,
            capability_digest,
            response: response_tx,
        };
        {
            let accepting = self
                .accepting
                .lock()
                .map_err(|_| StationControlServiceError::Stopped)?;
            if !*accepting {
                return Err(StationControlServiceError::Stopped);
            }
            match self.sender.try_send(command) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => return Err(StationControlServiceError::QueueFull),
                Err(TrySendError::Disconnected(_)) => {
                    return Err(StationControlServiceError::Stopped)
                }
            }
        }
        match response_rx.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(StationControlServiceError::Runtime(error)),
            Err(RecvTimeoutError::Timeout) => Err(StationControlServiceError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(StationControlServiceError::Stopped),
        }
    }

    /// Remove the connection-scoped key after a one-request authenticated RPC.
    /// This does not revoke the Worker binding or release its driver reservation.
    pub fn unregister_session_key(
        &self,
        session_id: impl Into<String>,
        timeout: Duration,
    ) -> Result<(), StationControlServiceError> {
        let session_id = session_id.into();
        if session_id.trim().is_empty()
            || session_id.len() > 128
            || session_id.bytes().any(|byte| byte.is_ascii_control())
            || timeout.is_zero()
        {
            return Err(StationControlServiceError::InvalidFrame);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        let command = Command::UnregisterSessionKey {
            session_id,
            response: response_tx,
        };
        {
            let accepting = self
                .accepting
                .lock()
                .map_err(|_| StationControlServiceError::Stopped)?;
            if !*accepting {
                return Err(StationControlServiceError::Stopped);
            }
            match self.sender.try_send(command) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => return Err(StationControlServiceError::QueueFull),
                Err(TrySendError::Disconnected(_)) => {
                    return Err(StationControlServiceError::Stopped)
                }
            }
        }
        match response_rx.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(StationControlServiceError::Runtime(error)),
            Err(RecvTimeoutError::Timeout) => Err(StationControlServiceError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(StationControlServiceError::Stopped),
        }
    }

    /// Submit one candidate frame to the single Runtime owner. A timed-out
    /// request may still finish, so retry the exact same frame/message ID.
    pub fn submit(
        &self,
        session_id: impl Into<String>,
        frame: Vec<u8>,
        timeout: Duration,
    ) -> Result<(RuntimeControlOutcome, Vec<u8>), StationControlServiceError> {
        let session_id = session_id.into();
        if frame.is_empty()
            || frame.len() > MAX_CONTROL_FRAME_BYTES
            || timeout.is_zero()
            || session_id.trim().is_empty()
            || session_id.len() > 128
            || session_id.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(StationControlServiceError::InvalidFrame);
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        let command = Command::Apply {
            session_id,
            frame,
            response: response_tx,
        };
        {
            let accepting = self
                .accepting
                .lock()
                .map_err(|_| StationControlServiceError::Stopped)?;
            if !*accepting {
                return Err(StationControlServiceError::Stopped);
            }
            match self.sender.try_send(command) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    return Err(StationControlServiceError::QueueFull);
                }
                Err(TrySendError::Disconnected(_)) => {
                    return Err(StationControlServiceError::Stopped);
                }
            }
        }
        match response_rx.recv_timeout(timeout) {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(error)) => Err(StationControlServiceError::Runtime(error)),
            Err(RecvTimeoutError::Timeout) => Err(StationControlServiceError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(StationControlServiceError::Stopped),
        }
    }
}

pub struct StationRuntimeControlService {
    client: StationRuntimeControlClient,
    join: Option<JoinHandle<()>>,
}

impl StationRuntimeControlService {
    /// Transfer exclusive mutable ownership of a started StationRuntime and
    /// its bounded WorkerIngressHub to one dedicated owner thread.
    pub fn start(runtime: StationRuntime, clock: StationMonotonicClock) -> io::Result<Self> {
        Self::start_inner(runtime, clock, None, None, None)
    }

    /// Start with a Station-owned BACnet server dispatcher. The dispatcher is
    /// moved into the owner thread and is never called from a C Worker thread.
    pub fn start_with_bacnet_server_dispatcher(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        dispatcher: Box<dyn BacnetServerRpcDispatcher>,
    ) -> io::Result<Self> {
        Self::start_inner(runtime, clock, Some(dispatcher), None, None)
    }

    /// Start with the Station-pinned signed admission catalog and no BACnet server dispatcher.
    /// Registration remains fail-closed unless this trusted dependency is supplied.
    pub fn start_with_admission_authority(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
    ) -> io::Result<Self> {
        Self::start_inner(runtime, clock, None, Some(admission_authority), None)
    }

    /// Start with a durable command authority journal owned by the Station queue.
    pub fn start_with_command_authority(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        store: CommandAuthorityStore,
    ) -> io::Result<Self> {
        Self::start_inner(runtime, clock, None, None, Some(store))
    }

    /// Production startup with the Station-pinned signed driver release catalog.
    /// The authority is moved into the sole owner thread and never exposed to RPC clients.
    pub fn start_with_bacnet_server_dispatcher_and_admission_authority(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        dispatcher: Box<dyn BacnetServerRpcDispatcher>,
        admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
    ) -> io::Result<Self> {
        Self::start_inner(
            runtime,
            clock,
            Some(dispatcher),
            Some(admission_authority),
            None,
        )
    }

    /// Production composition with BACnet server, signed driver catalog and
    /// Station-owned command authority journal in the same sole owner thread.
    pub fn start_with_bacnet_server_admission_and_command_authority(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        dispatcher: Box<dyn BacnetServerRpcDispatcher>,
        admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
        command_authority: CommandAuthorityStore,
    ) -> io::Result<Self> {
        Self::start_inner(
            runtime,
            clock,
            Some(dispatcher),
            Some(admission_authority),
            Some(command_authority),
        )
    }

    fn start_inner(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        dispatcher: Option<Box<dyn BacnetServerRpcDispatcher>>,
        admission_authority: Option<crate::driver_admission::SignedDriverAdmissionAuthority>,
        command_authority: Option<CommandAuthorityStore>,
    ) -> io::Result<Self> {
        if runtime.state() != StationRuntimeState::Running {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station Runtime must be running before control service startup",
            ));
        }
        // Bind the command-source registry to the exact durable authority
        // epoch before the owner thread starts. The only physical command
        // ingress currently wired end-to-end is authenticated Operator Host
        // Control; Schedule/FBD/Safety/Remote/Internal sources remain disabled
        // until their own trusted adapters register them.
        if let Some(authority) = command_authority.as_ref() {
            if authority.generation() != runtime.generation() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Station command authority generation does not match Runtime",
                ));
            }
            runtime
                .install_station_command_ownership(authority.fencing_epoch())
                .map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("Station command-source registry initialization failed: {error:?}"),
                    )
                })?;
            if runtime
                .station_command_source_priority(
                    crate::station_command_ownership::StationCommandSource::Operator,
                    "*",
                )
                .is_err()
            {
                runtime
                    .register_station_command_source(
                        crate::station_command_ownership::StationCommandSource::Operator,
                        "*".to_owned(),
                    )
                    .map_err(|error| {
                        io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            format!("Station Operator source registration failed: {error:?}"),
                        )
                    })?;
            }
        }
        let ingress = WorkerIngressHub::new(DEFAULT_WORKER_INGRESS_LIMITS).map_err(|error| {
            io::Error::other(format!("Worker ingress initialization failed: {error:?}"))
        })?;
        let (sender, receiver) = mpsc::sync_channel(STATION_CONTROL_QUEUE_CAPACITY);
        let thread_clock = clock.clone();
        let accepting = Arc::new(Mutex::new(true));
        let pending_bacnet_polls = Arc::new(Mutex::new(VecDeque::new()));
        let thread_pending_bacnet_polls = Arc::clone(&pending_bacnet_polls);
        let join = thread::Builder::new()
            .name("avic-station-runtime-control".to_owned())
            .spawn(move || {
                run_owner(
                    runtime,
                    ingress,
                    receiver,
                    thread_clock,
                    thread_pending_bacnet_polls,
                    dispatcher,
                    admission_authority,
                    command_authority,
                )
            })?;
        Ok(Self {
            client: StationRuntimeControlClient {
                sender,
                clock,
                accepting,
                pending_bacnet_polls,
            },
            join: Some(join),
        })
    }

    pub fn client(&self) -> StationRuntimeControlClient {
        self.client.clone()
    }

    pub fn shutdown(mut self) -> thread::Result<()> {
        self.close_admission_and_send_shutdown();
        match self.join.take() {
            Some(join) => join.join(),
            None => Ok(()),
        }
    }

    fn close_admission_and_send_shutdown(&self) {
        if let Ok(mut accepting) = self.client.accepting.lock() {
            if *accepting {
                *accepting = false;
                let _ = self.client.sender.send(Command::Shutdown);
            }
        }
    }
}

impl Drop for StationRuntimeControlService {
    fn drop(&mut self) {
        self.close_admission_and_send_shutdown();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Serve exactly one AVCS frame over an already peer-authenticated stream.
/// Platform adapters must wrap the stream in an absolute-deadline I/O adapter;
/// this function bounds frame length, owner-queue admission and response size.
pub fn serve_one_control_stream<S: Read + Write>(
    stream: &mut S,
    client: &StationRuntimeControlClient,
    timeout: Duration,
) -> io::Result<()> {
    let frame = match read_control_stream_frame(stream)? {
        Some(frame) => frame,
        None => return Ok(()),
    };
    let (_, reply) = client
        .submit_frame(frame, timeout)
        .map_err(|error| match error {
            StationControlServiceError::InvalidFrame => {
                io::Error::new(io::ErrorKind::InvalidData, "invalid AVCS control frame")
            }
            StationControlServiceError::QueueFull => io::Error::new(
                io::ErrorKind::WouldBlock,
                "Station Runtime control queue is full",
            ),
            StationControlServiceError::Stopped => io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Station Runtime control owner stopped",
            ),
            StationControlServiceError::Timeout => io::Error::new(
                io::ErrorKind::TimedOut,
                "Station Runtime control request timed out",
            ),
            StationControlServiceError::Runtime(_) => io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime rejected control frame",
            ),
        })?;
    write_control_stream_frame(stream, &reply)?;
    stream.flush()
}

fn poll_pending_bacnet_server_rpcs(
    pending: &mut Vec<PendingStationBacnetServerRpc>,
    runtime: &mut StationRuntime,
    dispatcher: &mut Option<Box<dyn BacnetServerRpcDispatcher>>,
    now_ms: u64,
    now: Instant,
    completed: &mut VecDeque<CompletedStationBacnetServerRpc>,
) {
    let Some(dispatcher) = dispatcher.as_deref_mut() else {
        return;
    };
    pending.retain_mut(|entry| {
        // Once Host has accepted a physical command, an APDU timeout or ingress
        // lease loss detaches the network waiter but does not drop the Host
        // completion. We continue polling so a confirmed write can still be
        // durably reflected in the Station export model; no late ACK is sent.
        if !entry.apdu_detached {
            let terminal_error = if now >= entry.deadline {
                Some(StationDataPlaneError::Timeout)
            } else if runtime.state() != StationRuntimeState::Running
                || entry.request.station_generation != runtime.generation()
                || entry.request.station_generation != entry.binding.generation()
                || entry.request.worker_epoch != entry.binding.epoch()
                || !runtime.validate_worker_ingress_binding(&entry.binding, now_ms)
            {
                Some(StationDataPlaneError::NoActiveBinding)
            } else {
                None
            };
            if let Some(error) = terminal_error {
                let result = Err(error.clone());
                for response in entry.responses.drain(..) {
                    let _ = response.send(result.clone());
                }
                cache_completed_bacnet_server_rpc(completed, entry.request.clone(), result);
                entry.apdu_detached = true;
                entry.terminal_error = Some(error);
            }
        }
        match entry.continuation.poll(runtime) {
            None => true,
            Some(Ok(response)) if response.validate_for(&entry.request).is_ok() => {
                let response = dispatcher.complete_pending(runtime, &entry.request, response);
                if response.validate_for(&entry.request).is_err() {
                    if !entry.apdu_detached {
                        let result = Err(StationDataPlaneError::InvalidRequest);
                        for response_tx in entry.responses.drain(..) {
                            let _ = response_tx.send(result.clone());
                        }
                        cache_completed_bacnet_server_rpc(completed, entry.request.clone(), result);
                    }
                    return false;
                }
                if !entry.apdu_detached {
                    let result = Ok(response);
                    for response_tx in entry.responses.drain(..) {
                        let _ = response_tx.send(result.clone());
                    }
                    cache_completed_bacnet_server_rpc(completed, entry.request.clone(), result);
                }
                false
            }
            Some(Ok(_)) => {
                dispatcher.abandon_pending(runtime, &entry.request);
                if !entry.apdu_detached {
                    let result = Err(StationDataPlaneError::InvalidRequest);
                    for response_tx in entry.responses.drain(..) {
                        let _ = response_tx.send(result.clone());
                    }
                    cache_completed_bacnet_server_rpc(completed, entry.request.clone(), result);
                }
                false
            }
            Some(Err(error)) => {
                dispatcher.abandon_pending(runtime, &entry.request);
                if !entry.apdu_detached {
                    let result = Err(error);
                    for response_tx in entry.responses.drain(..) {
                        let _ = response_tx.send(result.clone());
                    }
                    cache_completed_bacnet_server_rpc(completed, entry.request.clone(), result);
                }
                false
            }
        }
    });
}

fn run_owner(
    mut runtime: StationRuntime,
    mut ingress: WorkerIngressHub,
    receiver: Receiver<Command>,
    clock: StationMonotonicClock,
    pending_bacnet_polls: PendingBacnetPollQueue,
    mut bacnet_server_dispatcher: Option<Box<dyn BacnetServerRpcDispatcher>>,
    admission_authority: Option<crate::driver_admission::SignedDriverAdmissionAuthority>,
    mut command_authority: Option<CommandAuthorityStore>,
) {
    let mut pending_bacnet_server_rpcs: Vec<PendingStationBacnetServerRpc> = Vec::new();
    let mut completed_bacnet_server_rpcs: VecDeque<CompletedStationBacnetServerRpc> =
        VecDeque::new();
    loop {
        let now_monotonic_ms = clock.now_ms();
        if let Some(dispatcher) = bacnet_server_dispatcher.as_mut() {
            dispatcher.tick_with_clock(&mut runtime, now_monotonic_ms);
        }
        // Subscription expiry and in-flight COV lease recovery are Station
        // owner work; they must not wait for an idle receive timeout.
        expire_due_bacnet_cov_subscriptions(&mut runtime, now_monotonic_ms);
        poll_pending_bacnet_server_rpcs(
            &mut pending_bacnet_server_rpcs,
            &mut runtime,
            &mut bacnet_server_dispatcher,
            clock.now_ms(),
            Instant::now(),
            &mut completed_bacnet_server_rpcs,
        );
        let wait = runtime
            .next_fbd_deadline()
            .map(|deadline| {
                TELEMETRY_PUMP_INTERVAL.min(deadline.saturating_duration_since(Instant::now()))
            })
            .unwrap_or(TELEMETRY_PUMP_INTERVAL);
        let command = match receiver.recv_timeout(wait) {
            Ok(command) => command,
            Err(RecvTimeoutError::Timeout) => {
                // Lease expiry is an owner event, not something that may wait
                // for an API stop request. Fence expired sessions before draining
                // telemetry so no queued frame can refresh a stale Good value.
                if expire_due_worker_bindings(
                    &mut runtime,
                    &mut ingress,
                    clock.now_ms(),
                    clock.now_ns(),
                ) {
                    continue;
                }
                drain_automatic_telemetry(&mut ingress, &mut runtime, clock.now_ms());
                run_due_fbd_scan(&mut runtime, clock.now_ns());
                pump_due_bacnet_polls(&mut runtime, &pending_bacnet_polls, clock.now_ms());
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match command {
            Command::StationCommandAuthority { operation } => {
                operation(&mut runtime, command_authority.as_mut());
            }
            Command::StationMutation { operation } => {
                operation(&mut runtime);
            }
            Command::StationCommandArbitrationSnapshot {
                point_id,
                operation,
                now_ns,
                response,
            } => {
                let result = match command_authority.as_ref() {
                    Some(store)
                        if runtime.station_command_sources_ready_for_operation(
                            &operation,
                            store.generation(),
                            store.fencing_epoch(),
                        ) =>
                    {
                        store
                            .arbitration_owner(&point_id, &operation, now_ns)
                            .map(|owner| crate::command_admission::ArbitrationSnapshot {
                                active_generation: store.generation(),
                                active_fencing_epoch: store.fencing_epoch(),
                                owner: owner.map(|owner| crate::command_admission::CommandOwner {
                                    command_id: owner.command_id,
                                    principal_id: owner.principal_id,
                                    priority: owner.command_priority,
                                }),
                            })
                            .map_err(|error| {
                                StationDataPlaneError::CommandOwnership(format!("{error:?}"))
                            })
                    }
                    Some(_) => Err(StationDataPlaneError::CommandOwnership(
                        "station_command_sources_not_ready_or_fenced".into(),
                    )),
                    None => Err(StationDataPlaneError::CommandOwnership(
                        "station_command_authority_not_configured".into(),
                    )),
                };
                let _ = response.send(result);
            }
            Command::CommandAuthority { operation } => {
                if let Some(store) = command_authority.as_mut() {
                    operation(store);
                }
            }
            Command::RegisterWorkerLane {
                approval,
                source_id,
                allowed_point_ids,
                response,
            } => {
                let result = ingress
                    .register_worker_with_point_allowlist(approval, source_id, allowed_point_ids)
                    .map_err(StationDataPlaneError::Ingress);
                let _ = response.send(result);
            }
            Command::UnregisterWorkerLane {
                worker_id,
                response,
            } => {
                let result = if runtime
                    .active_worker_ingress_binding(&worker_id, clock.now_ms())
                    .is_some()
                {
                    Err(StationDataPlaneError::ActiveWorker)
                } else {
                    ingress
                        .unregister_worker(&worker_id)
                        .map_err(StationDataPlaneError::Ingress)
                };
                let _ = response.send(result);
            }
            Command::PrepareBinding {
                descriptor,
                verified_session,
                response,
            } => {
                let session_id = descriptor.session_id.clone();
                let result = if runtime.state() != StationRuntimeState::Running
                    || descriptor.station_id != runtime.station_id()
                    || descriptor.generation != runtime.generation()
                {
                    Err(StationDataPlaneError::InvalidRequest)
                } else {
                    runtime
                        .control_bindings_mut()
                        .prepare(descriptor)
                        .and_then(|_| {
                            runtime
                                .control_bindings_mut()
                                .authenticate_session(&session_id, verified_session)
                        })
                        .map(|_| ())
                        .map_err(StationDataPlaneError::Binding)
                };
                let _ = response.send(result);
            }
            Command::WorkerReady {
                session_id,
                process_identity,
                response,
            } => {
                let result = runtime
                    .control_bindings_mut()
                    .process_started(&session_id, process_identity.clone())
                    .and_then(|_| {
                        runtime
                            .control_bindings_mut()
                            .worker_ready(&session_id, &process_identity)
                    })
                    .map_err(StationDataPlaneError::Binding);
                let _ = response.send(result);
            }
            Command::ActivateBinding {
                session_id,
                response,
            } => {
                let result = runtime
                    .control_bindings_mut()
                    .activate(&session_id, clock.now_ms())
                    .map_err(StationDataPlaneError::Binding)
                    .and_then(|_| {
                        let worker_id = runtime
                            .control_bindings_mut()
                            .snapshot(&session_id)
                            .map(|snapshot| snapshot.descriptor.worker_id.clone())
                            .ok_or_else(|| {
                                StationDataPlaneError::Binding(ControlSyncError::UnknownSession(
                                    session_id.clone(),
                                ))
                            })?;
                        runtime
                            .active_worker_ingress_binding(&worker_id, clock.now_ms())
                            .ok_or(StationDataPlaneError::NoActiveBinding)
                    });
                let _ = response.send(result);
            }
            Command::RevokeBinding {
                session_id,
                response,
            } => {
                // Revoke is deliberately idempotent for rollback after an
                // ambiguous PrepareBinding timeout. Since this command is
                // serialized by the Runtime owner, an absent session means
                // Prepare was not applied (or has already been fully removed).
                let snapshot = runtime.control_bindings_mut().snapshot(&session_id);
                // The exact-session rollback path is used by staged Supervisor
                // stop/restart as well as failed activation. Invalidate the
                // Worker-owned points here too; otherwise this path could
                // revoke the lease while leaving stale Good values in Station.
                let quality_result = match snapshot.as_ref() {
                    Some(snapshot) => match ingress
                        .worker_point_ownership(&snapshot.descriptor.worker_id)
                    {
                        Some((source_id, point_ids)) if !point_ids.is_empty() => {
                            let now_unix_ns = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|duration| duration.as_nanos().min(u64::MAX as u128) as u64)
                                .unwrap_or(0);
                            runtime
                                .mark_worker_points_comm_lost(
                                    &source_id,
                                    &point_ids,
                                    now_unix_ns,
                                    clock.now_ns(),
                                )
                                .map(|_| ())
                                .map_err(|_| StationDataPlaneError::PointPublicationFailed)
                        }
                        _ => Ok(()),
                    },
                    None => Ok(()),
                };
                let result = quality_result.and_then(|_| match snapshot {
                    None => Ok(()),
                    Some(snapshot)
                        if matches!(
                            snapshot.state,
                            crate::control_sync::BindingState::Revoking
                                | crate::control_sync::BindingState::Revoked
                        ) =>
                    {
                        Ok(())
                    }
                    Some(_) => runtime
                        .control_bindings_mut()
                        .revoke(&session_id)
                        .map_err(StationDataPlaneError::Binding),
                });
                let _ = response.send(result);
            }
            Command::RenewBindingLease {
                session_id,
                renewal_revision,
                response,
            } => {
                let result = runtime
                    .control_bindings_mut()
                    .renew_lease(&session_id, renewal_revision, clock.now_ms())
                    .map_err(StationDataPlaneError::Binding);
                let _ = response.send(result);
            }
            Command::ConfirmProcessReaped {
                session_id,
                process_identity,
                response,
            } => {
                // A repeated confirmation is safe only for the same measured
                // process identity. Never turn a mismatched PID/start token into
                // successful cleanup evidence.
                let result = match runtime.control_bindings_mut().snapshot(&session_id) {
                    None => Ok(()),
                    Some(snapshot)
                        if snapshot.state == crate::control_sync::BindingState::Revoked
                            && snapshot.process_identity.as_ref() == Some(&process_identity) =>
                    {
                        Ok(())
                    }
                    Some(_) => runtime
                        .control_bindings_mut()
                        .confirm_process_reaped(&session_id, &process_identity)
                        .map_err(StationDataPlaneError::Binding),
                };
                let _ = response.send(result);
            }
            Command::GetActiveBinding {
                worker_id,
                response,
            } => {
                let binding = runtime.active_worker_ingress_binding(&worker_id, clock.now_ms());
                let _ = response.send(binding);
            }
            Command::RevokeActiveBinding {
                worker_id,
                response,
            } => {
                let binding = runtime.active_worker_ingress_binding(&worker_id, clock.now_ms());
                // Invalidate points even if the lease has already expired and
                // the active-binding lookup therefore returns None.
                let quality_result = match ingress.worker_point_ownership(&worker_id) {
                    Some((source_id, point_ids)) if !point_ids.is_empty() => {
                        let now_unix_ns = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|duration| duration.as_nanos().min(u64::MAX as u128) as u64)
                            .unwrap_or(0);
                        runtime
                            .mark_worker_points_quality(
                                &source_id,
                                &point_ids,
                                PointQuality::CommLost,
                                now_unix_ns,
                                clock.now_ns(),
                            )
                            .map(|_| ())
                            .map_err(|_| StationDataPlaneError::PointPublicationFailed)
                    }
                    _ => Ok(()),
                };
                let result = quality_result.and_then(|_| match binding {
                    Some(binding) => runtime
                        .control_bindings_mut()
                        .revoke(binding.session_id())
                        .map(|_| true)
                        .map_err(|_| StationDataPlaneError::BindingRevokeFailed),
                    None => Ok(false),
                });
                let _ = response.send(result);
            }
            Command::EnqueueActiveBatch {
                worker_id,
                binding,
                items,
                received_monotonic_ns,
                response,
            } => {
                let result = match runtime.active_worker_ingress_binding(&worker_id, clock.now_ms())
                {
                    Some(active) if active == binding => ingress
                        .enqueue_trusted_batch(&binding, items, received_monotonic_ns)
                        .map_err(StationDataPlaneError::Ingress),
                    Some(_) => Err(StationDataPlaneError::ProcessIdentityMismatch),
                    None => Err(StationDataPlaneError::NoActiveBinding),
                };
                let _ = response.send(result);
            }
            Command::DrainTelemetry {
                max_items,
                response,
            } => {
                let mut outcomes = Vec::with_capacity(max_items);
                for _ in 0..max_items {
                    let outcome = ingress.publish_next(&mut runtime, clock.now_ms());
                    if outcome == WorkerPublishOutcome::Idle {
                        break;
                    }
                    outcomes.push(outcome);
                }
                let _ = response.send(outcomes);
            }
            Command::IngressStats { response } => {
                let _ = response.send(ingress.stats());
            }
            Command::PointSnapshot { point_id, response } => {
                let _ = response.send(runtime.point_snapshot(&point_id));
            }
            Command::BacnetPointCommandSnapshot {
                point_id,
                now_ns,
                max_age_ns,
                response,
            } => {
                let snapshot = runtime.bacnet_point_command_snapshot(&point_id, now_ns, max_age_ns);
                let _ = response.send(snapshot);
            }
            Command::QueueBacnetPollNow { list, response } => {
                let result = runtime.queue_bacnet_poll_now(list);
                let _ = response.send(result);
            }
            Command::MarkBacnetPollPointsQuality {
                worker_id,
                point_ids,
                quality,
                response,
            } => {
                let result = match ingress.worker_point_ownership(&worker_id) {
                    Some((source_id, allowed_point_ids))
                        if point_ids
                            .iter()
                            .all(|point_id| allowed_point_ids.contains(point_id)) =>
                    {
                        let now_unix_ns = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|duration| duration.as_nanos().min(u64::MAX as u128) as u64)
                            .unwrap_or(0);
                        runtime
                            .mark_worker_points_quality(
                                &source_id,
                                &point_ids,
                                quality,
                                now_unix_ns,
                                clock.now_ns(),
                            )
                            .map_err(|_| StationDataPlaneError::PointPublicationFailed)
                    }
                    _ => Err(StationDataPlaneError::InvalidRequest),
                };
                let _ = response.send(result);
            }
            Command::RecordBacnetPollDuration {
                frequency,
                duration_ms,
                response,
            } => {
                let result = runtime
                    .record_bacnet_poll_duration(frequency, duration_ms)
                    .map_err(|_| StationDataPlaneError::InvalidRequest);
                let _ = response.send(result);
            }
            Command::GetBacnetRpmCapability {
                network_number,
                device_instance,
                advertised_max_apdu,
                response,
            } => {
                let result = runtime
                    .bacnet_rpm_capability(network_number, device_instance, advertised_max_apdu)
                    .map_err(|_| StationDataPlaneError::InvalidRequest);
                let _ = response.send(result);
            }
            Command::UpdateBacnetRpmRemoteMaxApdu {
                network_number,
                device_instance,
                remote_max_apdu,
                response,
            } => {
                let result = runtime
                    .update_bacnet_rpm_remote_max_apdu(
                        network_number,
                        device_instance,
                        remote_max_apdu,
                    )
                    .map_err(|_| StationDataPlaneError::InvalidRequest);
                let _ = response.send(result);
            }
            Command::RecordBacnetRpmReject {
                network_number,
                device_instance,
                reject,
                response,
            } => {
                let result = runtime
                    .record_bacnet_rpm_reject(network_number, device_instance, reject)
                    .map_err(|_| StationDataPlaneError::InvalidRequest);
                let _ = response.send(result);
            }
            Command::PointSnapshots {
                point_ids,
                response,
            } => {
                let points = point_ids
                    .into_iter()
                    .map(|point_id| PointSnapshotEntry {
                        value: runtime.point_snapshot(&point_id),
                        last_write_value: runtime.bacnet_last_write_value(&point_id),
                        point_id,
                    })
                    .collect();
                let _ = response.send(StationPointSnapshotBatch {
                    station_id: runtime.station_id().to_owned(),
                    generation: runtime.generation(),
                    runtime_state: runtime.state(),
                    deployment_identity: runtime.deployment_identity().cloned(),
                    points,
                });
            }
            Command::PointPublicationsSince {
                after_event_id,
                limit,
                response,
            } => {
                let _ = response.send(runtime.point_publications_since(after_event_id, limit));
            }
            Command::RegisterPointPublicationConsumer {
                consumer_id,
                initial_cursor,
                response,
            } => {
                let result = runtime
                    .register_point_publication_consumer(&consumer_id, initial_cursor)
                    .map_err(|error| StationDataPlaneError::PublicationAck(format!("{error:?}")));
                let _ = response.send(result);
            }
            Command::AcknowledgePointPublications {
                consumer_id,
                event_id,
                response,
            } => {
                let result = runtime
                    .acknowledge_point_publications(&consumer_id, event_id)
                    .map_err(|error| StationDataPlaneError::PublicationAck(format!("{error:?}")));
                let _ = response.send(result);
            }
            Command::UnregisterPointPublicationConsumer {
                consumer_id,
                response,
            } => {
                let result = runtime
                    .unregister_point_publication_consumer(&consumer_id)
                    .map_err(|error| StationDataPlaneError::PublicationAck(format!("{error:?}")));
                let _ = response.send(result);
            }
            Command::ListPointPublicationConsumers { response } => {
                let _ = response.send(runtime.point_publication_consumers());
            }
            Command::Reserve {
                frame,
                binding,
                response,
            } => {
                let active =
                    runtime.active_worker_ingress_binding(&binding.worker_id, clock.now_ms());
                let binding_is_current = active.as_ref().is_some_and(|current| {
                    current.trusted_command_binding() == binding
                        && current.station_id() == binding.station_id
                        && current.driver_instance_id() == binding.driver_instance_id
                        && current.artifact_id() == binding.artifact_id
                        && current.lease_id() == binding.lease_id
                        && current.generation() == binding.generation
                        && current.epoch() == binding.fencing_epoch
                });
                let now_ns = clock.now_ns();
                let bacnet_interlocks_permissive = match &frame.operation {
                    ProtocolWrite::BacnetWriteProperty {
                        device_instance,
                        object_type,
                        object_instance,
                        property_id,
                        priority,
                        ..
                    } => runtime
                        .bacnet_point_command_snapshot(
                            &frame.point_id,
                            now_ns,
                            crate::station_runtime::BACNET_POINT_COMMAND_MAX_AGE_NS,
                        )
                        .is_some_and(|snapshot| {
                            snapshot.station_id == frame.station_id
                                && snapshot.driver_id == frame.driver_instance_id
                                && snapshot.generation == frame.generation
                                && snapshot.matches_bacnet_target(
                                    u64::from(*device_instance),
                                    u64::from(*object_type),
                                    u64::from(*object_instance),
                                    u64::from(*property_id),
                                    u64::from(*priority),
                                )
                                && snapshot.contract.writable
                                && snapshot.contract.quality_good
                                && snapshot.contract.fresh
                                && snapshot.contract.interlocks_permissive
                        }),
                };
                let result = if runtime.state() != StationRuntimeState::Running
                    || frame.station_id != runtime.station_id()
                    || frame.generation != runtime.generation()
                    || !binding_is_current
                {
                    Err(StationDataPlaneError::NoActiveBinding)
                } else if !bacnet_interlocks_permissive {
                    Err(StationDataPlaneError::InvalidRequest)
                } else if let Some(active) = active.as_ref() {
                    runtime
                        .reserve_command_from_active_worker(&frame, active, clock.now_ms(), now_ns)
                        .map_err(|error| StationDataPlaneError::CommandLedger(format!("{error:?}")))
                } else {
                    Err(StationDataPlaneError::NoActiveBinding)
                };
                let _ = response.send(result);
            }
            Command::BacnetPriority { request, response } => {
                let result = match request {
                    BacnetPriorityRequest::Begin {
                        point_id,
                        command_id,
                        requested_priority,
                        requested_value,
                    } => runtime
                        .begin_bacnet_priority_write(
                            &point_id,
                            &command_id,
                            requested_priority,
                            requested_value,
                        )
                        .map(Some),
                    BacnetPriorityRequest::Inspect { point_id } => {
                        Ok(runtime.pending_bacnet_priority_transition(&point_id))
                    }
                    BacnetPriorityRequest::BeginRelinquish {
                        point_id,
                        command_id,
                        priority,
                    } => runtime
                        .begin_bacnet_priority_relinquish(&point_id, &command_id, priority)
                        .map(Some),
                    BacnetPriorityRequest::ConfirmNewSlot { token } => {
                        runtime.confirm_bacnet_priority_new_slot(token).map(Some)
                    }
                    BacnetPriorityRequest::ConfirmPreviousRelinquished { token } => runtime
                        .confirm_bacnet_priority_previous_relinquished(token)
                        .map(Some),
                    BacnetPriorityRequest::MarkUncertain { token } => {
                        runtime.mark_bacnet_priority_uncertain(token).map(Some)
                    }
                    BacnetPriorityRequest::Reconcile {
                        point_id,
                        observations,
                    } => runtime.reconcile_bacnet_priority(&point_id, &observations),
                }
                .map_err(|error| StationDataPlaneError::Priority(format!("{error:?}")));
                let _ = response.send(result);
            }
            Command::BacnetServerRpc {
                request,
                binding,
                response,
            } => {
                if let Some(cached) = completed_bacnet_server_rpcs
                    .iter()
                    .find(|entry| entry.request.rpc_id == request.rpc_id)
                {
                    let result = if same_bacnet_server_rpc_operation(&cached.request, &request) {
                        cached.result.clone()
                    } else {
                        Err(StationDataPlaneError::InvalidRequest)
                    };
                    let _ = response.send(result);
                    continue;
                }
                if let Some(in_flight) = pending_bacnet_server_rpcs
                    .iter_mut()
                    .find(|entry| entry.request.rpc_id == request.rpc_id)
                {
                    if in_flight.apdu_detached {
                        let _ = response.send(Err(in_flight
                            .terminal_error
                            .clone()
                            .unwrap_or(StationDataPlaneError::Timeout)));
                    } else if same_bacnet_server_rpc_operation(&in_flight.request, &request)
                        && in_flight.binding == binding
                    {
                        in_flight.responses.push(response);
                    } else {
                        let _ = response.send(Err(StationDataPlaneError::InvalidRequest));
                    }
                    continue;
                }
                let active =
                    runtime.active_worker_ingress_binding(binding.worker_id(), clock.now_ms());
                let binding_is_current = active.as_ref().is_some_and(|current| {
                    current.worker_id() == binding.worker_id()
                        && current.generation() == binding.generation()
                        && current.epoch() == binding.epoch()
                        && current.process_identity() == binding.process_identity()
                        && current.endpoint_identity() == binding.endpoint_identity()
                });
                let result = if runtime.state() != StationRuntimeState::Running
                    || request.station_generation != runtime.generation()
                    || request.station_generation != binding.generation()
                    || request.worker_epoch != binding.epoch()
                    || !binding_is_current
                    || request.validate().is_err()
                {
                    Err(StationDataPlaneError::NoActiveBinding)
                } else {
                    let dispatch = match bacnet_server_dispatcher.as_mut() {
                        Some(dispatcher) => dispatcher.begin_dispatch_with_command_authority(
                            &mut runtime,
                            &request,
                            &binding,
                            command_authority.as_ref(),
                            clock.now_ns(),
                        ),
                        None => BacnetServerRpcDispatch::Complete(BacnetServerRpcResponse {
                            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
                            rpc_id: request.rpc_id.clone(),
                            invoke_id: request.invoke_id,
                            service: request.service,
                            station_generation: request.station_generation,
                            worker_epoch: request.worker_epoch,
                            outcome: BacnetServerRpcOutcome::Abort { reason: 0 },
                        }),
                    };
                    match dispatch {
                        BacnetServerRpcDispatch::Complete(decision) => {
                            if decision.validate_for(&request).is_ok() {
                                Ok(decision)
                            } else {
                                Err(StationDataPlaneError::InvalidRequest)
                            }
                        }
                        BacnetServerRpcDispatch::Pending(continuation) => {
                            if pending_bacnet_server_rpcs.len() >= MAX_PENDING_BACNET_SERVER_RPCS {
                                Err(StationDataPlaneError::QueueFull)
                            } else {
                                let deadline = Instant::now()
                                    .checked_add(Duration::from_millis(u64::from(
                                        request.deadline_budget_ms,
                                    )))
                                    .unwrap_or_else(Instant::now);
                                pending_bacnet_server_rpcs.push(PendingStationBacnetServerRpc {
                                    request,
                                    binding,
                                    deadline,
                                    responses: vec![response],
                                    apdu_detached: false,
                                    terminal_error: None,
                                    continuation,
                                });
                                continue;
                            }
                        }
                    }
                };
                cache_completed_bacnet_server_rpc(
                    &mut completed_bacnet_server_rpcs,
                    request,
                    result.clone(),
                );
                let _ = response.send(result);
            }
            Command::ClaimBacnetCovDelivery {
                binding,
                lease_ms,
                response,
            } => {
                let active =
                    runtime.active_worker_ingress_binding(binding.worker_id(), clock.now_ms());
                let binding_is_current = active.as_ref().is_some_and(|current| {
                    current.worker_id() == binding.worker_id()
                        && current.generation() == binding.generation()
                        && current.epoch() == binding.epoch()
                        && current.process_identity() == binding.process_identity()
                        && current.endpoint_identity() == binding.endpoint_identity()
                });
                let result = if runtime.state() != StationRuntimeState::Running
                    || binding.generation() != runtime.generation()
                    || !binding_is_current
                {
                    Err(StationDataPlaneError::NoActiveBinding)
                } else {
                    runtime
                        .claim_next_bacnet_cov_delivery_any(clock.now_ms(), lease_ms)
                        .map_err(|_| StationDataPlaneError::InvalidRequest)
                };
                let _ = response.send(result);
            }
            Command::CompleteBacnetCovDelivery {
                binding,
                delivery_id,
                response,
            } => {
                let active =
                    runtime.active_worker_ingress_binding(binding.worker_id(), clock.now_ms());
                let binding_is_current = active.as_ref().is_some_and(|current| {
                    current.worker_id() == binding.worker_id()
                        && current.generation() == binding.generation()
                        && current.epoch() == binding.epoch()
                        && current.process_identity() == binding.process_identity()
                        && current.endpoint_identity() == binding.endpoint_identity()
                });
                let result = if runtime.state() != StationRuntimeState::Running
                    || binding.generation() != runtime.generation()
                    || !binding_is_current
                {
                    Err(StationDataPlaneError::NoActiveBinding)
                } else {
                    runtime
                        .complete_bacnet_cov_delivery(delivery_id, clock.now_ms())
                        .map_err(|_| StationDataPlaneError::InvalidRequest)
                };
                let _ = response.send(result);
            }
            Command::FailBacnetCovDelivery {
                binding,
                delivery_id,
                response,
            } => {
                let active =
                    runtime.active_worker_ingress_binding(binding.worker_id(), clock.now_ms());
                let binding_is_current = active.as_ref().is_some_and(|current| {
                    current.worker_id() == binding.worker_id()
                        && current.generation() == binding.generation()
                        && current.epoch() == binding.epoch()
                        && current.process_identity() == binding.process_identity()
                        && current.endpoint_identity() == binding.endpoint_identity()
                });
                let result = if runtime.state() != StationRuntimeState::Running
                    || binding.generation() != runtime.generation()
                    || !binding_is_current
                {
                    Err(StationDataPlaneError::NoActiveBinding)
                } else {
                    runtime
                        .fail_bacnet_cov_delivery(delivery_id, clock.now_ms())
                        .map_err(|_| StationDataPlaneError::InvalidRequest)
                };
                let _ = response.send(result);
            }
            Command::RuntimeIdentity { response } => {
                let snapshot = StationRuntimeIdentitySnapshot {
                    schema_version: STATION_RUNTIME_IDENTITY_SCHEMA,
                    runtime_version: env!("CARGO_PKG_VERSION").to_owned(),
                    runtime_api_major: STATION_RUNTIME_API_MAJOR,
                    control_protocol_version: CONTROL_PROTOCOL_VERSION,
                    station_id: runtime.station_id().to_owned(),
                    generation: runtime.generation(),
                    runtime_state: runtime.state(),
                    deployment_identity: runtime.deployment_identity().cloned(),
                    capabilities: vec![
                        "station-control.v1".to_owned(),
                        "point-snapshot.v1".to_owned(),
                    ],
                    readiness: RuntimeReadinessEvidence::NotEvaluated,
                };
                let _ = response.send(snapshot);
            }
            Command::RegisterSession {
                key,
                expected_context,
                capability_digest,
                response,
            } => {
                let result =
                    runtime.register_control_session_key(key, &expected_context, capability_digest);
                let _ = response.send(result);
            }
            Command::UnregisterSessionKey {
                session_id,
                response,
            } => {
                let result = runtime.unregister_control_session_key(&session_id);
                let _ = response.send(result);
            }
            Command::Apply {
                session_id,
                frame,
                response,
            } => {
                let now_monotonic_ms = clock.now_ms();
                let result = runtime
                    .apply_supervisor_control_frame_with_reply_and_dispatchers(
                        &session_id,
                        &frame,
                        now_monotonic_ms,
                        DEFAULT_CONTROL_REPLY_TTL_NS,
                        |runtime, request, binding| match bacnet_server_dispatcher.as_mut() {
                            Some(dispatcher) => dispatcher.dispatch_with_command_authority(
                                runtime,
                                request,
                                binding,
                                command_authority.as_ref(),
                                clock.now_ns(),
                            ),
                            None => BacnetServerRpcResponse {
                                schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
                                rpc_id: request.rpc_id.clone(),
                                invoke_id: request.invoke_id,
                                service: request.service,
                                station_generation: request.station_generation,
                                worker_epoch: request.worker_epoch,
                                outcome: BacnetServerRpcOutcome::Abort { reason: 0 },
                            },
                        },
                        |runtime, rpc_request, context, now_monotonic_ns| {
                            use crate::station_control_rpc::{
                                StationControlRpcOperation, StationControlRpcStatus,
                            };
                            match rpc_request.operation {
                                StationControlRpcOperation::UnregisterWorkerLane => {
                                    if !rpc_request.body.is_empty() {
                                        return Some((
                                            StationControlRpcStatus::Rejected,
                                            Some(
                                                "unregister_worker_lane_body_not_empty".to_owned(),
                                            ),
                                            Vec::new(),
                                        ));
                                    }
                                    if runtime
                                        .active_worker_ingress_binding(
                                            &context.worker_id,
                                            now_monotonic_ns / 1_000_000,
                                        )
                                        .is_some()
                                    {
                                        return Some((
                                            StationControlRpcStatus::Rejected,
                                            Some("worker_lane_active_binding".to_owned()),
                                            Vec::new(),
                                        ));
                                    }
                                    match ingress.unregister_worker(&context.worker_id) {
                                        Ok(()) => Some((
                                            StationControlRpcStatus::Ok,
                                            None,
                                            Vec::new(),
                                        )),
                                        Err(_) => Some((
                                            StationControlRpcStatus::Rejected,
                                            Some(
                                                "worker_lane_not_registered_or_busy".to_owned(),
                                            ),
                                            Vec::new(),
                                        )),
                                    }
                                }
                                StationControlRpcOperation::RegisterWorkerLane => {
                                    let dto: crate::station_control_rpc::StationControlRegisterWorkerLane =
                                        match serde_json::from_slice(&rpc_request.body) {
                                            Ok(dto) => dto,
                                            Err(_) => {
                                                return Some((
                                                    StationControlRpcStatus::Rejected,
                                                    Some(
                                                        "register_worker_lane_dto_invalid"
                                                            .to_owned(),
                                                    ),
                                                    Vec::new(),
                                                ));
                                            }
                                        };
                                    if dto.profile_id.trim().is_empty()
                                        || dto.profile_id.len() > 128
                                        || dto.executable_sha256.len() != 64
                                        || !dto
                                            .executable_sha256
                                            .bytes()
                                            .all(|b| b.is_ascii_hexdigit())
                                    {
                                        return Some((
                                            StationControlRpcStatus::Rejected,
                                            Some("register_worker_lane_fields_invalid".to_owned()),
                                            Vec::new(),
                                        ));
                                    }
                                    let protocol = match dto.protocol.as_str() {
                                        "bacnet-ip" => {
                                            crate::driver_admission::DriverProtocol::BacnetIp
                                        }
                                        _ => {
                                            return Some((
                                                StationControlRpcStatus::Rejected,
                                                Some(
                                                    "register_worker_lane_protocol_not_enabled"
                                                        .to_owned(),
                                                ),
                                                Vec::new(),
                                            ));
                                        }
                                    };
                                    let authority = match admission_authority.as_ref() {
                                        Some(authority) => authority,
                                        None => {
                                            return Some((
                                                StationControlRpcStatus::Rejected,
                                                Some(
                                                    "signed_station_admission_authority_not_injected"
                                                        .to_owned(),
                                                ),
                                                Vec::new(),
                                            ));
                                        }
                                    };
                                    let approval = match authority.approve_station_request(
                                        &context.worker_id,
                                        &dto.profile_id,
                                        &protocol,
                                        &dto.executable_sha256,
                                    ) {
                                        Ok(approval) => approval,
                                        Err(_) => {
                                            return Some((
                                                StationControlRpcStatus::Rejected,
                                                Some(
                                                    "signed_station_admission_rejected".to_owned(),
                                                ),
                                                Vec::new(),
                                            ));
                                        }
                                    };
                                    let (source_id, allowed_point_ids) = match runtime
                                        .deployment_identity()
                                        .and_then(|identity| {
                                            identity.worker_point_allowlist(
                                                &context.driver_instance_id,
                                            )
                                        }) {
                                        Some((source_id, point_ids)) if !point_ids.is_empty() => {
                                            (source_id.to_owned(), point_ids.to_vec())
                                        }
                                        _ => {
                                            return Some((
                                                StationControlRpcStatus::Rejected,
                                                Some(
                                                    "station_manifest_point_allowlist_unavailable"
                                                        .to_owned(),
                                                ),
                                                Vec::new(),
                                            ));
                                        }
                                    };
                                    match ingress.register_worker_with_point_allowlist(
                                        approval,
                                        source_id,
                                        allowed_point_ids,
                                    ) {
                                        Ok(()) => Some((
                                            StationControlRpcStatus::Ok,
                                            None,
                                            Vec::new(),
                                        )),
                                        Err(_) => Some((
                                            StationControlRpcStatus::Rejected,
                                            Some("worker_lane_registration_rejected".to_owned()),
                                            Vec::new(),
                                        )),
                                    }
                                }
                                _ => None,
                            }
                        },
                    );
                let _ = response.send(result);
            }
            #[cfg(test)]
            Command::HoldOwnerForTest { entered, release } => {
                let _ = entered.send(());
                let _ = release.recv();
            }
            Command::Shutdown => break,
        }
        drain_automatic_telemetry(&mut ingress, &mut runtime, clock.now_ms());
        run_due_fbd_scan(&mut runtime, clock.now_ns());
        pump_due_bacnet_polls(&mut runtime, &pending_bacnet_polls, clock.now_ms());
    }
}

fn pump_due_bacnet_polls(
    runtime: &mut StationRuntime,
    pending: &PendingBacnetPollQueue,
    now_monotonic_ms: u64,
) {
    let Ok(queue) = pending.lock() else {
        eprintln!("AVIC BACnet PollList outbox lock poisoned; refusing to dispatch further polls");
        runtime.fault_owner();
        return;
    };
    // Leave headroom for the largest single pump (five DIBS plus three buckets).
    if queue.len() > 248 {
        return;
    }
    drop(queue);
    match runtime.take_due_bacnet_poll_lists(now_monotonic_ms) {
        Ok(due) => {
            if let Ok(mut queue) = pending.lock() {
                queue.extend(due);
            } else {
                eprintln!("AVIC BACnet PollList outbox lock poisoned; faulting Station");
                runtime.fault_owner();
            }
        }
        Err(crate::station_runtime::StationFbdError::InvalidRuntimeState(_)) => {}
        Err(error) => {
            eprintln!("AVIC BACnet PollList scheduler failed; faulting Station: {error:?}");
            runtime.fault_owner();
        }
    }
}

fn expire_due_worker_bindings(
    runtime: &mut StationRuntime,
    ingress: &mut WorkerIngressHub,
    now_monotonic_ms: u64,
    received_monotonic_ns: u64,
) -> bool {
    let expired = runtime
        .control_bindings_mut()
        .take_expired_active_bindings(now_monotonic_ms);
    for snapshot in expired {
        // Disable the expired session before touching point state. This keeps
        // all later ingress checks fenced even if durable quality publication
        // fails and forces the Station owner into Faulted.
        if runtime
            .control_bindings_mut()
            .revoke(&snapshot.descriptor.session_id)
            .is_err()
        {
            runtime.fault_owner();
            return true;
        }
        if let Some((source_id, point_ids)) =
            ingress.worker_point_ownership(&snapshot.descriptor.worker_id)
        {
            if !point_ids.is_empty() {
                let now_unix_ns = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|duration| duration.as_nanos().min(u64::MAX as u128) as u64)
                    .unwrap_or(0);
                if runtime
                    .mark_worker_points_comm_lost(
                        &source_id,
                        &point_ids,
                        now_unix_ns,
                        received_monotonic_ns,
                    )
                    .is_err()
                {
                    runtime.fault_owner();
                    return true;
                }
            }
        }
    }
    false
}

fn expire_due_bacnet_cov_subscriptions(runtime: &mut StationRuntime, now_monotonic_ms: u64) {
    match runtime.expire_bacnet_cov_subscriptions(now_monotonic_ms) {
        Ok(_) | Err(StationCovError::InvalidRuntimeState(_)) => {}
        Err(error) => {
            eprintln!("AVIC Station Runtime COV expiry failed; faulting Station: {error:?}");
            runtime.fault_owner();
            return;
        }
    }

    match runtime.recover_expired_bacnet_cov_deliveries(now_monotonic_ms) {
        Ok(_) | Err(StationCovError::InvalidRuntimeState(_)) => {}
        Err(error) => {
            eprintln!(
                "AVIC Station Runtime COV lease recovery failed; faulting Station: {error:?}"
            );
            runtime.fault_owner();
        }
    }
}

fn run_due_fbd_scan(runtime: &mut StationRuntime, now_monotonic_ns: u64) {
    let now = Instant::now();
    if runtime
        .next_fbd_deadline()
        .is_none_or(|deadline| deadline > now)
    {
        return;
    }

    let now_unix_ns = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => match u64::try_from(duration.as_nanos()) {
            Ok(value) => value,
            Err(_) => {
                eprintln!("AVIC Station Runtime FBD clock overflow; faulting Station");
                runtime.fault_owner();
                return;
            }
        },
        Err(error) => {
            eprintln!(
                "AVIC Station Runtime wall clock is before UNIX epoch: {error}; faulting Station"
            );
            runtime.fault_owner();
            return;
        }
    };

    match runtime.tick_fbd_scheduled(now, now_monotonic_ns, now_unix_ns) {
        Ok(Some((skipped, result))) => {
            if skipped > 0 {
                eprintln!(
                    "AVIC Station Runtime FBD scan deadline overrun: skipped_periods={skipped} tick_sequence={}",
                    result.tick_sequence
                );
            }
        }
        Ok(None) => {}
        Err(error) => {
            eprintln!("AVIC Station Runtime FBD scan failed; faulting Station: {error:?}");
            runtime.fault_owner();
        }
    }
}

fn drain_automatic_telemetry(
    ingress: &mut WorkerIngressHub,
    runtime: &mut StationRuntime,
    now_monotonic_ms: u64,
) {
    for _ in 0..AUTOMATIC_TELEMETRY_DRAIN_BATCH {
        if ingress.publish_next(runtime, now_monotonic_ms) == WorkerPublishOutcome::Idle {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bacnet_server_rpc_pending_can_be_polled_without_blocking_or_retrying() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let pending = StationBacnetServerRpcPending { receiver };

        assert_eq!(pending.try_wait(), Ok(None));
        sender.send(Err(StationDataPlaneError::Timeout)).unwrap();
        assert_eq!(
            pending.try_wait(),
            Ok(Some(Err(StationDataPlaneError::Timeout)))
        );
    }

    #[test]
    fn bacnet_server_rpc_pending_reports_owner_disconnect() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let pending = StationBacnetServerRpcPending { receiver };
        drop(sender);

        assert_eq!(pending.try_wait(), Err(StationDataPlaneError::Stopped));
    }

    use super::*;

    fn idempotency_test_request(rpc_id: &str) -> BacnetServerRpcRequest {
        BacnetServerRpcRequest {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: rpc_id.to_owned(),
            invoke_id: 7,
            transport: crate::bacnet_server_rpc::BacnetServerRpcTransport::BacnetIp,
            source: "192.0.2.44".to_owned(),
            source_port: 47808,
            station_generation: 9,
            worker_epoch: 3,
            deadline_budget_ms: 2_000,
            service: crate::bacnet_server_rpc::BacnetServerRpcService::WriteProperty,
            decoded_request: serde_json::json!({
                "object": {"object_type": 2, "instance": 17},
                "property_id": 85,
                "value": {"kind": "real", "value": 21.5},
                "priority": 8
            }),
        }
    }

    #[test]
    fn bacnet_server_rpc_idempotency_matches_semantics_not_remaining_deadline() {
        let first = idempotency_test_request("rpc-idempotency-1");
        let mut retry = idempotency_test_request("rpc-idempotency-1");
        retry.deadline_budget_ms = 250;
        assert!(same_bacnet_server_rpc_operation(&first, &retry));

        retry.decoded_request["value"]["value"] = serde_json::json!(22.0);
        assert!(!same_bacnet_server_rpc_operation(&first, &retry));
    }

    #[test]
    fn completed_bacnet_server_rpc_cache_is_bounded_and_replays_result() {
        let mut completed = VecDeque::new();
        let request = idempotency_test_request("rpc-cache-0");
        let response = BacnetServerRpcResponse {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: request.rpc_id.clone(),
            invoke_id: request.invoke_id,
            service: request.service,
            station_generation: request.station_generation,
            worker_epoch: request.worker_epoch,
            outcome: BacnetServerRpcOutcome::Abort { reason: 0 },
        };
        cache_completed_bacnet_server_rpc(&mut completed, request.clone(), Ok(response.clone()));
        let cached = completed
            .iter()
            .find(|entry| same_bacnet_server_rpc_operation(&entry.request, &request))
            .expect("completed RPC result must be cached");
        assert_eq!(cached.result, Ok(response));

        for index in 1..=(MAX_COMPLETED_BACNET_SERVER_RPCS + 1) {
            let request = idempotency_test_request(&format!("rpc-cache-{index}"));
            cache_completed_bacnet_server_rpc(
                &mut completed,
                request,
                Err(StationDataPlaneError::Timeout),
            );
        }
        assert_eq!(completed.len(), MAX_COMPLETED_BACNET_SERVER_RPCS);
        assert!(completed
            .iter()
            .all(|entry| entry.request.rpc_id != "rpc-cache-0"));
    }

    use crate::control_protocol::{
        read_control_stream_frame, write_control_stream_frame, ControlEnvelope, ControlMessageType,
    };
    use crate::session_auth::{derive_session_key, SessionContext};
    use crate::station_runtime::StationRuntime;

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-service-test".into(),
            worker_id: "worker-service-test".into(),
            driver_instance_id: "modbus-test-segment".into(),
            artifact_id: "artifact-service-test".into(),
            generation: 5,
            epoch: 2,
            session_id: "session-service-test".into(),
            lease_id: "lease-service-test".into(),
            control_revision: 1,
            protocol_version: 1,
        }
    }

    fn key(context: &SessionContext) -> crate::session_auth::SessionKeyMaterial {
        derive_session_key(
            "service-test-key-v1",
            &[0x6a; 32],
            context,
            &[0x11; 32],
            &[0x22; 32],
        )
        .unwrap()
    }

    #[test]
    fn device_handler_rpc_runs_on_the_station_owner_before_bacnet_ack() {
        use crate::bacnet_server_dispatch::BacnetServerRuntimeDispatcher;
        use crate::bacnet_server_rpc::{
            BacnetServerRpcOutcome, BacnetServerRpcRequest, BacnetServerRpcService,
            BacnetServerRpcTransport, BACNET_SERVER_RPC_SCHEMA_VERSION,
        };
        use crate::control_sync::{BindingDescriptor, ProcessIdentity};
        use crate::session_auth::{create_runtime_proof, verify_runtime_proof};
        use avic_engineering_core::bacnet_server_contract::{
            BacnetExportTable, BacnetSegmentationSupport, BacnetServerAuxObjectTable,
            BacnetServerDevice, BacnetServerExportFolderTable, BacnetServerFileDescriptorTable,
        };
        use avic_engineering_core::bacnet_server_device::BacnetDeviceCommunicationState;
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventEnrollmentTable, BacnetNotificationClassTable,
        };
        use avic_engineering_core::bacnet_server_resources::{
            BacnetHistoryExportTable, BacnetScheduleExportTable,
        };
        use avic_engineering_core::bacnet_server_write::BacnetWritePrincipal;
        use std::sync::{Arc, Mutex};

        let context = context();
        let capability_digest = [0x55; 32];
        let descriptor = BindingDescriptor {
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            capability_digest,
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            lease_id: context.lease_id.clone(),
            control_revision: context.control_revision,
            protocol_version: context.protocol_version,
            lease_duration_ms: 10_000,
        };
        let proof = create_runtime_proof(
            "service-test-key-v1",
            &[0x6a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
        )
        .unwrap();
        let verified = verify_runtime_proof(
            "service-test-key-v1",
            &[0x6a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
            &proof,
        )
        .unwrap();

        let device = BacnetServerDevice {
            device_instance: 4194303,
            object_name: "AVIC-Station".into(),
            vendor_identifier: 999,
            vendor_name: "AVIC".into(),
            model_name: "AVIC Core".into(),
            firmware_revision: "1".into(),
            application_software_version: "1".into(),
            protocol_revision: 24,
            max_apdu_length_accepted: 1476,
            segmentation_supported: BacnetSegmentationSupport::Both,
            export_table: BacnetExportTable::default(),
            auxiliary_objects: BacnetServerAuxObjectTable::default(),
            export_folders: BacnetServerExportFolderTable::default(),
            file_descriptors: BacnetServerFileDescriptorTable::default(),
            notification_classes: BacnetNotificationClassTable::default(),
            event_enrollments: BacnetEventEnrollmentTable::default(),
            calendars: Default::default(),
            schedule_exports: BacnetScheduleExportTable::default(),
            history_exports: BacnetHistoryExportTable::default(),
        };
        use crate::bacnet_device_handler_store::BacnetDeviceHandlerJournalStore;
        let journal_directory =
            std::env::temp_dir().join(format!("avic-device-handler-owner-{}", std::process::id(),));
        let _ = std::fs::remove_dir_all(&journal_directory);
        std::fs::create_dir(&journal_directory).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&journal_directory, std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        let journal_path = journal_directory.join("device-handler.journal");
        let device_handler_store = Arc::new(Mutex::new(
            BacnetDeviceHandlerJournalStore::open(
                &journal_path,
                &context.station_id,
                context.generation,
            )
            .unwrap(),
        ));
        let principal_station_id = context.station_id.clone();
        let principal_generation = context.generation;
        let principal_epoch = context.epoch;
        let dispatcher = BacnetServerRuntimeDispatcher::new(
            device,
            move |_, _| {
                Ok(BacnetWritePrincipal {
                    principal_id: "operator-1".into(),
                    station_id: principal_station_id.clone(),
                    expected_station_generation: principal_generation,
                    lease_epoch: principal_epoch,
                })
            },
            |_, _| Ok(()),
            |_| Ok(()),
            |_, _| Ok(()),
        )
        .with_device_handler_journal(
            Arc::clone(&device_handler_store),
            |_, _| Ok(()),
            |_, password| {
                if password == Some("secret") {
                    Ok(())
                } else {
                    Err("invalid DeviceCommunicationControl password".to_owned())
                }
            },
            || Ok(1_000),
        )
        .unwrap()
        // Every APDU requires the binding-aware peer authorization stage,
        // including DeviceCommunicationControl on the Station owner.
        .with_binding_peer_authorizer(|_, _, _, _| Ok(()));

        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime.start().unwrap();
        let service = StationRuntimeControlService::start_with_bacnet_server_dispatcher(
            runtime,
            StationMonotonicClock::new(),
            Box::new(dispatcher),
        )
        .unwrap();
        let adapter =
            HostStationRuntimeControlAdapter::new(service.client(), Duration::from_secs(2))
                .unwrap();

        crate::host_control::StationRuntimeControlClient::prepare_binding(
            &adapter, descriptor, verified,
        )
        .unwrap();
        crate::host_control::StationRuntimeControlClient::worker_ready(
            &adapter,
            &context.session_id,
            ProcessIdentity {
                pid: 1234,
                start_token: 88,
                executable_sha256: "b".repeat(64),
            },
        )
        .unwrap();
        let binding = crate::host_control::StationRuntimeControlClient::activate_binding(
            &adapter,
            &context.session_id,
        )
        .unwrap();
        crate::host_control::StationRuntimeControlClient::renew_worker_binding_lease(
            &adapter,
            &context.session_id,
            2,
        )
        .expect("Supervisor lease renewal is serialized by the Station owner");

        let request = BacnetServerRpcRequest {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: "00000000-0000-4000-8000-000000000001".into(),
            invoke_id: 17,
            transport: BacnetServerRpcTransport::BacnetIp,
            source: "192.0.2.10".into(),
            source_port: 47808,
            station_generation: context.generation,
            worker_epoch: context.epoch,
            deadline_budget_ms: 2_000,
            service: BacnetServerRpcService::DeviceCommunicationControl,
            decoded_request: serde_json::json!({
                "mode": "disable_initiation",
                "duration_minutes": 5,
                "password": "secret"
            }),
        };
        let pending = service
            .client()
            .submit_bacnet_server_rpc(request, binding)
            .unwrap();
        let response = pending.wait(Duration::from_secs(2)).unwrap();

        assert!(matches!(
            response.outcome,
            BacnetServerRpcOutcome::Ack { .. }
        ));
        let persisted = device_handler_store.lock().unwrap();
        assert_eq!(
            persisted.state().communication,
            BacnetDeviceCommunicationState::DisableInitiation {
                until_unix_ms: Some(301_000),
            }
        );
        assert!(persisted.pending_intents().is_empty());
        drop(persisted);

        crate::host_control::StationRuntimeControlClient::revoke_binding(
            &adapter,
            &context.session_id,
        )
        .unwrap();
        service.shutdown().unwrap();
        drop(device_handler_store);
        let _ = std::fs::remove_dir_all(journal_directory);
    }

    #[test]
    fn host_adapter_drives_bounded_runtime_binding_lifecycle() {
        use crate::control_sync::{BindingDescriptor, ProcessIdentity};
        use crate::session_auth::{create_runtime_proof, verify_runtime_proof};

        let context = context();
        let capability_digest = [0x55; 32];
        let descriptor = BindingDescriptor {
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            capability_digest,
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            lease_id: context.lease_id.clone(),
            control_revision: context.control_revision,
            protocol_version: context.protocol_version,
            lease_duration_ms: 1_500,
        };
        let proof = create_runtime_proof(
            "service-test-key-v1",
            &[0x6a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
        )
        .unwrap();
        let verified = verify_runtime_proof(
            "service-test-key-v1",
            &[0x6a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
            &proof,
        )
        .unwrap();

        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let adapter =
            HostStationRuntimeControlAdapter::new(service.client(), Duration::from_secs(2))
                .unwrap();

        crate::host_control::StationRuntimeControlClient::prepare_binding(
            &adapter, descriptor, verified,
        )
        .unwrap();
        let identity = ProcessIdentity {
            pid: 1234,
            start_token: 88,
            executable_sha256: "b".repeat(64),
        };
        crate::host_control::StationRuntimeControlClient::worker_ready(
            &adapter,
            &context.session_id,
            identity.clone(),
        )
        .unwrap();
        let binding = crate::host_control::StationRuntimeControlClient::activate_binding(
            &adapter,
            &context.session_id,
        )
        .unwrap();
        assert_eq!(binding.worker_id(), context.worker_id);

        crate::host_control::StationRuntimeControlClient::revoke_binding(
            &adapter,
            &context.session_id,
        )
        .unwrap();
        assert!(service
            .client()
            .active_ingress_binding(context.worker_id.clone(), Duration::from_secs(2))
            .unwrap()
            .is_none());
        // Retrying rollback commands is safe after the owner has already
        // transitioned the binding to Revoking/Revoked.
        crate::host_control::StationRuntimeControlClient::revoke_binding(
            &adapter,
            &context.session_id,
        )
        .unwrap();
        assert!(
            crate::host_control::StationRuntimeControlClient::monotonic_now_ms(&adapter).is_ok()
        );
        let wrong_identity = ProcessIdentity {
            pid: identity.pid,
            start_token: identity.start_token + 1,
            executable_sha256: identity.executable_sha256.clone(),
        };
        assert!(
            crate::host_control::StationRuntimeControlClient::confirm_process_reaped(
                &adapter,
                &context.session_id,
                wrong_identity
            )
            .is_err()
        );
        crate::host_control::StationRuntimeControlClient::confirm_process_reaped(
            &adapter,
            &context.session_id,
            identity.clone(),
        )
        .unwrap();
        crate::host_control::StationRuntimeControlClient::confirm_process_reaped(
            &adapter,
            &context.session_id,
            identity,
        )
        .unwrap();
        crate::host_control::StationRuntimeControlClient::revoke_binding(
            &adapter,
            "session-never-prepared",
        )
        .unwrap();
        crate::host_control::StationRuntimeControlClient::confirm_process_reaped(
            &adapter,
            "session-never-prepared",
            ProcessIdentity {
                pid: 9876,
                start_token: 1,
                executable_sha256: "c".repeat(64),
            },
        )
        .unwrap();
        service.shutdown().unwrap();
    }

    #[test]
    fn prepare_timeout_after_enqueue_is_revoked_on_real_runtime_owner() {
        use crate::control_sync::{BindingDescriptor, ProcessIdentity};
        use crate::session_auth::{create_runtime_proof, verify_runtime_proof};

        let context = context();
        let capability_digest = [0x55; 32];
        let descriptor = BindingDescriptor {
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            capability_digest,
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            lease_id: context.lease_id.clone(),
            control_revision: context.control_revision,
            protocol_version: context.protocol_version,
            lease_duration_ms: 30_000,
        };
        let proof = create_runtime_proof(
            "service-test-key-v1",
            &[0x6a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
        )
        .unwrap();
        let verified = verify_runtime_proof(
            "service-test-key-v1",
            &[0x6a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
            &proof,
        )
        .unwrap();
        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let client = service.client();

        // Hold the real owner thread so PrepareBinding is definitely queued
        // before its bounded reply timeout expires.
        let (entered, release) = client.hold_owner_for_test();
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        let identity = ProcessIdentity {
            pid: 4321,
            start_token: 77,
            executable_sha256: "d".repeat(64),
        };
        assert_eq!(
            client.prepare_binding(descriptor, verified, Duration::from_millis(2)),
            Err(StationDataPlaneError::Timeout),
        );
        // Queue READY and Revoke behind the timed-out Prepare. The owner will
        // process all three in order after the barrier is released.
        assert_eq!(
            client.worker_ready(
                context.session_id.clone(),
                identity.clone(),
                Duration::from_millis(2)
            ),
            Err(StationDataPlaneError::Timeout),
        );
        assert_eq!(
            client.revoke_binding(context.session_id.clone(), Duration::from_millis(2)),
            Err(StationDataPlaneError::Timeout),
        );
        release.send(()).unwrap();

        // Retry through the same owner. Revoke/confirm are idempotent and
        // the exact process identity is required before reservation release.
        client
            .revoke_binding(context.session_id.clone(), Duration::from_secs(2))
            .unwrap();
        client
            .confirm_process_reaped(context.session_id.clone(), identity, Duration::from_secs(2))
            .unwrap();
        assert!(client
            .active_ingress_binding(context.worker_id.clone(), Duration::from_secs(2),)
            .unwrap()
            .is_none());

        // The exact Driver reservation must have been released: a newer
        // authenticated session for the same Worker/driver can now prepare.
        let mut next_context = context.clone();
        next_context.epoch += 1;
        next_context.control_revision += 1;
        next_context.session_id = "session-service-test-next".into();
        let next_descriptor = BindingDescriptor {
            station_id: next_context.station_id.clone(),
            worker_id: next_context.worker_id.clone(),
            driver_instance_id: next_context.driver_instance_id.clone(),
            artifact_id: next_context.artifact_id.clone(),
            capability_digest,
            generation: next_context.generation,
            epoch: next_context.epoch,
            session_id: next_context.session_id.clone(),
            lease_id: next_context.lease_id.clone(),
            control_revision: next_context.control_revision,
            protocol_version: next_context.protocol_version,
            lease_duration_ms: 30_000,
        };
        let next_proof = create_runtime_proof(
            "service-test-key-v1",
            &[0x6a; 32],
            &next_context,
            &[0x11; 32],
            &[0x22; 32],
        )
        .unwrap();
        let next_verified = verify_runtime_proof(
            "service-test-key-v1",
            &[0x6a; 32],
            &next_context,
            &[0x11; 32],
            &[0x22; 32],
            &next_proof,
        )
        .unwrap();
        client
            .prepare_binding(next_descriptor, next_verified, Duration::from_secs(2))
            .unwrap();
        let next_identity = ProcessIdentity {
            pid: 4322,
            start_token: 78,
            executable_sha256: "e".repeat(64),
        };
        client
            .worker_ready(
                next_context.session_id.clone(),
                next_identity.clone(),
                Duration::from_secs(2),
            )
            .unwrap();
        client
            .revoke_binding(next_context.session_id.clone(), Duration::from_secs(2))
            .unwrap();
        client
            .confirm_process_reaped(
                next_context.session_id,
                next_identity,
                Duration::from_secs(2),
            )
            .unwrap();
        service.shutdown().unwrap();
    }

    #[test]
    fn one_shot_transport_session_key_can_be_released_and_registered_again() {
        let context = context();
        let capability_digest = [0x55; 32];
        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let client = service.client();

        client
            .register_session_key(
                key(&context),
                context.clone(),
                capability_digest,
                Duration::from_secs(2),
            )
            .unwrap();
        client
            .unregister_session_key(context.session_id.clone(), Duration::from_secs(2))
            .unwrap();

        // A fresh mutually authenticated transport connection may reuse the
        // Worker session identity only after the prior transport key is gone.
        client
            .register_session_key(
                key(&context),
                context.clone(),
                capability_digest,
                Duration::from_secs(2),
            )
            .unwrap();
        client
            .unregister_session_key(context.session_id.clone(), Duration::from_secs(2))
            .unwrap();
        assert!(client
            .unregister_session_key(context.session_id, Duration::from_secs(2))
            .is_err());

        service.shutdown().unwrap();
    }

    #[test]
    fn dedicated_runtime_owner_applies_control_and_returns_signed_reply() {
        let context = context();
        let signing_key = key(&context);
        let verification_key = key(&context);
        let capability_digest = [0x55; 32];
        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime.start().unwrap();

        let clock = StationMonotonicClock::new();
        let service = StationRuntimeControlService::start(runtime, clock.clone()).unwrap();
        let client = service.client();
        client
            .register_session_key(
                signing_key,
                context.clone(),
                capability_digest,
                Duration::from_secs(2),
            )
            .unwrap();
        let request = ControlEnvelope {
            message_type: ControlMessageType::PrepareBinding,
            message_id: [1; 16],
            correlation_id: [2; 16],
            control_revision: context.control_revision,
            sequence: 1,
            deadline_monotonic_ns: u64::MAX,
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            key_id: verification_key.key_id().to_owned(),
            capability_digest,
            payload: 1_500u64.to_be_bytes().to_vec(),
        }
        .encode_authenticated(&verification_key)
        .unwrap();

        let mut stream = Vec::new();
        write_control_stream_frame(&mut stream, &request).unwrap();
        let framed_request = read_control_stream_frame(&mut std::io::Cursor::new(stream))
            .unwrap()
            .unwrap();

        let (outcome, reply) = client
            .submit(
                context.session_id.clone(),
                framed_request,
                Duration::from_secs(2),
            )
            .unwrap();
        assert_eq!(outcome, RuntimeControlOutcome::BindingPrepared);
        let decoded = ControlEnvelope::decode_authenticated(&reply, &verification_key, 0).unwrap();
        assert_eq!(decoded.message_type, ControlMessageType::BindingPrepared);
        assert_eq!(decoded.correlation_id, [1; 16]);

        service.shutdown().unwrap();
    }

    #[test]
    fn transport_stream_routes_session_and_returns_authenticated_reply() {
        let context = context();
        let signing_key = key(&context);
        let verification_key = key(&context);
        let capability_digest = [0x55; 32];
        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime
            .register_control_session_key(signing_key, &context, capability_digest)
            .unwrap();
        runtime.start().unwrap();
        let clock = StationMonotonicClock::new();
        let service = StationRuntimeControlService::start(runtime, clock).unwrap();
        let verification_clock = StationMonotonicClock::new();
        let client = service.client();

        let request = ControlEnvelope {
            message_type: ControlMessageType::PrepareBinding,
            message_id: [9; 16],
            correlation_id: [8; 16],
            control_revision: context.control_revision,
            sequence: 1,
            deadline_monotonic_ns: u64::MAX,
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            key_id: verification_key.key_id().to_owned(),
            capability_digest,
            payload: 1_500u64.to_be_bytes().to_vec(),
        }
        .encode_authenticated(&verification_key)
        .unwrap();

        let mut bytes = Vec::new();
        write_control_stream_frame(&mut bytes, &request).unwrap();
        let request_end = bytes.len() as u64;
        let mut stream = std::io::Cursor::new(bytes);
        serve_one_control_stream(&mut stream, &client, Duration::from_secs(2)).unwrap();
        stream.set_position(request_end);
        let reply = read_control_stream_frame(&mut stream).unwrap().unwrap();
        let decoded = ControlEnvelope::decode_authenticated(
            &reply,
            &verification_key,
            verification_clock.now_ns(),
        )
        .unwrap();
        assert_eq!(decoded.message_type, ControlMessageType::BindingPrepared);
        assert_eq!(decoded.correlation_id, [9; 16]);
        service.shutdown().unwrap();
    }

    #[test]
    fn stale_bacnet_worker_binding_cannot_settle_cov_lease_after_rebind() {
        use crate::control_sync::{BindingDescriptor, ProcessIdentity};
        use crate::session_auth::{create_runtime_proof, verify_runtime_proof};

        let context = context();
        let capability_digest = [0x55; 32];
        let subscriber = avic_engineering_core::bacnet_server_cov::BacnetCovSubscriber {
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

        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        let station_clock = StationMonotonicClock::new();
        let subscription_now_ms = station_clock.now_ms();
        runtime.start().unwrap();
        runtime
            .subscribe_bacnet_cov(
                avic_engineering_core::bacnet_server_cov::BacnetCovSubscribeRequest {
                    subscriber: subscriber.clone(),
                    monitored_object: object,
                    monitored_property: property,
                    confirmed_notifications: true,
                    lifetime_seconds: 120,
                    cov_increment: None,
                },
                subscription_now_ms,
            )
            .unwrap();
        runtime
            .publish_bacnet_cov_source(
                &avic_engineering_core::bacnet_server_cov_publish::BacnetCovSourceSnapshot {
                    object,
                    property,
                    value: avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(
                        23.0,
                    ),
                    source_revision: 1,
                    station_generation: context.generation,
                },
                subscription_now_ms.saturating_add(1),
            )
            .unwrap();
        let service = StationRuntimeControlService::start(runtime, station_clock).unwrap();
        let adapter =
            HostStationRuntimeControlAdapter::new(service.client(), Duration::from_secs(2))
                .unwrap();

        let descriptor = |ctx: &crate::session_auth::SessionContext| BindingDescriptor {
            station_id: ctx.station_id.clone(),
            worker_id: ctx.worker_id.clone(),
            driver_instance_id: ctx.driver_instance_id.clone(),
            artifact_id: ctx.artifact_id.clone(),
            capability_digest,
            generation: ctx.generation,
            epoch: ctx.epoch,
            session_id: ctx.session_id.clone(),
            lease_id: ctx.lease_id.clone(),
            control_revision: ctx.control_revision,
            protocol_version: ctx.protocol_version,
            lease_duration_ms: 30_000,
        };
        let verified_proof = |ctx: &crate::session_auth::SessionContext| {
            let proof = create_runtime_proof(
                "service-test-key-v1",
                &[0x6a; 32],
                ctx,
                &[0x11; 32],
                &[0x22; 32],
            )
            .unwrap();
            verify_runtime_proof(
                "service-test-key-v1",
                &[0x6a; 32],
                ctx,
                &[0x11; 32],
                &[0x22; 32],
                &proof,
            )
            .unwrap()
        };

        crate::host_control::StationRuntimeControlClient::prepare_binding(
            &adapter,
            descriptor(&context),
            verified_proof(&context),
        )
        .unwrap();
        let first_identity = ProcessIdentity {
            pid: 7_001,
            start_token: 101,
            executable_sha256: "a".repeat(64),
        };
        crate::host_control::StationRuntimeControlClient::worker_ready(
            &adapter,
            &context.session_id,
            first_identity.clone(),
        )
        .unwrap();
        let stale_binding = crate::host_control::StationRuntimeControlClient::activate_binding(
            &adapter,
            &context.session_id,
        )
        .unwrap();

        let lease = service
            .client()
            .claim_next_bacnet_cov_delivery(stale_binding.clone(), 25, Duration::from_secs(2))
            .unwrap()
            .expect("first authenticated Worker claims the Station COV lease");

        crate::host_control::StationRuntimeControlClient::revoke_binding(
            &adapter,
            &context.session_id,
        )
        .unwrap();
        crate::host_control::StationRuntimeControlClient::confirm_process_reaped(
            &adapter,
            &context.session_id,
            first_identity,
        )
        .unwrap();

        let mut next_context = context.clone();
        next_context.epoch += 1;
        next_context.control_revision += 1;
        next_context.session_id = "session-service-test-cov-restart".into();
        crate::host_control::StationRuntimeControlClient::prepare_binding(
            &adapter,
            descriptor(&next_context),
            verified_proof(&next_context),
        )
        .unwrap();
        let next_identity = ProcessIdentity {
            pid: 7_002,
            start_token: 102,
            executable_sha256: "b".repeat(64),
        };
        crate::host_control::StationRuntimeControlClient::worker_ready(
            &adapter,
            &next_context.session_id,
            next_identity.clone(),
        )
        .unwrap();
        let current_binding = crate::host_control::StationRuntimeControlClient::activate_binding(
            &adapter,
            &next_context.session_id,
        )
        .unwrap();

        // The second argument is a lease duration, not a Station timestamp.
        // Wait for the Station owner to observe expiry and apply its bounded
        // retry backoff. Polling avoids assuming Windows scheduler granularity.
        let retry_deadline = Instant::now() + Duration::from_secs(1);
        let retry = loop {
            if let Some(retry) = service
                .client()
                .claim_next_bacnet_cov_delivery(
                    current_binding.clone(),
                    25,
                    Duration::from_secs(2),
                )
                .unwrap()
            {
                break retry;
            }
            assert!(
                Instant::now() < retry_deadline,
                "the Station must requeue an expired lease for the replacement Worker"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(retry.attempt, 2);
        assert_eq!(retry.candidate.source_revision, 1);

        assert_eq!(
            service.client().complete_bacnet_cov_delivery(
                stale_binding,
                lease.delivery_id,
                Duration::from_secs(2),
            ),
            Err(StationDataPlaneError::NoActiveBinding),
            "a revoked process/epoch must not settle a lease claimed before restart"
        );
        service
            .client()
            .complete_bacnet_cov_delivery(
                current_binding.clone(),
                retry.delivery_id,
                Duration::from_secs(2),
            )
            .expect("the replacement authenticated Worker may settle only its newly claimed lease");
        // Model a lost settlement response: the Worker retries the same
        // authenticated RPC after Station has durably committed the receipt.
        service
            .client()
            .complete_bacnet_cov_delivery(
                current_binding,
                retry.delivery_id,
                Duration::from_secs(2),
            )
            .expect("duplicate settlement retry must return the durable idempotent receipt");

        crate::host_control::StationRuntimeControlClient::revoke_binding(
            &adapter,
            &next_context.session_id,
        )
        .unwrap();
        crate::host_control::StationRuntimeControlClient::confirm_process_reaped(
            &adapter,
            &next_context.session_id,
            next_identity,
        )
        .unwrap();
        service.shutdown().unwrap();
    }

    #[test]
    fn shutdown_closes_admission_for_previously_cloned_clients() {
        let context = context();
        let key = key(&context);
        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime
            .register_control_session_key(key, &context, [0x55; 32])
            .unwrap();
        runtime.start().unwrap();

        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let stale_client = service.client();
        service.shutdown().unwrap();

        assert_eq!(
            stale_client.submit(context.session_id, vec![1], Duration::from_secs(1),),
            Err(StationControlServiceError::Stopped)
        );
    }

    #[test]
    fn service_rejects_unbounded_or_empty_frames_before_queue_admission() {
        let context = context();
        let signing_key = key(&context);
        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime
            .register_control_session_key(signing_key, &context, [0x55; 32])
            .unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let client = service.client();

        assert_eq!(
            client.submit(
                context.session_id.clone(),
                Vec::new(),
                Duration::from_secs(1),
            ),
            Err(StationControlServiceError::InvalidFrame)
        );
        assert_eq!(
            client.submit(
                context.session_id.clone(),
                vec![0; MAX_CONTROL_FRAME_BYTES + 1],
                Duration::from_secs(1),
            ),
            Err(StationControlServiceError::InvalidFrame)
        );
        assert_eq!(
            client.submit("s".repeat(129), vec![1], Duration::from_secs(1),),
            Err(StationControlServiceError::InvalidFrame)
        );
        service.shutdown().unwrap();
    }

    #[test]
    fn host_provisioning_adapter_registers_allowlist_and_revokes_through_runtime_owner() {
        use crate::driver_admission::{
            test_complete_evidence, DriverAdmissionGate, DriverProtocol,
        };
        use crate::host_control::StationRuntimeControlClient as HostRuntimeClient;

        let mut runtime = StationRuntime::new("station-host-adapter-test", 5).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let adapter =
            HostStationRuntimeControlAdapter::new(service.client(), Duration::from_secs(2))
                .unwrap();

        let invalid_approval = DriverAdmissionGate::evaluate(
            "worker-host-adapter-test",
            DriverProtocol::ModbusTcp,
            test_complete_evidence(),
        )
        .unwrap();
        assert_eq!(
            HostRuntimeClient::register_worker_lane(
                &adapter,
                invalid_approval,
                "source-host-adapter-test",
                Vec::new(),
            ),
            Err("station_runtime_lane_register_failed")
        );
        assert_eq!(
            service
                .client()
                .ingress_stats(Duration::from_secs(2))
                .unwrap()
                .registered_workers,
            0
        );

        let approval = DriverAdmissionGate::evaluate(
            "worker-host-adapter-test",
            DriverProtocol::ModbusTcp,
            test_complete_evidence(),
        )
        .unwrap();
        HostRuntimeClient::register_worker_lane(
            &adapter,
            approval,
            "source-host-adapter-test",
            vec!["space.temp".to_owned(), "space.humidity".to_owned()],
        )
        .unwrap();

        let registered = service
            .client()
            .ingress_stats(Duration::from_secs(2))
            .unwrap();
        assert_eq!(registered.registered_workers, 1);
        assert_eq!(registered.queued_items, 0);

        HostRuntimeClient::unregister_worker_lane(&adapter, "worker-host-adapter-test").unwrap();
        let revoked = service
            .client()
            .ingress_stats(Duration::from_secs(2))
            .unwrap();
        assert_eq!(revoked.registered_workers, 0);
        assert_eq!(revoked.queued_items, 0);
        assert_eq!(revoked.queued_bytes, 0);

        service.shutdown().unwrap();
    }

    #[test]
    fn data_plane_owner_rejects_telemetry_without_live_runtime_binding() {
        use crate::driver_admission::{
            test_complete_evidence, DriverAdmissionGate, DriverProtocol,
        };
        let mut runtime = StationRuntime::new("station-service-test", 5).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let client = service.client();

        let approval = DriverAdmissionGate::evaluate(
            "worker-service-test",
            DriverProtocol::ModbusTcp,
            test_complete_evidence(),
        )
        .unwrap();
        client
            .register_worker_lane(
                approval,
                "source-service-test",
                vec!["space.temp".to_owned()],
                Duration::from_secs(2),
            )
            .unwrap();

        assert!(client
            .active_ingress_binding("worker-service-test", Duration::from_secs(2))
            .unwrap()
            .is_none());
        let stats = client.ingress_stats(Duration::from_secs(2)).unwrap();
        assert_eq!(stats.registered_workers, 1);
        assert_eq!(stats.queued_items, 0);

        service.shutdown().unwrap();
    }

    #[test]
    fn data_plane_owner_unregisters_lane_and_releases_queue_budget() {
        use crate::driver_admission::{
            test_complete_evidence, DriverAdmissionGate, DriverProtocol,
        };

        let mut runtime = StationRuntime::new("station-service-test", 5).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let client = service.client();

        let approval = DriverAdmissionGate::evaluate(
            "worker-remove-test",
            DriverProtocol::ModbusTcp,
            test_complete_evidence(),
        )
        .unwrap();
        client
            .register_worker_lane(
                approval,
                "source-remove-test",
                vec!["space.temp".to_owned()],
                Duration::from_secs(2),
            )
            .unwrap();

        let before = client.ingress_stats(Duration::from_secs(2)).unwrap();
        assert_eq!(before.registered_workers, 1);
        assert_eq!(before.queued_items, 0);

        client
            .unregister_worker_lane("worker-remove-test", Duration::from_secs(2))
            .unwrap();
        let stats = client.ingress_stats(Duration::from_secs(2)).unwrap();
        assert_eq!(stats.registered_workers, 0);
        assert_eq!(stats.queued_items, 0);
        assert_eq!(stats.queued_bytes, 0);
        service.shutdown().unwrap();
    }

    #[test]
    fn data_plane_owner_publishes_only_after_authenticated_active_binding() {
        use crate::control_protocol::ControlMessageType;
        use crate::driver_admission::{
            test_complete_evidence, DriverAdmissionGate, DriverProtocol,
        };
        use crate::session_auth::SessionKeyMaterial;
        use crate::station_runtime::{PointQuality, PointValue, POINT_VALUE_SCHEMA_VERSION};
        use serde_json::Value;

        fn frame(
            context: &SessionContext,
            key: &SessionKeyMaterial,
            capability_digest: [u8; 32],
            message_type: ControlMessageType,
            sequence: u64,
            payload: Vec<u8>,
        ) -> Vec<u8> {
            ControlEnvelope {
                message_type,
                message_id: [sequence as u8; 16],
                correlation_id: [(sequence as u8).wrapping_add(1); 16],
                control_revision: context.control_revision,
                sequence,
                deadline_monotonic_ns: u64::MAX,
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

        let context = context();
        let signing_key = key(&context);
        let verification_key = key(&context);
        let capability_digest = [0x55; 32];
        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime.start().unwrap();
        let clock = StationMonotonicClock::new();
        let service = StationRuntimeControlService::start(runtime, clock).unwrap();
        let client = service.client();

        client
            .register_session_key(
                signing_key,
                context.clone(),
                capability_digest,
                Duration::from_secs(2),
            )
            .unwrap();
        let prepared = frame(
            &context,
            &verification_key,
            capability_digest,
            ControlMessageType::PrepareBinding,
            1,
            1_500u64.to_be_bytes().to_vec(),
        );
        assert_eq!(
            client
                .submit(&context.session_id, prepared, Duration::from_secs(2))
                .unwrap()
                .0,
            RuntimeControlOutcome::BindingPrepared
        );

        let identity = ProcessIdentity {
            pid: std::process::id(),
            start_token: 1,
            executable_sha256: "aa".repeat(32),
        };
        let mut ready_payload = Vec::with_capacity(44);
        ready_payload.extend_from_slice(&identity.pid.to_be_bytes());
        ready_payload.extend_from_slice(&identity.start_token.to_be_bytes());
        ready_payload.extend_from_slice(&[0xaa; 32]);
        let ready = frame(
            &context,
            &verification_key,
            capability_digest,
            ControlMessageType::WorkerReady,
            2,
            ready_payload,
        );
        assert_eq!(
            client
                .submit(&context.session_id, ready, Duration::from_secs(2))
                .unwrap()
                .0,
            RuntimeControlOutcome::WorkerReady
        );
        let active = frame(
            &context,
            &verification_key,
            capability_digest,
            ControlMessageType::ActivateBinding,
            3,
            Vec::new(),
        );
        assert_eq!(
            client
                .submit(&context.session_id, active, Duration::from_secs(2))
                .unwrap()
                .0,
            RuntimeControlOutcome::BindingActive
        );

        let approval = DriverAdmissionGate::evaluate(
            &context.worker_id,
            DriverProtocol::ModbusTcp,
            test_complete_evidence(),
        )
        .unwrap();
        client
            .register_worker_lane(
                approval,
                "source-service-test",
                vec!["space.temp".to_owned()],
                Duration::from_secs(2),
            )
            .unwrap();
        assert_eq!(
            client.unregister_worker_lane(&context.worker_id, Duration::from_secs(2)),
            Err(StationDataPlaneError::ActiveWorker)
        );
        let active_binding = client
            .active_ingress_binding(&context.worker_id, Duration::from_secs(2))
            .unwrap()
            .expect("active binding issued by Station Runtime");
        let wrong_binding = active_binding
            .clone()
            .with_test_process_identity(ProcessIdentity {
                pid: identity.pid,
                start_token: identity.start_token + 1,
                executable_sha256: identity.executable_sha256.clone(),
            });
        let stale_epoch_binding = active_binding
            .clone()
            .with_test_epoch(active_binding.epoch() + 1);
        let sample = WorkerPoint {
            point_id: "space.temp".to_owned(),
            point: PointValue {
                value: Value::from(21),
                quality: PointQuality::Good,
                source_timestamp_ns: None,
                receive_timestamp_ns: 1,
                server_timestamp_ns: 1,
                source_id: "source-service-test".to_owned(),
                generation: context.generation,
                sequence: 1,
                status_flags: 0,
                schema_version: POINT_VALUE_SCHEMA_VERSION,
            },
        };
        assert_eq!(
            client.enqueue_authenticated_batch(
                &context.worker_id,
                wrong_binding,
                vec![sample.clone()],
                Duration::from_secs(2),
            ),
            Err(StationDataPlaneError::ProcessIdentityMismatch)
        );
        assert_eq!(
            client.enqueue_authenticated_batch(
                &context.worker_id,
                stale_epoch_binding,
                vec![sample.clone()],
                Duration::from_secs(2),
            ),
            Err(StationDataPlaneError::ProcessIdentityMismatch)
        );
        client
            .enqueue_authenticated_batch(
                &context.worker_id,
                active_binding.clone(),
                vec![sample],
                Duration::from_secs(2),
            )
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let published = loop {
            if let Some(point) = client
                .point_snapshot("space.temp", Duration::from_secs(2))
                .unwrap()
            {
                break point;
            }
            assert!(
                Instant::now() < deadline,
                "Station Runtime owner did not automatically publish queued telemetry"
            );
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(published.value, Value::from(21));
        assert_eq!(published.sequence, 1);
        let point_context = client
            .point_snapshots(
                vec!["space.temp".to_owned(), "space.missing".to_owned()],
                Duration::from_secs(2),
            )
            .unwrap();
        assert_eq!(point_context.station_id, context.station_id);
        assert_eq!(point_context.generation, context.generation);
        assert_eq!(point_context.runtime_state, StationRuntimeState::Running);
        assert_eq!(point_context.points.len(), 2);
        assert_eq!(point_context.points[0].point_id, "space.temp");
        assert_eq!(
            point_context.points[0].value.as_ref().unwrap().value,
            Value::from(21)
        );
        assert_eq!(
            point_context.points[0].value.as_ref().unwrap().quality,
            PointQuality::Good
        );
        assert_eq!(point_context.points[0].value.as_ref().unwrap().sequence, 1);
        assert_eq!(point_context.points[1].point_id, "space.missing");
        assert!(point_context.points[1].value.is_none());
        assert_eq!(
            client
                .ingress_stats(Duration::from_secs(2))
                .unwrap()
                .queued_items,
            0
        );
        assert_eq!(
            client.revoke_active_binding(&context.worker_id, Duration::from_secs(2)),
            Ok(true)
        );
        assert!(client
            .active_ingress_binding(&context.worker_id, Duration::from_secs(2))
            .unwrap()
            .is_none());
        assert_eq!(
            client.enqueue_authenticated_batch(
                &context.worker_id,
                active_binding,
                vec![WorkerPoint {
                    point_id: "space.temp".to_owned(),
                    point: PointValue {
                        value: Value::from(22),
                        quality: PointQuality::Good,
                        source_timestamp_ns: None,
                        receive_timestamp_ns: 2,
                        server_timestamp_ns: 2,
                        source_id: "source-service-test".to_owned(),
                        generation: context.generation,
                        sequence: 2,
                        status_flags: 0,
                        schema_version: POINT_VALUE_SCHEMA_VERSION,
                    },
                }],
                Duration::from_secs(2),
            ),
            Err(StationDataPlaneError::NoActiveBinding)
        );
        service.shutdown().unwrap();
    }

    #[test]
    fn station_control_service_pumps_due_bacnet_poll_lists_to_bounded_outbox() {
        let mut runtime = StationRuntime::new("station-a", 3).unwrap();
        runtime
            .configure_bacnet_poll_bucket(
                NiagaraPollFrequency::Normal,
                vec![NiagaraPollList {
                    device_instance: 1001,
                    network_number: 7,
                    entries: vec![
                        avic_engineering_core::bacnet_manager_contract::NiagaraPollEntry {
                            point_id: "normal-point".into(),
                            device_instance: 1001,
                            network_number: 7,
                            estimated_data_size: 20,
                        },
                    ],
                    estimated_data_size: 20,
                }],
            )
            .unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let client = service.client();
        let host_adapter =
            HostStationRuntimeControlAdapter::new(client.clone(), Duration::from_secs(1)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        let due = loop {
            let due = crate::host_control::StationRuntimeControlClient::take_due_bacnet_poll_lists(
                &host_adapter,
                8,
            )
            .unwrap();
            if !due.is_empty() || Instant::now() >= deadline {
                break due;
            }
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].0, Some(NiagaraPollFrequency::Normal));
        assert_eq!(due[0].1.device_instance, 1001);
        assert_eq!(due[0].1.entries[0].point_id, "normal-point");
        client
            .queue_bacnet_poll_now(
                NiagaraPollList {
                    device_instance: 1002,
                    network_number: 7,
                    entries: vec![
                        avic_engineering_core::bacnet_manager_contract::NiagaraPollEntry {
                            point_id: "forced-point".into(),
                            device_instance: 1002,
                            network_number: 7,
                            estimated_data_size: 20,
                        },
                    ],
                    estimated_data_size: 20,
                },
                Duration::from_secs(1),
            )
            .unwrap();
        let forced_deadline = Instant::now() + Duration::from_secs(1);
        let forced = loop {
            let forced =
                crate::host_control::StationRuntimeControlClient::take_due_bacnet_poll_lists(
                    &host_adapter,
                    8,
                )
                .unwrap();
            if !forced.is_empty() || Instant::now() >= forced_deadline {
                break forced;
            }
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(forced.len(), 1);
        assert_eq!(forced[0].0, None);
        assert_eq!(forced[0].1.entries[0].point_id, "forced-point");
        service.shutdown().unwrap();
    }

    #[test]
    fn runtime_identity_snapshot_is_owner_consistent_and_does_not_infer_readiness() {
        let mut runtime = StationRuntime::new("station-identity-test", 17).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let snapshot = service
            .client()
            .runtime_identity(Duration::from_secs(2))
            .unwrap();
        assert_eq!(snapshot.schema_version, STATION_RUNTIME_IDENTITY_SCHEMA);
        assert_eq!(snapshot.runtime_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(snapshot.runtime_api_major, STATION_RUNTIME_API_MAJOR);
        assert_eq!(snapshot.control_protocol_version, CONTROL_PROTOCOL_VERSION);
        assert_eq!(snapshot.station_id, "station-identity-test");
        assert_eq!(snapshot.generation, 17);
        assert_eq!(snapshot.runtime_state, StationRuntimeState::Running);
        assert!(snapshot.deployment_identity.is_none());
        assert_eq!(snapshot.readiness, RuntimeReadinessEvidence::NotEvaluated);
        assert!(snapshot
            .capabilities
            .iter()
            .any(|value| value == "station-control.v1"));
        service.shutdown().unwrap();
    }

    #[test]
    fn point_snapshot_page_reads_more_than_one_batch_without_station_limit() {
        let mut runtime = StationRuntime::new("station-page-test", 11).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let client = service.client();
        let point_ids: Vec<String> = (0..(MAX_POINT_SNAPSHOT_BATCH + 1))
            .map(|index| format!("page.point.{index}"))
            .collect();

        let page = client
            .point_snapshot_page(point_ids.clone(), Duration::from_secs(2))
            .unwrap();
        assert_eq!(page.station_id, "station-page-test");
        assert_eq!(page.generation, 11);
        assert_eq!(page.runtime_state, StationRuntimeState::Running);
        assert_eq!(page.points.len(), MAX_POINT_SNAPSHOT_BATCH + 1);
        assert_eq!(
            page.points
                .iter()
                .map(|entry| entry.point_id.as_str())
                .collect::<Vec<_>>(),
            point_ids.iter().map(String::as_str).collect::<Vec<_>>()
        );
        assert!(page.points.iter().all(|entry| entry.value.is_none()));

        let mut duplicate_ids = vec!["duplicate.point".to_owned(); 2];
        assert_eq!(
            client.point_snapshot_page(std::mem::take(&mut duplicate_ids), Duration::from_secs(2)),
            Err(StationDataPlaneError::InvalidRequest)
        );

        let oversized_page: Vec<String> = (0..=MAX_POINT_SNAPSHOT_PAGE)
            .map(|index| format!("oversized.point.{index}"))
            .collect();
        assert_eq!(
            client.point_snapshot_page(oversized_page, Duration::from_secs(2)),
            Err(StationDataPlaneError::InvalidRequest)
        );
        service.shutdown().unwrap();
    }
    #[test]
    fn station_owner_returns_expired_lease_only_for_admin_lookup() {
        let directory = tempfile::tempdir().unwrap();
        let authority_path = directory.path().join("command-authority.wal");
        let mut authority =
            CommandAuthorityStore::open(&authority_path, "station-service-test", 5).unwrap();
        let lease = crate::command_authority::CommandLease {
            lease_id: "expired-admin-lease".into(),
            principal_id: "operator-1".into(),
            station_id: "station-service-test".into(),
            point_scope: ["point-1".to_owned()].into_iter().collect(),
            operations: ["write".to_owned()].into_iter().collect(),
            allowed_bacnet_priorities: [8].into_iter().collect(),
            expires_at_ns: 10,
            generation: 5,
            fencing_epoch: authority.fencing_epoch(),
        };
        authority.grant(lease.clone(), 1, |_| Ok(())).unwrap();

        let mut runtime = StationRuntime::new("station-service-test", 5).unwrap();
        runtime.start().unwrap();
        let service = StationRuntimeControlService::start_with_command_authority(
            runtime,
            StationMonotonicClock::new(),
            authority,
        )
        .unwrap();
        let client = service.client();

        assert_eq!(
            client
                .station_admin_lease(
                    "expired-admin-lease".into(),
                    "point-1".into(),
                    Duration::from_secs(2),
                )
                .unwrap(),
            Some(lease),
        );
        assert!(client
            .command_authority_snapshot(
                "expired-admin-lease".into(),
                "point-1".into(),
                10,
                Duration::from_secs(2),
            )
            .unwrap()
            .lease
            .is_none());
        assert!(client
            .station_admin_lease(
                "expired-admin-lease".into(),
                "other-point".into(),
                Duration::from_secs(2),
            )
            .unwrap()
            .is_none());

        // Failed audit must preserve the expired record; successful audited
        // revoke must remove it even though it is no longer active for writes.
        assert!(client
            .revoke_command_lease("expired-admin-lease".into(), Duration::from_secs(2), |_| {
                Err(())
            },)
            .is_err());
        assert!(client
            .station_admin_lease(
                "expired-admin-lease".into(),
                "point-1".into(),
                Duration::from_secs(2),
            )
            .unwrap()
            .is_some());
        client
            .revoke_command_lease("expired-admin-lease".into(), Duration::from_secs(2), |_| {
                Ok(())
            })
            .unwrap();
        assert!(client
            .station_admin_lease(
                "expired-admin-lease".into(),
                "point-1".into(),
                Duration::from_secs(2),
            )
            .unwrap()
            .is_none());

        service.shutdown().unwrap();
    }
}

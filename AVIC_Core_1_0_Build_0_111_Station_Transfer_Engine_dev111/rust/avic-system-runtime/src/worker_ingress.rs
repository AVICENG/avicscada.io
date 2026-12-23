//! Per-Worker bounded telemetry lanes with round-robin service.
//!
//! A shared PointValue schema is not a shared driver queue. Each registered
//! Worker has an independent lane, source binding, item/byte budget and stats.
//! One blocked or overloaded lane cannot consume another Worker's quota.
//! This is an in-process scheduling foundation, not an authenticated IPC
//! transport or a claim that OS-level channels already exist.

use crate::command_channel::TrustedCommandBinding;
use crate::control_sync::{BindingSnapshot, BindingState, ProcessIdentity};
use crate::driver_admission::{DriverAdmissionApproval, DriverProtocol};
use crate::station_runtime::{PointPublishError, PointValue, StationRuntime};
use std::collections::BTreeSet;
use std::collections::{BTreeMap, VecDeque};

const ENVELOPE_OVERHEAD_BYTES: usize = 104;
const MAX_WORKERS: usize = 256;
const MAX_LANE_ITEMS: usize = 65_536;
const MAX_LANE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_ITEMS: usize = 262_144;
const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;
// In-memory quarantine is bounded and diagnostic only; durable audit/recovery is a later stage.
const MAX_QUARANTINE_ITEMS: usize = 1024;
const MAX_QUARANTINE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerLaneLimits {
    pub max_items: usize,
    pub max_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerIngressLimits {
    pub max_workers: usize,
    pub per_worker: WorkerLaneLimits,
    pub total_items: usize,
    pub total_bytes: usize,
}

impl WorkerIngressLimits {
    pub fn validate(self) -> Result<Self, WorkerIngressError> {
        if self.max_workers == 0
            || self.max_workers > MAX_WORKERS
            || self.per_worker.max_items == 0
            || self.per_worker.max_items > MAX_LANE_ITEMS
            || self.per_worker.max_bytes == 0
            || self.per_worker.max_bytes > MAX_LANE_BYTES
            || self.total_items == 0
            || self.total_items > MAX_TOTAL_ITEMS
            || self.total_bytes == 0
            || self.total_bytes > MAX_TOTAL_BYTES
        {
            return Err(WorkerIngressError::InvalidLimits);
        }
        Ok(self)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkerPoint {
    pub point_id: String,
    pub point: PointValue,
}

/// Opaque, Station-issued identity for one authenticated ACTIVE Worker binding.
/// Fields are private so protocol frames and external callers cannot manufacture
/// Session/Epoch authority. It is a snapshot, not a lease: Runtime must revalidate
/// it before enqueue and again before Point publication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedWorkerIngressBinding {
    worker_id: String,
    station_id: String,
    driver_instance_id: String,
    artifact_id: String,
    session_id: String,
    lease_id: String,
    generation: u64,
    epoch: u64,
    process_identity: ProcessIdentity,
    lease_deadline_ms: u64,
}

impl TrustedWorkerIngressBinding {
    pub(crate) fn from_active_snapshot(
        snapshot: &BindingSnapshot,
        now_monotonic_ms: u64,
    ) -> Option<Self> {
        let lease_deadline_ms = snapshot.lease_deadline_ms?;
        if snapshot.state != BindingState::Active
            || snapshot.authenticated_key_id.is_none()
            || now_monotonic_ms >= lease_deadline_ms
        {
            return None;
        }
        let process_identity = snapshot.process_identity.clone()?;
        Some(Self {
            worker_id: snapshot.descriptor.worker_id.clone(),
            station_id: snapshot.descriptor.station_id.clone(),
            driver_instance_id: snapshot.descriptor.driver_instance_id.clone(),
            artifact_id: snapshot.descriptor.artifact_id.clone(),
            session_id: snapshot.descriptor.session_id.clone(),
            lease_id: snapshot.descriptor.lease_id.clone(),
            generation: snapshot.descriptor.generation,
            epoch: snapshot.descriptor.epoch,
            process_identity,
            lease_deadline_ms,
        })
    }

    pub fn worker_id(&self) -> &str {
        &self.worker_id
    }
    pub fn station_id(&self) -> &str {
        &self.station_id
    }
    pub fn driver_instance_id(&self) -> &str {
        &self.driver_instance_id
    }
    pub fn artifact_id(&self) -> &str {
        &self.artifact_id
    }
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    pub fn lease_id(&self) -> &str {
        &self.lease_id
    }

    /// Build the command-channel binding only from this sealed ACTIVE Supervisor
    /// snapshot. The opaque lease ID is Supervisor-issued and handshake-authenticated;
    /// it is never inferred from the session ID or supplied by a protocol frame.
    pub fn trusted_command_binding(&self) -> TrustedCommandBinding {
        TrustedCommandBinding {
            worker_id: self.worker_id.clone(),
            driver_instance_id: self.driver_instance_id.clone(),
            station_id: self.station_id.clone(),
            artifact_id: self.artifact_id.clone(),
            lease_id: self.lease_id.clone(),
            generation: self.generation,
            fencing_epoch: self.epoch,
        }
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Runtime process generation fence. In the current control-sync contract,
    /// epoch is allocated per concrete process session and is distinct from
    /// artifact generation returned by generation().
    pub fn runtime_generation(&self) -> u64 {
        self.epoch
    }
    pub fn process_identity(&self) -> &ProcessIdentity {
        &self.process_identity
    }

    pub fn lease_deadline_ms(&self) -> u64 {
        self.lease_deadline_ms
    }

    /// Validate the complete identity tuple before any platform listener is
    /// created. Artifact generation and Runtime process generation are
    /// intentionally separate fences.
    pub fn validate_endpoint_activation(
        &self,
        worker_id: &str,
        artifact_generation: u64,
        runtime_generation: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), EndpointArmError> {
        if worker_id != self.worker_id {
            return Err(EndpointArmError::WorkerIdentityChanged);
        }
        if artifact_generation == 0 || artifact_generation != self.generation {
            return Err(EndpointArmError::ArtifactGenerationMismatch);
        }
        if runtime_generation == 0 || runtime_generation != self.epoch {
            return Err(EndpointArmError::RuntimeGenerationMismatch);
        }
        if !self.lease_is_live_at(now_monotonic_ms) {
            return Err(EndpointArmError::LeaseExpired);
        }
        Ok(())
    }

    pub fn lease_is_live_at(&self, now_monotonic_ms: u64) -> bool {
        now_monotonic_ms < self.lease_deadline_ms
    }

    #[cfg(test)]
    pub(crate) fn with_test_process_identity(mut self, identity: ProcessIdentity) -> Self {
        self.process_identity = identity;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_test_epoch(mut self, epoch: u64) -> Self {
        self.epoch = epoch;
        self
    }

    pub fn endpoint_identity(&self) -> EndpointBindingIdentity {
        EndpointBindingIdentity {
            worker_id: self.worker_id.clone(),
            station_id: self.station_id.clone(),
            driver_instance_id: self.driver_instance_id.clone(),
            artifact_id: self.artifact_id.clone(),
            lease_id: self.lease_id.clone(),
            artifact_generation: self.generation,
            epoch: self.epoch,
            session_id: self.session_id.clone(),
            process_identity: self.process_identity.clone(),
        }
    }
}

/// Immutable identity of one Station Runtime-authorized endpoint session.
/// `artifact_generation` versions the compiled Worker configuration;
/// `epoch` fences one concrete process/session across restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointBindingIdentity {
    worker_id: String,
    station_id: String,
    driver_instance_id: String,
    artifact_id: String,
    lease_id: String,
    artifact_generation: u64,
    epoch: u64,
    session_id: String,
    process_identity: ProcessIdentity,
}

impl EndpointBindingIdentity {
    pub fn worker_id(&self) -> &str {
        &self.worker_id
    }
    pub fn station_id(&self) -> &str {
        &self.station_id
    }
    pub fn driver_instance_id(&self) -> &str {
        &self.driver_instance_id
    }
    pub fn artifact_id(&self) -> &str {
        &self.artifact_id
    }
    pub fn lease_id(&self) -> &str {
        &self.lease_id
    }
    pub fn artifact_generation(&self) -> u64 {
        self.artifact_generation
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    /// Runtime process generation represented by this session's epoch.
    pub fn runtime_generation(&self) -> u64 {
        self.epoch
    }
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    pub fn process_identity(&self) -> &ProcessIdentity {
        &self.process_identity
    }
}

/// Endpoint lifecycle is separate from Worker process lifecycle. A revoked
/// identity can only be replaced through the explicit new-session rearm path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndpointArmState {
    Disarmed {
        last_binding: Option<EndpointBindingIdentity>,
    },
    Armed(EndpointBindingIdentity),
    Revoked(EndpointBindingIdentity),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointArmError {
    RequiresDisarm,
    RequiresExplicitRearm,
    EpochNotAdvanced,
    WorkerIdentityChanged,
    SessionReused,
    ProcessIdentityReused,
    ArtifactGenerationMismatch,
    RuntimeGenerationMismatch,
    LeaseExpired,
}

impl EndpointArmState {
    pub fn disarmed() -> Self {
        Self::Disarmed { last_binding: None }
    }

    /// Initial arm only. The caller must possess an opaque binding issued
    /// from a currently ACTIVE Runtime session with a live lease.
    pub fn arm(
        &mut self,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<bool, EndpointArmError> {
        if !binding.lease_is_live_at(now_monotonic_ms) {
            return Err(EndpointArmError::LeaseExpired);
        }
        let identity = binding.endpoint_identity();
        match self {
            Self::Disarmed { last_binding: None } => {
                *self = Self::Armed(identity);
                Ok(true)
            }
            Self::Armed(current) if current == &identity => Ok(false),
            Self::Disarmed {
                last_binding: Some(_),
            } => Err(EndpointArmError::RequiresExplicitRearm),
            Self::Revoked(_) => Err(EndpointArmError::RequiresExplicitRearm),
            Self::Armed(_) => Err(EndpointArmError::RequiresDisarm),
        }
    }

    /// Close the current listener/connection path while retaining the last
    /// identity so a stale or same-epoch session cannot be armed again.
    pub fn disarm(&mut self) {
        let previous = match self {
            Self::Armed(identity) | Self::Revoked(identity) => Some(identity.clone()),
            Self::Disarmed { last_binding } => last_binding.clone(),
        };
        *self = Self::Disarmed {
            last_binding: previous,
        };
    }

    /// Permanently revoke the current session identity. A later process must
    /// use rearm_for_new_session with a strictly newer epoch.
    pub fn revoke(&mut self) {
        match self {
            Self::Armed(identity) => *self = Self::Revoked(identity.clone()),
            Self::Disarmed {
                last_binding: Some(identity),
            } => *self = Self::Revoked(identity.clone()),
            Self::Disarmed { last_binding: None } | Self::Revoked(_) => {}
        }
    }

    /// Restart-only transition. It refuses to revive the old session, even
    /// when the artifact generation is unchanged.
    pub fn rearm_for_new_session(
        &mut self,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<bool, EndpointArmError> {
        if !binding.lease_is_live_at(now_monotonic_ms) {
            return Err(EndpointArmError::LeaseExpired);
        }
        let identity = binding.endpoint_identity();
        let previous = match self {
            Self::Disarmed { last_binding: None } => {
                *self = Self::Armed(identity);
                return Ok(true);
            }
            Self::Disarmed {
                last_binding: Some(previous),
            }
            | Self::Revoked(previous) => previous,
            Self::Armed(current) if current == &identity => return Ok(false),
            Self::Armed(_) => return Err(EndpointArmError::RequiresDisarm),
        };
        if identity.worker_id != previous.worker_id {
            return Err(EndpointArmError::WorkerIdentityChanged);
        }
        if identity.epoch <= previous.epoch {
            return Err(EndpointArmError::EpochNotAdvanced);
        }
        if identity.session_id == previous.session_id {
            return Err(EndpointArmError::SessionReused);
        }
        if identity.process_identity == previous.process_identity {
            return Err(EndpointArmError::ProcessIdentityReused);
        }
        *self = Self::Armed(identity);
        Ok(true)
    }

    pub fn is_armed_for(&self, identity: &EndpointBindingIdentity) -> bool {
        matches!(self, Self::Armed(current) if current == identity)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerLaneStats {
    pub accepted: u64,
    pub published: u64,
    pub rejected_full: u64,
    pub rejected_oversize: u64,
    pub rejected_source_mismatch: u64,
    pub rejected_publish: u64,
    pub quarantined: u64,
    pub quarantine_blocked: u64,
    pub queued_items: usize,
    pub queued_bytes: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerIngressStats {
    pub queued_items: usize,
    pub queued_bytes: usize,
    pub registered_workers: usize,
    pub active_lanes: usize,
    pub quarantined_items: usize,
    pub quarantined_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerIngressError {
    InvalidLimits,
    InvalidWorkerId,
    InvalidSourceId,
    DuplicateWorker(String),
    UnknownWorker(String),
    QueueAccountingCorrupt,
    WorkerLimitReached,
    InvalidPointId,
    EmptyBatch,
    SourceMismatch {
        expected: String,
        received: String,
    },
    PayloadTooLarge {
        accounted_bytes: usize,
        max_bytes: usize,
    },
    LaneFull,
    GlobalBudgetFull,
    InvalidSessionBinding,
    InvalidPointAllowlist,
    MissingPointAllowlist,
    PointNotAllowed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerPublishOutcome {
    Idle,
    Published {
        worker_id: String,
    },
    Quarantined {
        worker_id: String,
        error: PointPublishError,
    },
    QuarantineFull {
        worker_id: String,
        error: PointPublishError,
    },
    Rejected {
        worker_id: String,
        error: PointPublishError,
    },
}

/// Original telemetry item removed from a lane after a permanent Point Runtime rejection.
/// The in-memory quarantine is bounded and is not a durable audit journal.
#[derive(Clone, Debug, PartialEq)]
pub struct QuarantinedWorkerPoint {
    pub worker_id: String,
    pub item: WorkerPoint,
    pub reason: PointPublishError,
    bytes: usize,
}

#[derive(Clone, Debug)]
struct WorkerBindingContext {
    session_id: String,
    epoch: u64,
}

#[derive(Debug)]
struct Queued {
    item: WorkerPoint,
    bytes: usize,
    binding: Option<WorkerBindingContext>,
    received_monotonic_ns: Option<u64>,
}

#[derive(Debug)]
struct WorkerLane {
    source_id: String,
    protocol: DriverProtocol,
    allowed_point_ids: Option<BTreeSet<String>>,
    queue: VecDeque<Queued>,
    stats: WorkerLaneStats,
}

/// Single-writer hub. Registering a Worker is an explicit trusted-registry
/// operation; telemetry cannot create new lanes or choose another source ID.
#[derive(Debug)]
pub struct WorkerIngressHub {
    limits: WorkerIngressLimits,
    lanes: BTreeMap<String, WorkerLane>,
    round_robin: VecDeque<String>,
    total_items: usize,
    total_bytes: usize,
    quarantine: VecDeque<QuarantinedWorkerPoint>,
    quarantine_bytes: usize,
}

impl WorkerIngressHub {
    pub fn new(limits: WorkerIngressLimits) -> Result<Self, WorkerIngressError> {
        Ok(Self {
            limits: limits.validate()?,
            lanes: BTreeMap::new(),
            round_robin: VecDeque::new(),
            total_items: 0,
            total_bytes: 0,
            quarantine: VecDeque::new(),
            quarantine_bytes: 0,
        })
    }

    pub fn register_worker(
        &mut self,
        approval: DriverAdmissionApproval,
        source_id: impl Into<String>,
    ) -> Result<(), WorkerIngressError> {
        self.register_worker_inner(approval, source_id.into(), None)
    }

    /// Register a Worker with the exact point IDs compiled from its active
    /// Station Artifact. Production trusted ingress requires this allowlist;
    /// a Worker cannot grant itself additional point publication rights.
    pub fn register_worker_with_point_allowlist(
        &mut self,
        approval: DriverAdmissionApproval,
        source_id: impl Into<String>,
        allowed_point_ids: impl IntoIterator<Item = String>,
    ) -> Result<(), WorkerIngressError> {
        let mut allowlist = BTreeSet::new();
        for point_id in allowed_point_ids {
            if !valid_point_id(&point_id) || !allowlist.insert(point_id) {
                return Err(WorkerIngressError::InvalidPointAllowlist);
            }
            if allowlist.len() > 4_096 {
                return Err(WorkerIngressError::InvalidPointAllowlist);
            }
        }
        if allowlist.is_empty() {
            return Err(WorkerIngressError::InvalidPointAllowlist);
        }
        self.register_worker_inner(approval, source_id.into(), Some(allowlist))
    }

    fn register_worker_inner(
        &mut self,
        approval: DriverAdmissionApproval,
        source_id: String,
        allowed_point_ids: Option<BTreeSet<String>>,
    ) -> Result<(), WorkerIngressError> {
        let worker_id = approval.worker_id().to_owned();
        let protocol = approval.protocol().clone();
        if !valid_id(&worker_id) {
            return Err(WorkerIngressError::InvalidWorkerId);
        }
        if !valid_id(&source_id) {
            return Err(WorkerIngressError::InvalidSourceId);
        }
        if self.lanes.contains_key(&worker_id) {
            return Err(WorkerIngressError::DuplicateWorker(worker_id));
        }
        if self.lanes.len() >= self.limits.max_workers {
            return Err(WorkerIngressError::WorkerLimitReached);
        }
        self.lanes.insert(
            worker_id,
            WorkerLane {
                source_id,
                protocol,
                allowed_point_ids,
                queue: VecDeque::new(),
                stats: WorkerLaneStats::default(),
            },
        );
        Ok(())
    }

    /// Remove an inactive lane and release every queued byte/item from the
    /// global budget. Active binding checks belong to the Station owner and
    /// must be performed before calling this method.
    pub fn unregister_worker(&mut self, worker_id: &str) -> Result<(), WorkerIngressError> {
        let lane = self
            .lanes
            .get(worker_id)
            .ok_or_else(|| WorkerIngressError::UnknownWorker(worker_id.to_owned()))?;
        let lane_items = lane.queue.len();
        let lane_bytes = lane
            .queue
            .iter()
            .try_fold(0usize, |total, queued| total.checked_add(queued.bytes))
            .ok_or(WorkerIngressError::QueueAccountingCorrupt)?;
        if lane_items != lane.stats.queued_items || lane_bytes != lane.stats.queued_bytes {
            return Err(WorkerIngressError::QueueAccountingCorrupt);
        }
        let next_items = self
            .total_items
            .checked_sub(lane_items)
            .ok_or(WorkerIngressError::QueueAccountingCorrupt)?;
        let next_bytes = self
            .total_bytes
            .checked_sub(lane_bytes)
            .ok_or(WorkerIngressError::QueueAccountingCorrupt)?;

        self.lanes.remove(worker_id);
        self.total_items = next_items;
        self.total_bytes = next_bytes;
        self.round_robin.retain(|scheduled| scheduled != worker_id);
        Ok(())
    }

    fn validate_point_allowlist(
        &self,
        worker_id: &str,
        items: &[WorkerPoint],
    ) -> Result<(), WorkerIngressError> {
        let lane = self
            .lanes
            .get(worker_id)
            .ok_or_else(|| WorkerIngressError::UnknownWorker(worker_id.to_owned()))?;
        let allowed = lane
            .allowed_point_ids
            .as_ref()
            .ok_or(WorkerIngressError::MissingPointAllowlist)?;
        for item in items {
            if !allowed.contains(&item.point_id) {
                return Err(WorkerIngressError::PointNotAllowed(item.point_id.clone()));
            }
        }
        Ok(())
    }

    pub fn enqueue(
        &mut self,
        worker_id: &str,
        point_id: impl Into<String>,
        point: PointValue,
    ) -> Result<(), WorkerIngressError> {
        self.enqueue_batch(
            worker_id,
            vec![WorkerPoint {
                point_id: point_id.into(),
                point,
            }],
        )
    }

    /// Enqueue telemetry with the exact control-plane session and Supervisor
    /// epoch that authenticated the source. These values are revalidated by
    /// StationRuntime at publication time; queue admission alone is not authority.
    pub fn enqueue_bound_batch(
        &mut self,
        worker_id: &str,
        session_id: impl Into<String>,
        epoch: u64,
        items: Vec<WorkerPoint>,
        received_monotonic_ns: u64,
    ) -> Result<(), WorkerIngressError> {
        let session_id = session_id.into();
        if !valid_id(&session_id) || epoch == 0 || received_monotonic_ns == 0 {
            return Err(WorkerIngressError::InvalidSessionBinding);
        }
        self.validate_point_allowlist(worker_id, &items)?;
        self.enqueue_batch_with_binding(
            worker_id,
            items,
            Some(WorkerBindingContext { session_id, epoch }),
            Some(received_monotonic_ns),
        )
    }

    /// Enqueue using an opaque binding minted by the Station Runtime. The
    /// token's Worker/Generation are checked before bounded admission; the
    /// session/epoch are retained and revalidated again at publication.
    pub fn enqueue_trusted_batch(
        &mut self,
        binding: &TrustedWorkerIngressBinding,
        items: Vec<WorkerPoint>,
        received_monotonic_ns: u64,
    ) -> Result<(), WorkerIngressError> {
        if received_monotonic_ns == 0 {
            return Err(WorkerIngressError::InvalidSessionBinding);
        }
        if items.is_empty()
            || items
                .iter()
                .any(|item| item.point.generation != binding.generation)
        {
            return Err(WorkerIngressError::InvalidSessionBinding);
        }
        self.validate_point_allowlist(binding.worker_id(), &items)?;
        self.enqueue_batch_with_binding(
            binding.worker_id(),
            items,
            Some(WorkerBindingContext {
                session_id: binding.session_id().to_owned(),
                epoch: binding.epoch(),
            }),
            Some(received_monotonic_ns),
        )
    }

    /// Legacy/local enqueue is deliberately unbound. It can be buffered for
    /// diagnostics but cannot be published into StationRuntime.
    pub fn enqueue_batch(
        &mut self,
        worker_id: &str,
        items: Vec<WorkerPoint>,
    ) -> Result<(), WorkerIngressError> {
        self.enqueue_batch_with_binding(worker_id, items, None, None)
    }

    fn enqueue_batch_with_binding(
        &mut self,
        worker_id: &str,
        items: Vec<WorkerPoint>,
        binding: Option<WorkerBindingContext>,
        received_monotonic_ns: Option<u64>,
    ) -> Result<(), WorkerIngressError> {
        if items.is_empty() {
            return Err(WorkerIngressError::EmptyBatch);
        }
        let batch_count = items.len();
        let lane = self
            .lanes
            .get(worker_id)
            .ok_or_else(|| WorkerIngressError::UnknownWorker(worker_id.to_owned()))?;
        let source_id = lane.source_id.clone();
        if lane.queue.len().saturating_add(batch_count) > self.limits.per_worker.max_items {
            let lane = self.lanes.get_mut(worker_id).expect("registered lane");
            lane.stats.rejected_full = lane.stats.rejected_full.saturating_add(batch_count as u64);
            return Err(WorkerIngressError::LaneFull);
        }
        if self.total_items.saturating_add(batch_count) > self.limits.total_items {
            return Err(WorkerIngressError::GlobalBudgetFull);
        }

        // Prepare and validate the complete batch before mutating any queue.
        let mut prepared = Vec::with_capacity(batch_count);
        let mut batch_bytes = 0usize;
        for item in items {
            if !valid_point_id(&item.point_id) {
                return Err(WorkerIngressError::InvalidPointId);
            }
            if item.point.source_id != source_id {
                return Err(WorkerIngressError::SourceMismatch {
                    expected: source_id.clone(),
                    received: item.point.source_id,
                });
            }
            let value_bytes = serde_json::to_vec(&item.point.value)
                .map_err(|_| WorkerIngressError::PayloadTooLarge {
                    accounted_bytes: usize::MAX,
                    max_bytes: self.limits.per_worker.max_bytes,
                })?
                .len();
            let bytes = ENVELOPE_OVERHEAD_BYTES
                .checked_add(item.point_id.len())
                .and_then(|n| n.checked_add(item.point.source_id.len()))
                .and_then(|n| n.checked_add(value_bytes))
                .unwrap_or(usize::MAX);
            if bytes > self.limits.per_worker.max_bytes {
                let lane = self.lanes.get_mut(worker_id).expect("registered lane");
                lane.stats.rejected_oversize = lane.stats.rejected_oversize.saturating_add(1);
                return Err(WorkerIngressError::PayloadTooLarge {
                    accounted_bytes: bytes,
                    max_bytes: self.limits.per_worker.max_bytes,
                });
            }
            batch_bytes = batch_bytes.saturating_add(bytes);
            prepared.push(Queued {
                item,
                bytes,
                binding: binding.clone(),
                received_monotonic_ns,
            });
        }
        let lane = self.lanes.get(worker_id).expect("registered lane");
        if lane.stats.queued_bytes.saturating_add(batch_bytes) > self.limits.per_worker.max_bytes {
            let lane = self.lanes.get_mut(worker_id).expect("registered lane");
            lane.stats.rejected_full = lane.stats.rejected_full.saturating_add(batch_count as u64);
            return Err(WorkerIngressError::LaneFull);
        }
        if self.total_bytes.saturating_add(batch_bytes) > self.limits.total_bytes {
            return Err(WorkerIngressError::GlobalBudgetFull);
        }

        let was_empty = self.lanes[worker_id].queue.is_empty();
        let lane = self.lanes.get_mut(worker_id).expect("registered lane");
        for queued in prepared {
            lane.queue.push_back(queued);
        }
        lane.stats.accepted = lane.stats.accepted.saturating_add(batch_count as u64);
        lane.stats.queued_items = lane.queue.len();
        lane.stats.queued_bytes = lane.stats.queued_bytes.saturating_add(batch_bytes);
        self.total_items = self.total_items.saturating_add(batch_count);
        self.total_bytes = self.total_bytes.saturating_add(batch_bytes);
        if was_empty {
            self.round_robin.push_back(worker_id.to_owned());
        }
        Ok(())
    }

    /// Services at most one sample from one Worker lane. Only samples accepted
    /// with enqueue_bound_batch carry a Session/Epoch binding and may reach Runtime.
    /// Legacy unbound samples are permanently rejected and quarantined. Transient
    /// runtime-state failures remain queued; permanent failures use bounded quarantine.
    pub fn publish_next(
        &mut self,
        runtime: &mut StationRuntime,
        now_monotonic_ms: u64,
    ) -> WorkerPublishOutcome {
        let Some(worker_id) = self.round_robin.pop_front() else {
            return WorkerPublishOutcome::Idle;
        };
        let Some(head) = self
            .lanes
            .get(&worker_id)
            .and_then(|lane| lane.queue.front())
        else {
            return WorkerPublishOutcome::Idle;
        };
        let item = head.item.clone();
        let publish_result = match head.binding.as_ref() {
            Some(binding) => match head.received_monotonic_ns {
                Some(received_monotonic_ns) => runtime.publish_point_from_binding(
                    &binding.session_id,
                    &worker_id,
                    binding.epoch,
                    now_monotonic_ms,
                    received_monotonic_ns,
                    item.point_id,
                    item.point,
                ),
                None => Err(PointPublishError::SessionNotAdmitted),
            },
            None => Err(PointPublishError::SessionNotAdmitted),
        };
        match publish_result {
            Ok(()) => {
                let lane = self.lanes.get_mut(&worker_id).expect("scheduled lane");
                let removed = lane.queue.pop_front().expect("scheduled head");
                lane.stats.queued_items = lane.queue.len();
                lane.stats.queued_bytes = lane.stats.queued_bytes.saturating_sub(removed.bytes);
                lane.stats.published = lane.stats.published.saturating_add(1);
                self.total_items = self.total_items.saturating_sub(1);
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
                if !lane.queue.is_empty() {
                    self.round_robin.push_back(worker_id.clone());
                }
                WorkerPublishOutcome::Published { worker_id }
            }
            Err(error) => {
                // Exhaustive by design: adding a new PointPublishError must force an
                // explicit retry/quarantine policy decision at compile time.
                let permanent = match &error {
                    PointPublishError::RuntimeNotRunning => false,
                    PointPublishError::InvalidPointId
                    | PointPublishError::InvalidSourceId
                    | PointPublishError::UnsupportedSchemaVersion
                    | PointPublishError::StaleGeneration { .. }
                    | PointPublishError::StaleSequence { .. }
                    | PointPublishError::StartupReadinessRejected
                    | PointPublishError::SessionNotAdmitted => true,
                    // A persistence failure may be transient; keep the item queued
                    // so the owner can retry after the WAL recovers.
                    PointPublishError::PublicationPersistenceFailed => false,
                };
                if permanent {
                    let bytes = self.lanes[&worker_id]
                        .queue
                        .front()
                        .expect("scheduled head")
                        .bytes;
                    let quarantine_fits = self.quarantine.len() < MAX_QUARANTINE_ITEMS
                        && self.quarantine_bytes.saturating_add(bytes) <= MAX_QUARANTINE_BYTES;
                    if quarantine_fits {
                        let lane = self.lanes.get_mut(&worker_id).expect("scheduled lane");
                        let removed = lane.queue.pop_front().expect("scheduled head");
                        lane.stats.queued_items = lane.queue.len();
                        lane.stats.queued_bytes =
                            lane.stats.queued_bytes.saturating_sub(removed.bytes);
                        lane.stats.quarantined = lane.stats.quarantined.saturating_add(1);
                        self.total_items = self.total_items.saturating_sub(1);
                        self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
                        if !lane.queue.is_empty() {
                            self.round_robin.push_back(worker_id.clone());
                        }
                        self.quarantine_bytes = self.quarantine_bytes.saturating_add(removed.bytes);
                        self.quarantine.push_back(QuarantinedWorkerPoint {
                            worker_id: worker_id.clone(),
                            item: removed.item,
                            reason: error.clone(),
                            bytes: removed.bytes,
                        });
                        WorkerPublishOutcome::Quarantined { worker_id, error }
                    } else {
                        let lane = self.lanes.get_mut(&worker_id).expect("scheduled lane");
                        lane.stats.quarantine_blocked =
                            lane.stats.quarantine_blocked.saturating_add(1);
                        lane.stats.rejected_publish = lane.stats.rejected_publish.saturating_add(1);
                        self.round_robin.push_back(worker_id.clone());
                        WorkerPublishOutcome::QuarantineFull { worker_id, error }
                    }
                } else {
                    let lane = self.lanes.get_mut(&worker_id).expect("scheduled lane");
                    lane.stats.rejected_publish = lane.stats.rejected_publish.saturating_add(1);
                    self.round_robin.push_back(worker_id.clone());
                    WorkerPublishOutcome::Rejected { worker_id, error }
                }
            }
        }
    }

    /// Remove the oldest quarantined item for explicit inspection/handling.
    /// No item is silently discarded; callers own the returned record.
    pub fn take_quarantined(&mut self) -> Option<QuarantinedWorkerPoint> {
        let entry = self.quarantine.pop_front()?;
        self.quarantine_bytes = self.quarantine_bytes.saturating_sub(entry.bytes);
        Some(entry)
    }

    pub fn worker_protocol(&self, worker_id: &str) -> Option<&DriverProtocol> {
        self.lanes.get(worker_id).map(|lane| &lane.protocol)
    }

    /// Return the immutable source and Artifact point allowlist for a registered lane.
    /// Used by Station Runtime when a binding is revoked to invalidate only its points.
    pub fn worker_point_ownership(&self, worker_id: &str) -> Option<(String, Vec<String>)> {
        self.lanes.get(worker_id).map(|lane| {
            (
                lane.source_id.clone(),
                lane.allowed_point_ids
                    .as_ref()
                    .map(|ids| ids.iter().cloned().collect())
                    .unwrap_or_default(),
            )
        })
    }

    pub fn lane_stats(&self, worker_id: &str) -> Option<WorkerLaneStats> {
        self.lanes.get(worker_id).map(|lane| lane.stats)
    }

    pub fn stats(&self) -> WorkerIngressStats {
        WorkerIngressStats {
            queued_items: self.total_items,
            queued_bytes: self.total_bytes,
            registered_workers: self.lanes.len(),
            active_lanes: self.round_robin.len(),
            quarantined_items: self.quarantine.len(),
            quarantined_bytes: self.quarantine_bytes,
        }
    }
}

fn valid_id(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 128
}

fn valid_point_id(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_channel::{
        BacnetWriteValue, CommandDispatchFrame, ProtocolWrite, COMMAND_CHANNEL_MAJOR,
    };
    use crate::driver_admission::{test_complete_evidence, DriverAdmissionGate, DriverProtocol};
    use crate::station_runtime::{PointQuality, POINT_VALUE_SCHEMA_VERSION};
    use serde_json::Value;

    fn approval(worker_id: &str) -> DriverAdmissionApproval {
        DriverAdmissionGate::evaluate(
            worker_id,
            DriverProtocol::Other("test".into()),
            test_complete_evidence(),
        )
        .unwrap()
    }

    fn limits() -> WorkerIngressLimits {
        WorkerIngressLimits {
            max_workers: 4,
            per_worker: WorkerLaneLimits {
                max_items: 2,
                max_bytes: 4096,
            },
            total_items: 4,
            total_bytes: 8192,
        }
    }

    fn point(source: &str, generation: u64, sequence: u64) -> PointValue {
        PointValue {
            value: Value::from(sequence),
            quality: PointQuality::Good,
            source_timestamp_ns: None,
            receive_timestamp_ns: 10,
            server_timestamp_ns: 11,
            source_id: source.to_owned(),
            generation,
            sequence,
            status_flags: 0,
            schema_version: POINT_VALUE_SCHEMA_VERSION,
        }
    }

    fn activate_test_binding(runtime: &mut StationRuntime) {
        use crate::control_sync::{BindingDescriptor, ProcessIdentity};
        use crate::session_auth::{
            create_supervisor_proof, verify_supervisor_proof, SessionContext,
        };

        let descriptor = BindingDescriptor {
            station_id: "site-a".into(),
            worker_id: "bacnet".into(),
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
    }

    #[test]
    fn unregister_releases_lane_queue_and_round_robin_budget() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker_with_point_allowlist(
            approval("worker-a"),
            "source-a",
            vec!["point-a".to_owned()],
        )
        .unwrap();
        hub.enqueue("worker-a", "point-a", point("source-a", 1, 1))
            .unwrap();
        let before = hub.stats();
        assert_eq!(before.queued_items, 1);
        assert!(before.queued_bytes > 0);
        assert_eq!(before.registered_workers, 1);
        assert_eq!(before.active_lanes, 1);

        hub.unregister_worker("worker-a").unwrap();
        let after = hub.stats();
        assert_eq!(after.queued_items, 0);
        assert_eq!(after.queued_bytes, 0);
        assert_eq!(after.registered_workers, 0);
        assert_eq!(after.active_lanes, 0);
        assert_eq!(
            hub.unregister_worker("worker-a"),
            Err(WorkerIngressError::UnknownWorker("worker-a".to_owned()))
        );
    }

    #[test]
    fn workers_require_explicit_registration_and_unique_identity() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        assert_eq!(
            hub.enqueue("bacnet-a", "p", point("bacnet-a", 1, 1)),
            Err(WorkerIngressError::UnknownWorker("bacnet-a".into()))
        );
        hub.register_worker(approval("bacnet-a"), "bacnet-a")
            .unwrap();
        assert_eq!(
            hub.register_worker(approval("bacnet-a"), "bacnet-a"),
            Err(WorkerIngressError::DuplicateWorker("bacnet-a".into()))
        );
    }

    #[test]
    fn registered_lane_retains_its_approved_protocol_profile() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        let approved = DriverAdmissionGate::evaluate(
            "bacnet-profile",
            DriverProtocol::BacnetIp,
            test_complete_evidence(),
        )
        .unwrap();
        hub.register_worker(approved, "source:bacnet").unwrap();
        assert_eq!(
            hub.worker_protocol("bacnet-profile"),
            Some(&DriverProtocol::BacnetIp)
        );
    }

    #[test]
    fn source_identity_is_bound_to_registered_worker() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet-worker"), "source:bacnet-site-a")
            .unwrap();
        assert!(matches!(
            hub.enqueue("bacnet-worker", "p", point("source:modbus-site-b", 1, 1)),
            Err(WorkerIngressError::SourceMismatch { .. })
        ));
    }

    #[test]
    fn each_worker_has_an_independent_item_budget() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        hub.register_worker(approval("modbus"), "modbus").unwrap();
        hub.enqueue("bacnet", "b1", point("bacnet", 1, 1)).unwrap();
        hub.enqueue("bacnet", "b2", point("bacnet", 1, 2)).unwrap();
        assert_eq!(
            hub.enqueue("bacnet", "b3", point("bacnet", 1, 3)),
            Err(WorkerIngressError::LaneFull)
        );
        hub.enqueue("modbus", "m1", point("modbus", 1, 1)).unwrap();
        assert_eq!(hub.lane_stats("modbus").unwrap().queued_items, 1);
    }

    #[test]
    fn batch_enqueue_is_atomic_when_per_worker_budget_is_exceeded() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        let batch = vec![
            WorkerPoint {
                point_id: "p1".into(),
                point: point("bacnet", 1, 1),
            },
            WorkerPoint {
                point_id: "p2".into(),
                point: point("bacnet", 1, 2),
            },
            WorkerPoint {
                point_id: "p3".into(),
                point: point("bacnet", 1, 3),
            },
        ];
        assert_eq!(
            hub.enqueue_batch("bacnet", batch),
            Err(WorkerIngressError::LaneFull)
        );
        assert_eq!(hub.stats().queued_items, 0);
        assert_eq!(hub.lane_stats("bacnet").unwrap().accepted, 0);
    }

    #[test]
    fn batch_enqueue_is_atomic_when_station_budget_is_exceeded() {
        let mut cfg = limits();
        cfg.total_items = 1;
        let mut hub = WorkerIngressHub::new(cfg).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        let batch = vec![
            WorkerPoint {
                point_id: "p1".into(),
                point: point("bacnet", 1, 1),
            },
            WorkerPoint {
                point_id: "p2".into(),
                point: point("bacnet", 1, 2),
            },
        ];
        assert_eq!(
            hub.enqueue_batch("bacnet", batch),
            Err(WorkerIngressError::GlobalBudgetFull)
        );
        assert_eq!(hub.stats().queued_items, 0);
        assert_eq!(hub.lane_stats("bacnet").unwrap().accepted, 0);
    }

    #[test]
    fn empty_batch_is_rejected_without_queue_mutation() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        assert_eq!(
            hub.enqueue_batch("bacnet", Vec::new()),
            Err(WorkerIngressError::EmptyBatch)
        );
        assert_eq!(hub.stats().queued_items, 0);
    }

    #[test]
    fn batch_enqueue_rejects_source_spoof_without_partial_acceptance() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        let batch = vec![
            WorkerPoint {
                point_id: "p1".into(),
                point: point("bacnet", 1, 1),
            },
            WorkerPoint {
                point_id: "p2".into(),
                point: point("modbus", 1, 2),
            },
        ];
        assert!(matches!(
            hub.enqueue_batch("bacnet", batch),
            Err(WorkerIngressError::SourceMismatch { .. })
        ));
        assert_eq!(hub.stats().queued_items, 0);
    }

    #[test]
    fn endpoint_arm_state_requires_active_binding_and_monotonic_rearm() {
        let mut runtime = StationRuntime::new("site-a", 42).unwrap();
        runtime.start().unwrap();
        activate_test_binding(&mut runtime);
        let first = runtime
            .active_worker_ingress_binding("bacnet", 101)
            .unwrap();

        let mut state = EndpointArmState::disarmed();
        assert_eq!(
            state.arm(&first, 1_100),
            Err(EndpointArmError::LeaseExpired)
        );
        assert_eq!(state.arm(&first, 101), Ok(true));
        assert!(state.is_armed_for(&first.endpoint_identity()));
        assert_eq!(state.arm(&first, 101), Ok(false));

        state.revoke();
        assert_eq!(
            state.arm(&first, 101),
            Err(EndpointArmError::RequiresExplicitRearm)
        );
        assert_eq!(
            state.rearm_for_new_session(&first, 101),
            Err(EndpointArmError::EpochNotAdvanced)
        );
    }

    #[test]
    fn endpoint_rearm_requires_new_epoch_session_and_process_identity() {
        let mut runtime = StationRuntime::new("site-a", 42).unwrap();
        runtime.start().unwrap();
        activate_test_binding(&mut runtime);
        let first = runtime
            .active_worker_ingress_binding("bacnet", 101)
            .unwrap();
        let mut state = EndpointArmState::disarmed();
        state.arm(&first, 101).unwrap();
        state.revoke();

        let mut next = first.clone();
        next.epoch = first.epoch() + 1;
        next.session_id = "session-8".to_owned();
        next.process_identity.start_token += 1;
        assert_eq!(state.rearm_for_new_session(&next, 101), Ok(true));
        assert!(state.is_armed_for(&next.endpoint_identity()));
        assert!(!state.is_armed_for(&first.endpoint_identity()));

        state.disarm();
        assert_eq!(
            state.arm(&next, 101),
            Err(EndpointArmError::RequiresExplicitRearm)
        );
        state.revoke();
        let mut reused_session = next.clone();
        reused_session.epoch += 1;
        reused_session.process_identity.start_token += 1;
        assert_eq!(
            state.rearm_for_new_session(&reused_session, 101),
            Err(EndpointArmError::SessionReused)
        );

        let mut process_reuse = EndpointArmState::disarmed();
        process_reuse.arm(&first, 101).unwrap();
        process_reuse.revoke();
        let mut same_process = first.clone();
        same_process.epoch += 1;
        same_process.session_id = "session-9".to_owned();
        assert_eq!(
            process_reuse.rearm_for_new_session(&same_process, 101),
            Err(EndpointArmError::ProcessIdentityReused)
        );
    }

    #[test]
    fn station_issued_opaque_binding_controls_trusted_batch_admission() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker_with_point_allowlist(
            approval("bacnet"),
            "bacnet",
            vec!["ahu.supply_temp".to_owned(), "ahu.return_temp".to_owned()],
        )
        .unwrap();
        let mut runtime = StationRuntime::new("site-a", 42).unwrap();
        runtime.start().unwrap();
        activate_test_binding(&mut runtime);

        let binding = runtime
            .active_worker_ingress_binding("bacnet", 101)
            .expect("Station Runtime must issue a token only for an ACTIVE live binding");
        assert_eq!(binding.worker_id(), "bacnet");
        assert_eq!(binding.station_id(), "site-a");
        assert_eq!(binding.driver_instance_id(), "bacnet-segment-a");
        assert_eq!(binding.artifact_id(), "artifact-42");
        assert_eq!(binding.session_id(), "session-7");
        assert_eq!(binding.lease_id(), "lease-7");
        let command_binding = binding.trusted_command_binding();
        assert_eq!(command_binding.worker_id, "bacnet");
        assert_eq!(command_binding.station_id, "site-a");
        assert_eq!(command_binding.driver_instance_id, "bacnet-segment-a");
        assert_eq!(command_binding.artifact_id, "artifact-42");
        assert_eq!(command_binding.lease_id, "lease-7");
        assert_eq!(command_binding.generation, 42);
        assert_eq!(command_binding.fencing_epoch, 7);
        assert_eq!(binding.generation(), 42);
        assert_eq!(binding.epoch(), 7);
        assert_eq!(binding.process_identity().pid, 1234);

        hub.enqueue_trusted_batch(
            &binding,
            vec![WorkerPoint {
                point_id: "ahu.supply_temp".into(),
                point: point("bacnet", 42, 1),
            }],
            100_000_000,
        )
        .unwrap();
        assert_eq!(hub.stats().queued_items, 1);
        assert_eq!(
            hub.publish_next(&mut runtime, 101),
            WorkerPublishOutcome::Published {
                worker_id: "bacnet".into()
            }
        );
        // The queue waited until 101 ms, but the accepted sample was received
        // at 100 ms. Publication must preserve the original receive time.
        assert_eq!(
            runtime.point_receive_monotonic_ns.get("ahu.supply_temp"),
            Some(&100_000_000)
        );

        let wrong_generation = vec![WorkerPoint {
            point_id: "ahu.return_temp".into(),
            point: point("bacnet", 43, 2),
        }];
        assert_eq!(
            hub.enqueue_trusted_batch(&binding, wrong_generation, 100_000_000),
            Err(WorkerIngressError::InvalidSessionBinding)
        );
        assert_eq!(hub.stats().queued_items, 0);

        let unauthorized_point = vec![WorkerPoint {
            point_id: "ahu.exhaust_temp".into(),
            point: point("bacnet", 42, 2),
        }];
        assert_eq!(
            hub.enqueue_trusted_batch(&binding, unauthorized_point, 100_000_000),
            Err(WorkerIngressError::PointNotAllowed(
                "ahu.exhaust_temp".into()
            ))
        );
        assert_eq!(hub.stats().queued_items, 0);
    }

    #[test]
    fn trusted_ingress_without_artifact_allowlist_is_rejected() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        let mut runtime = StationRuntime::new("site-a", 42).unwrap();
        runtime.start().unwrap();
        activate_test_binding(&mut runtime);
        let binding = runtime
            .active_worker_ingress_binding("bacnet", 101)
            .unwrap();
        assert_eq!(
            hub.enqueue_trusted_batch(
                &binding,
                vec![WorkerPoint {
                    point_id: "ahu.supply_temp".into(),
                    point: point("bacnet", 42, 1),
                }],
                100_000_000,
            ),
            Err(WorkerIngressError::MissingPointAllowlist)
        );
    }

    #[test]
    fn issued_ingress_binding_is_rechecked_for_lease_expiry_and_revoke() {
        let mut runtime = StationRuntime::new("site-a", 42).unwrap();
        runtime.start().unwrap();
        activate_test_binding(&mut runtime);
        let binding = runtime
            .active_worker_ingress_binding("bacnet", 101)
            .expect("active binding required");

        assert!(runtime.validate_worker_ingress_binding(&binding, 101));
        assert!(!runtime.validate_worker_ingress_binding(&binding, 1_100));

        runtime.control_bindings_mut().revoke("session-7").unwrap();
        assert!(
            !runtime.validate_worker_ingress_binding(&binding, 1_101),
            "a token issued before revoke must not authorize later frames"
        );
    }

    #[test]
    fn trusted_command_binding_cannot_be_forged_by_changing_lease_or_artifact() {
        let mut runtime = StationRuntime::new("site-a", 42).unwrap();
        runtime.start().unwrap();
        activate_test_binding(&mut runtime);
        let binding = runtime
            .active_worker_ingress_binding("bacnet", 101)
            .expect("active binding required");
        assert!(runtime.validate_worker_ingress_binding(&binding, 101));

        let mut wrong_lease = binding.clone();
        wrong_lease.lease_id = "lease-for-another-session".into();
        assert!(!runtime.validate_worker_ingress_binding(&wrong_lease, 101));

        let mut wrong_artifact = binding.clone();
        wrong_artifact.artifact_id = "unapproved-artifact".into();
        assert!(!runtime.validate_worker_ingress_binding(&wrong_artifact, 101));

        let mut wrong_driver = binding.clone();
        wrong_driver.driver_instance_id = "another-driver".into();
        assert!(!runtime.validate_worker_ingress_binding(&wrong_driver, 101));
    }

    #[test]
    fn bacnet_command_reservation_uses_only_the_live_supervisor_lease() {
        let path = std::env::temp_dir().join(format!(
            "avic-active-worker-command-{}-{}.jsonl",
            std::process::id(),
            902
        ));
        let _ = std::fs::remove_file(&path);
        let mut runtime = StationRuntime::new("site-a", 42).unwrap();
        runtime.attach_command_ledger(&path).unwrap();
        runtime.start().unwrap();
        activate_test_binding(&mut runtime);
        let binding = runtime
            .active_worker_ingress_binding("bacnet", 101)
            .expect("active binding required");
        let frame = CommandDispatchFrame {
            protocol_major: COMMAND_CHANNEL_MAJOR,
            protocol_minor: 0,
            command_id: "bacnet-cmd-lease-1".into(),
            correlation_id: "bacnet-corr-lease-1".into(),
            worker_id: "bacnet".into(),
            driver_instance_id: "bacnet-segment-a".into(),
            station_id: "site-a".into(),
            artifact_id: "artifact-42".into(),
            lease_id: "lease-7".into(),
            point_id: "ahu.supply_temp".into(),
            generation: 42,
            fencing_epoch: 7,
            deadline_monotonic_ns: 1_000_000_000,
            operation: ProtocolWrite::BacnetWriteProperty {
                device_instance: 1001,
                object_type: 2,
                object_instance: 7,
                property_id: 85,
                array_index: None,
                priority: 8,
                value: BacnetWriteValue::Real(22.5),
            },
        };

        let mut forged = binding.clone();
        forged.lease_id = "lease-forged".into();
        assert_eq!(
            runtime.reserve_command_from_active_worker(&frame, &forged, 101, 101_000_000,),
            Err(crate::station_runtime::RuntimeCommandLedgerError::WorkerBindingNotActive)
        );
        assert_eq!(
            runtime.reserve_command_from_active_worker(&frame, &binding, 101, 101_000_000,),
            Ok(1)
        );
        assert_eq!(runtime.command_reservation_count(), Some(1));
        drop(runtime);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn queued_trusted_batch_is_quarantined_after_session_revoke() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker_with_point_allowlist(
            approval("bacnet"),
            "bacnet",
            vec!["ahu.supply_temp".to_owned()],
        )
        .unwrap();
        let mut runtime = StationRuntime::new("site-a", 42).unwrap();
        runtime.start().unwrap();
        activate_test_binding(&mut runtime);

        let binding = runtime
            .active_worker_ingress_binding("bacnet", 101)
            .expect("active binding required");
        hub.enqueue_trusted_batch(
            &binding,
            vec![WorkerPoint {
                point_id: "ahu.supply_temp".into(),
                point: point("bacnet", 42, 1),
            }],
            100_000_000,
        )
        .unwrap();
        assert_eq!(hub.stats().queued_items, 1);

        // Model the restart fence winning the race after queue admission but
        // before Station Runtime drains the old session's queued sample.
        runtime.control_bindings_mut().revoke("session-7").unwrap();

        assert_eq!(
            hub.publish_next(&mut runtime, 102),
            WorkerPublishOutcome::Quarantined {
                worker_id: "bacnet".into(),
                error: PointPublishError::SessionNotAdmitted,
            }
        );
        assert!(runtime.point_snapshot("ahu.supply_temp").is_none());
        assert_eq!(hub.stats().queued_items, 0);
        assert_eq!(hub.stats().quarantined_items, 1);
        let quarantined = hub.take_quarantined().expect("revoked sample quarantined");
        assert_eq!(quarantined.worker_id, "bacnet");
        assert_eq!(quarantined.item.point_id, "ahu.supply_temp");
        assert_eq!(quarantined.reason, PointPublishError::SessionNotAdmitted);
    }

    #[test]
    fn bound_telemetry_is_published_only_for_active_matching_session() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker_with_point_allowlist(
            approval("bacnet"),
            "bacnet",
            vec!["ahu.supply_temp".to_owned()],
        )
        .unwrap();
        let mut runtime = StationRuntime::new("site-a", 42).unwrap();
        runtime.start().unwrap();
        activate_test_binding(&mut runtime);

        hub.enqueue_bound_batch(
            "bacnet",
            "session-7",
            7,
            vec![WorkerPoint {
                point_id: "ahu.supply_temp".into(),
                point: point("bacnet", 42, 1),
            }],
            100_000_000,
        )
        .unwrap();

        assert_eq!(
            hub.publish_next(&mut runtime, 101),
            WorkerPublishOutcome::Published {
                worker_id: "bacnet".into()
            }
        );
        assert_eq!(
            runtime.point_snapshot("ahu.supply_temp").unwrap().sequence,
            1
        );
        assert_eq!(
            runtime.point_receive_monotonic_ns.get("ahu.supply_temp"),
            Some(&100_000_000)
        );
    }

    #[test]
    fn bound_telemetry_is_rejected_after_lease_expiry() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker_with_point_allowlist(
            approval("bacnet"),
            "bacnet",
            vec!["ahu.supply_temp".to_owned()],
        )
        .unwrap();
        let mut runtime = StationRuntime::new("site-a", 42).unwrap();
        runtime.start().unwrap();
        activate_test_binding(&mut runtime);

        hub.enqueue_bound_batch(
            "bacnet",
            "session-7",
            7,
            vec![WorkerPoint {
                point_id: "ahu.supply_temp".into(),
                point: point("bacnet", 42, 1),
            }],
            100_000_000,
        )
        .unwrap();

        assert!(matches!(
            hub.publish_next(&mut runtime, 1_100),
            WorkerPublishOutcome::Quarantined {
                worker_id,
                error: PointPublishError::SessionNotAdmitted,
            } if worker_id == "bacnet"
        ));
        assert!(runtime.point_snapshot("ahu.supply_temp").is_none());
    }

    #[test]
    fn bound_enqueue_rejects_empty_session_or_zero_epoch() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        let batch = vec![WorkerPoint {
            point_id: "p1".into(),
            point: point("bacnet", 42, 1),
        }];
        assert_eq!(
            hub.enqueue_bound_batch("bacnet", "", 7, batch.clone(), 100_000_000),
            Err(WorkerIngressError::InvalidSessionBinding)
        );
        assert_eq!(
            hub.enqueue_bound_batch("bacnet", "session-7", 0, batch, 100_000_000),
            Err(WorkerIngressError::InvalidSessionBinding)
        );
        assert_eq!(hub.stats().queued_items, 0);
    }

    #[test]
    fn round_robin_prevents_busy_worker_from_monopolizing_runtime() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        hub.register_worker(approval("modbus"), "modbus").unwrap();
        hub.enqueue("bacnet", "b1", point("bacnet", 1, 1)).unwrap();
        hub.enqueue("bacnet", "b2", point("bacnet", 1, 2)).unwrap();
        hub.enqueue("modbus", "m1", point("modbus", 1, 1)).unwrap();
        let mut runtime = StationRuntime::new("site-a", 1).unwrap();
        runtime.start().unwrap();
        assert_eq!(
            hub.publish_next(&mut runtime, 100),
            WorkerPublishOutcome::Quarantined {
                worker_id: "bacnet".into(),
                error: PointPublishError::SessionNotAdmitted,
            }
        );
        assert_eq!(
            hub.publish_next(&mut runtime, 100),
            WorkerPublishOutcome::Quarantined {
                worker_id: "modbus".into(),
                error: PointPublishError::SessionNotAdmitted,
            }
        );
        assert_eq!(
            hub.publish_next(&mut runtime, 100),
            WorkerPublishOutcome::Quarantined {
                worker_id: "bacnet".into(),
                error: PointPublishError::SessionNotAdmitted,
            }
        );
    }

    #[test]
    fn rejected_head_does_not_block_another_workers_lane() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        hub.register_worker(approval("modbus"), "modbus").unwrap();
        hub.enqueue("bacnet", "b1", point("bacnet", 9, 1)).unwrap();
        hub.enqueue("modbus", "m1", point("modbus", 1, 1)).unwrap();
        let mut runtime = StationRuntime::new("site-a", 1).unwrap();
        runtime.start().unwrap();
        assert!(matches!(
            hub.publish_next(&mut runtime, 100),
            WorkerPublishOutcome::Quarantined {
                worker_id,
                error: PointPublishError::SessionNotAdmitted,
            } if worker_id == "bacnet"
        ));
        assert_eq!(hub.stats().queued_items, 1);
        assert_eq!(hub.stats().quarantined_items, 1);
        assert_eq!(
            hub.publish_next(&mut runtime, 100),
            WorkerPublishOutcome::Quarantined {
                worker_id: "modbus".into(),
                error: PointPublishError::SessionNotAdmitted,
            }
        );
        assert_eq!(hub.lane_stats("bacnet").unwrap().queued_items, 0);
        let quarantined = hub.take_quarantined().unwrap();
        assert_eq!(quarantined.worker_id, "bacnet");
        assert_eq!(quarantined.item.point_id, "b1");
        assert!(matches!(
            quarantined.reason,
            PointPublishError::SessionNotAdmitted
        ));
        assert_eq!(hub.stats().quarantined_items, 1);
    }

    #[test]
    fn unbound_telemetry_is_rejected_before_runtime_publication() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        hub.enqueue("bacnet", "p1", point("bacnet", 1, 1)).unwrap();
        let mut runtime = StationRuntime::new("site-a", 1).unwrap();
        assert_eq!(
            hub.publish_next(&mut runtime, 100),
            WorkerPublishOutcome::Quarantined {
                worker_id: "bacnet".into(),
                error: PointPublishError::SessionNotAdmitted,
            }
        );
        assert_eq!(hub.lane_stats("bacnet").unwrap().queued_items, 0);
        assert_eq!(hub.stats().quarantined_items, 1);
    }

    #[test]
    fn quarantine_capacity_fails_closed_without_dropping_the_rejected_sample() {
        let mut hub = WorkerIngressHub::new(limits()).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        let mut runtime = StationRuntime::new("site-a", 1).unwrap();
        runtime.start().unwrap();
        for sequence in 1..=MAX_QUARANTINE_ITEMS as u64 {
            hub.enqueue(
                "bacnet",
                format!("bad-{sequence}"),
                point("bacnet", 9, sequence),
            )
            .unwrap();
            assert!(matches!(
                hub.publish_next(&mut runtime, 100),
                WorkerPublishOutcome::Quarantined { .. }
            ));
        }
        hub.enqueue("bacnet", "still-bad", point("bacnet", 9, 2000))
            .unwrap();
        assert!(matches!(
            hub.publish_next(&mut runtime, 100),
            WorkerPublishOutcome::QuarantineFull { .. }
        ));
        assert_eq!(hub.lane_stats("bacnet").unwrap().queued_items, 1);
        assert_eq!(hub.stats().quarantined_items, MAX_QUARANTINE_ITEMS);
        assert_eq!(hub.stats().queued_items, 1);
    }

    #[test]
    fn global_budget_is_a_separate_station_wide_ceiling() {
        let mut cfg = limits();
        cfg.total_items = 1;
        let mut hub = WorkerIngressHub::new(cfg).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        hub.register_worker(approval("modbus"), "modbus").unwrap();
        hub.enqueue("bacnet", "b1", point("bacnet", 1, 1)).unwrap();
        assert_eq!(
            hub.enqueue("modbus", "m1", point("modbus", 1, 1)),
            Err(WorkerIngressError::GlobalBudgetFull)
        );
    }

    #[test]
    fn enforces_registered_worker_ceiling() {
        let mut cfg = limits();
        cfg.max_workers = 1;
        let mut hub = WorkerIngressHub::new(cfg).unwrap();
        hub.register_worker(approval("bacnet"), "bacnet").unwrap();
        assert_eq!(
            hub.register_worker(approval("modbus"), "modbus"),
            Err(WorkerIngressError::WorkerLimitReached)
        );
    }
    #[test]
    fn endpoint_activation_requires_exact_worker_artifact_runtime_and_live_lease() {
        let binding = TrustedWorkerIngressBinding {
            worker_id: "worker-test".into(),
            station_id: "station-test".into(),
            driver_instance_id: "driver-test".into(),
            artifact_id: "artifact-test".into(),
            session_id: "session-9".into(),
            lease_id: "lease-9".into(),
            generation: 17,
            epoch: 9,
            process_identity: ProcessIdentity {
                pid: 4321,
                start_token: 99,
                executable_sha256: "a".repeat(64),
            },
            lease_deadline_ms: 5_000,
        };
        assert_eq!(
            binding.validate_endpoint_activation("worker-test", 17, 9, 4_999),
            Ok(())
        );
        assert_eq!(
            binding.validate_endpoint_activation("other-worker", 17, 9, 4_999),
            Err(EndpointArmError::WorkerIdentityChanged)
        );
        assert_eq!(
            binding.validate_endpoint_activation("worker-test", 18, 9, 4_999),
            Err(EndpointArmError::ArtifactGenerationMismatch)
        );
        assert_eq!(
            binding.validate_endpoint_activation("worker-test", 17, 10, 4_999),
            Err(EndpointArmError::RuntimeGenerationMismatch)
        );
        assert_eq!(
            binding.validate_endpoint_activation("worker-test", 17, 9, 5_000),
            Err(EndpointArmError::LeaseExpired)
        );
    }
}

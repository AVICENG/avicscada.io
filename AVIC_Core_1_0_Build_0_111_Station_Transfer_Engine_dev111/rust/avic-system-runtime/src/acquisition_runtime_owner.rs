//! Single-writer owner for cyclic AVAQ acquisition dispatch and Point publication.
//!
//! Transport I/O remains outside this type. The platform adapter owns each
//! authenticated socket/pipe and publishes decoded channel events into the
//! bounded AcquisitionRuntimeIngress. This owner is called only by the
//! Station Runtime owner loop; it never waits for transport I/O.

use crate::acquisition_binding::{AcquisitionSessionIdentity, AuthenticatedAcquisitionBinding};
use crate::acquisition_channel::AcquisitionChannelEvent;
use crate::acquisition_contract::{
    AcquisitionContractError, AcquisitionOperation as WireOperation, AcquisitionOutcome,
    AcquisitionPointBinding, AcquisitionQuality, AcquisitionReadRequest,
    AcquisitionTransport as WireTransport, ACQUISITION_CONTRACT_ID, ACQUISITION_CONTRACT_MAJOR,
    ACQUISITION_CONTRACT_MINOR,
};
use crate::acquisition_runtime_queue::{
    AcquisitionRuntimeOwnerQueue, AcquisitionRuntimeQueueError,
};
use crate::acquisition_scheduler::{
    AcquisitionJob, AcquisitionOperation, AcquisitionScheduler, AcquisitionSchedulerError,
    AcquisitionTask, AcquisitionTransport,
};
use crate::station_runtime::{
    PointPublishError, PointQuality, PointValue, StationRuntime, POINT_VALUE_SCHEMA_VERSION,
};
use crate::worker_ingress::TrustedWorkerIngressBinding;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionRuntimeOwnerError {
    InvalidIdentity,
    SessionNotInstalled,
    SessionIdentityMismatch,
    ControlBindingRejected,
    UnknownTask,
    InvalidPointBindings,
    CorrelationIdExhausted,
    TimestampOverflow,
    ClockUnavailable,
    InvalidTimeout,
    DispatchQueueFull,
    DispatchQueueClosed,
    Scheduler(AcquisitionSchedulerError),
    Queue(AcquisitionRuntimeQueueError),
    Point(PointPublishError),
    Contract(AcquisitionContractError),
}

impl From<AcquisitionSchedulerError> for AcquisitionRuntimeOwnerError {
    fn from(value: AcquisitionSchedulerError) -> Self {
        Self::Scheduler(value)
    }
}

impl From<AcquisitionRuntimeQueueError> for AcquisitionRuntimeOwnerError {
    fn from(value: AcquisitionRuntimeQueueError) -> Self {
        Self::Queue(value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AcquisitionDispatchRequest {
    pub worker_id: String,
    pub task_id: String,
    pub dispatch_sequence: u64,
    pub correlation_id: u64,
    /// Typed request; the platform transport owns AVAQ framing and socket/pipe I/O.
    pub request: AcquisitionReadRequest,
}

#[derive(Clone, Debug)]
struct RegisteredAcquisitionTask {
    point_bindings: Vec<AcquisitionPointBinding>,
}

struct WorkerAcquisitionSession {
    identity: AcquisitionSessionIdentity,
    control_binding: TrustedWorkerIngressBinding,
    acquisition_binding: AuthenticatedAcquisitionBinding,
}

/// One Station Runtime's acquisition owner. It owns the scheduler, task
/// bindings, authenticated session identities and bounded event receiver.
/// Construct and call it on the same single-writer owner thread as StationRuntime.
pub(crate) struct AcquisitionRuntimeOwner {
    station_id: String,
    generation: u64,
    scheduler: AcquisitionScheduler,
    queue: AcquisitionRuntimeOwnerQueue,
    tasks: BTreeMap<String, RegisteredAcquisitionTask>,
    sessions: BTreeMap<String, WorkerAcquisitionSession>,
    next_correlation_id: u64,
    in_flight: BTreeMap<String, AcquisitionReadRequest>,
}

impl AcquisitionRuntimeOwner {
    pub(crate) fn new(
        station_id: impl Into<String>,
        generation: u64,
        queue: AcquisitionRuntimeOwnerQueue,
    ) -> Result<Self, AcquisitionRuntimeOwnerError> {
        let station_id = station_id.into();
        if station_id.trim().is_empty()
            || generation == 0
            || station_id.len() > 128
            || !station_id.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(AcquisitionRuntimeOwnerError::InvalidIdentity);
        }
        let scheduler = AcquisitionScheduler::new(station_id.clone(), generation)?;
        Ok(Self {
            station_id,
            generation,
            scheduler,
            queue,
            tasks: BTreeMap::new(),
            sessions: BTreeMap::new(),
            next_correlation_id: 1,
            in_flight: BTreeMap::new(),
        })
    }

    /// Install a Worker session only after the platform transport authenticated the
    /// OS peer and Station Runtime issued a live control-plane binding.
    pub(crate) fn install_worker_session(
        &mut self,
        runtime: &mut StationRuntime,
        acquisition_binding: AuthenticatedAcquisitionBinding,
        control_binding: TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<(), AcquisitionRuntimeOwnerError> {
        let identity = acquisition_binding.identity().clone();
        if identity.station_id != self.station_id
            || identity.artifact_id.trim().is_empty()
            || identity.generation != self.generation
            || identity.worker_id != control_binding.worker_id()
            || identity.driver_instance_id != control_binding.driver_instance_id()
            || identity.artifact_id != control_binding.artifact_id()
            || identity.worker_session_id != control_binding.session_id()
            || identity.generation != control_binding.generation()
            || identity.worker_epoch != control_binding.epoch()
            || runtime.station_id() != self.station_id
            || runtime.generation() != self.generation
            || !runtime.validate_worker_ingress_binding(&control_binding, now_monotonic_ms)
        {
            return Err(AcquisitionRuntimeOwnerError::ControlBindingRejected);
        }

        if let Some(previous) = self.sessions.get(&identity.worker_id) {
            if identity.worker_epoch <= previous.identity.worker_epoch
                || identity.worker_session_id == previous.identity.worker_session_id
            {
                return Err(AcquisitionRuntimeOwnerError::SessionIdentityMismatch);
            }
            self.scheduler.replace_worker_session(
                &identity.worker_id,
                identity.worker_epoch,
                &identity.worker_session_id,
            )?;
        }

        self.sessions.insert(
            identity.worker_id.clone(),
            WorkerAcquisitionSession {
                identity,
                control_binding,
                acquisition_binding,
            },
        );
        Ok(())
    }

    /// Register scheduler work together with the exact decoder-to-Point
    /// mapping compiled from the signed Station Artifact. No decoder IDs or
    /// Point IDs are inferred from protocol responses.
    pub(crate) fn register_task(
        &mut self,
        task: AcquisitionTask,
        point_bindings: Vec<AcquisitionPointBinding>,
    ) -> Result<(), AcquisitionRuntimeOwnerError> {
        let session = self
            .sessions
            .get(&task.worker_id)
            .ok_or(AcquisitionRuntimeOwnerError::SessionNotInstalled)?;
        if task.driver_instance_id != session.identity.driver_instance_id
            || task.worker_epoch != session.identity.worker_epoch
            || task.worker_session_id != session.identity.worker_session_id
        {
            return Err(AcquisitionRuntimeOwnerError::SessionIdentityMismatch);
        }
        if point_bindings.len() != task.point_ids.len() {
            return Err(AcquisitionRuntimeOwnerError::InvalidPointBindings);
        }
        let mut ids: Vec<&str> = point_bindings
            .iter()
            .map(|binding| binding.point_id.as_str())
            .collect();
        ids.sort_unstable();
        let mut expected: Vec<&str> = task.point_ids.iter().map(String::as_str).collect();
        expected.sort_unstable();
        let mut value_indices = BTreeSet::new();
        let invalid_encoding = point_bindings.iter().any(|binding| {
            binding.value_encoding.trim().is_empty()
                || binding.value_encoding.len() > 128
                || !binding
                    .value_encoding
                    .bytes()
                    .all(|byte| byte.is_ascii_graphic())
                || !value_indices.insert(binding.value_index)
        });
        let invalid_index = match &task.operation {
            AcquisitionOperation::ModbusRead { count, .. } => point_bindings
                .iter()
                .any(|binding| binding.value_index >= *count),
            AcquisitionOperation::BacnetReadProperty { .. } => {
                point_bindings.len() != 1
                    || point_bindings
                        .iter()
                        .any(|binding| binding.value_index != 0)
            }
        };
        if ids != expected || invalid_encoding || invalid_index {
            return Err(AcquisitionRuntimeOwnerError::InvalidPointBindings);
        }
        let task_id = task.task_id.clone();
        self.scheduler.register(task)?;
        self.tasks
            .insert(task_id, RegisteredAcquisitionTask { point_bindings });
        Ok(())
    }

    /// Poll due jobs and create typed AVAQ requests. The caller passes each
    /// request to the matching authenticated platform connection, which owns
    /// frame sequencing and bounded socket/pipe I/O. issued_at_ns must use the
    /// same monotonic clock domain as the Worker-side deadline validation.
    pub(crate) fn poll_dispatch(
        &mut self,
        runtime: &mut StationRuntime,
        now: Instant,
        now_monotonic_ms: u64,
        issued_at_ns: u64,
        max_jobs: usize,
    ) -> Result<Vec<AcquisitionDispatchRequest>, AcquisitionRuntimeOwnerError> {
        let jobs = self.scheduler.poll(now, max_jobs)?;
        let mut frames = Vec::with_capacity(jobs.len());
        for job in jobs {
            let correlation_id = self.next_correlation_id;
            self.next_correlation_id = self
                .next_correlation_id
                .checked_add(1)
                .ok_or(AcquisitionRuntimeOwnerError::CorrelationIdExhausted)?;
            let timeout_ns = u64::try_from(job.timeout.as_nanos())
                .map_err(|_| AcquisitionRuntimeOwnerError::TimestampOverflow)?;
            let deadline_ns = issued_at_ns
                .checked_add(timeout_ns)
                .ok_or(AcquisitionRuntimeOwnerError::TimestampOverflow)?;
            let timeout_ms = u32::try_from(job.timeout.as_millis())
                .map_err(|_| AcquisitionRuntimeOwnerError::InvalidTimeout)?;
            if timeout_ms == 0 {
                return Err(AcquisitionRuntimeOwnerError::InvalidTimeout);
            }
            let session = self
                .sessions
                .get(&job.worker_id)
                .ok_or(AcquisitionRuntimeOwnerError::SessionNotInstalled)?;
            let task = self
                .tasks
                .get(&job.task_id)
                .ok_or(AcquisitionRuntimeOwnerError::UnknownTask)?;
            let request = request_from_job(
                &job,
                session.identity.artifact_id.clone(),
                correlation_id,
                issued_at_ns,
                deadline_ns,
                timeout_ms,
                task.point_bindings.clone(),
            );
            if let Err(error) = request.validate() {
                self.scheduler
                    .complete(&job.task_id, job.dispatch_sequence)?;
                return Err(AcquisitionRuntimeOwnerError::Contract(error));
            }
            if session.identity.worker_epoch != job.epoch
                || session.identity.worker_session_id != job.worker_session_id
                || session.identity.generation != job.generation
                || !runtime
                    .validate_worker_ingress_binding(&session.control_binding, now_monotonic_ms)
            {
                self.scheduler.complete(&job.task_id, job.dispatch_sequence)?;
                return Err(AcquisitionRuntimeOwnerError::ControlBindingRejected);
            }
            if self.in_flight.contains_key(&job.worker_id) {
                self.scheduler.complete(&job.task_id, job.dispatch_sequence)?;
                return Err(AcquisitionRuntimeOwnerError::SessionIdentityMismatch);
            }
            self.in_flight
                .insert(job.worker_id.clone(), request.clone());
            frames.push(AcquisitionDispatchRequest {
                worker_id: job.worker_id,
                task_id: job.task_id,
                dispatch_sequence: job.dispatch_sequence,
                correlation_id,
                request,
            });
        }
        Ok(frames)
    }

    /// Cancel a dispatch that could not enter the bounded platform
    /// transport queue. The scheduler slot is released so the task can retry
    /// on its next due interval; this is not a Worker protocol response.
    pub(crate) fn cancel_dispatch(
        &mut self,
        worker_id: &str,
        task_id: &str,
        dispatch_sequence: u64,
    ) -> Result<(), AcquisitionRuntimeOwnerError> {
        let request = self
            .in_flight
            .get(worker_id)
            .ok_or(AcquisitionRuntimeOwnerError::SessionIdentityMismatch)?;
        if request.task_id != task_id || request.dispatch_sequence != dispatch_sequence {
            return Err(AcquisitionRuntimeOwnerError::SessionIdentityMismatch);
        }
        self.scheduler.complete(task_id, dispatch_sequence)?;
        self.in_flight.remove(worker_id);
        Ok(())
    }

    /// Drain and apply at most max_events. ReadResult is the only event that
    /// updates Point values; receipts and protocol-layer responses are metadata.
    pub(crate) fn process_pending(
        &mut self,
        runtime: &mut StationRuntime,
        now_monotonic_ms: u64,
        now_unix_ns: u64,
        max_events: usize,
    ) -> Result<usize, AcquisitionRuntimeOwnerError> {
        if max_events == 0 || max_events > 1_024 {
            return Err(AcquisitionRuntimeOwnerError::Queue(
                AcquisitionRuntimeQueueError::InvalidDrainBudget,
            ));
        }
        let mut processed = 0usize;
        while processed < max_events {
            let Some(queued) = self.queue.try_pop()? else {
                break;
            };
            let session = self
                .sessions
                .get(&queued.identity.worker_id)
                .ok_or(AcquisitionRuntimeOwnerError::SessionNotInstalled)?;
            if session.identity != queued.identity
                || session.identity.station_id != runtime.station_id()
                || session.identity.generation != runtime.generation()
                || !runtime
                    .validate_worker_ingress_binding(&session.control_binding, now_monotonic_ms)
            {
                return Err(AcquisitionRuntimeOwnerError::ControlBindingRejected);
            }

            match queued.event {
                AcquisitionChannelEvent::DispatchAccepted(receipt) => {
                    let request = self
                        .in_flight
                        .get(&queued.identity.worker_id)
                        .ok_or(AcquisitionRuntimeOwnerError::SessionIdentityMismatch)?;
                    receipt
                        .validate_for(request)
                        .map_err(AcquisitionRuntimeOwnerError::Contract)?;
                    self.validate_event_fence(
                        &queued.identity,
                        &receipt.station_id,
                        &receipt.worker_id,
                        &receipt.driver_instance_id,
                        &receipt.artifact_id,
                        receipt.generation,
                        &receipt.worker_epoch,
                        &receipt.worker_session_id,
                        &receipt.task_id,
                        receipt.dispatch_sequence,
                        receipt.correlation_id,
                    )?;
                }
                AcquisitionChannelEvent::ProtocolResponse(response) => {
                    let request = self
                        .in_flight
                        .get(&queued.identity.worker_id)
                        .ok_or(AcquisitionRuntimeOwnerError::SessionIdentityMismatch)?;
                    response
                        .validate_for(request)
                        .map_err(AcquisitionRuntimeOwnerError::Contract)?;
                    self.validate_event_fence(
                        &queued.identity,
                        &response.station_id,
                        &response.worker_id,
                        &response.driver_instance_id,
                        &response.artifact_id,
                        response.generation,
                        &response.worker_epoch,
                        &response.worker_session_id,
                        &response.task_id,
                        response.dispatch_sequence,
                        response.correlation_id,
                    )?;
                }
                AcquisitionChannelEvent::DispatchRejected(nack) => {
                    let request = self.in_flight.get(&queued.identity.worker_id)
                        .ok_or(AcquisitionRuntimeOwnerError::SessionIdentityMismatch)?;
                    nack.validate_for(request)
                        .map_err(AcquisitionRuntimeOwnerError::Contract)?;
                    self.validate_event_fence(
                        &queued.identity,
                        &nack.station_id,
                        &nack.worker_id,
                        &nack.driver_instance_id,
                        &nack.artifact_id,
                        nack.generation,
                        &nack.worker_epoch,
                        &nack.worker_session_id,
                        &nack.task_id,
                        nack.dispatch_sequence,
                        nack.correlation_id,
                    )?;
                    self.scheduler
                        .complete(&nack.task_id, nack.dispatch_sequence)?;
                    self.in_flight.remove(&queued.identity.worker_id);
                }
                AcquisitionChannelEvent::ReadResult(result) => {
                    let request = self.in_flight.get(&queued.identity.worker_id)
                        .ok_or(AcquisitionRuntimeOwnerError::SessionIdentityMismatch)?;
                    result
                        .validate_for(request)
                        .map_err(AcquisitionRuntimeOwnerError::Contract)?;
                    self.validate_event_fence(
                        &queued.identity,
                        &result.station_id,
                        &result.worker_id,
                        &result.driver_instance_id,
                        &result.artifact_id,
                        result.generation,
                        &result.worker_epoch,
                        &result.worker_session_id,
                        &result.task_id,
                        result.dispatch_sequence,
                        result.correlation_id,
                    )?;
                    if result.station_id != self.station_id
                        || result.driver_instance_id != queued.identity.driver_instance_id
                    {
                        return Err(AcquisitionRuntimeOwnerError::SessionIdentityMismatch);
                    }
                    let task = self
                        .tasks
                        .get(&result.task_id)
                        .ok_or(AcquisitionRuntimeOwnerError::UnknownTask)?;
                    let expected: Vec<&str> = task
                        .point_bindings
                        .iter()
                        .map(|binding| binding.point_id.as_str())
                        .collect();
                    if result
                        .results
                        .iter()
                        .any(|value| !expected.contains(&value.point_id.as_str()))
                    {
                        return Err(AcquisitionRuntimeOwnerError::InvalidPointBindings);
                    }

                    match result.outcome {
                        AcquisitionOutcome::Success | AcquisitionOutcome::Partial => {
                            for value in &result.results {
                                let point = PointValue {
                                    value: value.value.clone(),
                                    quality: point_quality(value.quality),
                                    source_timestamp_ns: value.source_timestamp_ns,
                                    receive_timestamp_ns: now_unix_ns,
                                    server_timestamp_ns: now_unix_ns,
                                    source_id: format!(
                                        "worker:{}:{}",
                                        queued.identity.worker_id,
                                        queued.identity.driver_instance_id
                                    ),
                                    generation: self.generation,
                                    sequence: next_point_sequence(runtime, &value.point_id),
                                    status_flags: 0,
                                    schema_version: POINT_VALUE_SCHEMA_VERSION,
                                };
                                runtime
                                    .publish_point_from_binding(
                                        session.control_binding.session_id(),
                                        &queued.identity.worker_id,
                                        queued.identity.worker_epoch,
                                        now_monotonic_ms,
                                        value.point_id.clone(),
                                        point,
                                    )
                                    .map_err(AcquisitionRuntimeOwnerError::Point)?;
                            }
                            if result.outcome == AcquisitionOutcome::Partial {
                                let present: Vec<&str> = result
                                    .results
                                    .iter()
                                    .map(|value| value.point_id.as_str())
                                    .collect();
                                for point_id in &expected {
                                    if !present.contains(point_id) {
                                        publish_quality_only(
                                            runtime,
                                            session,
                                            &queued.identity,
                                            point_id,
                                            PointQuality::Uncertain,
                                            now_monotonic_ms,
                                            now_unix_ns,
                                        )?;
                                    }
                                }
                            }
                        }
                        AcquisitionOutcome::Timeout => {
                            publish_task_quality(
                                runtime,
                                session,
                                &queued.identity,
                                &expected,
                                PointQuality::CommLost,
                                now_monotonic_ms,
                                now_unix_ns,
                            )?;
                        }
                        AcquisitionOutcome::ProtocolError | AcquisitionOutcome::Unsupported => {
                            publish_task_quality(
                                runtime,
                                session,
                                &queued.identity,
                                &expected,
                                PointQuality::Bad,
                                now_monotonic_ms,
                                now_unix_ns,
                            )?;
                        }
                        AcquisitionOutcome::Cancelled => {
                            publish_task_quality(
                                runtime,
                                session,
                                &queued.identity,
                                &expected,
                                PointQuality::Uncertain,
                                now_monotonic_ms,
                                now_unix_ns,
                            )?;
                        }
                    }
                    self.scheduler
                        .complete(&result.task_id, result.dispatch_sequence)?;
                    self.in_flight.remove(&queued.identity.worker_id);
                }
            }
            processed += 1;
        }
        Ok(processed)
    }

    /// Convert scheduler deadline expiry into explicit CommLost quality while
    /// the old control lease remains valid. Scheduler quarantines the Worker
    /// until a newer authenticated Epoch and Session ID are installed.
    pub(crate) fn expire_overdue(
        &mut self,
        runtime: &mut StationRuntime,
        now: Instant,
        now_monotonic_ms: u64,
        now_unix_ns: u64,
    ) -> Result<usize, AcquisitionRuntimeOwnerError> {
        let expired = self.scheduler.expire_overdue(now);
        let mut updated = 0usize;
        for item in expired {
            let session = self
                .sessions
                .get(&item.worker_id)
                .ok_or(AcquisitionRuntimeOwnerError::SessionNotInstalled)?;
            if !runtime.validate_worker_ingress_binding(&session.control_binding, now_monotonic_ms)
            {
                return Err(AcquisitionRuntimeOwnerError::ControlBindingRejected);
            }
            self.in_flight.remove(&item.worker_id);
            for point_id in &item.point_ids {
                publish_quality_only(
                    runtime,
                    session,
                    &session.identity,
                    point_id,
                    PointQuality::CommLost,
                    now_monotonic_ms,
                    now_unix_ns,
                )?;
                updated += 1;
            }
        }
        Ok(updated)
    }

    fn validate_event_fence(
        &self,
        identity: &AcquisitionSessionIdentity,
        station_id: &str,
        worker_id: &str,
        driver_instance_id: &str,
        artifact_id: &str,
        generation: u64,
        epoch: &u64,
        session_id: &str,
        task_id: &str,
        dispatch_sequence: u64,
        correlation_id: u64,
    ) -> Result<(), AcquisitionRuntimeOwnerError> {
        let Some(request) = self.in_flight.get(&identity.worker_id) else {
            return Err(AcquisitionRuntimeOwnerError::SessionIdentityMismatch);
        };
        if station_id != self.station_id
            || worker_id != identity.worker_id
            || driver_instance_id != identity.driver_instance_id
            || artifact_id != identity.artifact_id
            || generation != self.generation
            || *epoch != identity.worker_epoch
            || session_id != identity.worker_session_id
            || request.station_id != station_id
            || request.worker_id != worker_id
            || request.driver_instance_id != driver_instance_id
            || request.artifact_id != identity.artifact_id
            || request.generation != generation
            || request.worker_epoch != *epoch
            || request.worker_session_id != session_id
            || request.task_id != task_id
            || request.dispatch_sequence != dispatch_sequence
            || request.correlation_id != correlation_id
        {
            return Err(AcquisitionRuntimeOwnerError::SessionIdentityMismatch);
        }
        Ok(())
    }

    /// Clone the pinned acquisition identity for the authenticated transport
    /// adapter. It is used only to stamp events entering the bounded queue.
    pub(crate) fn acquisition_binding(&self, worker_id: &str) -> Option<AuthenticatedAcquisitionBinding> {
        self.sessions
            .get(worker_id)
            .map(|session| session.acquisition_binding.clone())
    }

    pub(crate) fn scheduler(&self) -> &AcquisitionScheduler {
        &self.scheduler
    }
}

fn request_from_job(
    job: &AcquisitionJob,
    artifact_id: String,
    correlation_id: u64,
    issued_at_ns: u64,
    deadline_ns: u64,
    timeout_ms: u32,
    point_bindings: Vec<AcquisitionPointBinding>,
) -> AcquisitionReadRequest {
    AcquisitionReadRequest {
        contract: ACQUISITION_CONTRACT_ID.to_owned(),
        major_version: ACQUISITION_CONTRACT_MAJOR,
        minor_version: ACQUISITION_CONTRACT_MINOR,
        station_id: job.station_id.clone(),
        artifact_id,
        generation: job.generation,
        worker_id: job.worker_id.clone(),
        driver_instance_id: job.driver_instance_id.clone(),
        worker_epoch: job.epoch,
        worker_session_id: job.worker_session_id.clone(),
        task_id: job.task_id.clone(),
        dispatch_sequence: job.dispatch_sequence,
        correlation_id,
        transport: match job.transport {
            AcquisitionTransport::BacnetIp => WireTransport::BacnetIp,
            AcquisitionTransport::BacnetMstp => WireTransport::BacnetMstp,
            AcquisitionTransport::ModbusTcp => WireTransport::ModbusTcp,
            AcquisitionTransport::ModbusRtu => WireTransport::ModbusRtu,
        },
        operation: match &job.operation {
            AcquisitionOperation::ModbusRead {
                unit_id,
                function,
                address,
                count,
            } => WireOperation::ModbusRead {
                    unit_id: *unit_id,
                    function: *function,
                    address: *address,
                    count: *count,
                },
            AcquisitionOperation::BacnetReadProperty {
                device_instance,
                object_type,
                object_instance,
                property_id,
                array_index,
            } => WireOperation::BacnetReadProperty {
                device_instance: *device_instance,
                object_type: *object_type,
                object_instance: *object_instance,
                property_id: *property_id,
                array_index: *array_index,
            },
        },
        point_bindings,
        issued_at_ns,
        deadline_ns,
        timeout_ms,
    }
}

fn point_quality(quality: AcquisitionQuality) -> PointQuality {
    match quality {
        AcquisitionQuality::Good => PointQuality::Good,
        AcquisitionQuality::Uncertain => PointQuality::Uncertain,
        AcquisitionQuality::Bad => PointQuality::Bad,
        AcquisitionQuality::CommLost => PointQuality::CommLost,
    }
}

fn next_point_sequence(runtime: &StationRuntime, point_id: &str) -> u64 {
    runtime
        .point_snapshot(point_id)
        .map(|point| point.sequence.saturating_add(1))
        .unwrap_or(1)
}

fn publish_quality_only(
    runtime: &mut StationRuntime,
    session: &WorkerAcquisitionSession,
    identity: &AcquisitionSessionIdentity,
    point_id: &str,
    quality: PointQuality,
    now_monotonic_ms: u64,
    now_unix_ns: u64,
) -> Result<(), AcquisitionRuntimeOwnerError> {
    let point = PointValue {
        value: runtime
            .point_snapshot(point_id)
            .map(|current| current.value)
            .unwrap_or(Value::Null),
        quality,
        source_timestamp_ns: None,
        receive_timestamp_ns: now_unix_ns,
        server_timestamp_ns: now_unix_ns,
        source_id: format!(
            "worker:{}:{}",
            identity.worker_id, identity.driver_instance_id
        ),
        generation: identity.generation,
        sequence: next_point_sequence(runtime, point_id),
        status_flags: 0,
        schema_version: POINT_VALUE_SCHEMA_VERSION,
    };
    runtime
        .publish_point_from_binding(
            session.control_binding.session_id(),
            &identity.worker_id,
            identity.worker_epoch,
            now_monotonic_ms,
            point_id.to_owned(),
            point,
        )
        .map_err(AcquisitionRuntimeOwnerError::Point)
}

fn publish_task_quality(
    runtime: &mut StationRuntime,
    session: &WorkerAcquisitionSession,
    identity: &AcquisitionSessionIdentity,
    point_ids: &[&str],
    quality: PointQuality,
    now_monotonic_ms: u64,
    now_unix_ns: u64,
) -> Result<(), AcquisitionRuntimeOwnerError> {
    for point_id in point_ids {
        publish_quality_only(
            runtime,
            session,
            identity,
            point_id,
            quality,
            now_monotonic_ms,
            now_unix_ns,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_request_keeps_task_sequence_and_independent_correlation() {
        let job = AcquisitionJob {
            station_id: "station-a".into(),
            generation: 7,
            epoch: 3,
            task_id: "task-a".into(),
            worker_id: "worker-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_session_id: "session-a".into(),
            transport: AcquisitionTransport::ModbusTcp,
            point_ids: vec!["point-a".into()],
            operation: AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 100,
                count: 1,
            },
            dispatch_sequence: 12,
            timeout: std::time::Duration::from_secs(1),
            deadline: Instant::now() + std::time::Duration::from_secs(1),
        };
        let request = request_from_job(
            &job,
            "artifact-a".into(),
            99,
            1_000,
            1_000_001_000,
            1_000,
            vec![AcquisitionPointBinding {
                point_id: "point-a".into(),
                value_index: 0,
                value_encoding: "modbus.uint16".into(),
            }],
        );
        assert_eq!(request.dispatch_sequence, 12);
        assert_eq!(request.correlation_id, 99);
        assert_eq!(request.artifact_id, "artifact-a");
    }

    #[test]
    fn acquisition_quality_maps_without_promoting_bad_values() {
        assert_eq!(point_quality(AcquisitionQuality::Good), PointQuality::Good);
        assert_eq!(
            point_quality(AcquisitionQuality::Uncertain),
            PointQuality::Uncertain
        );
        assert_eq!(point_quality(AcquisitionQuality::Bad), PointQuality::Bad);
        assert_eq!(
            point_quality(AcquisitionQuality::CommLost),
            PointQuality::CommLost
        );
    }

    #[test]
    fn owner_event_fence_requires_exact_inflight_task_sequence_and_correlation() {
        let (_ingress, queue) =
            crate::acquisition_runtime_queue::AcquisitionRuntimeIngress::bounded(1).unwrap();
        let mut owner = AcquisitionRuntimeOwner::new("station-a", 7, queue).unwrap();
        let identity = AcquisitionSessionIdentity {
            station_id: "station-a".into(),
            artifact_id: "artifact-a".into(),
            generation: 7,
            worker_id: "worker-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_epoch: 3,
            worker_session_id: "session-a".into(),
        };
        let job = AcquisitionJob {
            station_id: "station-a".into(),
            generation: 7,
            epoch: 3,
            task_id: "task-a".into(),
            worker_id: "worker-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_session_id: "session-a".into(),
            transport: AcquisitionTransport::ModbusTcp,
            point_ids: vec!["point-a".into()],
            operation: AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 100,
                count: 1,
            },
            dispatch_sequence: 12,
            timeout: std::time::Duration::from_secs(1),
            deadline: Instant::now() + std::time::Duration::from_secs(1),
        };
        let request = request_from_job(
            &job,
            "artifact-a".into(),
            99,
            1_000,
            1_000_001_000,
            1_000,
            vec![AcquisitionPointBinding {
                point_id: "point-a".into(),
                value_index: 0,
                value_encoding: "modbus.uint16".into(),
            }],
        );
        owner.in_flight.insert("worker-a".into(), request);
        assert!(owner
            .validate_event_fence(
                &identity,
                "station-a",
                "worker-a",
                "driver-a",
                "artifact-a",
                7,
                &3,
                "session-a",
                "task-a",
                12,
                99,
            )
            .is_ok());
        assert_eq!(
            owner.validate_event_fence(
                &identity,
                "station-a",
                "worker-a",
                "driver-a",
                "artifact-a",
                7,
                &3,
                "session-a",
                "task-a",
                12,
                100,
            ),
            Err(AcquisitionRuntimeOwnerError::SessionIdentityMismatch),
        );
    }
}

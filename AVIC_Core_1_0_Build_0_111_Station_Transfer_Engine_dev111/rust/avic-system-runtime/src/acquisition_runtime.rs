//! Host-side acquisition coordinator.
//!
//! The Station plan is authenticated against the verified artifact before tasks
//! enter the scheduler. Only a live ACTIVE binding can materialize those tasks.
//! Dispatch is deliberately one-at-a-time because WorkerSupervisor owns the
//! synchronous IPC stream; telemetry publication remains on the independent,
//! authenticated Station Data Plane path.

use crate::acquisition_dispatch::{AcquisitionDispatch, AcquisitionReadOutcome, WorkerReadProfile};
use crate::acquisition_plan::{
    authenticate_and_parse_station_acquisition_plan_v1, AcquisitionPlanAuthenticationError,
};
use crate::acquisition_scheduler::{
    AcquisitionJob, AcquisitionScheduler, AcquisitionSchedulerError,
};
use crate::host_control::ResolvedPointManifest;
use crate::station_artifact_resolver::TrustStoreConfig;
use crate::worker_ingress::TrustedWorkerIngressBinding;
use crate::WorkerSupervisor;
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Debug)]
pub enum AcquisitionRuntimeError {
    Authentication(AcquisitionPlanAuthenticationError),
    Scheduler(AcquisitionSchedulerError),
    BindingMismatch,
    NoTasksForBinding,
    ProfileUnavailable,
    Dispatch(String),
    SupervisorStop(String),
}

impl From<AcquisitionPlanAuthenticationError> for AcquisitionRuntimeError {
    fn from(value: AcquisitionPlanAuthenticationError) -> Self {
        Self::Authentication(value)
    }
}

impl From<AcquisitionSchedulerError> for AcquisitionRuntimeError {
    fn from(value: AcquisitionSchedulerError) -> Self {
        Self::Scheduler(value)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AcquisitionCycleReport {
    pub task_id: Option<String>,
    pub worker_id: Option<String>,
    pub read_completed: bool,
    pub device_error: bool,
    pub worker_faulted: bool,
    pub published_point_values: usize,
}

/// One Station's bounded acquisition scheduler and its currently authenticated
/// Worker bindings. It does not own StationRuntime or WorkerIngressHub.
pub struct StationAcquisitionRuntime {
    scheduler: AcquisitionScheduler,
    bindings: BTreeMap<String, TrustedWorkerIngressBinding>,
}

impl StationAcquisitionRuntime {
    pub fn new(
        station_id: impl Into<String>,
        artifact_generation: u64,
    ) -> Result<Self, AcquisitionRuntimeError> {
        Ok(Self {
            scheduler: AcquisitionScheduler::new(station_id, artifact_generation)?,
            bindings: BTreeMap::new(),
        })
    }

    /// Verify the signed plan and install only tasks belonging to this ACTIVE
    /// Worker binding. The manifest must come from the trusted artifact resolver.
    #[allow(clippy::too_many_arguments)]
    pub fn install_authenticated_plan(
        &mut self,
        raw_plan_bytes: &[u8],
        raw_signature_envelope: &[u8],
        expected_sha256_hex: &str,
        expected_signing_key_id: &str,
        trust_store: &TrustStoreConfig,
        trusted_public_key_bytes: &[u8],
        manifest: &ResolvedPointManifest,
        binding: TrustedWorkerIngressBinding,
        bacnet_device_instance: Option<u32>,
        now: Instant,
    ) -> Result<usize, AcquisitionRuntimeError> {
        let identity = manifest.identity.as_ref().ok_or(
            AcquisitionRuntimeError::BindingMismatch,
        )?;
        if identity.station_id != self.scheduler_station_id()
            || identity.driver_instance_id != binding.driver_instance_id()
            || identity.generation != binding.generation()
            || binding.worker_id().trim().is_empty()
            || binding.session_id().trim().is_empty()
            || binding.epoch() == 0
        {
            return Err(AcquisitionRuntimeError::BindingMismatch);
        }

        let plan = authenticate_and_parse_station_acquisition_plan_v1(
            raw_plan_bytes,
            raw_signature_envelope,
            expected_sha256_hex,
            expected_signing_key_id,
            trust_store,
            trusted_public_key_bytes,
            manifest,
        )?;
        if plan.artifact_generation != binding.generation() {
            return Err(AcquisitionRuntimeError::BindingMismatch);
        }

        let mut next_scheduler = self.scheduler.clone();
        let mut installed = 0usize;
        for task in plan
            .tasks
            .iter()
            .filter(|task| task.driver_instance_id == binding.driver_instance_id())
        {
            next_scheduler.register(task.to_scheduler_task(
                &binding,
                bacnet_device_instance,
                now,
            )?)?;
            installed += 1;
        }
        if installed == 0 {
            return Err(AcquisitionRuntimeError::NoTasksForBinding);
        }

        self.scheduler = next_scheduler;
        self.bindings
            .insert(binding.worker_id().to_owned(), binding);
        Ok(installed)
    }

    /// Dispatch one due job. A successful IPC reply completes only the
    /// scheduler transaction; Point publication is counted separately and
    /// must be observed through Station Data Plane ingress.
    pub fn dispatch_one_due<F>(
        &mut self,
        supervisor: &mut WorkerSupervisor,
        now: Instant,
        mut resolve_profile: F,
    ) -> Result<AcquisitionCycleReport, AcquisitionRuntimeError>
    where
        F: FnMut(&AcquisitionJob) -> Option<WorkerReadProfile>,
    {
        let Some(job) = self.scheduler.poll(now, 1)?.into_iter().next() else {
            return Ok(AcquisitionCycleReport::default());
        };
        let mut report = AcquisitionCycleReport {
            task_id: Some(job.task_id.clone()),
            worker_id: Some(job.worker_id.clone()),
            ..AcquisitionCycleReport::default()
        };

        let binding_matches = self.bindings.get(&job.worker_id).is_some_and(|binding| {
            binding.worker_id() == job.worker_id
                && binding.driver_instance_id() == job.driver_instance_id
                && binding.session_id() == job.worker_session_id
                && binding.epoch() == job.epoch
                && binding.generation() == job.generation
        });
        if !binding_matches {
            self.scheduler
                .reject_dispatch(&job.task_id, job.dispatch_sequence)?;
            return Err(AcquisitionRuntimeError::BindingMismatch);
        }

        let Some(profile) = resolve_profile(&job) else {
            self.scheduler
                .reject_dispatch(&job.task_id, job.dispatch_sequence)?;
            return Err(AcquisitionRuntimeError::ProfileUnavailable);
        };
        let dispatch = match AcquisitionDispatch::try_from(&job) {
            Ok(dispatch) => dispatch,
            Err(error) => {
                self.scheduler
                    .reject_dispatch(&job.task_id, job.dispatch_sequence)?;
                return Err(AcquisitionRuntimeError::Dispatch(format!("{error:?}")));
            }
        };

        match supervisor.request_worker_read(&dispatch, &profile) {
            Ok(reply) => {
                self.scheduler
                    .complete(&job.task_id, job.dispatch_sequence)?;
                report.read_completed = true;
                report.device_error = matches!(reply.outcome, AcquisitionReadOutcome::Error(_));
                // No value is inferred from IPC success. The C Worker must
                // independently enqueue telemetry and Station Runtime must
                // authenticate, accept and publish it.
                report.published_point_values = 0;
            }
            Err(error) => {
                // A failed correlated IPC exchange is uncertain. Expire the
                // reservation, keep the Worker blocked, and request a confirmed
                // Supervisor stop before any replacement session can be used.
                let _ = self.scheduler.expire_overdue(job.deadline);
                self.bindings.remove(&job.worker_id);
                supervisor
                    .stop(&job.worker_id)
                    .map_err(|stop_error| {
                        AcquisitionRuntimeError::SupervisorStop(format!("{stop_error:?}"))
                    })?;
                report.worker_faulted = true;
                return Err(AcquisitionRuntimeError::Dispatch(format!("{error:?}")));
            }
        }
        Ok(report)
    }

    pub fn scheduler_stats(&self) -> &crate::acquisition_scheduler::AcquisitionSchedulerStats {
        self.scheduler.stats()
    }

    fn scheduler_station_id(&self) -> &str {
        // Keep the scheduler's station identity authoritative; the scheduler
        // exposes this accessor so the Host cannot substitute a plan's station.
        self.scheduler.station_id()
    }
}

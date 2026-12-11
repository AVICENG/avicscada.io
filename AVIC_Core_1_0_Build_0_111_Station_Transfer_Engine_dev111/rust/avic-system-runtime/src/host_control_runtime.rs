//! Single-owner, bounded command queue for the local Runtime Host control plane.
//!
//! This module deliberately does not open a socket or named pipe. Platform
//! transports must authenticate their peer, enforce ACLs, frame requests and
//! submit bounded bodies through this queue. The WorkerSupervisor is moved
//! into one dedicated thread and is never shared with connection threads.

use crate::acquisition_dispatch::{AcquisitionDispatch, AcquisitionReadOutcome, WorkerReadProfile};
use crate::acquisition_scheduler::AcquisitionTransport;
use crate::host_control::{
    host_control_error_response_bytes, host_control_success_response_bytes, HostControlError,
    HostControlOperation, HostControlProvisioningDeps, HostControlRequest,
    StagedStartDriverInstance, MAX_HOST_CONTROL_FRAME_BYTES, MAX_HOST_CONTROL_RESPONSE_BYTES,
};
use crate::host_generation_ledger::HostGenerationLedger;
use crate::host_instance_table::HostInstanceState;
use crate::host_instance_table::HostInstanceTable;
use crate::ipc::{IpcEnvelope, WorkerScope};
use crate::worker_registry::WorkerRegistry;
use crate::WorkerSupervisor;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Maximum interval between autonomous Supervisor watchdog cycles.
pub const SUPERVISOR_WATCHDOG_INTERVAL: Duration = Duration::from_millis(100);
const HOST_ACQUISITION_PUMP_INTERVAL: Duration = Duration::from_millis(10);

pub const HOST_CONTROL_QUEUE_CAPACITY: usize = 128;

enum Command {
    Request {
        body: Vec<u8>,
        response: SyncSender<Result<Vec<u8>, HostControlError>>,
    },
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostControlSubmitError {
    EmptyFrame,
    FrameTooLarge,
    QueueFull,
    ServiceStopped,
}

impl std::fmt::Display for HostControlSubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFrame => write!(f, "Host Control request frame is empty"),
            Self::FrameTooLarge => write!(f, "Host Control request frame is too large"),
            Self::QueueFull => write!(f, "Host Control command queue is full"),
            Self::ServiceStopped => write!(f, "Host Control dispatcher has stopped"),
        }
    }
}

impl std::error::Error for HostControlSubmitError {}

/// A cloneable submission handle. Clones share one bounded queue and one
/// Supervisor owner; they never obtain direct access to Supervisor state.
#[derive(Clone)]
pub struct HostControlClient {
    sender: SyncSender<Command>,
}

impl HostControlClient {
    /// Submit one bounded JSON request without waiting for queue capacity.
    /// The caller receives a one-shot response channel on success.
    pub fn submit(
        &self,
        body: Vec<u8>,
    ) -> Result<Receiver<Result<Vec<u8>, HostControlError>>, HostControlSubmitError> {
        if body.is_empty() {
            return Err(HostControlSubmitError::EmptyFrame);
        }
        if body.len() > MAX_HOST_CONTROL_FRAME_BYTES {
            return Err(HostControlSubmitError::FrameTooLarge);
        }

        let (response_tx, response_rx) = mpsc::sync_channel(1);
        let command = Command::Request {
            body,
            response: response_tx,
        };
        match self.sender.try_send(command) {
            Ok(()) => Ok(response_rx),
            Err(TrySendError::Full(_)) => Err(HostControlSubmitError::QueueFull),
            Err(TrySendError::Disconnected(_)) => Err(HostControlSubmitError::ServiceStopped),
        }
    }
}

/// Owns the dispatcher thread. Explicit shutdown (also used by Drop) places
/// a terminal command after already accepted work and joins the owner thread.
pub struct HostControlRuntime {
    client: HostControlClient,
    join: Option<JoinHandle<()>>,
}

impl HostControlRuntime {
    /// Construct the sole WorkerSupervisor inside its dedicated owner thread.
    /// This ephemeral form is retained for tests and in-process embedding only.
    pub fn start<F>(create_supervisor: F) -> std::io::Result<Self>
    where
        F: FnOnce() -> std::io::Result<WorkerSupervisor> + Send + 'static,
    {
        Self::start_internal(
            create_supervisor,
            Arc::new(WorkerRegistry::empty()),
            None,
            None,
            None,
        )
    }

    /// Start the production owner with a durable state directory, trusted
    /// registry and watchdog event journal. The state lock/epoch is acquired
    /// inside the owner thread before the Host reports itself ready.
    pub fn start_production(
        state_dir: impl AsRef<Path>,
        registry: WorkerRegistry,
        shutdown_signal: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let state_dir = state_dir.as_ref().to_path_buf();
        let journal_path = state_dir.join("watchdog-events.jsonl");
        let supervisor_state = state_dir.clone();
        Self::start_internal(
            move || {
                WorkerSupervisor::new_with_state_dir(&supervisor_state)
                    .map_err(|error| io::Error::other(error.to_string()))
            },
            Arc::new(registry),
            Some(journal_path),
            Some(shutdown_signal),
            None,
        )
    }

    /// Start the production owner with trusted provisioning dependencies.
    /// The dependencies are moved into the sole Host owner thread.
    pub fn start_production_with_provisioning(
        state_dir: impl AsRef<Path>,
        registry: WorkerRegistry,
        shutdown_signal: Arc<AtomicBool>,
        provisioning_deps: HostControlProvisioningDeps,
    ) -> io::Result<Self> {
        let state_dir = state_dir.as_ref().to_path_buf();
        let journal_path = state_dir.join("watchdog-events.jsonl");
        let supervisor_state = state_dir.clone();
        Self::start_internal(
            move || {
                WorkerSupervisor::new_with_state_dir(&supervisor_state)
                    .map_err(|error| io::Error::other(error.to_string()))
            },
            Arc::new(registry),
            Some(journal_path),
            Some(shutdown_signal),
            Some(provisioning_deps),
        )
    }

    fn start_internal<F>(
        create_supervisor: F,
        registry: Arc<WorkerRegistry>,
        journal_path: Option<PathBuf>,
        shutdown_signal: Option<Arc<AtomicBool>>,
        provisioning_deps: Option<HostControlProvisioningDeps>,
    ) -> io::Result<Self>
    where
        F: FnOnce() -> io::Result<WorkerSupervisor> + Send + 'static,
    {
        // Registry autostart has no signed Station Artifact, Runtime admission,
        // authenticated READY barrier or endpoint lease. Fail closed instead
        // of taking the legacy direct Supervisor::start path.
        if let Some((worker_id, _)) = registry.autostart().next() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "Worker {worker_id} requests legacy autostart; use staged DriverInstance deployment"
                ),
            ));
        }
        let (sender, receiver) = mpsc::sync_channel(HOST_CONTROL_QUEUE_CAPACITY);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("avic-runtime-host-control".to_owned())
            .spawn(move || {
                let generation_ledger_path = journal_path
                    .as_ref()
                    .map(|path| path.with_file_name("driver-instance-generations.jsonl"));
                match create_supervisor() {
                    Ok(mut supervisor) => {
                        let mut journal = match journal_path {
                            Some(path) => match open_event_journal(&path) {
                                Ok(file) => Some(file),
                                Err(error) => {
                                    let _ = ready_tx.send(Err(error));
                                    return;
                                }
                            },
                            None => None,
                        };
                        // Durable DriverInstance generation ownership is initialized before
                        // Host readiness. The ledger lock and table remain on this sole
                        // owner thread for the complete dispatcher lifetime.
                        let generation_ledger = match generation_ledger_path {
                            Some(path) => match HostGenerationLedger::open(&path) {
                                Ok(ledger) => Some(ledger),
                                Err(error) => {
                                    let _ = ready_tx.send(Err(io::Error::other(format!(
                                        "DriverInstance generation ledger initialization failed: {error}"
                                    ))));
                                    return;
                                }
                            },
                            None => None,
                        };
                        let instance_table = HostInstanceTable::new();

                        // Desired autostart state is part of the protected local
                        // registry, not inferred from stale Core database flags.
                        let mut critical_workers = Vec::new();
                        for (worker_id, registered) in registry.autostart() {
                            match supervisor.start(registered.spec.clone()) {
                                Ok(status) => {
                                    eprintln!(
                                        "AVIC Runtime Host autostart: worker_id={worker_id} state={:?}",
                                        status.state
                                    );
                                    if registered.critical {
                                        critical_workers.push(worker_id.to_owned());
                                    }
                                }
                                Err(error) if registered.critical => {
                                    let _ = ready_tx.send(Err(io::Error::other(format!(
                                        "critical Worker {worker_id} failed to spawn: {error}"
                                    ))));
                                    return;
                                }
                                Err(error) => eprintln!(
                                    "AVIC Runtime Host optional autostart failed: worker_id={worker_id}: {error}"
                                ),
                            }
                        }

                        // A critical autostart Worker must complete the full
                        // initialize/configure/start handshake before Host readiness.
                        let critical_deadline = Instant::now() + Duration::from_secs(120);
                        while !critical_workers.is_empty() {
                            let events = supervisor.watchdog_tick();
                            for event in events {
                                if event.action == crate::WatchdogAction::HeartbeatSent {
                                    continue;
                                }
                                if let Some(deps) = provisioning_deps.as_ref() {
                                    if crate::host_control::fence_worker_data_plane(deps, &event.worker_id).is_err() {
                                        eprintln!("AVIC Runtime Host could not fence endpoint/session after watchdog event: worker_id={}", event.worker_id);
                                        if let Some(signal) = shutdown_signal.as_ref() {
                                            signal.store(true, Ordering::Release);
                                        }
                                        let _ = ready_tx.send(Err(io::Error::other(
                                            "startup watchdog endpoint/session fence failed",
                                        )));
                                        return;
                                    }
                                }
                                if let Some(file) = journal.as_mut() {
                                    if let Err(error) =
                                        write_watchdog_event(file, supervisor.supervisor_epoch(), &event)
                                    {
                                        eprintln!("AVIC Runtime Host startup watchdog journal failure; entering fail-closed shutdown: {error}");
                                        if let Some(signal) = shutdown_signal.as_ref() {
                                            signal.store(true, Ordering::Release);
                                        }
                                        let _ = ready_tx.send(Err(io::Error::other(format!(
                                            "startup watchdog journal failed: {error}"
                                        ))));
                                        return;
                                    }
                                }
                                eprintln!(
                                    "AVIC Runtime Host startup watchdog: worker_id={} action={:?} detail={:?}",
                                    event.worker_id, event.action, event.detail
                                );
                            }
                            let mut pending = false;
                            for worker_id in &critical_workers {
                                let status = match supervisor.status(worker_id) {
                                    Ok(status) => status,
                                    Err(error) => {
                                        let _ = ready_tx.send(Err(io::Error::other(format!(
                                            "critical Worker {worker_id} status failed: {error}"
                                        ))));
                                        return;
                                    }
                                };
                                match status.state {
                                    crate::WorkerState::Running => {}
                                    crate::WorkerState::Quarantined
                                    | crate::WorkerState::RestartLimitReached
                                    | crate::WorkerState::Exited
                                    | crate::WorkerState::Stopped => {
                                        let _ = ready_tx.send(Err(io::Error::other(format!(
                                            "critical Worker {worker_id} entered {:?}",
                                            status.state
                                        ))));
                                        return;
                                    }
                                    _ => pending = true,
                                }
                            }
                            if !pending {
                                break;
                            }
                            if Instant::now() >= critical_deadline {
                                let _ = ready_tx.send(Err(io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "critical Worker startup deadline exceeded",
                                )));
                                return;
                            }
                            thread::sleep(SUPERVISOR_WATCHDOG_INTERVAL);
                        }
                        let _ = ready_tx.send(Ok(()));
                        run_dispatcher(
                            supervisor,
                            receiver,
                            registry,
                            journal,
                            shutdown_signal,
                            instance_table,
                            generation_ledger,
                            provisioning_deps,
                        );
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                    }
                }
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                client: HostControlClient { sender },
                join: Some(join),
            }),
            Ok(Err(error)) => {
                let _ = join.join();
                Err(error)
            }
            Err(_) => {
                let _ = join.join();
                Err(std::io::Error::other(
                    "Runtime Host dispatcher exited before initialization completed",
                ))
            }
        }
    }

    pub fn client(&self) -> HostControlClient {
        self.client.clone()
    }

    /// Stop accepting requests, process all previously accepted commands,
    /// then join the single owner thread.
    pub fn shutdown(mut self) -> std::thread::Result<()> {
        let _ = self.client.sender.send(Command::Shutdown);
        match self.join.take() {
            Some(join) => join.join(),
            None => Ok(()),
        }
    }
}

#[allow(clippy::too_many_arguments)] // Runtime owner loop receives independently owned resources explicitly.
fn run_dispatcher(
    supervisor: WorkerSupervisor,
    receiver: Receiver<Command>,
    registry: Arc<WorkerRegistry>,
    journal: Option<File>,
    shutdown_signal: Option<Arc<AtomicBool>>,
    mut instance_table: HostInstanceTable,
    mut generation_ledger: Option<HostGenerationLedger>,
    provisioning_deps: Option<HostControlProvisioningDeps>,
) {
    run_dispatcher_with_watchdog(
        supervisor,
        receiver,
        registry,
        journal,
        shutdown_signal,
        &mut instance_table,
        &mut generation_ledger,
        provisioning_deps,
        |supervisor| supervisor.watchdog_tick(),
    );
}

// The injected watchdog source keeps the production loop identical while
// allowing deterministic failure-injection tests for the complete dispatcher
// shutdown path without timing-dependent child-process failures.
#[allow(clippy::too_many_arguments)] // Injected watchdog keeps deterministic fault tests on the production loop.
fn run_dispatcher_with_watchdog<F>(
    mut supervisor: WorkerSupervisor,
    receiver: Receiver<Command>,
    registry: Arc<WorkerRegistry>,
    mut journal: Option<File>,
    shutdown_signal: Option<Arc<AtomicBool>>,
    instance_table: &mut HostInstanceTable,
    generation_ledger: &mut Option<HostGenerationLedger>,
    provisioning_deps: Option<HostControlProvisioningDeps>,
    mut watchdog_tick: F,
) where
    F: FnMut(&mut WorkerSupervisor) -> Vec<crate::WatchdogEvent>,
{
    type PendingStart = (
        StagedStartDriverInstance,
        SyncSender<Result<Vec<u8>, HostControlError>>,
    );
    let mut pending_starts: BTreeMap<String, PendingStart> = BTreeMap::new();
    let mut pending_acquisition_reads: BTreeMap<(String, String), PendingAcquisitionRead> =
        BTreeMap::new();
    let mut pending_discoveries: BTreeMap<(String, String), PendingDiscovery> = BTreeMap::new();

    'dispatcher: loop {
        let mut watchdog_events = watchdog_tick(&mut supervisor);
        let fenced_workers: std::collections::BTreeSet<String> = watchdog_events
            .iter()
            .filter(|event| {
                !matches!(
                    event.action,
                    crate::WatchdogAction::HeartbeatSent | crate::WatchdogAction::ProcessSpawned
                )
            })
            .map(|event| event.worker_id.clone())
            .collect();
        let fenced_discoveries: Vec<(String, String)> = pending_discoveries
            .keys()
            .filter(|(worker_id, _)| fenced_workers.contains(worker_id))
            .cloned()
            .collect();
        for key in fenced_discoveries {
            if let Some(entry) = pending_discoveries.remove(&key) {
                send_discovery_error(
                    &entry.response,
                    &entry.request_id,
                    entry.version,
                    "worker_session_fenced",
                );
            }
        }
        let mut endpoint_fence_failure = None;
        if let Some(deps) = provisioning_deps.as_ref() {
            for event in &watchdog_events {
                if event.action == crate::WatchdogAction::HeartbeatSent
                    || event.action == crate::WatchdogAction::ProcessSpawned
                    || pending_starts.contains_key(&event.worker_id)
                {
                    continue;
                }
                if let Err(error) =
                    crate::host_control::fence_worker_data_plane(deps, &event.worker_id)
                {
                    endpoint_fence_failure = Some((event.worker_id.clone(), error));
                    break;
                }
            }
        }
        if let Some(deps) = provisioning_deps.as_ref() {
            let failed_workers: std::collections::BTreeSet<String> = watchdog_events
                .iter()
                .filter(|event| {
                    event.action != crate::WatchdogAction::HeartbeatSent
                        && event.action != crate::WatchdogAction::ProcessSpawned
                        && !pending_starts.contains_key(&event.worker_id)
                })
                .map(|event| event.worker_id.clone())
                .collect();
            for worker_id in failed_workers {
                let now = Instant::now();
                let cancellable: Vec<(String, String)> = pending_acquisition_reads
                    .iter()
                    .filter(|((pending_worker, _), entry)| {
                        pending_worker == &worker_id && now < entry.deadline
                    })
                    .map(|(key, _)| key.clone())
                    .collect();
                for key in cancellable {
                    if let Some(entry) = pending_acquisition_reads.remove(&key) {
                        let _ = deps.runtime_client.reject_acquisition_job(
                            &entry.dispatch.task_id,
                            entry.dispatch.dispatch_sequence,
                        );
                    }
                }
            }
        }

        if let Some((worker_id, error)) = endpoint_fence_failure.as_ref() {
            watchdog_events.push(crate::WatchdogEvent {
                worker_id: worker_id.clone(),
                action: crate::WatchdogAction::Fault,
                detail: Some(format!("endpoint/session fence failed: {error}")),
            });
        }
        if let Some(file) = journal.as_mut() {
            for event in watchdog_events {
                if event.action == crate::WatchdogAction::HeartbeatSent {
                    continue;
                }
                if let Err(error) =
                    write_watchdog_event(file, supervisor.supervisor_epoch(), &event)
                {
                    // Audit durability is a Host safety prerequisite. Stop
                    // accepting commands, signal the transport to exit, then
                    // drop Supervisor on its sole owner thread (stopping Workers).
                    eprintln!("AVIC Runtime Host watchdog journal failure; entering fail-closed shutdown: {error}");
                    if let Some(signal) = shutdown_signal.as_ref() {
                        signal.store(true, Ordering::Release);
                    }
                    break 'dispatcher;
                }
            }
        }
        if endpoint_fence_failure.is_some() {
            eprintln!(
                "AVIC Runtime Host endpoint/session fence failed; entering fail-closed shutdown"
            );
            if let Some(signal) = shutdown_signal.as_ref() {
                signal.store(true, Ordering::Release);
            }
            break 'dispatcher;
        }

        // Advance pending staged starts once per dispatcher cycle. READY and
        // RUNNING waits never block the sole Supervisor owner thread.
        let pending_ids: Vec<String> = pending_starts.keys().cloned().collect();
        for worker_id in pending_ids {
            let completion = match (
                pending_starts.get_mut(&worker_id),
                generation_ledger.as_mut(),
                provisioning_deps.as_ref(),
            ) {
                (Some((transaction, _)), Some(ledger), Some(deps)) => {
                    transaction.advance(&mut supervisor, instance_table, ledger, deps)
                }
                _ => None,
            };
            if let Some(bytes) = completion {
                if let Some((_transaction, response)) = pending_starts.remove(&worker_id) {
                    let _ = response.send(Ok(bytes));
                }
            }
        }

        if let Some(deps) = provisioning_deps.as_ref() {
            pump_acquisition_dispatch(
                &mut supervisor,
                instance_table,
                deps,
                &mut pending_acquisition_reads,
                &mut pending_discoveries,
            );
        }

        let ledger_poisoned = generation_ledger
            .as_ref()
            .is_some_and(HostGenerationLedger::is_poisoned);
        if ledger_poisoned {
            eprintln!(
                "AVIC Runtime Host generation ledger is poisoned; entering fail-closed shutdown"
            );
            if let Some(signal) = shutdown_signal.as_ref() {
                signal.store(true, Ordering::Release);
            }
            break 'dispatcher;
        }

        let dispatcher_wait = if instance_table.has_active_acquisition_plan() {
            HOST_ACQUISITION_PUMP_INTERVAL.min(SUPERVISOR_WATCHDOG_INTERVAL)
        } else {
            SUPERVISOR_WATCHDOG_INTERVAL
        };
        match receiver.recv_timeout(dispatcher_wait) {
            Ok(Command::Request { body, response }) => {
                match HostControlRequest::parse(&body) {
                    Err(error) => {
                        let _ = response.send(Err(error));
                    }
                    Ok(request) => {
                        let HostControlRequest {
                            version,
                            request_id,
                            operation,
                        } = request;
                        match operation {
                            HostControlOperation::StartDriverInstance {
                                installation_id,
                                project_id,
                                station_id,
                                driver_instance_id,
                            } => {
                                let worker_id = instance_table
                                    .get(
                                        &installation_id,
                                        &project_id,
                                        &station_id,
                                        &driver_instance_id,
                                    )
                                    .map(|record| record.prepared.spec.id.clone());
                                if let Some(worker_id) = worker_id {
                                    match pending_starts.entry(worker_id) {
                                        std::collections::btree_map::Entry::Occupied(_) => {
                                            let bytes = host_control_error_response_bytes(
                                                &request_id,
                                                version,
                                                "driver_instance_start_already_pending",
                                            );
                                            let _ = response.send(Ok(bytes));
                                        }
                                        std::collections::btree_map::Entry::Vacant(
                                            pending_entry,
                                        ) => {
                                            match (
                                                provisioning_deps.as_ref(),
                                                generation_ledger.as_mut(),
                                            ) {
                                                (Some(deps), Some(ledger)) => {
                                                    match StagedStartDriverInstance::begin(
                                                        &mut supervisor,
                                                        instance_table,
                                                        installation_id,
                                                        project_id,
                                                        station_id,
                                                        driver_instance_id,
                                                        request_id.clone(),
                                                        version,
                                                        deps,
                                                        ledger,
                                                    ) {
                                                        Ok(transaction) => {
                                                            pending_entry
                                                                .insert((transaction, response));
                                                        }
                                                        Err(code) => {
                                                            let bytes =
                                                                host_control_error_response_bytes(
                                                                    &request_id,
                                                                    version,
                                                                    code,
                                                                );
                                                            let _ = response.send(Ok(bytes));
                                                        }
                                                    }
                                                }
                                                _ => {
                                                    let bytes = host_control_error_response_bytes(
                                                        &request_id,
                                                        version,
                                                        "driver_instance_provisioning_dependencies_unavailable",
                                                    );
                                                    let _ = response.send(Ok(bytes));
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    let bytes = host_control_error_response_bytes(
                                        &request_id,
                                        version,
                                        "driver_instance_not_registered",
                                    );
                                    let _ = response.send(Ok(bytes));
                                }
                            }
                            HostControlOperation::DiscoverBacnet {
                                installation_id,
                                project_id,
                                station_id,
                                driver_instance_id,
                                request: discovery_request,
                            } => {
                                if provisioning_deps
                                    .as_ref()
                                    .and_then(|deps| deps.discovery_sink.as_ref())
                                    .is_none()
                                {
                                    send_discovery_error(
                                        &response,
                                        &request_id,
                                        version,
                                        "discovery_persistence_unavailable",
                                    );
                                    continue;
                                }
                                if provisioning_deps.is_none() || generation_ledger.is_none() {
                                    send_discovery_error(
                                        &response,
                                        &request_id,
                                        version,
                                        "driver_instance_provisioning_dependencies_unavailable",
                                    );
                                    continue;
                                }
                                let resolved = instance_table
                                    .get(
                                        &installation_id,
                                        &project_id,
                                        &station_id,
                                        &driver_instance_id,
                                    )
                                    .and_then(|record| {
                                        let active = record.active_session.as_ref()?;
                                        if record.state != HostInstanceState::Active
                                            || record.prepared.spec.expected_identity.driver_id
                                                != "bacnet-ip"
                                            || active.runtime_generation
                                                != record.prepared.artifact_generation
                                        {
                                            return None;
                                        }
                                        Some((
                                            record.prepared.spec.id.clone(),
                                            record.prepared.spec.expected_scope.clone(),
                                            active.runtime_generation,
                                        ))
                                    });
                                let Some((worker_id, expected_scope, generation)) = resolved else {
                                    send_discovery_error(
                                        &response,
                                        &request_id,
                                        version,
                                        "bacnet_discovery_requires_active_registered_instance",
                                    );
                                    continue;
                                };
                                if pending_discoveries
                                    .keys()
                                    .any(|(pending_worker, _)| pending_worker == &worker_id)
                                    || pending_acquisition_reads
                                        .keys()
                                        .any(|(pending_worker, _)| pending_worker == &worker_id)
                                {
                                    send_discovery_error(
                                        &response,
                                        &request_id,
                                        version,
                                        "bacnet_discovery_worker_busy",
                                    );
                                    continue;
                                }
                                if supervisor.generation(&worker_id).ok() != Some(generation) {
                                    send_discovery_error(
                                        &response,
                                        &request_id,
                                        version,
                                        "bacnet_discovery_generation_fence_mismatch",
                                    );
                                    continue;
                                }
                                match supervisor.send_bacnet_discovery(
                                    &worker_id,
                                    generation,
                                    &discovery_request,
                                ) {
                                    Ok(message_id) => {
                                        let key = (worker_id, message_id);
                                        if pending_discoveries.contains_key(&key) {
                                            send_discovery_error(
                                                &response,
                                                &request_id,
                                                version,
                                                "bacnet_discovery_request_collision",
                                            );
                                            continue;
                                        }
                                        let deadline = Instant::now()
                                            + Duration::from_millis(
                                                u64::from(discovery_request.timeout_ms) + 2_000,
                                            );
                                        pending_discoveries.insert(
                                            key,
                                            PendingDiscovery {
                                                request_id,
                                                version,
                                                response,
                                                expected_scope,
                                                generation,
                                                project_id: project_id.clone(),
                                                station_id: station_id.clone(),
                                                driver_instance_id: driver_instance_id.clone(),
                                                request: discovery_request,
                                                deadline,
                                            },
                                        );
                                    }
                                    Err(_) => send_discovery_error(
                                        &response,
                                        &request_id,
                                        version,
                                        "bacnet_discovery_dispatch_rejected",
                                    ),
                                }
                            }
                            operation => {
                                let request = HostControlRequest {
                                    version,
                                    request_id,
                                    operation,
                                };
                                let result = match provisioning_deps.as_ref() {
                                    Some(deps) => match generation_ledger.as_mut() {
                                        Some(ledger) => Ok(request.dispatch_with_provisioning(
                                            &mut supervisor,
                                            &registry,
                                            instance_table,
                                            ledger,
                                            deps,
                                        )),
                                        None => Ok(request.dispatch_with_instance_state(
                                            &mut supervisor,
                                            &registry,
                                            instance_table,
                                            None,
                                        )),
                                    },
                                    None => Ok(request.dispatch_with_instance_state(
                                        &mut supervisor,
                                        &registry,
                                        instance_table,
                                        generation_ledger.as_mut(),
                                    )),
                                };
                                let _ = response.send(result);
                            }
                        }
                    }
                }
                let ledger_poisoned = generation_ledger
                    .as_ref()
                    .is_some_and(HostGenerationLedger::is_poisoned);
                if ledger_poisoned {
                    eprintln!("AVIC Runtime Host generation ledger is poisoned; entering fail-closed shutdown");
                    if let Some(signal) = shutdown_signal.as_ref() {
                        signal.store(true, Ordering::Release);
                    }
                    break 'dispatcher;
                }
            }
            Ok(Command::Shutdown) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // Shutdown compensation for every in-flight staged start. A failed
    // compensation is durably quarantined by the transaction itself.
    if let (Some(ledger), Some(deps)) = (generation_ledger.as_mut(), provisioning_deps.as_ref()) {
        for (_worker_id, (mut transaction, response)) in pending_starts {
            let bytes = transaction.abort(&mut supervisor, instance_table, ledger, deps);
            let _ = response.send(Ok(bytes));
        }
    } else {
        for (_worker_id, (_transaction, response)) in pending_starts {
            let _ = response.send(Ok(host_control_error_response_bytes(
                "host-shutdown",
                2,
                "driver_instance_start_aborted_without_cleanup_dependencies",
            )));
        }
    }
    for (_key, entry) in pending_discoveries {
        send_discovery_error(
            &entry.response,
            &entry.request_id,
            entry.version,
            "host_shutdown",
        );
    }
    // Dropping Supervisor here stops all owned workers on its sole owner thread.
}

#[derive(Clone)]
struct PendingAcquisitionRead {
    dispatch: AcquisitionDispatch,
    request_message_id: String,
    deadline: Instant,
}

struct PendingDiscovery {
    request_id: String,
    version: u64,
    response: SyncSender<Result<Vec<u8>, HostControlError>>,
    expected_scope: WorkerScope,
    generation: u64,
    project_id: String,
    station_id: String,
    driver_instance_id: String,
    request: crate::discovery_dispatch::BacnetDiscoveryRequest,
    deadline: Instant,
}

fn persist_validated_discovery_reply(
    sink: Option<&dyn crate::host_control::DiscoveryObservationSink>,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    correlation_id: &str,
    reply: &crate::discovery_dispatch::ValidatedDiscoveryReply,
    observed_at_unix_ms: u64,
) -> Result<usize, &'static str> {
    let sink = sink.ok_or("discovery_persistence_unavailable")?;
    let observations = crate::discovery_dispatch::to_engineering_observations(
        reply,
        driver_instance_id,
        correlation_id,
        observed_at_unix_ms,
    )
    .map_err(|_| "discovery_observation_mapping_failed")?;
    if !observations.is_empty() {
        sink.append(project_id, station_id, &observations)?;
    }
    Ok(observations.len())
}

fn send_discovery_error(
    response: &SyncSender<Result<Vec<u8>, HostControlError>>,
    request_id: &str,
    version: u64,
    code: &'static str,
) {
    let bytes = host_control_error_response_bytes(request_id, version, code);
    let _ = response.send(Ok(bytes));
}

fn configured_timeout_ms(config: &Value) -> Option<u32> {
    if let Some(value) = config.get("timeout_ms").and_then(Value::as_u64) {
        return u32::try_from(value).ok().filter(|value| *value > 0);
    }
    let seconds = config.get("timeout").and_then(Value::as_f64)?;
    if !seconds.is_finite() || !(0.1..=60.0).contains(&seconds) {
        return None;
    }
    let millis = (seconds * 1000.0).round();
    u32::try_from(millis as u64).ok().filter(|value| *value > 0)
}

fn worker_read_profile(
    record: &crate::host_instance_table::HostInstanceRecord,
    transport: AcquisitionTransport,
) -> Result<WorkerReadProfile, &'static str> {
    let config = record
        .prepared
        .spec
        .initial_config
        .as_ref()
        .ok_or("worker_initial_config_missing")?;
    let object = config.as_object().ok_or("worker_initial_config_invalid")?;

    match transport {
        AcquisitionTransport::BacnetIp => {
            if object.get("protocol").and_then(Value::as_str) != Some("bacnet-ip") {
                return Err("worker_protocol_profile_mismatch");
            }
            let host = object
                .get("host")
                .and_then(Value::as_str)
                .ok_or("bacnet_worker_host_missing")?
                .to_owned();
            let device_instance = object
                .get("device_instance")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or("bacnet_worker_device_instance_missing")?;
            let timeout_ms =
                configured_timeout_ms(config).ok_or("bacnet_worker_timeout_invalid")?;
            Ok(WorkerReadProfile::BacnetIp {
                host,
                device_instance,
                timeout_ms,
            })
        }
        AcquisitionTransport::ModbusTcp => {
            if object.get("protocol").and_then(Value::as_str) != Some("modbus-tcp") {
                return Err("worker_protocol_profile_mismatch");
            }
            let host = object
                .get("host")
                .and_then(Value::as_str)
                .ok_or("modbus_tcp_worker_host_missing")?
                .to_owned();
            let port = object
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|value| u16::try_from(value).ok())
                .filter(|value| *value > 0)
                .ok_or("modbus_tcp_worker_port_invalid")?;
            let configured_unit_id = object
                .get("unit_id")
                .and_then(Value::as_u64)
                .and_then(|value| u8::try_from(value).ok())
                .filter(|value| (1..=247).contains(value))
                .ok_or("modbus_tcp_worker_unit_id_invalid")?;
            let timeout_ms =
                configured_timeout_ms(config).ok_or("modbus_tcp_worker_timeout_invalid")?;
            Ok(WorkerReadProfile::ModbusTcp {
                host,
                port,
                configured_unit_id,
                timeout_ms,
            })
        }
        AcquisitionTransport::ModbusRtu => {
            if object.get("protocol").and_then(Value::as_str) != Some("modbus-rtu") {
                return Err("worker_protocol_profile_mismatch");
            }
            let serial = record
                .provisioned_manifest
                .as_ref()
                .and_then(|manifest| manifest.serial_config.as_ref())
                .and_then(Value::as_object)
                .ok_or("modbus_rtu_serial_profile_missing")?;
            let serial_port = serial
                .get("endpoint")
                .and_then(Value::as_str)
                .ok_or("modbus_rtu_serial_endpoint_missing")?
                .to_owned();
            let baud_rate = serial
                .get("baud_rate")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or("modbus_rtu_baud_rate_invalid")?;
            let parity_text = serial
                .get("parity")
                .and_then(Value::as_str)
                .ok_or("modbus_rtu_parity_invalid")?;
            let mut parity_chars = parity_text.chars();
            let parity = parity_chars
                .next()
                .filter(|_| parity_chars.next().is_none())
                .ok_or("modbus_rtu_parity_invalid")?;
            let data_bits = serial
                .get("data_bits")
                .and_then(Value::as_u64)
                .and_then(|value| u8::try_from(value).ok())
                .ok_or("modbus_rtu_data_bits_invalid")?;
            let stop_bits = serial
                .get("stop_bits")
                .and_then(Value::as_u64)
                .and_then(|value| u8::try_from(value).ok())
                .ok_or("modbus_rtu_stop_bits_invalid")?;
            let rts_mode = serial
                .get("rts_mode")
                .and_then(Value::as_str)
                .ok_or("modbus_rtu_rts_mode_invalid")?
                .to_owned();
            let signed_point_bindings = record
                .provisioned_manifest
                .as_ref()
                .and_then(|manifest| manifest.point_bindings.as_array())
                .ok_or("modbus_rtu_signed_point_bindings_missing")?;
            let mut configured_unit_ids = signed_point_bindings
                .iter()
                .map(|binding| {
                    binding
                        .get("unit_id")
                        .and_then(Value::as_u64)
                        .and_then(|value| u8::try_from(value).ok())
                        .filter(|value| (1..=247).contains(value))
                })
                .collect::<Option<Vec<_>>>()
                .ok_or("modbus_rtu_signed_unit_ids_invalid")?;
            configured_unit_ids.sort_unstable();
            configured_unit_ids.dedup();
            let timeout_ms = configured_timeout_ms(&Value::Object(serial.clone()))
                .ok_or("modbus_rtu_worker_timeout_invalid")?;
            Ok(WorkerReadProfile::ModbusRtu {
                serial_port,
                baud_rate,
                parity,
                data_bits,
                stop_bits,
                rts_mode,
                configured_unit_ids,
                timeout_ms,
            })
        }
        AcquisitionTransport::BacnetMstp => Err("bacnet_mstp_worker_transport_not_operational"),
    }
}

fn pump_acquisition_dispatch(
    supervisor: &mut crate::WorkerSupervisor,
    table: &crate::host_instance_table::HostInstanceTable,
    deps: &HostControlProvisioningDeps,
    pending: &mut BTreeMap<(String, String), PendingAcquisitionRead>,
    pending_discoveries: &mut BTreeMap<(String, String), PendingDiscovery>,
) {
    if table.has_active_acquisition_plan() {
        match deps.runtime_client.expire_acquisition_jobs() {
            Ok(expired) => {
                for item in expired {
                    pending.retain(|_, entry| {
                        !(entry.dispatch.task_id == item.task_id
                            && entry.dispatch.dispatch_sequence == item.dispatch_sequence)
                    });
                }
            }
            Err(error) => eprintln!("AVIC acquisition expiry request failed: {error}"),
        }
        match deps.runtime_client.poll_acquisition_jobs(8) {
            Ok(jobs) => {
                for job in jobs {
                    if pending_discoveries
                        .keys()
                        .any(|(pending_worker, _)| pending_worker == &job.worker_id)
                    {
                        let _ = deps
                            .runtime_client
                            .reject_acquisition_job(&job.task_id, job.dispatch_sequence);
                        continue;
                    }
                    let result = (|| {
                        let record = table
                            .get_by_worker_id(&job.worker_id)
                            .ok_or("acquisition_worker_not_registered")?;
                        let active = record
                            .active_session
                            .as_ref()
                            .ok_or("acquisition_worker_session_not_active")?;
                        if record.state != HostInstanceState::Active
                            || active.epoch != job.epoch
                            || active.session_id != job.worker_session_id
                            || active.runtime_generation != job.generation
                            || record.prepared.artifact_generation != job.generation
                        {
                            return Err("acquisition_worker_session_fence_mismatch");
                        }
                        let profile = worker_read_profile(record, job.transport)?;
                        let configured_timeout_ms = match &profile {
                            WorkerReadProfile::BacnetIp { timeout_ms, .. }
                            | WorkerReadProfile::ModbusTcp { timeout_ms, .. }
                            | WorkerReadProfile::ModbusRtu { timeout_ms, .. } => *timeout_ms,
                        };
                        if Duration::from_millis(u64::from(configured_timeout_ms)) > job.timeout {
                            return Err("acquisition_timeout_shorter_than_worker_io_timeout");
                        }
                        let dispatch = AcquisitionDispatch::try_from(&job)
                            .map_err(|_| "acquisition_dispatch_validation_failed")?;
                        let request_id = supervisor
                            .send_acquisition_read(&dispatch, &profile)
                            .map_err(|_| "supervisor_acquisition_handoff_rejected")?;
                        Ok((dispatch, request_id))
                    })();

                    match result {
                        Ok((dispatch, request_message_id)) => {
                            pending.insert(
                                (job.worker_id.clone(), request_message_id.clone()),
                                PendingAcquisitionRead {
                                    dispatch,
                                    request_message_id,
                                    deadline: job.deadline,
                                },
                            );
                        }
                        Err(error) => {
                            let _ = deps
                                .runtime_client
                                .reject_acquisition_job(&job.task_id, job.dispatch_sequence);
                            eprintln!("AVIC acquisition dispatch rejected: {error}");
                        }
                    }
                }
            }
            Err(error) => eprintln!("AVIC acquisition poll request failed: {error}"),
        }
    }

    let now = Instant::now();
    let expired: Vec<(String, String)> = pending_discoveries
        .iter()
        .filter(|(_, entry)| now >= entry.deadline)
        .map(|(key, _)| key.clone())
        .collect();
    for key in expired {
        if let Some(entry) = pending_discoveries.remove(&key) {
            let bytes = host_control_error_response_bytes(
                &entry.request_id,
                entry.version,
                "discovery_deadline_exceeded",
            );
            let _ = entry.response.send(Ok(bytes));
        }
    }

    let mut workers: std::collections::BTreeSet<String> = pending
        .keys()
        .map(|(worker_id, _)| worker_id.clone())
        .collect();
    workers.extend(
        pending_discoveries
            .keys()
            .map(|(worker_id, _)| worker_id.clone()),
    );
    for worker_id in workers {
        while let Ok(Some(body)) = supervisor.receive_frame(&worker_id, Duration::ZERO) {
            let envelope = match IpcEnvelope::parse(&body) {
                Ok(envelope) => envelope,
                Err(_) => continue,
            };
            let Some(correlation_id) = envelope.correlation_id.as_deref() else {
                continue;
            };
            let key = (worker_id.clone(), correlation_id.to_owned());
            if let Some(entry) = pending_discoveries.remove(&key) {
                let result = crate::discovery_dispatch::validate_bacnet_discovery_reply(
                    &body,
                    &entry.expected_scope,
                    entry.generation,
                    correlation_id,
                    &entry.request,
                );
                let response = match result {
                    Ok(reply) => {
                        let observed_at_unix_ms = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .ok()
                            .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
                            .filter(|value| *value > 0);
                        let persisted = observed_at_unix_ms
                            .ok_or("discovery_observation_clock_unavailable")
                            .and_then(|observed_at| {
                                persist_validated_discovery_reply(
                                    deps.discovery_sink.as_deref(),
                                    &entry.project_id,
                                    &entry.station_id,
                                    &entry.driver_instance_id,
                                    correlation_id,
                                    &reply,
                                    observed_at,
                                )
                            });
                        match persisted {
                            Ok(persisted_count) => {
                                let value = serde_json::json!({
                                    "devices": reply.devices,
                                    "complete": reply.complete,
                                    "overflow": reply.overflow,
                                    "elapsed_ms": reply.elapsed_ms,
                                    "generation": entry.generation,
                                    "persisted_observations": persisted_count,
                                });
                                let bytes = host_control_success_response_bytes(
                                    &entry.request_id,
                                    entry.version,
                                    value,
                                );
                                if bytes.len() <= MAX_HOST_CONTROL_RESPONSE_BYTES {
                                    bytes
                                } else {
                                    host_control_error_response_bytes(
                                        &entry.request_id,
                                        entry.version,
                                        "discovery_response_too_large",
                                    )
                                }
                            }
                            Err(code) => host_control_error_response_bytes(
                                &entry.request_id,
                                entry.version,
                                code,
                            ),
                        }
                    }
                    Err(code) => {
                        host_control_error_response_bytes(&entry.request_id, entry.version, code)
                    }
                };
                let _ = entry.response.send(Ok(response));
                continue;
            }
            let Some(entry) = pending.get(&key).cloned() else {
                continue;
            };
            let Some(record) = table.get_by_worker_id(&worker_id) else {
                continue;
            };
            let validated = entry.dispatch.validate_read_reply(
                &body,
                &record.prepared.spec.expected_scope,
                &entry.request_message_id,
                entry.dispatch.generation,
                // Supervisor has already enforced the monotonic sequence fence
                // before placing this frame in its validated mailbox. Use the
                // immediately preceding sequence for this DTO's local check;
                // receive_frame may have drained several frames in one batch.
                envelope.sequence.saturating_sub(1),
            );
            match validated {
                Ok(reply) => {
                    let reservation_result = match reply.outcome {
                        AcquisitionReadOutcome::Result(_) => {
                            deps.runtime_client.complete_acquisition_job(
                                &reply.dispatch.task_id,
                                reply.dispatch.dispatch_sequence,
                            )
                        }
                        AcquisitionReadOutcome::Error(_) => {
                            eprintln!(
                                "AVIC acquisition protocol read failed; releasing reservation for the next scheduled cycle"
                            );
                            deps.runtime_client.reject_acquisition_job(
                                &reply.dispatch.task_id,
                                reply.dispatch.dispatch_sequence,
                            )
                        }
                    };
                    if reservation_result.is_err() {
                        eprintln!(
                            "AVIC acquisition reply outcome could not be committed to Station owner"
                        );
                    }
                    pending.remove(&key);
                }
                Err(_) => {
                    eprintln!("AVIC acquisition reply failed typed correlation validation");
                    // The Scheduler timeout path will quarantine this Worker session.
                }
            }
        }
    }
}

fn write_watchdog_event(
    file: &mut File,
    epoch: u32,
    event: &crate::WatchdogEvent,
) -> io::Result<()> {
    let record = serde_json::json!({
        "event": "worker_watchdog",
        "epoch": epoch,
        "worker_id": event.worker_id,
        "action": format!("{:?}", event.action),
        "detail": event.detail,
        "timestamp_unix_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    });
    let mut bytes = serde_json::to_vec(&record).map_err(io::Error::other)?;
    bytes.push(b'\n');
    file.write_all(&bytes)?;
    file.sync_data()
}

fn open_event_journal(path: &Path) -> io::Result<File> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "watchdog journal parent is missing",
        )
    })?;
    fs::create_dir_all(parent)?;

    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        let parent_metadata = fs::symlink_metadata(parent)?;
        if !parent_metadata.file_type().is_dir()
            || parent_metadata.file_type().is_symlink()
            || parent_metadata.uid() != unsafe { libc::geteuid() }
            || parent_metadata.mode() & 0o077 != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "watchdog journal directory must be Host-owned and private (0700)",
            ));
        }

        // O_NOFOLLOW binds validation to the inode actually opened and prevents
        // a planted symlink from redirecting the durable watchdog journal.
        let mut options = OpenOptions::new();
        options
            .create(true)
            .append(true)
            .read(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        let file = options.open(path).map_err(|error| {
            if error.raw_os_error() == Some(libc::ELOOP) {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "watchdog journal must not be a symbolic link",
                )
            } else {
                error
            }
        })?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "watchdog journal must be a regular file owned by the Host account",
            ));
        }
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file
    };

    #[cfg(not(unix))]
    let file = {
        if path.exists() {
            let metadata = fs::symlink_metadata(path)?;
            if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "watchdog journal must be a regular, non-symlink file",
                ));
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "watchdog journal must be a regular file",
            ));
        }
        file
    };

    Ok(file)
}

impl Drop for HostControlRuntime {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            let _ = self.client.sender.send(Command::Shutdown);
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn request(operation: &str, payload: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "contract": crate::host_control::HOST_CONTROL_CONTRACT,
            "version": crate::host_control::HOST_CONTROL_VERSION,
            "request_id": "queue-test-01",
            "operation": operation,
            "payload": payload
        }))
        .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn watchdog_journal_write_failure_is_reported_for_fail_closed_handling() {
        let mut file = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let event = crate::WatchdogEvent {
            worker_id: "journal-failure-test".to_owned(),
            action: crate::WatchdogAction::Fault,
            detail: Some("injected full device".to_owned()),
        };
        let error = write_watchdog_event(&mut file, 7, &event).unwrap_err();
        assert!(
            matches!(error.raw_os_error(), Some(libc::ENOSPC)),
            "expected ENOSPC from /dev/full, got {error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn dispatcher_journal_failure_signals_shutdown_and_rejects_new_commands() {
        let journal = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let signal = Arc::new(AtomicBool::new(false));
        let thread_signal = Arc::clone(&signal);
        let (sender, receiver) = mpsc::sync_channel(HOST_CONTROL_QUEUE_CAPACITY);
        let client = HostControlClient { sender };
        let join = thread::spawn(move || {
            let mut instance_table = HostInstanceTable::new();
            let mut generation_ledger = None;
            run_dispatcher_with_watchdog(
                WorkerSupervisor::new(),
                receiver,
                Arc::new(WorkerRegistry::empty()),
                Some(journal),
                Some(thread_signal),
                &mut instance_table,
                &mut generation_ledger,
                None,
                |_| {
                    vec![crate::WatchdogEvent {
                        worker_id: "dispatcher-failure-test".to_owned(),
                        action: crate::WatchdogAction::Fault,
                        detail: Some("injected journal failure".to_owned()),
                    }]
                },
            );
        });

        join.join().unwrap();
        assert!(
            signal.load(Ordering::Acquire),
            "journal failure must signal the Host transport to shut down"
        );
        assert!(
            matches!(
                client.submit(b"{} ".to_vec()),
                Err(HostControlSubmitError::ServiceStopped)
            ),
            "dispatcher must stop accepting commands after journal failure"
        );
    }

    #[cfg(unix)]
    #[test]
    fn watchdog_journal_rejects_symlink_targets_before_writing() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "avic-watchdog-journal-test-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let target = directory.join("outside.log");
        fs::write(&target, b"untouched").unwrap();
        let journal = directory.join("watchdog-events.jsonl");
        symlink(&target, &journal).unwrap();

        let result = open_event_journal(&journal);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn bounded_queue_dispatches_requests_from_cloned_clients() {
        let runtime = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let client_a = runtime.client();
        let client_b = runtime.client();

        let ping = client_a
            .submit(request("ping", json!({})))
            .unwrap()
            .recv()
            .unwrap()
            .unwrap();
        let ping: Value = serde_json::from_slice(&ping).unwrap();
        assert_eq!(ping["request_id"], "queue-test-01");
        assert_eq!(ping["ok"], true);

        let inventory = client_b
            .submit(request("list_workers", json!({})))
            .unwrap()
            .recv()
            .unwrap()
            .unwrap();
        let inventory: Value = serde_json::from_slice(&inventory).unwrap();
        assert_eq!(inventory["result"], json!([]));

        runtime.shutdown().unwrap();
    }

    #[test]
    fn production_host_opens_driver_instance_ledger_before_ready() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let state_dir = std::env::temp_dir().join(format!(
            "avic-runtime-host-ledger-{}-{nonce}",
            std::process::id()
        ));
        let signal = Arc::new(AtomicBool::new(false));
        let runtime =
            HostControlRuntime::start_production(&state_dir, WorkerRegistry::empty(), signal)
                .unwrap();

        assert!(
            state_dir
                .join("driver-instance-generations.jsonl")
                .is_file(),
            "Host must durably initialize the DriverInstance generation ledger before readiness"
        );

        runtime.shutdown().unwrap();
        fs::remove_dir_all(state_dir).unwrap();
    }

    #[test]
    fn supervisor_initialization_failure_is_returned_to_caller() {
        let result =
            HostControlRuntime::start(|| Err(std::io::Error::other("test initialization failure")));
        assert!(result.is_err());
    }

    #[test]
    fn rejects_empty_and_oversized_frames_before_queueing() {
        let runtime = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let client = runtime.client();
        assert_eq!(
            client.submit(Vec::new()).unwrap_err(),
            HostControlSubmitError::EmptyFrame
        );
        assert_eq!(
            client
                .submit(vec![b'x'; MAX_HOST_CONTROL_FRAME_BYTES + 1])
                .unwrap_err(),
            HostControlSubmitError::FrameTooLarge
        );
        runtime.shutdown().unwrap();
    }

    #[test]
    fn invalid_request_is_rejected_without_panicking_owner_thread() {
        let runtime = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let client = runtime.client();
        let result = client.submit(b"{".to_vec()).unwrap().recv().unwrap();
        assert_eq!(result, Err(HostControlError::InvalidJson));

        let next = client
            .submit(request("ping", json!({})))
            .unwrap()
            .recv()
            .unwrap()
            .unwrap();
        let response: Value = serde_json::from_slice(&next).unwrap();
        assert_eq!(response["ok"], true);
        runtime.shutdown().unwrap();
    }
}


#[cfg(test)]
mod discovery_persistence_tests {
    use super::*;
    use avic_engineering_core::station_model::DiscoveryObservation;
    use std::sync::Mutex;

    struct RecordingSink {
        observations: Mutex<Vec<DiscoveryObservation>>,
        fail: bool,
    }

    impl crate::host_control::DiscoveryObservationSink for RecordingSink {
        fn append(
            &self,
            _project_id: &str,
            _station_id: &str,
            observations: &[DiscoveryObservation],
        ) -> Result<(), &'static str> {
            if self.fail {
                return Err("discovery_inbox_commit_failed");
            }
            self.observations
                .lock()
                .unwrap()
                .extend_from_slice(observations);
            Ok(())
        }
    }

    fn reply() -> crate::discovery_dispatch::ValidatedDiscoveryReply {
        crate::discovery_dispatch::ValidatedDiscoveryReply {
            devices: vec![serde_json::json!({
                "device_instance": 1001,
                "vendor_id": 42,
                "source_network": 0,
                "source_mac_hex": "0A0A0A02BAC0",
                "source_mac_length": 6,
                "source_address_hex": "",
                "max_apdu": 1476,
                "segmentation": 0,
                "address_conflict": false
            })],
            complete: true,
            overflow: false,
            elapsed_ms: 10,
        }
    }

    #[test]
    fn validated_reply_is_persisted_before_success_count_is_returned() {
        let sink = RecordingSink {
            observations: Mutex::new(Vec::new()),
            fail: false,
        };
        let count = persist_validated_discovery_reply(
            Some(&sink),
            "project-1",
            "station-1",
            "bacnet-driver-1",
            "correlation-1",
            &reply(),
            1_800_000_000_000,
        )
        .unwrap();
        assert_eq!(count, 1);
        let saved = sink.observations.lock().unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].source_driver_id, "bacnet-driver-1");
        assert_eq!(saved[0].identity_evidence[0].value, "42");
    }

    #[test]
    fn missing_or_failing_sink_never_reports_persisted_observations() {
        assert_eq!(
            persist_validated_discovery_reply(
                None,
                "project-1",
                "station-1",
                "bacnet-driver-1",
                "correlation-1",
                &reply(),
                1_800_000_000_000,
            ),
            Err("discovery_persistence_unavailable")
        );
        let sink = RecordingSink {
            observations: Mutex::new(Vec::new()),
            fail: true,
        };
        assert_eq!(
            persist_validated_discovery_reply(
                Some(&sink),
                "project-1",
                "station-1",
                "bacnet-driver-1",
                "correlation-1",
                &reply(),
                1_800_000_000_000,
            ),
            Err("discovery_inbox_commit_failed")
        );
    }
}

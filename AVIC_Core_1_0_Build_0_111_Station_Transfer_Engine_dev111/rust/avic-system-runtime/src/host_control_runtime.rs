//! Single-owner, bounded command queue for the local Runtime Host control plane.
//!
//! This module deliberately does not open a socket or named pipe. Platform
//! transports must authenticate their peer, enforce ACLs, frame requests and
//! submit bounded bodies through this queue. The WorkerSupervisor is moved
//! into one dedicated thread and is never shared with connection threads.

use crate::host_control::{
    host_control_error_response_bytes, HostControlError, HostControlOperation,
    HostControlProvisioningDeps, HostControlRequest, StagedStartDriverInstance,
    MAX_HOST_CONTROL_FRAME_BYTES,
};
use crate::host_generation_ledger::HostGenerationLedger;
use crate::host_instance_table::HostInstanceTable;
use crate::worker_registry::WorkerRegistry;
use crate::WorkerSupervisor;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Maximum interval between autonomous Supervisor watchdog cycles.
pub const SUPERVISOR_WATCHDOG_INTERVAL: Duration = Duration::from_millis(100);
/// Renew 30-second Station leases well before their deadline.
pub const WORKER_BINDING_RENEW_INTERVAL: Duration = Duration::from_secs(10);

pub const HOST_CONTROL_QUEUE_CAPACITY: usize = 128;

type InternalHostOperation = Box<
    dyn FnOnce(
            &mut WorkerSupervisor,
            &HostInstanceTable,
            Option<&HostControlProvisioningDeps>,
        ) -> Result<Vec<u8>, HostControlError>
        + Send,
>;

enum Command {
    Request {
        body: Vec<u8>,
        response: SyncSender<Result<Vec<u8>, HostControlError>>,
    },
    /// Typed in-process work only. This variant has no wire representation and
    /// cannot be submitted through the Host Control socket/API.
    Internal {
        operation: InternalHostOperation,
        response: SyncSender<Result<Vec<u8>, HostControlError>>,
    },
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostControlSubmitError {
    EmptyFrame,
    FrameTooLarge,
    InvalidPayload,
    QueueFull,
    ServiceStopped,
}

impl std::fmt::Display for HostControlSubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFrame => write!(f, "Host Control request frame is empty"),
            Self::FrameTooLarge => write!(f, "Host Control request frame is too large"),
            Self::InvalidPayload => write!(f, "Host Control request payload is invalid"),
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

/// Late-bound, cloneable Host Owner handle used to break Station/Host startup
/// ordering without exposing Supervisor. The slot is empty until the Host
/// Owner is ready; Station BACnet writes fail closed while it is empty.
#[derive(Clone, Default)]
pub struct HostControlClientSlot {
    client: Arc<RwLock<Option<HostControlClient>>>,
}

impl HostControlClientSlot {
    /// Install the sole Host Owner client once startup has completed.
    pub fn attach(&self, client: HostControlClient) -> io::Result<()> {
        let mut slot = self
            .client
            .write()
            .map_err(|_| io::Error::other("Host Control client slot poisoned"))?;
        if slot.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Host Control client already attached",
            ));
        }
        *slot = Some(client);
        Ok(())
    }

    /// Submit through the currently attached Host Owner; an empty slot is a hard denial.
    pub fn submit_bacnet_point_write(
        &self,
        request: HostBacnetPointWriteRequest,
    ) -> Result<HostControlPendingRequest, HostControlSubmitError> {
        self.client()
            .ok_or(HostControlSubmitError::ServiceStopped)?
            .submit_bacnet_point_write_for_principal(request)
    }

    pub(crate) fn client(&self) -> Option<HostControlClient> {
        self.client.read().ok()?.clone()
    }
}

/// One accepted Host request whose result can be awaited by a non-owner thread.
/// Holding this value never blocks the Station owner or the Host submitter.
/// Host-owner-only BACnet point write request. Every identity field must
/// come from trusted Station/Host state, never from decoded APDU fields.
pub struct HostBacnetPointWriteRequest {
    pub request_id: String,
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub driver_instance_id: String,
    pub principal_id: String,
    pub point_id: String,
    pub device_instance: u64,
    pub object_type: u64,
    pub object_instance: u64,
    pub property_id: u64,
    pub array_index: u64,
    pub priority: u64,
    pub value: serde_json::Value,
    pub timeout_ms: u64,
}

pub struct HostControlPendingRequest {
    receiver: Receiver<Result<Vec<u8>, HostControlError>>,
}

impl HostControlPendingRequest {
    /// Poll completion without blocking an owner/event-loop thread.
    /// A missing result means the Host request is still in flight; it is never
    /// interpreted as success and does not consume the pending handle.
    pub fn try_wait(&self) -> io::Result<Option<Vec<u8>>> {
        match self.receiver.try_recv() {
            Ok(result) => result
                .map(Some)
                .map_err(|error| io::Error::other(format!("{error:?}"))),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "Host Control dispatcher stopped",
            )),
        }
    }

    #[cfg(test)]
    pub(crate) fn try_wait_bacnet_point_write(
        &self,
    ) -> io::Result<Option<Result<serde_json::Value, String>>> {
        let Some(bytes) = self.try_wait()? else {
            return Ok(None);
        };
        let envelope: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Host BACnet write result",
            )
        })?;
        let Some(object) = envelope.as_object() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Host BACnet write result must be an outcome object",
            ));
        };
        match (object.get("ok"), object.get("error")) {
            (Some(value), None) if value != &serde_json::Value::Bool(false) && !value.is_null() => {
                Ok(Some(Ok(value.clone())))
            }
            (Some(serde_json::Value::Bool(false)), None) => {
                Ok(Some(Err("host_rejected_bacnet_point_write".to_owned())))
            }
            (None, Some(serde_json::Value::String(reason))) if !reason.is_empty() => {
                Ok(Some(Err(reason.clone())))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Host BACnet write result must contain exactly one valid outcome",
            )),
        }
    }

    pub(crate) fn try_wait_bacnet_point_write_batch(
        &self,
    ) -> io::Result<Option<Vec<Result<serde_json::Value, String>>>> {
        let Some(bytes) = self.try_wait()? else {
            return Ok(None);
        };
        let envelope: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Host BACnet batch result",
            )
        })?;
        let results = envelope
            .get("results")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "BACnet batch results missing")
            })?;
        let mut decoded = Vec::with_capacity(results.len());
        for result in results {
            let object = result.as_object().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "BACnet batch item must be an object",
                )
            })?;
            match (object.get("ok"), object.get("error")) {
                (Some(value), None)
                    if value != &serde_json::Value::Bool(false) && !value.is_null() =>
                {
                    decoded.push(Ok(value.clone()));
                }
                (Some(serde_json::Value::Bool(false)), None) => {
                    decoded.push(Err("host_rejected_bacnet_point_write".to_owned()));
                    break;
                }
                (None, Some(serde_json::Value::String(reason))) if !reason.is_empty() => {
                    decoded.push(Err(reason.clone()));
                    break;
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid BACnet batch item outcome",
                    ))
                }
            }
        }
        if decoded.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "empty BACnet batch result",
            ));
        }
        Ok(Some(decoded))
    }

    /// Poll a typed BACnet point-write completion. None remains pending;
    /// an error envelope is a failed command, never an ACK.
    pub fn wait(self, timeout: Duration) -> io::Result<Vec<u8>> {
        self.receiver
            .recv_timeout(timeout)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Host Control response deadline exceeded",
                ),
                mpsc::RecvTimeoutError::Disconnected => io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "Host Control dispatcher stopped",
                ),
            })?
            .map_err(|error| io::Error::other(format!("{error:?}")))
    }
}

/// Request/response contract shared by in-process and authenticated local IPC
/// clients. Callers must bound the request with a deadline.
pub trait HostControlRequestClient: Send + Sync {
    fn request(&self, body: Vec<u8>, timeout: Duration) -> io::Result<Vec<u8>>;
}

impl HostControlRequestClient for HostControlClient {
    fn request(&self, body: Vec<u8>, timeout: Duration) -> io::Result<Vec<u8>> {
        let response = self
            .submit(body)
            .map_err(|error| io::Error::other(error.to_string()))?
            .recv_timeout(timeout)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Host Control response deadline exceeded",
                ),
                mpsc::RecvTimeoutError::Disconnected => io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "Host Control dispatcher stopped",
                ),
            })?
            .map_err(|error| io::Error::other(format!("{error:?}")))?;
        Ok(response)
    }
}

impl HostControlClient {
    /// Submit an authorized BACnet point write to the sole Host Owner.
    /// The caller must resolve all identity/scope fields from trusted Station
    /// bindings and the peer registry before invoking this method. The decoded
    /// BACnet APDU is not an authority source.
    pub(crate) fn submit_bacnet_point_write_for_principal(
        &self,
        request: HostBacnetPointWriteRequest,
    ) -> Result<HostControlPendingRequest, HostControlSubmitError> {
        self.submit_internal(move |supervisor, table, deps| {
            let Some(deps) = deps else {
                return Err(HostControlError::InvalidPayload);
            };
            let result = crate::host_control::run_bacnet_point_write_command_for_principal(
                supervisor,
                table,
                deps,
                &request.request_id,
                &request.installation_id,
                &request.project_id,
                &request.station_id,
                &request.driver_instance_id,
                &request.principal_id,
                &request.point_id,
                request.device_instance,
                request.object_type,
                request.object_instance,
                request.property_id,
                request.array_index,
                request.priority,
                request.value,
                request.timeout_ms,
            );
            let envelope = match result {
                Ok(value) => serde_json::json!({"ok": value}),
                Err(reason) => serde_json::json!({"error": reason}),
            };
            serde_json::to_vec(&envelope).map_err(|_| HostControlError::InvalidPayload)
        })
    }

    pub(crate) fn submit_bacnet_point_write_batch_for_principal(
        &self,
        requests: Vec<HostBacnetPointWriteRequest>,
    ) -> Result<HostControlPendingRequest, HostControlSubmitError> {
        const MAX_BATCH_WRITES: usize = 64;
        if requests.is_empty()
            || requests.len() > MAX_BATCH_WRITES
            || requests.iter().any(|request| {
                request.request_id.trim().is_empty()
                    || request.request_id.len() > 60
                    || request.installation_id.trim().is_empty()
                    || request.project_id.trim().is_empty()
                    || request.station_id.trim().is_empty()
                    || request.driver_instance_id.trim().is_empty()
                    || request.principal_id.trim().is_empty()
                    || request.point_id.trim().is_empty()
                    || request.property_id != 85
                    || request.array_index != u64::from(u32::MAX)
                    || !(1..=16).contains(&request.priority)
                    || request.timeout_ms == 0
                    || request.timeout_ms > 30_000
            })
        {
            return Err(HostControlSubmitError::InvalidPayload);
        }
        let mut ids = std::collections::BTreeSet::new();
        if requests
            .iter()
            .any(|request| !ids.insert(request.request_id.clone()))
        {
            return Err(HostControlSubmitError::InvalidPayload);
        }
        self.submit_internal(move |supervisor, table, deps| {
            let Some(deps) = deps else {
                return Err(HostControlError::InvalidPayload);
            };
            let mut results = Vec::with_capacity(requests.len());
            for request in requests {
                let result = crate::host_control::run_bacnet_point_write_command_for_principal(
                    supervisor,
                    table,
                    deps,
                    &request.request_id,
                    &request.installation_id,
                    &request.project_id,
                    &request.station_id,
                    &request.driver_instance_id,
                    &request.principal_id,
                    &request.point_id,
                    request.device_instance,
                    request.object_type,
                    request.object_instance,
                    request.property_id,
                    request.array_index,
                    request.priority,
                    request.value,
                    request.timeout_ms,
                );
                match result {
                    Ok(value) => results.push(serde_json::json!({"ok": value})),
                    Err(reason) => {
                        results.push(serde_json::json!({"error": reason}));
                        break;
                    }
                }
            }
            serde_json::to_vec(&serde_json::json!({"results": results}))
                .map_err(|_| HostControlError::InvalidPayload)
        })
    }

    /// Accept one bounded request and return a one-shot completion handle.
    /// Submission never waits for queue capacity. Callers on an owner thread
    /// must return to their event loop before waiting for this completion.
    pub fn submit_pending(
        &self,
        body: Vec<u8>,
    ) -> Result<HostControlPendingRequest, HostControlSubmitError> {
        self.submit(body)
            .map(|receiver| HostControlPendingRequest { receiver })
    }

    /// Submit trusted in-process work to the sole Host Owner without exposing
    /// WorkerSupervisor or a new operation on the public Host Control protocol.
    /// The caller receives a pending handle and must not wait on a Station owner
    /// thread: the operation may itself need Station Runtime services.
    pub(crate) fn submit_internal<F>(
        &self,
        operation: F,
    ) -> Result<HostControlPendingRequest, HostControlSubmitError>
    where
        F: FnOnce(
                &mut WorkerSupervisor,
                &HostInstanceTable,
                Option<&HostControlProvisioningDeps>,
            ) -> Result<Vec<u8>, HostControlError>
            + Send
            + 'static,
    {
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        let command = Command::Internal {
            operation: Box::new(operation),
            response: response_tx,
        };
        match self.sender.try_send(command) {
            Ok(()) => Ok(HostControlPendingRequest {
                receiver: response_rx,
            }),
            Err(TrySendError::Full(_)) => Err(HostControlSubmitError::QueueFull),
            Err(TrySendError::Disconnected(_)) => Err(HostControlSubmitError::ServiceStopped),
        }
    }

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
        let bacnet_point_write_slot = provisioning_deps.bacnet_point_write_slot.clone();
        let runtime = Self::start_internal(
            move || {
                WorkerSupervisor::new_with_state_dir(&supervisor_state)
                    .map_err(|error| io::Error::other(error.to_string()))
            },
            Arc::new(registry),
            Some(journal_path),
            Some(shutdown_signal),
            Some(provisioning_deps),
        )?;
        if let Some(slot) = bacnet_point_write_slot {
            if let Err(error) = slot.attach(runtime.client()) {
                let _ = runtime.shutdown();
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("BACnet Station point-write Host slot attachment failed: {error}"),
                ));
            }
        }
        Ok(runtime)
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
                                if matches!(
                                    event.action,
                                    crate::WatchdogAction::HeartbeatSent
                                        | crate::WatchdogAction::ProcessSpawned
                                ) {
                                    continue;
                                }
                                if let Some(deps) = provisioning_deps.as_ref() {
                                    if crate::host_control::fence_watchdog_worker_data_plane(deps, &instance_table, &event).is_err() {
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
    // Revision 1 is installed by ActivateBinding. Keep the next revision and
    // last renewal time per exact active session; sessions are process-ephemeral.
    let mut lease_renewals: BTreeMap<String, (u64, Instant)> = BTreeMap::new();
    // COV TSM requests survive dispatcher cycles but never cross a Station
    // session boundary; a fresh session replays durable desired intent instead.
    let mut pending_cov: BTreeMap<String, Vec<crate::host_control::PendingBacnetClientCovStatus>> =
        BTreeMap::new();
    let mut cov_initialized_sessions: BTreeSet<String> = BTreeSet::new();

    'dispatcher: loop {
        let mut watchdog_events = watchdog_tick(&mut supervisor);
        let mut endpoint_fence_failure = None;
        if let Some(deps) = provisioning_deps.as_ref() {
            for event in &watchdog_events {
                if event.action == crate::WatchdogAction::HeartbeatSent {
                    continue;
                }
                if event.action == crate::WatchdogAction::ProcessSpawned {
                    // A watchdog restart is a new process incarnation. It may
                    // not inherit the previous Station session/epoch; only a
                    // fresh staged Start transaction can bind and arm it.
                    if !pending_starts.contains_key(&event.worker_id)
                        && instance_table
                            .active_runtime_sessions()
                            .iter()
                            .any(|session| session.worker_id == event.worker_id)
                    {
                        endpoint_fence_failure = Some((
                            event.worker_id.clone(),
                            "worker_restart_requires_new_station_session",
                        ));
                        break;
                    }
                    continue;
                }
                if pending_starts.contains_key(&event.worker_id) {
                    continue;
                }
                if let Err(error) = crate::host_control::fence_watchdog_worker_data_plane(
                    deps,
                    instance_table,
                    event,
                ) {
                    endpoint_fence_failure = Some((event.worker_id.clone(), error));
                    break;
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

        // Keep every ACTIVE Station lease alive from the sole Supervisor
        // owner. A renewal failure is fail-closed: dropping Supervisor reaps
        // Workers, while Station independently expires and marks their points
        // CommLost if the owner channel is unavailable.
        if let Some(deps) = provisioning_deps.as_ref() {
            let active_sessions = instance_table.active_runtime_sessions();
            lease_renewals.retain(|session_id, _| {
                active_sessions
                    .iter()
                    .any(|session| &session.session_id == session_id)
            });
            for session in active_sessions {
                let entry = lease_renewals
                    .entry(session.session_id.clone())
                    .or_insert((1, Instant::now()));
                if entry.1.elapsed() < WORKER_BINDING_RENEW_INTERVAL {
                    continue;
                }
                let Some(next_revision) = entry.0.checked_add(1) else {
                    eprintln!("AVIC Runtime Host Worker lease revision overflow");
                    if let Some(signal) = shutdown_signal.as_ref() {
                        signal.store(true, Ordering::Release);
                    }
                    break 'dispatcher;
                };
                if let Err(error) = deps
                    .runtime_client
                    .renew_worker_binding_lease(&session.session_id, next_revision)
                {
                    eprintln!(
                        "AVIC Runtime Host could not renew Worker lease {}; entering fail-closed shutdown: {error}",
                        session.worker_id
                    );
                    if let Some(signal) = shutdown_signal.as_ref() {
                        signal.store(true, Ordering::Release);
                    }
                    break 'dispatcher;
                }
                *entry = (next_revision, Instant::now());
            }
        }

        // Station owns COV desired state and retry/renewal deadlines. The
        // Host owner dispatches only against the exact ACTIVE session and
        // advances TSM correlations incrementally on each 100 ms cycle.
        if let Some(deps) = provisioning_deps.as_ref() {
            let active_sessions = instance_table.active_runtime_sessions();
            pending_cov.retain(|session_id, _| {
                active_sessions
                    .iter()
                    .any(|session| &session.session_id == session_id)
            });
            cov_initialized_sessions.retain(|session_id| {
                active_sessions
                    .iter()
                    .any(|session| &session.session_id == session_id)
            });
            for session in active_sessions {
                let restore_session_intent =
                    cov_initialized_sessions.insert(session.session_id.clone());
                let pending = pending_cov.entry(session.session_id.clone()).or_default();
                match crate::host_control::pump_bacnet_client_cov_for_session(
                    &mut supervisor,
                    instance_table,
                    deps.runtime_client.as_ref(),
                    &session,
                    pending,
                    restore_session_intent,
                ) {
                    Ok((dispatched, failed)) if dispatched > 0 || failed > 0 => {
                        eprintln!(
                            "AVIC BACnet client COV pump session={} dispatched={} failed={}",
                            session.session_id, dispatched, failed
                        );
                    }
                    Ok(_) => {}
                    Err(error) => {
                        if restore_session_intent {
                            cov_initialized_sessions.remove(&session.session_id);
                        }
                        eprintln!(
                            "AVIC BACnet client COV pump deferred for session {}: {error}",
                            session.session_id
                        );
                    }
                }
            }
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

        // One bounded BACnet PollList dispatcher owns the Host-side bridge.
        // Station remains the sole owner of Niagara DIBS timing; this owner
        // turn only drains, resolves the active signed Artifact and dispatches
        // through the fenced BACnet Worker. Never dispatch from an API thread.
        if let Some(deps) = provisioning_deps.as_ref() {
            match crate::host_control::dispatch_due_bacnet_poll_lists(
                &mut supervisor,
                instance_table,
                deps.runtime_client.as_ref(),
                8,
            ) {
                Ok(summary) => {
                    if summary
                        .get("due_count")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0)
                        > 0
                    {
                        eprintln!("AVIC BACnet PollList Host turn: {summary}");
                    }
                }
                Err(error) => {
                    eprintln!("AVIC BACnet PollList Host turn deferred: {error}");
                    if error == "bacnet_poll_requeue_failed" {
                        // A drained scheduler obligation could not be returned.
                        // Stop the Host owner rather than continue with a silent gap.
                        if let Some(signal) = shutdown_signal.as_ref() {
                            signal.store(true, Ordering::Release);
                        }
                        break 'dispatcher;
                    }
                }
            }
        }

        match receiver.recv_timeout(SUPERVISOR_WATCHDOG_INTERVAL) {
            Ok(Command::Internal {
                operation,
                response,
            }) => {
                // Internal callbacks run only on the Host owner thread. Missing
                // production dependencies are passed as None so each operation
                // must explicitly fail closed rather than invent authority.
                let result = operation(&mut supervisor, instance_table, provisioning_deps.as_ref());
                let _ = response.send(result);
            }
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
    // Dropping Supervisor here stops all owned workers on its sole owner thread.
}

/// A PollList is a scheduler obligation, not a best-effort packet. Return it
/// to Station DIBS when the active path is temporarily unavailable so a Worker
/// restart, transient IPC failure, or short network outage cannot silently
/// consume the only scheduled acquisition for that bucket. Permanent contract
/// errors are deliberately not retried: they require engineering correction.
pub(crate) fn bacnet_poll_dispatch_error_is_retryable(error: &str) -> bool {
    matches!(
        error,
        "bacnet_poll_target_not_active"
            | "bacnet_point_worker_command_failed"
            | "bacnet_poll_worker_batch_failed"
            | "bacnet_poll_telemetry_publish_failed"
            | "bacnet_poll_point_read_transient"
            | "driver_instance_not_registered"
            | "driver_instance_not_active"
            | "driver_instance_worker_not_running"
            | "driver_instance_worker_not_found"
            | "driver_instance_runtime_binding_unavailable"
    )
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

    #[test]
    fn bacnet_poll_lists_are_requeued_only_for_transient_dispatch_failures() {
        for error in [
            "bacnet_poll_target_not_active",
            "bacnet_point_worker_command_failed",
            "bacnet_poll_worker_batch_failed",
            "bacnet_poll_telemetry_publish_failed",
            "bacnet_poll_point_read_transient",
            "driver_instance_not_registered",
            "driver_instance_not_active",
            "driver_instance_worker_not_running",
            "driver_instance_worker_not_found",
            "driver_instance_runtime_binding_unavailable",
        ] {
            assert!(
                bacnet_poll_dispatch_error_is_retryable(error),
                "{error} must preserve the Niagara PollList obligation"
            );
        }

        for error in [
            "bacnet_poll_list_invalid",
            "bacnet_poll_list_duplicate_point",
            "bacnet_poll_driver_protocol_mismatch",
            "bacnet_poll_point_read_failed",
            "bacnet_poll_telemetry_ingress_not_admitted",
            "driver_protocol_mismatch",
            "bacnet_poll_target_ambiguous",
        ] {
            assert!(
                !bacnet_poll_dispatch_error_is_retryable(error),
                "{error} is a permanent contract error and must not spin in DIBS"
            );
        }
    }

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
    fn pending_submission_returns_before_host_response_and_can_be_awaited() {
        let runtime = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let pending = runtime
            .client()
            .submit_pending(request("ping", json!({})))
            .unwrap();
        let bytes = pending.wait(Duration::from_secs(2)).unwrap();
        let response: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(response["ok"], true);
        runtime.shutdown().unwrap();
    }

    #[test]
    fn internal_submission_runs_only_on_host_owner_and_returns_pending_result() {
        let runtime = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let pending = runtime
            .client()
            .submit_internal(|_supervisor, _table, deps| {
                if deps.is_some() {
                    return Err(HostControlError::InvalidPayload);
                }
                Ok(b"host-owner-internal-result".to_vec())
            })
            .unwrap();
        assert_eq!(
            pending.wait(Duration::from_secs(2)).unwrap(),
            b"host-owner-internal-result".to_vec()
        );
        runtime.shutdown().unwrap();
    }

    #[test]
    fn bacnet_point_write_slot_fails_closed_until_host_owner_is_attached() {
        let slot = HostControlClientSlot::default();
        let request = HostBacnetPointWriteRequest {
            request_id: "bacnet-write-slot-test".to_owned(),
            installation_id: "installation".to_owned(),
            project_id: "project".to_owned(),
            station_id: "station".to_owned(),
            driver_instance_id: "driver".to_owned(),
            principal_id: "principal".to_owned(),
            point_id: "point".to_owned(),
            device_instance: 1,
            object_type: 0,
            object_instance: 1,
            property_id: 85,
            array_index: u64::MAX,
            priority: 8,
            value: serde_json::json!(42),
            timeout_ms: 1_000,
        };
        assert!(matches!(
            slot.submit_bacnet_point_write(request),
            Err(HostControlSubmitError::ServiceStopped)
        ));
    }

    #[test]
    fn bacnet_point_write_slot_rejects_a_second_host_owner() {
        let first = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let second = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let slot = HostControlClientSlot::default();

        slot.attach(first.client()).unwrap();
        let error = slot
            .attach(second.client())
            .expect_err("the Station bridge must stay bound to its first Host owner");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);

        first.shutdown().unwrap();
        second.shutdown().unwrap();
    }

    #[test]
    fn bacnet_point_write_slot_routes_to_attached_host_owner_and_never_fabricates_ack() {
        let runtime = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let slot = HostControlClientSlot::default();
        slot.attach(runtime.client()).unwrap();

        let request = HostBacnetPointWriteRequest {
            request_id: "bacnet-write-slot-owner-test".to_owned(),
            installation_id: "installation".to_owned(),
            project_id: "project".to_owned(),
            station_id: "station".to_owned(),
            driver_instance_id: "driver".to_owned(),
            principal_id: "principal".to_owned(),
            point_id: "point".to_owned(),
            device_instance: 1,
            object_type: 0,
            object_instance: 1,
            property_id: 85,
            array_index: u64::MAX,
            priority: 8,
            value: serde_json::json!(42),
            timeout_ms: 1_000,
        };
        let pending = slot.submit_bacnet_point_write(request).unwrap();
        // This test Host intentionally has no production provisioning
        // dependencies. Reaching it proves the slot forwarded to the sole
        // Host Owner; the missing authority context must reject the command.
        let error = pending
            .wait(Duration::from_secs(2))
            .expect_err("unprovisioned Host must never acknowledge a BACnet write");
        assert_eq!(error.kind(), io::ErrorKind::Other);

        runtime.shutdown().unwrap();
    }

    #[test]
    fn bacnet_batch_write_completion_preserves_ordered_results() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let pending = HostControlPendingRequest { receiver };
        sender
            .send(Ok(
                br#"{"results":[{"ok":{"command_id":"one"}},{"ok":{"command_id":"two"}}]}"#
                    .to_vec(),
            ))
            .unwrap();
        let results = pending
            .try_wait_bacnet_point_write_batch()
            .unwrap()
            .unwrap();
        assert_eq!(
            results,
            vec![
                Ok(serde_json::json!({"command_id":"one"})),
                Ok(serde_json::json!({"command_id":"two"}))
            ]
        );
    }

    #[test]
    fn bacnet_batch_write_completion_stops_at_first_host_failure() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let pending = HostControlPendingRequest { receiver };
        sender
            .send(Ok(
                br#"{"results":[{"ok":{"command_id":"one"}},{"error":"worker_timeout"}]}"#.to_vec(),
            ))
            .unwrap();
        let results = pending
            .try_wait_bacnet_point_write_batch()
            .unwrap()
            .unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0], Ok(serde_json::json!({"command_id":"one"})));
        assert_eq!(results[1], Err("worker_timeout".to_owned()));
    }

    #[test]
    fn bacnet_batch_write_completion_rejects_empty_or_malformed_results() {
        for bytes in [
            br#"{"results":[]}"#.to_vec(),
            br#"{"results":[{"ok":null}]}"#.to_vec(),
            br#"{"results":[{"ok":true,"error":"ambiguous"}]}"#.to_vec(),
            br#"{"results":[{"error":""}]}"#.to_vec(),
            br#"{"results":"not-an-array"}"#.to_vec(),
        ] {
            let (sender, receiver) = mpsc::sync_channel(1);
            let pending = HostControlPendingRequest { receiver };
            sender.send(Ok(bytes)).unwrap();
            assert_eq!(
                pending
                    .try_wait_bacnet_point_write_batch()
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn bacnet_batch_write_submission_rejects_empty_duplicate_and_non_present_value_targets() {
        let runtime = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let client = runtime.client();
        assert!(matches!(
            client.submit_bacnet_point_write_batch_for_principal(Vec::new()),
            Err(HostControlSubmitError::InvalidPayload)
        ));

        let make_request = |request_id: &str, array_index: u64| HostBacnetPointWriteRequest {
            request_id: request_id.to_owned(),
            installation_id: "installation".to_owned(),
            project_id: "project".to_owned(),
            station_id: "station".to_owned(),
            driver_instance_id: "driver".to_owned(),
            principal_id: "principal".to_owned(),
            point_id: format!("point-{request_id}"),
            device_instance: 1,
            object_type: 0,
            object_instance: 1,
            property_id: 85,
            array_index,
            priority: 8,
            value: serde_json::json!({"kind":"real","value":42.0}),
            timeout_ms: 1_000,
        };
        assert!(matches!(
            client.submit_bacnet_point_write_batch_for_principal(vec![
                make_request("duplicate", u64::from(u32::MAX)),
                make_request("duplicate", u64::MAX),
            ]),
            Err(HostControlSubmitError::InvalidPayload)
        ));
        assert!(matches!(
            client.submit_bacnet_point_write_batch_for_principal(vec![make_request(
                "array-target",
                0
            )]),
            Err(HostControlSubmitError::InvalidPayload)
        ));
        assert!(client
            .submit_bacnet_point_write_batch_for_principal(vec![make_request(
                "valid-present-value",
                u64::from(u32::MAX),
            )])
            .is_ok());
        runtime.shutdown().unwrap();
    }

    #[test]
    fn bacnet_write_completion_treats_host_ok_false_as_rejection() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let pending = HostControlPendingRequest { receiver };
        sender.send(Ok(br#"{"ok":false}"#.to_vec())).unwrap();
        assert_eq!(
            pending.try_wait_bacnet_point_write().unwrap(),
            Some(Err("host_rejected_bacnet_point_write".to_owned()))
        );
    }

    #[test]
    fn bacnet_write_completion_rejects_ambiguous_or_malformed_envelopes() {
        for bytes in [
            br#"{"ok":null}"#.to_vec(),
            br#"{"ok":true,"error":"conflict"}"#.to_vec(),
            br#"{"error":""}"#.to_vec(),
            br#"[]"#.to_vec(),
        ] {
            let (sender, receiver) = mpsc::sync_channel(1);
            let pending = HostControlPendingRequest { receiver };
            sender.send(Ok(bytes)).unwrap();
            assert_eq!(
                pending.try_wait_bacnet_point_write().unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn pending_try_wait_is_nonblocking_and_reports_only_real_completion() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let pending = HostControlPendingRequest { receiver };

        assert!(pending.try_wait().unwrap().is_none());

        sender.send(Ok(b"host-result".to_vec())).unwrap();
        assert_eq!(pending.try_wait().unwrap(), Some(b"host-result".to_vec()));
    }

    #[test]
    fn pending_try_wait_reports_dispatcher_disconnect() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let pending = HostControlPendingRequest { receiver };
        drop(sender);

        let error = pending.try_wait().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
    }

    #[test]
    fn pending_wait_enforces_deadline_without_fabricating_a_result() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let pending = HostControlPendingRequest { receiver };
        let error = pending.wait(Duration::from_millis(1)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        drop(sender);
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

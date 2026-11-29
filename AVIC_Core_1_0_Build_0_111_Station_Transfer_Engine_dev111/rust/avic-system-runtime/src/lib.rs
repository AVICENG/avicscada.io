//! Protocol-agnostic process supervision for AVIC native workers.
//!
//! This crate owns process lifecycle only. It does not implement BACnet,
//! Modbus, MQTT, OPC UA, S7, KNX, point semantics, or field control.
//! Protocol IPC remains an explicit, separately versioned contract.

mod epoch;
pub mod ipc;
pub mod lifecycle;
mod process_host;

use epoch::SupervisorEpochLock;
use ipc::{IpcEnvelope, WorkerScope};
use lifecycle::{
    transition_allowed, WorkerGeneration, WorkerIdentity, WorkerLifecycleState, WorkerReady,
};
use process_host::{ProcessContainment, ProcessExit, VerifiedExecutable, WorkerProcess};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use uuid::Uuid;

const IPC_QUEUE_CAPACITY: usize = 128;
const MAX_OUTSTANDING_REQUESTS: usize = 128;
const DEFAULT_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const IPC_QUEUE_MAX_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_SEND_TIMEOUT: Duration = Duration::from_secs(2);
const STDERR_TAIL_CAPACITY: usize = 16 * 1024;

/// Maximum UTF-8 JSON body size for the stable avic.driver.ipc v1 wire format.
pub const MAX_IPC_FRAME_BYTES: usize = 1024 * 1024;

/// Read one length-prefixed IPC body. The four-byte prefix is unsigned
/// big-endian; the body is UTF-8 JSON validated by the Python Core contract.
pub fn read_ipc_frame<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    let mut received = 0usize;
    while received < header.len() {
        match reader.read(&mut header[received..])? {
            0 if received == 0 => return Ok(None),
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated AVIC IPC frame header",
                ))
            }
            count => received += count,
        }
    }

    let length = u32::from_be_bytes(header) as usize;
    if length == 0 || length > MAX_IPC_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "AVIC IPC frame length is outside allowed bounds",
        ));
    }

    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated AVIC IPC frame body",
            )
        } else {
            error
        }
    })?;
    std::str::from_utf8(&body).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "AVIC IPC frame body is not UTF-8",
        )
    })?;
    Ok(Some(body))
}

/// Write one complete AVIC IPC v1 frame without changing its JSON payload.
pub fn write_ipc_frame<W: Write>(writer: &mut W, body: &[u8]) -> io::Result<()> {
    if body.is_empty() || body.len() > MAX_IPC_FRAME_BYTES || body.len() > u32::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "AVIC IPC frame length is outside allowed bounds",
        ));
    }
    std::str::from_utf8(body).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "AVIC IPC frame body is not UTF-8",
        )
    })?;
    writer.write_all(&(body.len() as u32).to_be_bytes())?;
    writer.write_all(body)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerSpec {
    pub id: String,
    pub executable: PathBuf,
    /// SHA-256 pinned by the trusted Driver Manager launch descriptor.
    pub expected_executable_sha256: String,
    /// Immutable identity expected on every IPC frame.
    pub expected_scope: WorkerScope,
    /// Trusted build identity expected in the correlated READY response.
    pub expected_identity: WorkerIdentity,
    pub args: Vec<OsString>,
    pub restart: RestartPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestartPolicy {
    pub max_restarts: u32,
    pub initial_backoff: Duration,
    pub maximum_backoff: Duration,
    pub startup_timeout: Duration,
    pub heartbeat_interval: Duration,
    pub heartbeat_timeout: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            max_restarts: 3,
            initial_backoff: Duration::from_millis(250),
            maximum_backoff: Duration::from_secs(10),
            startup_timeout: Duration::from_secs(10),
            heartbeat_interval: Duration::from_secs(5),
            heartbeat_timeout: Duration::from_secs(15),
        }
    }
}

impl RestartPolicy {
    pub fn validate(self) -> Result<Self, SupervisorError> {
        if self.initial_backoff.is_zero()
            || self.maximum_backoff < self.initial_backoff
            || self.maximum_backoff > Duration::from_secs(300)
            || self.max_restarts > 100
            || self.startup_timeout < Duration::from_millis(250)
            || self.startup_timeout > Duration::from_secs(300)
            || self.heartbeat_interval < Duration::from_millis(250)
            || self.heartbeat_interval > Duration::from_secs(60)
            || self.heartbeat_timeout <= self.heartbeat_interval
            || self.heartbeat_timeout > Duration::from_secs(300)
        {
            return Err(SupervisorError::InvalidPolicy);
        }
        Ok(self)
    }

    pub fn backoff(self, restart_number: u32) -> Duration {
        let multiplier = 1u32.checked_shl(restart_number.min(31)).unwrap_or(u32::MAX);
        self.initial_backoff
            .saturating_mul(multiplier)
            .min(self.maximum_backoff)
    }
}

fn join_finished_thread(
    handle: &mut Option<JoinHandle<()>>,
    name: &str,
    deadline: Instant,
) -> Result<(), SupervisorError> {
    loop {
        let Some(join) = handle.as_ref() else {
            return Ok(());
        };
        if join.is_finished() {
            let Some(join) = handle.take() else {
                return Err(SupervisorError::Ipc(format!(
                    "worker {name} thread handle disappeared during join"
                )));
            };
            return join
                .join()
                .map_err(|_| SupervisorError::Ipc(format!("worker {name} thread panicked")));
        }
        if Instant::now() >= deadline {
            return Err(SupervisorError::IoThreadJoinTimeout(name.to_owned()));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[derive(Debug)]
pub enum SupervisorError {
    InvalidId,
    InvalidExecutable,
    InvalidPolicy,
    DuplicateWorker(String),
    UnknownWorker(String),
    Spawn(io::Error),
    Wait(io::Error),
    Stop(io::Error),
    Ipc(String),
    HandshakeRejected(String),
    QueueFull,
    DeadlineExceeded,
    IoThreadJoinTimeout(String),
}

impl std::fmt::Display for SupervisorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId => write!(f, "worker id must be non-empty and <= 128 bytes"),
            Self::InvalidExecutable => {
                write!(f, "worker executable must be an existing absolute file")
            }
            Self::InvalidPolicy => write!(f, "restart policy is outside safe bounds"),
            Self::DuplicateWorker(id) => write!(f, "worker already registered: {id}"),
            Self::UnknownWorker(id) => write!(f, "worker is not registered: {id}"),
            Self::Spawn(e) => write!(f, "worker spawn failed: {e}"),
            Self::Wait(e) => write!(f, "worker wait failed: {e}"),
            Self::Stop(e) => write!(f, "worker stop failed: {e}"),
            Self::Ipc(detail) => write!(f, "worker IPC failed: {detail}"),
            Self::HandshakeRejected(detail) => {
                write!(f, "worker READY handshake rejected: {detail}")
            }
            Self::QueueFull => write!(f, "worker IPC outgoing queue is full"),
            Self::DeadlineExceeded => write!(f, "worker IPC send deadline exceeded"),
            Self::IoThreadJoinTimeout(name) => {
                write!(
                    f,
                    "worker {name} I/O thread did not stop before join deadline"
                )
            }
        }
    }
}
impl std::error::Error for SupervisorError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerState {
    Starting,
    Ready,
    #[deprecated(note = "use Starting or Ready; process existence is not readiness")]
    Running,
    Backoff,
    Quarantined,
    Exited,
    Stopped,
    RestartLimitReached,
}

#[derive(Debug)]
pub struct WorkerStatus {
    pub id: String,
    pub state: WorkerState,
    pub pid: Option<u32>,
    pub restart_count: u32,
    pub last_exit_code: Option<i32>,
    pub last_signal_termination: bool,
}

struct OutboundFrame {
    bytes: Vec<u8>,
    deadline: std::time::Instant,
    state: Arc<AtomicU8>,
    completion: mpsc::SyncSender<Result<(), String>>,
}

struct SpawnedWorkerIo {
    child: WorkerProcess,
    containment: Arc<ProcessContainment>,
    outbound: SyncSender<OutboundFrame>,
    outbound_bytes: Arc<AtomicUsize>,
    writer: thread::JoinHandle<()>,
    stdout_reader: thread::JoinHandle<()>,
    stderr_drainer: thread::JoinHandle<()>,
    inbound: Receiver<Result<Vec<u8>, String>>,
    inbound_overflow: Arc<AtomicU8>,
    stderr_tail: Arc<Mutex<VecDeque<u8>>>,
}

struct QueuedFrameReceipt {
    result: Receiver<Result<(), String>>,
    state: Arc<AtomicU8>,
}

struct ManagedWorker {
    spec: WorkerSpec,
    child: WorkerProcess,
    containment: Option<Arc<ProcessContainment>>,
    restart_count: u32,
    last_exit: Option<ProcessExit>,
    stopped: bool,
    outbound: Option<SyncSender<OutboundFrame>>,
    outbound_bytes: Arc<AtomicUsize>,
    writer: Option<thread::JoinHandle<()>>,
    stdout_reader: Option<thread::JoinHandle<()>>,
    stderr_drainer: Option<thread::JoinHandle<()>>,
    inbound: Option<Receiver<Result<Vec<u8>, String>>>,
    inbound_overflow: Arc<AtomicU8>,
    inbound_sequence: u64,
    outbound_sequence: u64,
    outstanding_requests: BTreeMap<String, Instant>,
    initialize_correlation_id: Option<String>,
    heartbeat_pending: Option<String>,
    last_heartbeat_at: Instant,
    startup_deadline: Option<Instant>,
    stderr_tail: Arc<Mutex<VecDeque<u8>>>,
    lifecycle_state: WorkerLifecycleState,
    generation: WorkerGeneration,
    next_restart_at: Option<Instant>,
}

impl ManagedWorker {
    fn spawn(
        spec: WorkerSpec,
        initial_generation: WorkerGeneration,
    ) -> Result<Self, SupervisorError> {
        validate_spec(&spec)?;
        let io = spawn_child_io(&spec)?;
        let startup_deadline = Instant::now() + spec.restart.startup_timeout;
        let mut worker = Self {
            spec,
            child: io.child,
            containment: Some(io.containment),
            restart_count: 0,
            last_exit: None,
            stopped: false,
            outbound: Some(io.outbound),
            outbound_bytes: io.outbound_bytes,
            writer: Some(io.writer),
            stdout_reader: Some(io.stdout_reader),
            stderr_drainer: Some(io.stderr_drainer),
            inbound: Some(io.inbound),
            inbound_overflow: io.inbound_overflow,
            inbound_sequence: 0,
            outbound_sequence: 0,
            outstanding_requests: BTreeMap::new(),
            initialize_correlation_id: None,
            heartbeat_pending: None,
            last_heartbeat_at: Instant::now(),
            startup_deadline: Some(startup_deadline),
            stderr_tail: io.stderr_tail,
            lifecycle_state: WorkerLifecycleState::Registered,
            generation: initial_generation,
            next_restart_at: None,
        };
        worker.transition_to(WorkerLifecycleState::Starting)?;
        Ok(worker)
    }

    fn transition_to(&mut self, next: WorkerLifecycleState) -> Result<(), SupervisorError> {
        if !transition_allowed(self.lifecycle_state, next) {
            return Err(SupervisorError::Ipc(format!(
                "invalid worker lifecycle transition: {:?} -> {:?}",
                self.lifecycle_state, next
            )));
        }
        self.lifecycle_state = next;
        Ok(())
    }

    fn lifecycle_state(&self) -> WorkerLifecycleState {
        self.lifecycle_state
    }

    fn generation(&self) -> WorkerGeneration {
        self.generation
    }

    fn heartbeat_due(&self, now: Instant) -> bool {
        self.lifecycle_state == WorkerLifecycleState::Ready
            && self.heartbeat_pending.is_none()
            && self.outstanding_requests.is_empty()
            && now.duration_since(self.last_heartbeat_at) >= self.spec.restart.heartbeat_interval
    }

    fn heartbeat_frame(&self) -> Result<Vec<u8>, SupervisorError> {
        let sequence = self
            .outbound_sequence
            .checked_add(1)
            .ok_or_else(|| SupervisorError::Ipc("outbound IPC sequence exhausted".to_owned()))?;
        let sent_at = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(|error| {
                SupervisorError::Ipc(format!("UTC timestamp formatting failed: {error}"))
            })?;
        let scope = &self.spec.expected_scope;
        let raw = serde_json::json!({
            "contract": "avic.driver.ipc",
            "version": 1,
            "message_id": Uuid::new_v4().to_string(),
            "kind": "ping",
            "installation_id": scope.installation_id,
            "project_id": scope.project_id,
            "station_id": scope.station_id,
            "driver_instance_id": scope.driver_instance_id,
            "worker_id": scope.worker_id,
            "generation": self.generation.value(),
            "sequence": sequence,
            "sent_at": sent_at,
            "correlation_id": null,
            "payload": {"lease": true}
        });
        serde_json::to_vec(&raw).map_err(|error| {
            SupervisorError::Ipc(format!("heartbeat envelope encoding failed: {error}"))
        })
    }

    fn accept_inbound_frame(&mut self, frame: &[u8]) -> Result<(), SupervisorError> {
        let envelope = IpcEnvelope::parse(frame).map_err(SupervisorError::Ipc)?;
        envelope
            .validate_scope(&self.spec.expected_scope)
            .map_err(SupervisorError::Ipc)?;
        envelope
            .validate_fence(self.generation.value(), self.inbound_sequence)
            .map_err(SupervisorError::Ipc)?;
        let now = Instant::now();
        if self
            .outstanding_requests
            .values()
            .any(|deadline| *deadline <= now)
        {
            // Leave the expired request registered. The independent watchdog
            // owns process fencing and recovery; the IPC reader must not turn
            // this timeout into a permanent manual stop.
            return Err(SupervisorError::DeadlineExceeded);
        }
        let outstanding_ids: std::collections::BTreeSet<String> =
            self.outstanding_requests.keys().cloned().collect();
        if let Err(error) = envelope.validate_inbound_correlation(&outstanding_ids) {
            if self.lifecycle_state == WorkerLifecycleState::Starting
                || self.lifecycle_state == WorkerLifecycleState::Recovering
                || envelope.kind == "ready"
            {
                return Err(SupervisorError::HandshakeRejected(error));
            }
            return Err(SupervisorError::Ipc(error));
        }

        if self.lifecycle_state == WorkerLifecycleState::Starting
            || self.lifecycle_state == WorkerLifecycleState::Recovering
        {
            if envelope.kind != "ready" {
                return Err(SupervisorError::HandshakeRejected(
                    "Worker sent application traffic before READY".to_owned(),
                ));
            }
            if envelope.correlation_id.as_deref() != self.initialize_correlation_id.as_deref()
                || self.initialize_correlation_id.is_none()
            {
                return Err(SupervisorError::HandshakeRejected(
                    "READY is not correlated to the initial initialize request".to_owned(),
                ));
            }
            let ready = WorkerReady::parse(&envelope.payload)
                .map_err(|error| SupervisorError::HandshakeRejected(format!("{error:?}")))?;
            self.spec
                .expected_identity
                .verify_ready(&envelope.worker_id, &ready)
                .map_err(|error| SupervisorError::HandshakeRejected(format!("{error:?}")))?;
            if self
                .startup_deadline
                .is_some_and(|deadline| deadline <= now)
            {
                return Err(SupervisorError::HandshakeRejected(
                    "READY arrived after startup deadline".to_owned(),
                ));
            }
            self.transition_to(WorkerLifecycleState::Ready)?;
            self.startup_deadline = None;
            self.last_heartbeat_at = now;
            self.heartbeat_pending = None;
        } else if envelope.kind == "ready" {
            return Err(SupervisorError::HandshakeRejected(
                "duplicate or unsolicited READY message".to_owned(),
            ));
        }

        if envelope.kind == "pong" {
            if envelope.correlation_id.as_deref() != self.heartbeat_pending.as_deref()
                || self.heartbeat_pending.is_none()
            {
                return Err(SupervisorError::Ipc(
                    "unsolicited or mismatched heartbeat pong".to_owned(),
                ));
            }
            self.heartbeat_pending = None;
            self.last_heartbeat_at = now;
        } else if envelope.correlation_id.as_deref() == self.heartbeat_pending.as_deref()
            && self.heartbeat_pending.is_some()
        {
            return Err(SupervisorError::Ipc(
                "heartbeat request must be acknowledged with pong".to_owned(),
            ));
        }
        if let Some(correlation_id) = envelope.correlation_id.as_ref() {
            self.outstanding_requests.remove(correlation_id);
        }
        self.inbound_sequence = envelope.sequence;
        Ok(())
    }

    fn isolate_inbound_overflow(&mut self) -> Result<bool, SupervisorError> {
        if self.stopped || self.inbound_overflow.load(Ordering::Acquire) != 1 {
            return Ok(false);
        }
        if !self.stopped && self.lifecycle_state != WorkerLifecycleState::Exited {
            if let Some(containment) = self.containment.as_ref() {
                containment
                    .terminate(&mut self.child)
                    .map_err(SupervisorError::Stop)?;
            }
            self.containment.take();
            self.last_exit = Some(self.child.wait().map_err(SupervisorError::Wait)?);
            self.close_io_threads()?;
            self.transition_to(WorkerLifecycleState::Exited)?;
        }
        self.inbound_overflow.store(2, Ordering::Release);
        Ok(true)
    }

    fn status(&mut self) -> Result<WorkerStatus, SupervisorError> {
        let pid = self.child.id();
        if self.isolate_inbound_overflow()? {
            return Ok(status_from(
                &self.spec.id,
                WorkerState::Exited,
                None,
                self.restart_count,
                self.last_exit,
            ));
        }
        if self.lifecycle_state == WorkerLifecycleState::Quarantined {
            return Ok(status_from(
                &self.spec.id,
                WorkerState::Quarantined,
                None,
                self.restart_count,
                self.last_exit,
            ));
        }
        if self.stopped {
            return Ok(status_from(
                &self.spec.id,
                WorkerState::Stopped,
                None,
                self.restart_count,
                self.last_exit,
            ));
        }
        if self.lifecycle_state == WorkerLifecycleState::FailedLockout {
            return Ok(status_from(
                &self.spec.id,
                WorkerState::RestartLimitReached,
                None,
                self.restart_count,
                self.last_exit,
            ));
        }
        match self.child.try_wait().map_err(SupervisorError::Wait)? {
            None => {
                let state = match self.lifecycle_state {
                    WorkerLifecycleState::Ready => WorkerState::Ready,
                    WorkerLifecycleState::Backoff => WorkerState::Backoff,
                    _ => WorkerState::Starting,
                };
                Ok(status_from(
                    &self.spec.id,
                    state,
                    Some(pid),
                    self.restart_count,
                    self.last_exit,
                ))
            }
            Some(exit) => {
                if let Some(containment) = self.containment.as_ref() {
                    containment
                        .terminate(&mut self.child)
                        .map_err(SupervisorError::Stop)?;
                }
                self.containment.take();
                self.last_exit = Some(exit);
                if self.lifecycle_state != WorkerLifecycleState::Exited {
                    self.transition_to(WorkerLifecycleState::Exited)?;
                }
                Ok(status_from(
                    &self.spec.id,
                    WorkerState::Exited,
                    None,
                    self.restart_count,
                    self.last_exit,
                ))
            }
        }
    }

    fn close_io_threads(&mut self) -> Result<(), SupervisorError> {
        // Release manager-owned channels before waiting for any I/O thread.
        self.outbound.take();
        self.inbound.take();

        // One shared deadline bounds the total wait, not each thread separately.
        let deadline = Instant::now() + Duration::from_secs(2);
        join_finished_thread(&mut self.writer, "stdin writer", deadline)?;
        join_finished_thread(&mut self.stdout_reader, "stdout reader", deadline)?;
        join_finished_thread(&mut self.stderr_drainer, "stderr drainer", deadline)?;
        Ok(())
    }

    fn quarantine(&mut self) -> Result<(), SupervisorError> {
        if self.lifecycle_state == WorkerLifecycleState::Quarantined {
            return Ok(());
        }
        let process_exit = self.child.try_wait().map_err(SupervisorError::Wait)?;
        if let Some(containment) = self.containment.as_ref() {
            containment
                .terminate(&mut self.child)
                .map_err(SupervisorError::Stop)?;
        } else if process_exit.is_none() {
            self.child.kill().map_err(SupervisorError::Stop)?;
        }
        // Mark quarantine before joining I/O threads. Even if cleanup hits its
        // bounded join deadline, the watchdog must never restart an untrusted Worker.
        self.transition_to(WorkerLifecycleState::Quarantined)?;
        self.stopped = true;
        self.containment.take();
        self.outstanding_requests.clear();
        self.initialize_correlation_id = None;
        self.startup_deadline = None;
        self.last_exit = Some(self.child.wait().map_err(SupervisorError::Wait)?);
        self.close_io_threads()?;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), SupervisorError> {
        if self.stopped {
            return Ok(());
        }
        if self.lifecycle_state != WorkerLifecycleState::Stopping
            && self.lifecycle_state != WorkerLifecycleState::Stopped
        {
            self.transition_to(WorkerLifecycleState::Stopping)?;
        }
        if let Some(containment) = self.containment.as_ref() {
            containment
                .terminate(&mut self.child)
                .map_err(SupervisorError::Stop)?;
        } else if self
            .child
            .try_wait()
            .map_err(SupervisorError::Wait)?
            .is_none()
        {
            self.child.kill().map_err(SupervisorError::Stop)?;
        }
        self.containment.take();
        self.last_exit = Some(self.child.wait().map_err(SupervisorError::Wait)?);
        self.close_io_threads()?;
        self.stopped = true;
        self.transition_to(WorkerLifecycleState::Stopped)?;
        Ok(())
    }

    fn watchdog_observe(
        &mut self,
        now: Instant,
    ) -> Result<Option<WatchdogAction>, SupervisorError> {
        if self.stopped
            || matches!(
                self.lifecycle_state,
                WorkerLifecycleState::Backoff
                    | WorkerLifecycleState::FailedLockout
                    | WorkerLifecycleState::Stopped
                    | WorkerLifecycleState::Disabled
                    | WorkerLifecycleState::Quarantined
            )
        {
            return Ok(None);
        }

        let startup_expired = matches!(
            self.lifecycle_state,
            WorkerLifecycleState::Starting | WorkerLifecycleState::Recovering
        ) && self
            .startup_deadline
            .is_some_and(|deadline| deadline <= now);
        let response_expired = self
            .outstanding_requests
            .values()
            .any(|deadline| *deadline <= now);
        let exit = self.child.try_wait().map_err(SupervisorError::Wait)?;
        if !startup_expired && !response_expired && exit.is_none() {
            return Ok(None);
        }

        if let Some(containment) = self.containment.as_ref() {
            containment
                .terminate(&mut self.child)
                .map_err(SupervisorError::Stop)?;
        } else if exit.is_none() {
            self.child.kill().map_err(SupervisorError::Stop)?;
        }
        self.containment.take();
        self.last_exit = Some(self.child.wait().map_err(SupervisorError::Wait)?);
        self.close_io_threads()?;
        self.outstanding_requests.clear();
        self.initialize_correlation_id = None;
        self.heartbeat_pending = None;
        self.last_heartbeat_at = Instant::now();
        self.next_restart_at = None;
        self.startup_deadline = None;
        if self.lifecycle_state != WorkerLifecycleState::Exited {
            self.transition_to(WorkerLifecycleState::Exited)?;
        }

        Ok(Some(if startup_expired {
            WatchdogAction::StartupTimedOut
        } else if response_expired {
            WatchdogAction::ResponseDeadlineExpired
        } else {
            WatchdogAction::ProcessExited
        }))
    }

    fn schedule_watchdog_restart(
        &mut self,
        now: Instant,
    ) -> Result<WatchdogAction, SupervisorError> {
        if self.restart_count >= self.spec.restart.max_restarts {
            if self.lifecycle_state != WorkerLifecycleState::FailedLockout {
                self.transition_to(WorkerLifecycleState::FailedLockout)?;
            }
            self.next_restart_at = None;
            return Ok(WatchdogAction::RestartLimitReached);
        }
        if self.lifecycle_state != WorkerLifecycleState::Backoff {
            self.transition_to(WorkerLifecycleState::Backoff)?;
        }
        self.next_restart_at = Some(now + self.spec.restart.backoff(self.restart_count));
        Ok(WatchdogAction::RestartScheduled)
    }

    fn watchdog_start_if_due(
        &mut self,
        now: Instant,
    ) -> Result<Option<WatchdogAction>, SupervisorError> {
        if self.lifecycle_state != WorkerLifecycleState::Backoff
            || self.next_restart_at.is_none_or(|deadline| deadline > now)
        {
            return Ok(None);
        }

        self.transition_to(WorkerLifecycleState::Starting)?;
        self.generation = match self.generation.next() {
            Some(generation) => generation,
            None => {
                self.transition_to(WorkerLifecycleState::FailedLockout)?;
                self.next_restart_at = None;
                return Ok(Some(WatchdogAction::RestartLimitReached));
            }
        };
        self.restart_count += 1;

        match spawn_child_io(&self.spec) {
            Ok(io) => {
                self.child = io.child;
                self.containment = Some(io.containment);
                self.outbound = Some(io.outbound);
                self.outbound_bytes = io.outbound_bytes;
                self.writer = Some(io.writer);
                self.stdout_reader = Some(io.stdout_reader);
                self.stderr_drainer = Some(io.stderr_drainer);
                self.inbound = Some(io.inbound);
                self.inbound_overflow = io.inbound_overflow;
                self.inbound_sequence = 0;
                self.outbound_sequence = 0;
                self.outstanding_requests.clear();
                self.initialize_correlation_id = None;
                self.heartbeat_pending = None;
                self.last_heartbeat_at = Instant::now();
                self.startup_deadline = Some(Instant::now() + self.spec.restart.startup_timeout);
                self.stderr_tail = io.stderr_tail;
                self.last_exit = None;
                self.next_restart_at = None;
                Ok(Some(WatchdogAction::ProcessSpawned))
            }
            Err(error) => {
                self.transition_to(WorkerLifecycleState::Exited)?;
                self.next_restart_at = None;
                let _ = self.schedule_watchdog_restart(Instant::now())?;
                Err(error)
            }
        }
    }

    /// Compatibility API: record an exited process and schedule recovery.
    /// Only watchdog_tick may perform the next spawn; this method never sleeps.
    fn restart(&mut self) -> Result<WorkerStatus, SupervisorError> {
        if self.lifecycle_state == WorkerLifecycleState::Quarantined {
            return Ok(status_from(
                &self.spec.id,
                WorkerState::Quarantined,
                None,
                self.restart_count,
                self.last_exit,
            ));
        }
        if self.stopped {
            return Err(SupervisorError::UnknownWorker(self.spec.id.clone()));
        }
        if self.lifecycle_state == WorkerLifecycleState::FailedLockout {
            return Ok(status_from(
                &self.spec.id,
                WorkerState::RestartLimitReached,
                None,
                self.restart_count,
                self.last_exit,
            ));
        }
        if self.lifecycle_state == WorkerLifecycleState::Backoff {
            return Ok(status_from(
                &self.spec.id,
                WorkerState::Backoff,
                None,
                self.restart_count,
                self.last_exit,
            ));
        }
        if self.child.try_wait().map_err(SupervisorError::Wait)?.is_none() {
            return self.status();
        }

        self.last_exit = self.child.try_wait().map_err(SupervisorError::Wait)?;
        // Terminate the OS containment boundary even when the leader exited:
        // descendants may still be alive in the process group/job object.
        if let Some(containment) = self.containment.as_ref() {
            containment
                .terminate(&mut self.child)
                .map_err(SupervisorError::Stop)?;
        }
        self.containment.take();
        self.close_io_threads()?;
        self.outstanding_requests.clear();
        self.initialize_correlation_id = None;
        self.heartbeat_pending = None;
        self.startup_deadline = None;
        if self.lifecycle_state != WorkerLifecycleState::Exited {
            self.transition_to(WorkerLifecycleState::Exited)?;
        }

        let action = self.schedule_watchdog_restart(Instant::now())?;
        if action == WatchdogAction::RestartLimitReached {
            return Ok(status_from(
                &self.spec.id,
                WorkerState::RestartLimitReached,
                None,
                self.restart_count,
                self.last_exit,
            ));
        }
        Ok(status_from(
            &self.spec.id,
            WorkerState::Backoff,
            None,
            self.restart_count,
            self.last_exit,
        ))
    }
}

/// Spawn a worker and immediately service both output pipes. stdout is parsed
/// as framed IPC and delivered through a bounded queue; stderr is drained so
/// diagnostics can never deadlock the protocol stream.
fn spawn_child_io(spec: &WorkerSpec) -> Result<SpawnedWorkerIo, SupervisorError> {
    let verified = VerifiedExecutable::verify(&spec.executable, &spec.expected_executable_sha256)
        .map_err(|_| SupervisorError::InvalidExecutable)?;
    let (mut child, containment) =
        WorkerProcess::spawn(verified.path(), &spec.args).map_err(SupervisorError::Spawn)?;
    let containment = Arc::new(containment);
    let mut stdin = match child.take_stdin() {
        Some(pipe) => pipe,
        None => {
            return Err(abort_spawned_child(
                child,
                containment,
                "worker stdin pipe was not created",
            ))
        }
    };
    let mut stdout = match child.take_stdout() {
        Some(pipe) => pipe,
        None => {
            return Err(abort_spawned_child(
                child,
                containment,
                "worker stdout pipe was not created",
            ))
        }
    };
    let mut stderr = match child.take_stderr() {
        Some(pipe) => pipe,
        None => {
            return Err(abort_spawned_child(
                child,
                containment,
                "worker stderr pipe was not created",
            ))
        }
    };

    // One writer owns stdin. Message count and aggregate bytes are bounded separately.
    let (outbound_sender, outbound_receiver) =
        mpsc::sync_channel::<OutboundFrame>(IPC_QUEUE_CAPACITY);
    let outbound_bytes = Arc::new(AtomicUsize::new(0));
    let writer_bytes = Arc::clone(&outbound_bytes);
    let writer = match thread::Builder::new()
        .name(format!("avic-worker-{}-stdin", spec.id))
        .spawn(move || {
            while let Ok(item) = outbound_receiver.recv() {
                let result =
                    match item
                        .state
                        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                    {
                        Err(2) => Err("send cancelled before write".to_owned()),
                        Err(_) => Err("outgoing frame state is invalid".to_owned()),
                        Ok(_) if std::time::Instant::now() >= item.deadline => {
                            Err("send deadline expired before write".to_owned())
                        }
                        Ok(_) => stdin
                            .write_all(&item.bytes)
                            .map_err(|error| error.to_string()),
                    };
                writer_bytes.fetch_sub(item.bytes.len(), Ordering::AcqRel);
                let _ = item.completion.send(result);
            }
        }) {
        Ok(handle) => handle,
        Err(error) => {
            return Err(abort_spawned_child(
                child,
                containment,
                &format!("stdin writer spawn failed: {error}"),
            ))
        }
    };

    let (sender, receiver) = mpsc::sync_channel(IPC_QUEUE_CAPACITY);
    let inbound_overflow = Arc::new(AtomicU8::new(0));
    let reader_overflow = Arc::clone(&inbound_overflow);
    let reader_containment = Arc::clone(&containment);
    let stdout_reader = match thread::Builder::new()
        .name(format!("avic-worker-{}-stdout", spec.id))
        .spawn(move || loop {
            match read_ipc_frame(&mut stdout) {
                Ok(Some(frame)) => {
                    if !deliver_inbound_frame(
                        &sender,
                        &reader_overflow,
                        &reader_containment,
                        Ok(frame),
                    ) {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    let _ = deliver_inbound_frame(
                        &sender,
                        &reader_overflow,
                        &reader_containment,
                        Err(error.to_string()),
                    );
                    break;
                }
            }
        }) {
        Ok(handle) => handle,
        Err(error) => {
            drop(outbound_sender);
            let mut child = child;
            let _ = containment.terminate(&mut child);
            drop(containment);
            let _ = child.wait();
            let _ = writer.join();
            return Err(SupervisorError::Ipc(format!(
                "stdout reader spawn failed: {error}"
            )));
        }
    };

    let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_CAPACITY)));
    let tail_writer = Arc::clone(&stderr_tail);
    let stderr_drainer = match thread::Builder::new()
        .name(format!("avic-worker-{}-stderr", spec.id))
        .spawn(move || {
            let mut chunk = [0u8; 1024];
            loop {
                match stderr.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        if let Ok(mut tail) = tail_writer.lock() {
                            for byte in &chunk[..count] {
                                if tail.len() == STDERR_TAIL_CAPACITY {
                                    tail.pop_front();
                                }
                                tail.push_back(*byte);
                            }
                        } else {
                            break;
                        }
                    }
                }
            }
        }) {
        Ok(handle) => handle,
        Err(error) => {
            drop(outbound_sender);
            drop(receiver);
            let mut child = child;
            let _ = containment.terminate(&mut child);
            drop(containment);
            let _ = child.wait();
            let _ = writer.join();
            let _ = stdout_reader.join();
            return Err(SupervisorError::Ipc(format!(
                "stderr drainer spawn failed: {error}"
            )));
        }
    };
    Ok(SpawnedWorkerIo {
        child,
        containment,
        outbound: outbound_sender,
        outbound_bytes,
        writer,
        stdout_reader,
        stderr_drainer,
        inbound: receiver,
        inbound_overflow,
        stderr_tail,
    })
}

/// Deliver stdout frames without ever blocking the pipe-draining thread.
/// A full queue is a worker fault: the caller will fence and terminate that
/// worker tree instead of allowing unbounded buffering or pipe deadlock.
fn deliver_inbound_frame(
    sender: &SyncSender<Result<Vec<u8>, String>>,
    overflow: &AtomicU8,
    containment: &ProcessContainment,
    frame: Result<Vec<u8>, String>,
) -> bool {
    let delivered = try_deliver_inbound_frame(sender, overflow, frame);
    if !delivered && overflow.load(Ordering::Acquire) == 1 {
        // Do not wait for a future API poll: stop the process tree now so a
        // blocked Worker cannot fill the OS pipe and deadlock its own control path.
        let _ = containment.terminate_tree();
    }
    delivered
}

fn try_deliver_inbound_frame(
    sender: &SyncSender<Result<Vec<u8>, String>>,
    overflow: &AtomicU8,
    frame: Result<Vec<u8>, String>,
) -> bool {
    if overflow.load(Ordering::Acquire) != 0 {
        return false;
    }
    match sender.try_send(frame) {
        Ok(()) => true,
        Err(mpsc::TrySendError::Full(_)) => {
            overflow.store(1, Ordering::Release);
            false
        }
        Err(mpsc::TrySendError::Disconnected(_)) => false,
    }
}

/// A child must never be orphaned when its pipe setup is only partially
/// successful. Killing it closes the pipes and lets any already-started
/// reader thread observe EOF; wait reaps the process before returning.
fn abort_spawned_child(
    mut child: WorkerProcess,
    containment: Arc<ProcessContainment>,
    detail: &str,
) -> SupervisorError {
    let _ = containment.terminate(&mut child);
    drop(containment);
    let _ = child.wait();
    SupervisorError::Ipc(detail.to_owned())
}

fn validate_spec(spec: &WorkerSpec) -> Result<(), SupervisorError> {
    if spec.id.trim().is_empty() || spec.id.len() > 128 {
        return Err(SupervisorError::InvalidId);
    }
    if !spec.executable.is_absolute()
        || !spec.executable.is_file()
        || spec.expected_executable_sha256.len() != 64
        || !spec
            .expected_executable_sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(SupervisorError::InvalidExecutable);
    }
    spec.expected_scope
        .validate()
        .map_err(SupervisorError::Ipc)?;
    spec.expected_identity
        .validate()
        .map_err(|error| SupervisorError::HandshakeRejected(format!("{error:?}")))?;
    if spec.expected_identity.worker_id != spec.expected_scope.worker_id
        || !spec
            .expected_identity
            .executable_sha256
            .eq_ignore_ascii_case(&spec.expected_executable_sha256)
    {
        return Err(SupervisorError::HandshakeRejected(
            "trusted identity does not match worker scope or executable digest".to_owned(),
        ));
    }
    spec.restart.validate()?;
    Ok(())
}

fn status_from(
    id: &str,
    state: WorkerState,
    pid: Option<u32>,
    restart_count: u32,
    exit: Option<ProcessExit>,
) -> WorkerStatus {
    WorkerStatus {
        id: id.to_owned(),
        state,
        pid,
        restart_count,
        last_exit_code: exit.and_then(|value| value.code()),
        last_signal_termination: exit.map(|value| value.code().is_none()).unwrap_or(false),
    }
}

/// Typed failure classes for the common Supervisor recovery policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerFailureClass {
    ProcessExit,
    ResponseTimeout,
    StartupTimeout,
    TransportUnavailable,
    ProtocolViolation,
    SecurityViolation,
    ResourceExhaustion,
    OperatorStop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryDisposition {
    RestartWithBackoff,
    Quarantine,
    MarkDegraded,
    Stop,
}

pub fn recovery_disposition(failure: WorkerFailureClass) -> RecoveryDisposition {
    match failure {
        WorkerFailureClass::ProcessExit
        | WorkerFailureClass::ResponseTimeout
        | WorkerFailureClass::StartupTimeout
        | WorkerFailureClass::ResourceExhaustion => RecoveryDisposition::RestartWithBackoff,
        WorkerFailureClass::TransportUnavailable => RecoveryDisposition::MarkDegraded,
        WorkerFailureClass::ProtocolViolation | WorkerFailureClass::SecurityViolation => {
            RecoveryDisposition::Quarantine
        }
        WorkerFailureClass::OperatorStop => RecoveryDisposition::Stop,
    }
}

/// Action emitted by the periodic Supervisor watchdog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchdogAction {
    ProcessExited,
    ResponseDeadlineExpired,
    RestartScheduled,
    /// A process was spawned; it is not READY until the correlated handshake succeeds.
    ProcessSpawned,
    /// Legacy compatibility event; new code must emit ProcessSpawned.
    #[deprecated(note = "use ProcessSpawned; spawn is not READY")]
    Restarted,
    RestartAttemptFailed,
    HeartbeatSent,
    StartupTimedOut,
    RestartLimitReached,
    Fault,
}

/// A bounded, per-Worker observation from one watchdog cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchdogEvent {
    pub worker_id: String,
    pub action: WatchdogAction,
    pub detail: Option<String>,
}

/// Owns isolated child processes. It never interprets protocol payloads.
pub struct WorkerSupervisor {
    workers: BTreeMap<String, ManagedWorker>,
    supervisor_epoch: u32,
    _epoch_lock: Option<SupervisorEpochLock>,
}

impl WorkerSupervisor {
    /// Create an ephemeral Supervisor for tests and single-process embedding only.
    /// Production hosts must use `new_with_state_dir` to prevent split ownership
    /// and stale generation reuse after a process restart.
    pub fn new() -> Self {
        Self {
            workers: BTreeMap::new(),
            supervisor_epoch: 0,
            _epoch_lock: None,
        }
    }

    /// Open an exclusive, durable Supervisor owner for one installation state directory.
    /// The lock remains held until this WorkerSupervisor is dropped.
    pub fn new_with_state_dir(state_dir: impl AsRef<Path>) -> Result<Self, SupervisorError> {
        let lock = SupervisorEpochLock::acquire(state_dir.as_ref()).map_err(|error| {
            SupervisorError::Ipc(format!("Supervisor state lock/epoch failed: {error}"))
        })?;
        let supervisor_epoch = lock.epoch();
        Ok(Self {
            workers: BTreeMap::new(),
            supervisor_epoch,
            _epoch_lock: Some(lock),
        })
    }

    pub fn supervisor_epoch(&self) -> u32 {
        self.supervisor_epoch
    }

    pub fn start(&mut self, spec: WorkerSpec) -> Result<WorkerStatus, SupervisorError> {
        validate_spec(&spec)?;
        if self.workers.contains_key(&spec.id) {
            return Err(SupervisorError::DuplicateWorker(spec.id));
        }
        let id = spec.id.clone();
        let initial_generation = WorkerGeneration::new(((self.supervisor_epoch as u64) << 32) | 1)
            .ok_or_else(|| SupervisorError::Ipc("invalid initial worker generation".to_owned()))?;
        let mut worker = ManagedWorker::spawn(spec, initial_generation)?;
        let status = worker.status()?;
        self.workers.insert(id, worker);
        Ok(status)
    }

    pub fn status(&mut self, id: &str) -> Result<WorkerStatus, SupervisorError> {
        self.workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?
            .status()
    }

    pub fn restart_if_exited(&mut self, id: &str) -> Result<WorkerStatus, SupervisorError> {
        self.workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?
            .restart()
    }

    pub fn stop(&mut self, id: &str) -> Result<WorkerStatus, SupervisorError> {
        let worker = self
            .workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        worker.stop()?;
        Ok(status_from(
            id,
            WorkerState::Stopped,
            None,
            worker.restart_count,
            worker.last_exit,
        ))
    }

    pub fn stop_all(&mut self) -> Vec<(String, Result<(), SupervisorError>)> {
        self.workers
            .iter_mut()
            .map(|(id, worker)| (id.clone(), worker.stop()))
            .collect()
    }

    /// Enqueue one IPC frame and return immediately after bounded admission.
    /// Successful return means accepted by the local writer queue, not delivered
    /// to or acknowledged by the Worker.
    pub fn send_frame(&mut self, id: &str, body: &[u8]) -> Result<(), SupervisorError> {
        self.enqueue_frame(id, body, DEFAULT_SEND_TIMEOUT, DEFAULT_RESPONSE_TIMEOUT)
            .map(|_| ())
    }

    /// Enqueue a frame and wait at most timeout for the pipe write to complete.
    /// The supervisor's ordinary send_frame API does not wait for pipe I/O.
    pub fn send_frame_with_timeout(
        &mut self,
        id: &str,
        body: &[u8],
        timeout: Duration,
    ) -> Result<(), SupervisorError> {
        let receipt = self.enqueue_frame(id, body, timeout, DEFAULT_RESPONSE_TIMEOUT)?;
        match receipt.result.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => {
                worker.quarantine()?;
                Err(SupervisorError::Ipc(format!(
                    "worker IPC framing violation; worker quarantined: {error}"
                )))
            },
            Err(RecvTimeoutError::Timeout) => {
                let _ = receipt
                    .state
                    .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire);
                Err(SupervisorError::DeadlineExceeded)
            }
            Err(RecvTimeoutError::Disconnected) => Err(SupervisorError::Ipc(
                "worker writer dropped completion".to_owned(),
            )),
        }
    }

    fn enqueue_frame(
        &mut self,
        id: &str,
        body: &[u8],
        send_timeout: Duration,
        response_timeout: Duration,
    ) -> Result<QueuedFrameReceipt, SupervisorError> {
        if body.is_empty() || body.len() > MAX_IPC_FRAME_BYTES {
            return Err(SupervisorError::Ipc(
                "IPC payload length is outside allowed bounds".to_owned(),
            ));
        }
        std::str::from_utf8(body)
            .map_err(|_| SupervisorError::Ipc("IPC payload is not UTF-8".to_owned()))?;
        let envelope = IpcEnvelope::parse(body).map_err(SupervisorError::Ipc)?;
        let worker = self
            .workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        envelope
            .validate_outbound_request(
                &worker.spec.expected_scope,
                worker.generation.value(),
                worker.outbound_sequence,
            )
            .map_err(SupervisorError::Ipc)?;
        let now = Instant::now();
        let has_expired = worker
            .outstanding_requests
            .values()
            .any(|deadline| *deadline <= now);
        if has_expired {
            // Preserve the expired entries so watchdog_tick can fence and
            // recover this Worker even when send_frame observes the deadline first.
            return Err(SupervisorError::DeadlineExceeded);
        }
        if worker.outstanding_requests.len() >= MAX_OUTSTANDING_REQUESTS {
            return Err(SupervisorError::QueueFull);
        }
        if worker
            .outstanding_requests
            .contains_key(&envelope.message_id)
        {
            return Err(SupervisorError::Ipc(
                "outbound IPC message_id is already outstanding".to_owned(),
            ));
        }
        if worker.stopped
            || worker
                .child
                .try_wait()
                .map_err(SupervisorError::Wait)?
                .is_some()
        {
            return Err(SupervisorError::Ipc("worker is not running".to_owned()));
        }

        let mut bytes = Vec::with_capacity(body.len() + 4);
        bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
        bytes.extend_from_slice(body);
        let frame_size = bytes.len();
        let mut current = worker.outbound_bytes.load(Ordering::Acquire);
        loop {
            if current.saturating_add(frame_size) > IPC_QUEUE_MAX_BYTES {
                return Err(SupervisorError::QueueFull);
            }
            match worker.outbound_bytes.compare_exchange_weak(
                current,
                current + frame_size,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }

        let (completion, result) = mpsc::sync_channel(1);
        let state = Arc::new(AtomicU8::new(0));
        let item = OutboundFrame {
            bytes,
            deadline: std::time::Instant::now() + send_timeout,
            state: Arc::clone(&state),
            completion,
        };
        let Some(sender) = worker.outbound.as_ref() else {
            worker
                .outbound_bytes
                .fetch_sub(frame_size, Ordering::AcqRel);
            return Err(SupervisorError::Ipc(
                "worker writer is unavailable".to_owned(),
            ));
        };
        match sender.try_send(item) {
            Ok(()) => {
                worker.outbound_sequence = envelope.sequence;
                if envelope.kind == "initialize" {
                    worker.initialize_correlation_id = Some(envelope.message_id.clone());
                }
                if envelope.kind == "ping" {
                    worker.heartbeat_pending = Some(envelope.message_id.clone());
                }
                worker.outstanding_requests.insert(
                    envelope.message_id.clone(),
                    Instant::now() + response_timeout,
                );
                Ok(QueuedFrameReceipt { result, state })
            }
            Err(mpsc::TrySendError::Full(item)) => {
                worker
                    .outbound_bytes
                    .fetch_sub(item.bytes.len(), Ordering::AcqRel);
                Err(SupervisorError::QueueFull)
            }
            Err(mpsc::TrySendError::Disconnected(item)) => {
                worker
                    .outbound_bytes
                    .fetch_sub(item.bytes.len(), Ordering::AcqRel);
                Err(SupervisorError::Ipc(
                    "worker writer is disconnected".to_owned(),
                ))
            }
        }
    }

    /// Receive one framed worker message. None means the bounded wait expired.
    pub fn receive_frame(
        &mut self,
        id: &str,
        timeout: Duration,
    ) -> Result<Option<Vec<u8>>, SupervisorError> {
        let worker = self
            .workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        if worker.isolate_inbound_overflow()? {
            return Err(SupervisorError::Ipc(
                "worker inbound IPC queue overflow; worker process tree isolated".to_owned(),
            ));
        }
        let Some(inbound) = worker.inbound.as_ref() else {
            return Ok(None);
        };
        match inbound.recv_timeout(timeout) {
            Ok(Ok(frame)) => {
                match worker.accept_inbound_frame(&frame) {
                    Ok(()) => Ok(Some(frame)),
                    Err(SupervisorError::DeadlineExceeded) => {
                        // Keep ownership with the watchdog so a response timeout
                        // is recovered, not converted into a permanent stop.
                        Err(SupervisorError::DeadlineExceeded)
                    }
                    Err(error @ SupervisorError::HandshakeRejected(_)) => {
                        worker.quarantine()?;
                        Err(error)
                    }
                    Err(error) => {
                        worker.quarantine()?;
                        Err(SupervisorError::Ipc(format!(
                            "worker IPC trust/protocol violation; worker quarantined: {error}"
                        )))
                    }
                }
            }
            Ok(Err(error)) => Err(SupervisorError::Ipc(error)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                if worker.isolate_inbound_overflow()? {
                    Err(SupervisorError::Ipc(
                        "worker inbound IPC queue overflow; worker process tree isolated"
                            .to_owned(),
                    ))
                } else {
                    Ok(None)
                }
            }
        }
    }

    /// Return the most recent bounded stderr output for diagnostics.
    /// The tail is reset when the worker is restarted.
    pub fn stderr_tail(&self, id: &str) -> Result<String, SupervisorError> {
        let worker = self
            .workers
            .get(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        let tail = worker
            .stderr_tail
            .lock()
            .map_err(|_| SupervisorError::Ipc("worker stderr tail lock poisoned".to_owned()))?;
        let bytes: Vec<u8> = tail.iter().copied().collect();
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Return the policy lifecycle state. A live process remains STARTING until
    /// a future authenticated READY handshake is integrated.
    pub fn lifecycle_state(&self, id: &str) -> Result<WorkerLifecycleState, SupervisorError> {
        self.workers
            .get(id)
            .map(ManagedWorker::lifecycle_state)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))
    }

    /// Return the monotonic process generation used by the future IPC fence.
    pub fn generation(&self, id: &str) -> Result<u64, SupervisorError> {
        self.workers
            .get(id)
            .map(|worker| worker.generation().value())
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))
    }

    /// Run one non-blocking watchdog cycle. The Supervisor daemon must call this
    /// from its own periodic control loop; it does not depend on Core polling or
    /// Worker IPC receive calls. One Worker entering backoff never sleeps this loop.
    pub fn watchdog_tick(&mut self) -> Vec<WatchdogEvent> {
        let now = Instant::now();
        let ids: Vec<String> = self.workers.keys().cloned().collect();
        let mut events = Vec::new();

        for id in ids {
            let Some(worker) = self.workers.get_mut(&id) else {
                continue;
            };

            match worker.watchdog_observe(now) {
                Ok(Some(action)) => {
                    events.push(WatchdogEvent {
                        worker_id: id.clone(),
                        action,
                        detail: None,
                    });
                    match worker.schedule_watchdog_restart(Instant::now()) {
                        Ok(action) => events.push(WatchdogEvent {
                            worker_id: id.clone(),
                            action,
                            detail: None,
                        }),
                        Err(error) => events.push(WatchdogEvent {
                            worker_id: id.clone(),
                            action: WatchdogAction::RestartLimitReached,
                            detail: Some(error.to_string()),
                        }),
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    events.push(WatchdogEvent {
                        worker_id: id.clone(),
                        action: WatchdogAction::Fault,
                        detail: Some(format!("watchdog observation failed: {error}")),
                    });
                    continue;
                }
            }

            match worker.watchdog_start_if_due(Instant::now()) {
                Ok(Some(action)) => events.push(WatchdogEvent {
                    worker_id: id.clone(),
                    action,
                    detail: None,
                }),
                Ok(None) => {}
                Err(error) => {
                    let action = if worker.lifecycle_state == WorkerLifecycleState::FailedLockout {
                        WatchdogAction::RestartLimitReached
                    } else {
                        WatchdogAction::RestartAttemptFailed
                    };
                    events.push(WatchdogEvent {
                        worker_id: id.clone(),
                        action,
                        detail: Some(format!("Worker restart attempt failed: {error}")),
                    });
                }
            }

            let heartbeat = self.workers.get(&id).and_then(|worker| {
                if worker.heartbeat_due(Instant::now()) {
                    Some((
                        worker.heartbeat_frame(),
                        worker.spec.restart.heartbeat_timeout,
                    ))
                } else {
                    None
                }
            });
            if let Some((frame, response_timeout)) = heartbeat {
                match frame.and_then(|frame| {
                    self.enqueue_frame(&id, &frame, DEFAULT_SEND_TIMEOUT, response_timeout)
                        .map(|_| ())
                }) {
                    Ok(()) => events.push(WatchdogEvent {
                        worker_id: id,
                        action: WatchdogAction::HeartbeatSent,
                        detail: None,
                    }),
                    Err(error) => events.push(WatchdogEvent {
                        worker_id: id,
                        action: WatchdogAction::Fault,
                        detail: Some(format!("heartbeat enqueue failed: {error}")),
                    }),
                }
            }
        }
        events
    }

    pub fn worker_count(&self) -> usize {
        self.workers.len()
    }
}

/// Default creates an ephemeral instance for tests and embedding only.
/// Production hosts must use `new_with_state_dir` for durable exclusive ownership.
impl Default for WorkerSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WorkerSupervisor {
    fn drop(&mut self) {
        for worker in self.workers.values_mut() {
            let _ = worker.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Instant;

    #[test]
    fn durable_epoch_excludes_parallel_supervisors_and_fences_restarted_processes() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let state_dir = std::env::temp_dir().join(format!(
            "avic-supervisor-epoch-{}-{nonce}",
            std::process::id()
        ));
        let mut first = WorkerSupervisor::new_with_state_dir(&state_dir).unwrap();
        let first_epoch = first.supervisor_epoch();
        assert!(first_epoch > 0);
        assert!(WorkerSupervisor::new_with_state_dir(&state_dir).is_err());
        let first_status = first.start(fixture_spec("durable-worker", true)).unwrap();
        let first_generation = first.generation("durable-worker").unwrap();
        assert_eq!(first_status.state, WorkerState::Starting);
        drop(first);

        let mut second = WorkerSupervisor::new_with_state_dir(&state_dir).unwrap();
        assert!(second.supervisor_epoch() > first_epoch);
        second.start(fixture_spec("durable-worker", true)).unwrap();
        let second_generation = second.generation("durable-worker").unwrap();
        assert!(second_generation > first_generation);
        drop(second);
        std::fs::remove_dir_all(state_dir).unwrap();
    }
    #[test]
    fn io_thread_join_timeout_retains_handle_for_retry() {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let mut handle = Some(thread::spawn(move || {
            let _ = release_rx.recv();
        }));

        let first_deadline = Instant::now() + Duration::from_millis(30);
        assert!(matches!(
            join_finished_thread(&mut handle, "blocked test thread", first_deadline),
            Err(SupervisorError::IoThreadJoinTimeout(name))
                if name == "blocked test thread"
        ));
        assert!(handle.is_some(), "timed-out JoinHandle must remain owned");

        drop(release_tx);
        join_finished_thread(
            &mut handle,
            "blocked test thread",
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        assert!(handle.is_none(), "completed JoinHandle must be consumed");
    }

    #[test]
    fn inbound_queue_overflow_immediately_terminates_worker_process_tree() {
        use std::ffi::OsString;
        use std::time::{Duration, Instant};

        #[cfg(unix)]
        let (executable, args) = (
            std::path::PathBuf::from("/bin/sh"),
            vec![OsString::from("-c"), OsString::from("sleep 60")],
        );
        #[cfg(windows)]
        let (executable, args) = (
            std::path::PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"),
            vec![
                OsString::from("-NoProfile"),
                OsString::from("-Command"),
                OsString::from("Start-Sleep -Seconds 60"),
            ],
        );

        let (mut child, containment) = WorkerProcess::spawn(&executable, &args).unwrap();
        let (sender, _receiver) = mpsc::sync_channel(1);
        sender.send(Ok(br#"{"sequence":1}"#.to_vec())).unwrap();
        let overflow = AtomicU8::new(0);

        assert!(!deliver_inbound_frame(
            &sender,
            &overflow,
            &containment,
            Ok(br#"{"sequence":2}"#.to_vec()),
        ));
        assert_eq!(overflow.load(Ordering::Acquire), 1);

        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Worker process survived inbound IPC queue overflow"
            );
            thread::sleep(Duration::from_millis(10));
        }
        drop(containment);
    }

    #[test]
    fn inbound_queue_overflow_is_nonblocking_and_marks_worker_fault() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let overflow = AtomicU8::new(0);

        assert!(try_deliver_inbound_frame(
            &sender,
            &overflow,
            Ok(br#"{"sequence":1}"#.to_vec()),
        ));
        assert!(!try_deliver_inbound_frame(
            &sender,
            &overflow,
            Ok(br#"{"sequence":2}"#.to_vec()),
        ));
        assert_eq!(overflow.load(Ordering::Acquire), 1);
        assert_eq!(
            receiver.recv().unwrap().unwrap(),
            br#"{"sequence":1}"#.to_vec()
        );
        assert!(!try_deliver_inbound_frame(
            &sender,
            &overflow,
            Ok(br#"{"sequence":3}"#.to_vec()),
        ));
        assert_eq!(overflow.load(Ordering::Acquire), 1);
    }

    #[test]
    fn ipc_frame_round_trip_preserves_utf8_json_bytes() {
        let payload = br#"{"contract":"avic.driver.ipc","version":1,"kind":"read"}"#;
        let mut encoded = Vec::new();
        write_ipc_frame(&mut encoded, payload).unwrap();
        assert_eq!(&encoded[..4], &(payload.len() as u32).to_be_bytes());
        assert_eq!(
            read_ipc_frame(&mut encoded.as_slice()).unwrap(),
            Some(payload.to_vec())
        );
        assert_eq!(read_ipc_frame(&mut &b""[..]).unwrap(), None);
    }

    #[test]
    fn ipc_frame_rejects_truncated_and_invalid_frames() {
        assert_eq!(
            read_ipc_frame(&mut &b"\x00\x00"[..]).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(
            read_ipc_frame(&mut &b"\x00\x00\x00\x03{}"[..])
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(
            read_ipc_frame(&mut &b"\x00\x00\x00\x00"[..])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            read_ipc_frame(&mut &b"\x00\x10\x00\x01"[..])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        let mut invalid_utf8 = b"\x00\x00\x00\x01".to_vec();
        invalid_utf8.push(0xff);
        assert_eq!(
            read_ipc_frame(&mut invalid_utf8.as_slice())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn ipc_frame_writer_rejects_empty_and_non_utf8_payloads() {
        assert_eq!(
            write_ipc_frame(&mut Vec::new(), b"").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            write_ipc_frame(&mut Vec::new(), b"\xff")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    #[ignore = "spawned as a child-process fixture by supervisor tests"]
    fn child_process_fixture_hold() {
        loop {
            thread::sleep(Duration::from_secs(1));
        }
    }

    #[test]
    #[ignore = "spawned as a child-process fixture by supervisor tests"]
    fn child_process_fixture_exit() {
        // Leave a deterministic observation window after spawn so the parent
        // can observe Running before this fixture exits.
        thread::sleep(Duration::from_millis(250));
    }

    fn fixture() -> PathBuf {
        std::env::current_exe().expect("test executable")
    }

    fn outbound_test_frame(
        spec: &WorkerSpec,
        kind: &str,
        sequence: u64,
        padding: usize,
    ) -> Vec<u8> {
        let raw = serde_json::json!({
            "contract": "avic.driver.ipc",
            "version": 1,
            "message_id": format!("f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3{:02x}", sequence),
            "kind": kind,
            "installation_id": spec.expected_scope.installation_id,
            "project_id": spec.expected_scope.project_id,
            "station_id": spec.expected_scope.station_id,
            "driver_instance_id": spec.expected_scope.driver_instance_id,
            "worker_id": spec.expected_scope.worker_id,
            "generation": 1,
            "sequence": sequence,
            "sent_at": "2026-11-29T16:40:00.123Z",
            "correlation_id": null,
            "payload": {"padding": "x".repeat(padding)}
        });
        serde_json::to_vec(&raw).unwrap()
    }

    fn ready_test_frame(
        spec: &WorkerSpec,
        generation: u64,
        sequence: u64,
        correlation_id: &str,
        payload: serde_json::Value,
    ) -> Vec<u8> {
        let raw = serde_json::json!({
            "contract": "avic.driver.ipc",
            "version": 1,
            "message_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3e1",
            "kind": "ready",
            "installation_id": spec.expected_scope.installation_id,
            "project_id": spec.expected_scope.project_id,
            "station_id": spec.expected_scope.station_id,
            "driver_instance_id": spec.expected_scope.driver_instance_id,
            "worker_id": spec.expected_scope.worker_id,
            "generation": generation,
            "sequence": sequence,
            "sent_at": "2026-11-29T16:40:00.123Z",
            "correlation_id": correlation_id,
            "payload": payload
        });
        serde_json::to_vec(&raw).unwrap()
    }

    fn pong_test_frame(
        spec: &WorkerSpec,
        generation: u64,
        sequence: u64,
        correlation_id: &str,
    ) -> Vec<u8> {
        let raw = serde_json::json!({
            "contract": "avic.driver.ipc",
            "version": 1,
            "message_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3e3",
            "kind": "pong",
            "installation_id": spec.expected_scope.installation_id,
            "project_id": spec.expected_scope.project_id,
            "station_id": spec.expected_scope.station_id,
            "driver_instance_id": spec.expected_scope.driver_instance_id,
            "worker_id": spec.expected_scope.worker_id,
            "generation": generation,
            "sequence": sequence,
            "sent_at": "2026-11-29T16:40:00.123Z",
            "correlation_id": correlation_id,
            "payload": {"state": "READY"}
        });
        serde_json::to_vec(&raw).unwrap()
    }

    fn fixture_spec(id: &str, hold: bool) -> WorkerSpec {
        let test_name = if hold {
            "tests::child_process_fixture_hold"
        } else {
            "tests::child_process_fixture_exit"
        };
        let executable = fixture();
        let worker_id = uuid::Uuid::new_v4().to_string();
        let expected_executable_sha256 = {
            use sha2::{Digest, Sha256};
            let bytes = std::fs::read(&executable).unwrap();
            format!("{:x}", Sha256::digest(bytes))
        };
        WorkerSpec {
            id: id.into(),
            executable,
            expected_executable_sha256: expected_executable_sha256.clone(),
            expected_scope: WorkerScope {
                installation_id: "test-installation".into(),
                project_id: "test-project".into(),
                station_id: "test-station".into(),
                driver_instance_id: format!("test-driver-{id}"),
                worker_id: worker_id.clone(),
            },
            expected_identity: WorkerIdentity {
                worker_id: worker_id.clone(),
                driver_id: format!("test-driver-{id}"),
                package_version: "test-fixture-1.0".into(),
                package_sha256: "a".repeat(64),
                executable_sha256: expected_executable_sha256.clone(),
                ipc_contract_version: "1.0".into(),
                capabilities: ["test.echo".to_owned()].into_iter().collect(),
            },
            args: vec![
                "--exact".into(),
                test_name.into(),
                "--ignored".into(),
                "--nocapture".into(),
            ],
            restart: RestartPolicy {
                max_restarts: 1,
                initial_backoff: Duration::from_millis(10),
                maximum_backoff: Duration::from_millis(20),
                startup_timeout: Duration::from_secs(5),
                heartbeat_interval: Duration::from_millis(250),
                heartbeat_timeout: Duration::from_millis(500),
            },
        }
    }

    #[test]
    fn ready_handshake_requires_trusted_identity_and_initialize_correlation() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("ready-worker", true);
        let initial = supervisor.start(spec.clone()).unwrap();
        assert_eq!(initial.state, WorkerState::Starting);

        let worker = supervisor.workers.get_mut("ready-worker").unwrap();
        let correlation = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d1";
        worker.initialize_correlation_id = Some(correlation.to_owned());
        worker.outstanding_requests.insert(
            correlation.to_owned(),
            Instant::now() + Duration::from_secs(10),
        );

        let payload = serde_json::json!({
            "driver_id": spec.expected_identity.driver_id,
            "package_version": spec.expected_identity.package_version,
            "ipc_contract_version": spec.expected_identity.ipc_contract_version,
            "capabilities": ["test.echo"]
        });
        let frame = ready_test_frame(&spec, 1, 1, correlation, payload);
        worker.accept_inbound_frame(&frame).unwrap();

        assert_eq!(worker.lifecycle_state(), WorkerLifecycleState::Ready);
        assert!(worker.outstanding_requests.is_empty());
        assert_eq!(worker.status().unwrap().state, WorkerState::Ready);
        supervisor.stop("ready-worker").unwrap();
    }

    #[test]
    fn ready_identity_mismatch_quarantines_worker_and_prevents_auto_restart() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("spoofed-ready-worker", true);
        supervisor.start(spec.clone()).unwrap();

        let worker = supervisor.workers.get_mut("spoofed-ready-worker").unwrap();
        let correlation = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d2";
        worker.initialize_correlation_id = Some(correlation.to_owned());
        worker.outstanding_requests.insert(
            correlation.to_owned(),
            Instant::now() + Duration::from_secs(10),
        );

        let payload = serde_json::json!({
            "driver_id": spec.expected_identity.driver_id,
            "package_version": spec.expected_identity.package_version,
            "ipc_contract_version": spec.expected_identity.ipc_contract_version,
            "capabilities": ["point.write"]
        });
        let frame = ready_test_frame(&spec, 1, 1, correlation, payload);
        assert!(matches!(
            worker.accept_inbound_frame(&frame),
            Err(SupervisorError::HandshakeRejected(_))
        ));
        worker.quarantine().unwrap();

        assert_eq!(
            supervisor.status("spoofed-ready-worker").unwrap().state,
            WorkerState::Quarantined
        );
        assert!(supervisor.watchdog_tick().is_empty());
    }

    #[test]
    fn watchdog_restarts_worker_that_never_completes_startup_handshake() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("startup-timeout-worker", true);
        let initial = supervisor.start(spec).unwrap();
        assert_eq!(initial.state, WorkerState::Starting);
        supervisor
            .workers
            .get_mut("startup-timeout-worker")
            .unwrap()
            .startup_deadline = Some(Instant::now() - Duration::from_millis(1));

        let failed = supervisor.watchdog_tick();
        assert!(failed
            .iter()
            .any(|event| event.action == WatchdogAction::StartupTimedOut));
        assert!(failed
            .iter()
            .any(|event| event.action == WatchdogAction::RestartScheduled));

        thread::sleep(Duration::from_millis(20));
        let restarted = supervisor.watchdog_tick();
        assert!(restarted
            .iter()
            .any(|event| event.action == WatchdogAction::ProcessSpawned));
        assert_eq!(supervisor.generation("startup-timeout-worker").unwrap(), 2);
        assert_eq!(
            supervisor.status("startup-timeout-worker").unwrap().state,
            WorkerState::Starting
        );
        supervisor.stop("startup-timeout-worker").unwrap();
    }

    #[test]
    fn watchdog_sends_correlated_heartbeat_only_after_ready_and_accepts_pong() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("heartbeat-worker", true);
        supervisor.start(spec.clone()).unwrap();

        let worker = supervisor.workers.get_mut("heartbeat-worker").unwrap();
        let initialize_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d1";
        worker.outbound_sequence = 1;
        worker.initialize_correlation_id = Some(initialize_id.to_owned());
        worker.outstanding_requests.insert(
            initialize_id.to_owned(),
            Instant::now() + Duration::from_secs(10),
        );
        let ready = ready_test_frame(
            &spec,
            1,
            1,
            initialize_id,
            serde_json::json!({
                "driver_id": spec.expected_identity.driver_id,
                "package_version": spec.expected_identity.package_version,
                "ipc_contract_version": spec.expected_identity.ipc_contract_version,
                "capabilities": ["test.echo"]
            }),
        );
        worker.accept_inbound_frame(&ready).unwrap();
        worker.last_heartbeat_at = Instant::now() - Duration::from_secs(1);

        let events = supervisor.watchdog_tick();
        assert!(events
            .iter()
            .any(|event| event.action == WatchdogAction::HeartbeatSent));
        let pending = supervisor
            .workers
            .get("heartbeat-worker")
            .unwrap()
            .heartbeat_pending
            .clone()
            .unwrap();
        assert!(supervisor
            .workers
            .get("heartbeat-worker")
            .unwrap()
            .outstanding_requests
            .contains_key(&pending));

        let pong = pong_test_frame(&spec, 1, 2, &pending);
        supervisor
            .workers
            .get_mut("heartbeat-worker")
            .unwrap()
            .accept_inbound_frame(&pong)
            .unwrap();
        let worker = supervisor.workers.get("heartbeat-worker").unwrap();
        assert!(worker.heartbeat_pending.is_none());
        assert!(worker.outstanding_requests.is_empty());
        assert!(worker.last_heartbeat_at.elapsed() < Duration::from_secs(1));
        supervisor.stop("heartbeat-worker").unwrap();
    }

    #[test]
    fn watchdog_restarts_worker_when_heartbeat_lease_expires() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("heartbeat-timeout-worker", true);
        supervisor.start(spec.clone()).unwrap();

        let worker = supervisor
            .workers
            .get_mut("heartbeat-timeout-worker")
            .unwrap();
        let initialize_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d4";
        worker.outbound_sequence = 1;
        worker.initialize_correlation_id = Some(initialize_id.to_owned());
        worker.outstanding_requests.insert(
            initialize_id.to_owned(),
            Instant::now() + Duration::from_secs(10),
        );
        let ready = ready_test_frame(
            &spec,
            1,
            1,
            initialize_id,
            serde_json::json!({
                "driver_id": spec.expected_identity.driver_id,
                "package_version": spec.expected_identity.package_version,
                "ipc_contract_version": spec.expected_identity.ipc_contract_version,
                "capabilities": ["test.echo"]
            }),
        );
        worker.accept_inbound_frame(&ready).unwrap();
        worker.last_heartbeat_at = Instant::now() - Duration::from_secs(1);

        let sent = supervisor.watchdog_tick();
        assert!(sent
            .iter()
            .any(|event| event.action == WatchdogAction::HeartbeatSent));
        let pending = supervisor
            .workers
            .get("heartbeat-timeout-worker")
            .unwrap()
            .heartbeat_pending
            .clone()
            .unwrap();
        supervisor
            .workers
            .get_mut("heartbeat-timeout-worker")
            .unwrap()
            .outstanding_requests
            .insert(pending, Instant::now() - Duration::from_millis(1));

        let failed = supervisor.watchdog_tick();
        assert!(failed
            .iter()
            .any(|event| event.action == WatchdogAction::ResponseDeadlineExpired));
        assert!(failed
            .iter()
            .any(|event| event.action == WatchdogAction::RestartScheduled));
        thread::sleep(Duration::from_millis(20));
        let restarted = supervisor.watchdog_tick();
        assert!(restarted
            .iter()
            .any(|event| event.action == WatchdogAction::ProcessSpawned));
        assert_eq!(
            supervisor.generation("heartbeat-timeout-worker").unwrap(),
            2
        );
        supervisor.stop("heartbeat-timeout-worker").unwrap();
    }

    #[test]
    fn recovery_policy_classifies_process_transport_and_security_failures() {
        assert_eq!(
            recovery_disposition(WorkerFailureClass::ProcessExit),
            RecoveryDisposition::RestartWithBackoff
        );
        assert_eq!(
            recovery_disposition(WorkerFailureClass::ResponseTimeout),
            RecoveryDisposition::RestartWithBackoff
        );
        assert_eq!(
            recovery_disposition(WorkerFailureClass::StartupTimeout),
            RecoveryDisposition::RestartWithBackoff
        );
        assert_eq!(
            recovery_disposition(WorkerFailureClass::TransportUnavailable),
            RecoveryDisposition::MarkDegraded
        );
        assert_eq!(
            recovery_disposition(WorkerFailureClass::ProtocolViolation),
            RecoveryDisposition::Quarantine
        );
        assert_eq!(
            recovery_disposition(WorkerFailureClass::SecurityViolation),
            RecoveryDisposition::Quarantine
        );
        assert_eq!(
            recovery_disposition(WorkerFailureClass::OperatorStop),
            RecoveryDisposition::Stop
        );
    }

    #[test]
    fn quarantined_worker_is_never_restarted_by_watchdog() {
        let mut supervisor = WorkerSupervisor::new();
        supervisor
            .start(fixture_spec("quarantine-policy", true))
            .unwrap();
        supervisor
            .workers
            .get_mut("quarantine-policy")
            .unwrap()
            .quarantine()
            .unwrap();

        assert_eq!(
            supervisor.lifecycle_state("quarantine-policy").unwrap(),
            WorkerLifecycleState::Quarantined
        );
        for _ in 0..3 {
            let events = supervisor.watchdog_tick();
            assert!(!events.iter().any(|event| {
                event.worker_id == "quarantine-policy"
                    && matches!(
                        event.action,
                        WatchdogAction::ProcessSpawned | WatchdogAction::RestartScheduled
                    )
            }));
        }
        assert_eq!(
            supervisor.status("quarantine-policy").unwrap().restart_count,
            0
        );
    }

    #[test]
    fn startup_timeout_isolated_to_one_worker_and_recovery_remains_starting() {
        let mut supervisor = WorkerSupervisor::new();
        supervisor
            .start(fixture_spec("startup-hung", true))
            .unwrap();
        supervisor
            .start(fixture_spec("startup-healthy", true))
            .unwrap();
        supervisor
            .workers
            .get_mut("startup-hung")
            .unwrap()
            .startup_deadline = Some(Instant::now() - Duration::from_millis(1));

        let first = supervisor.watchdog_tick();
        assert!(first.iter().any(|event| {
            event.worker_id == "startup-hung" && event.action == WatchdogAction::StartupTimedOut
        }));
        assert!(first.iter().any(|event| {
            event.worker_id == "startup-hung" && event.action == WatchdogAction::RestartScheduled
        }));
        assert_eq!(
            supervisor.lifecycle_state("startup-hung").unwrap(),
            WorkerLifecycleState::Backoff
        );
        assert_eq!(
            supervisor.lifecycle_state("startup-healthy").unwrap(),
            WorkerLifecycleState::Starting
        );

        thread::sleep(Duration::from_millis(20));
        let second = supervisor.watchdog_tick();
        assert!(second.iter().any(|event| {
            event.worker_id == "startup-hung" && event.action == WatchdogAction::ProcessSpawned
        }));
        assert_eq!(
            supervisor.lifecycle_state("startup-hung").unwrap(),
            WorkerLifecycleState::Starting
        );
        assert_eq!(supervisor.status("startup-hung").unwrap().restart_count, 1);
        assert_eq!(supervisor.generation("startup-hung").unwrap(), 2);
        assert_eq!(
            supervisor.lifecycle_state("startup-healthy").unwrap(),
            WorkerLifecycleState::Starting
        );
        supervisor.stop("startup-hung").unwrap();
        supervisor.stop("startup-healthy").unwrap();
    }

    #[test]
    fn ready_payload_rejects_unknown_fields_duplicate_and_unbounded_capabilities() {
        let valid = serde_json::json!({
            "driver_id": "bacnet-ip",
            "package_version": "1.0.0",
            "ipc_contract_version": "1.0",
            "capabilities": ["device.read"]
        });
        assert!(WorkerReady::parse(&valid).is_ok());

        let extra = serde_json::json!({
            "driver_id": "bacnet-ip",
            "package_version": "1.0.0",
            "ipc_contract_version": "1.0",
            "capabilities": ["device.read"],
            "unexpected": true
        });
        assert!(WorkerReady::parse(&extra).is_err());

        let duplicate = serde_json::json!({
            "driver_id": "bacnet-ip",
            "package_version": "1.0.0",
            "ipc_contract_version": "1.0",
            "capabilities": ["device.read", "device.read"]
        });
        assert!(WorkerReady::parse(&duplicate).is_err());
    }

    #[test]
    fn starts_and_stops_child_process() {
        let mut supervisor = WorkerSupervisor::new();
        let status = supervisor.start(fixture_spec("fixture", true)).unwrap();
        assert_eq!(status.state, WorkerState::Starting);
        assert!(status.pid.is_some());
        assert_eq!(
            supervisor.lifecycle_state("fixture").unwrap(),
            WorkerLifecycleState::Starting
        );
        assert_eq!(supervisor.generation("fixture").unwrap(), 1);
        let stopped = supervisor.stop("fixture").unwrap();
        assert_eq!(stopped.state, WorkerState::Stopped);
        assert_eq!(
            supervisor.lifecycle_state("fixture").unwrap(),
            WorkerLifecycleState::Stopped
        );
    }

    #[test]
    fn legacy_restart_api_schedules_only_the_watchdog_recovery_path() {
        let mut spec = fixture_spec("exits", false);
        let mut supervisor = WorkerSupervisor::new();
        supervisor.start(spec.clone()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if supervisor.status("exits").unwrap().state == WorkerState::Exited {
                break;
            }
            assert!(Instant::now() < deadline, "child fixture did not exit");
            thread::sleep(Duration::from_millis(10));
        }

        // The replacement process is held alive so the test can prove that
        // only watchdog_tick performed the spawn and no second exit raced it.
        spec.args = fixture_spec("exits", true).args;
        supervisor.workers.get_mut("exits").unwrap().spec.args = spec.args;
        let scheduled = supervisor.restart_if_exited("exits").unwrap();
        assert_eq!(scheduled.state, WorkerState::Backoff);
        assert_eq!(scheduled.restart_count, 0);
        assert_eq!(
            supervisor.lifecycle_state("exits").unwrap(),
            WorkerLifecycleState::Backoff
        );

        thread::sleep(Duration::from_millis(20));
        let events = supervisor.watchdog_tick();
        assert!(events
            .iter()
            .any(|event| event.action == WatchdogAction::ProcessSpawned));
        assert_eq!(
            supervisor.lifecycle_state("exits").unwrap(),
            WorkerLifecycleState::Starting
        );
        assert_eq!(supervisor.status("exits").unwrap().restart_count, 1);
        assert_eq!(supervisor.generation("exits").unwrap(), 2);
        supervisor.stop("exits").unwrap();
    }


    #[test]
    fn send_to_non_reading_worker_returns_deadline_instead_of_blocking_control_thread() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("blocked-writer", true);
        supervisor.start(spec.clone()).unwrap();
        let payload = outbound_test_frame(&spec, "initialize", 1, MAX_IPC_FRAME_BYTES - 600);
        let started = Instant::now();
        supervisor.send_frame("blocked-writer", &payload).unwrap();
        assert!(started.elapsed() < Duration::from_millis(100));
        let next = outbound_test_frame(&spec, "configure", 2, MAX_IPC_FRAME_BYTES - 600);
        let result =
            supervisor.send_frame_with_timeout("blocked-writer", &next, Duration::from_millis(40));
        assert!(matches!(result, Err(SupervisorError::DeadlineExceeded)));
        assert!(started.elapsed() < Duration::from_secs(1));
        supervisor.stop("blocked-writer").unwrap();
    }

    #[test]
    fn outgoing_queue_is_bounded_by_aggregate_bytes() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("bounded-queue", true);
        supervisor.start(spec.clone()).unwrap();
        for sequence in 1..=4 {
            let kind = if sequence == 1 {
                "initialize"
            } else {
                "configure"
            };
            let payload = outbound_test_frame(&spec, kind, sequence, MAX_IPC_FRAME_BYTES - 600);
            let result = supervisor.send_frame_with_timeout(
                "bounded-queue",
                &payload,
                Duration::from_millis(15),
            );
            assert!(matches!(result, Err(SupervisorError::DeadlineExceeded)));
        }
        let overflow = outbound_test_frame(&spec, "get_status", 5, MAX_IPC_FRAME_BYTES - 600);
        let result = supervisor.send_frame_with_timeout(
            "bounded-queue",
            &overflow,
            Duration::from_millis(15),
        );
        assert!(matches!(result, Err(SupervisorError::QueueFull)));
        supervisor.stop("bounded-queue").unwrap();
    }

    #[test]
    fn watchdog_restarts_exited_worker_without_core_or_ipc_polling() {
        let mut supervisor = WorkerSupervisor::new();
        supervisor
            .start(fixture_spec("watchdog-exit", false))
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut restarted = false;
        while Instant::now() < deadline {
            let events = supervisor.watchdog_tick();
            restarted |= events.iter().any(|event| {
                event.worker_id == "watchdog-exit" && event.action == WatchdogAction::ProcessSpawned
            });
            if restarted {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }

        assert!(restarted, "watchdog did not restart an exited Worker");
        assert_eq!(supervisor.status("watchdog-exit").unwrap().restart_count, 1);
        assert_eq!(supervisor.generation("watchdog-exit").unwrap(), 2);
        supervisor.stop("watchdog-exit").unwrap();
    }

    #[test]
    fn send_deadline_detection_preserves_worker_for_watchdog_recovery() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("watchdog-send-timeout", true);
        supervisor.start(spec.clone()).unwrap();
        supervisor
            .workers
            .get_mut("watchdog-send-timeout")
            .unwrap()
            .outstanding_requests
            .insert(
                "expired-request".into(),
                Instant::now() - Duration::from_millis(1),
            );

        let frame = outbound_test_frame(&spec, "initialize", 1, 0);
        assert!(matches!(
            supervisor.send_frame("watchdog-send-timeout", &frame),
            Err(SupervisorError::DeadlineExceeded)
        ));
        assert!(
            !supervisor
                .workers
                .get("watchdog-send-timeout")
                .unwrap()
                .stopped
        );

        let events = supervisor.watchdog_tick();
        assert!(events
            .iter()
            .any(|event| { event.action == WatchdogAction::ResponseDeadlineExpired }));
        thread::sleep(Duration::from_millis(20));
        let events = supervisor.watchdog_tick();
        assert!(events
            .iter()
            .any(|event| event.action == WatchdogAction::ProcessSpawned));
        supervisor.stop("watchdog-send-timeout").unwrap();
    }

    #[test]
    fn watchdog_fences_worker_when_response_deadline_expires() {
        let mut supervisor = WorkerSupervisor::new();
        supervisor
            .start(fixture_spec("watchdog-timeout", true))
            .unwrap();
        supervisor
            .workers
            .get_mut("watchdog-timeout")
            .unwrap()
            .outstanding_requests
            .insert(
                "expired-request".into(),
                Instant::now() - Duration::from_millis(1),
            );

        let first = supervisor.watchdog_tick();
        assert!(first
            .iter()
            .any(|event| { event.action == WatchdogAction::ResponseDeadlineExpired }));
        assert!(first
            .iter()
            .any(|event| { event.action == WatchdogAction::RestartScheduled }));

        thread::sleep(Duration::from_millis(20));
        let second = supervisor.watchdog_tick();
        assert!(second
            .iter()
            .any(|event| { event.action == WatchdogAction::ProcessSpawned }));
        assert_eq!(
            supervisor.status("watchdog-timeout").unwrap().restart_count,
            1
        );
        supervisor.stop("watchdog-timeout").unwrap();
    }

    #[test]
    fn outstanding_request_registry_is_bounded_and_fails_closed() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("bounded-outstanding", true);
        supervisor.start(spec.clone()).unwrap();
        for sequence in 1..=MAX_OUTSTANDING_REQUESTS as u64 {
            let kind = if sequence == 1 {
                "initialize"
            } else {
                "get_status"
            };
            let frame = outbound_test_frame(&spec, kind, sequence, 0);
            supervisor
                .send_frame("bounded-outstanding", &frame)
                .unwrap();
        }
        let overflow =
            outbound_test_frame(&spec, "get_status", MAX_OUTSTANDING_REQUESTS as u64 + 1, 0);
        assert!(matches!(
            supervisor.send_frame("bounded-outstanding", &overflow),
            Err(SupervisorError::QueueFull)
        ));
        supervisor.stop("bounded-outstanding").unwrap();
    }
    #[test]
    fn rejects_duplicate_and_unsafe_worker_specs() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("dup", false);
        supervisor.start(spec.clone()).unwrap();
        assert!(matches!(
            supervisor.start(spec),
            Err(SupervisorError::DuplicateWorker(_))
        ));
        let invalid = WorkerSpec {
            id: "bad".into(),
            executable: Path::new("relative-worker").to_path_buf(),
            expected_executable_sha256: "0".repeat(64),
            expected_scope: fixture_spec("invalid-scope", false).expected_scope,
            expected_identity: fixture_spec("invalid-scope", false).expected_identity,
            args: vec![],
            restart: RestartPolicy::default(),
        };
        assert!(matches!(
            supervisor.start(invalid),
            Err(SupervisorError::InvalidExecutable)
        ));
        assert!(RestartPolicy {
            max_restarts: 101,
            ..RestartPolicy::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn workers_have_independent_lifecycles_and_failures() {
        let mut supervisor = WorkerSupervisor::new();

        supervisor
            .start(fixture_spec("independent-a", true))
            .unwrap();
        supervisor
            .start(fixture_spec("independent-b", true))
            .unwrap();
        supervisor
            .start(fixture_spec("independent-exit", false))
            .unwrap();

        assert_eq!(supervisor.worker_count(), 3);
        assert_eq!(
            supervisor.status("independent-a").unwrap().state,
            WorkerState::Starting
        );
        assert_eq!(
            supervisor.status("independent-b").unwrap().state,
            WorkerState::Starting
        );

        // Stopping one process must not stop or mutate another worker.
        assert_eq!(
            supervisor.stop("independent-a").unwrap().state,
            WorkerState::Stopped
        );
        assert_eq!(
            supervisor.status("independent-b").unwrap().state,
            WorkerState::Starting
        );

        // A separate worker may exit independently while the second stays live.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if supervisor.status("independent-exit").unwrap().state == WorkerState::Exited {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "independent exit fixture did not exit"
            );
            thread::sleep(Duration::from_millis(10));
        }

        assert_eq!(
            supervisor.status("independent-b").unwrap().state,
            WorkerState::Starting
        );
        assert_eq!(supervisor.worker_count(), 3);
        assert_eq!(
            supervisor.stop("independent-b").unwrap().state,
            WorkerState::Stopped
        );
        assert_eq!(
            supervisor.status("independent-exit").unwrap().state,
            WorkerState::Exited
        );
    }
}

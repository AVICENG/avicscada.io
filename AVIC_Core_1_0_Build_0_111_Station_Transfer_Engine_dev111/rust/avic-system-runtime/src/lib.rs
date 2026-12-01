//! Protocol-agnostic process supervision for AVIC native workers.
//!
//! This crate owns process lifecycle only. It does not implement BACnet,
//! Modbus, MQTT, OPC UA, S7, KNX, point semantics, or field control.
//! Protocol IPC remains an explicit, separately versioned contract.

pub mod control_protocol;
pub mod control_sync;
pub mod driver_admission;
mod epoch;
pub mod host_control;
#[cfg(windows)]
pub mod host_control_named_pipe;
pub mod host_control_runtime;
pub mod host_control_transport;
#[cfg(target_os = "linux")]
pub mod host_control_uds;
pub mod ipc;
pub mod lifecycle;
pub mod point_class_registry;
pub mod point_freshness;
pub mod point_quality_policy;
pub mod point_sequence_tracker;
pub mod point_value_v2;
mod process_host;
pub mod session_auth;
pub mod session_handshake;
pub mod startup_grace;
pub mod station_ingress;
pub mod station_runtime;
pub mod station_runtime_node;
pub mod station_control_service;
#[cfg(target_os = "linux")]
pub mod station_control_uds;
#[cfg(windows)]
pub mod station_control_named_pipe;
pub mod worker_contract;
pub mod worker_ingress;
#[cfg(windows)]
pub mod worker_named_pipe;
pub mod worker_payload;
pub mod worker_registry;
pub mod worker_session;
#[cfg(target_os = "linux")]
pub mod worker_uds;
use epoch::SupervisorEpochLock;
use ipc::{IpcEnvelope, WorkerScope};
use lifecycle::{
    transition_allowed, WorkerGeneration, WorkerIdentity, WorkerLifecycleState, WorkerReady,
};
use process_host::{ProcessContainment, ProcessExit, VerifiedExecutable, WorkerProcess};
use crate::control_sync::ProcessIdentity;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const IPC_QUEUE_CAPACITY: usize = 128;
const MAX_OUTSTANDING_REQUESTS: usize = 128;
const DEFAULT_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const IPC_QUEUE_MAX_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_SEND_TIMEOUT: Duration = Duration::from_secs(2);
const STOP_GRACE_TIMEOUT: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(5) };
const STDERR_TAIL_CAPACITY: usize = 16 * 1024;
const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const DEFAULT_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(15);
const INBOUND_MAILBOX_CAPACITY: usize = 128;
const INBOUND_MAILBOX_MAX_BYTES: usize = 4 * 1024 * 1024;
const INBOUND_DISPATCH_BATCH: usize = 64;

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
    /// Secret-free, validated protocol configuration sent only over Worker IPC.
    pub initial_config: Option<serde_json::Value>,
    pub restart: RestartPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestartPolicy {
    pub max_restarts: u32,
    pub initial_backoff: Duration,
    pub maximum_backoff: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            max_restarts: 3,
            initial_backoff: Duration::from_millis(250),
            maximum_backoff: Duration::from_secs(10),
        }
    }
}

impl RestartPolicy {
    pub fn validate(self) -> Result<Self, SupervisorError> {
        if self.initial_backoff.is_zero()
            || self.maximum_backoff < self.initial_backoff
            || self.maximum_backoff > Duration::from_secs(300)
            || self.max_restarts > 100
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
    Running,
    Backoff,
    Quarantined,
    Exited,
    Stopped,
    RestartLimitReached,
}

/// Observable outcome of the most recent operator-requested Worker stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerStopOutcome {
    /// Correlated STOPPED/shutdown ACK received and the original process exited.
    GracefulAckAndExit,
    /// No valid ACK or no exit before the monotonic grace deadline; containment was terminated.
    ForcedAfterDeadline,
    /// Worker violated IPC validation while stopping and was isolated immediately.
    ForcedOnProtocolViolation,
    /// Worker had not completed READY, so no protocol shutdown request was trusted.
    ForcedBeforeReady,
    /// Process had already exited before the stop request was issued.
    AlreadyExited,
    /// Process exited without returning the required correlated STOP acknowledgement.
    ExitedWithoutAck,
    /// Worker acknowledged STOP but exited only after the grace deadline.
    ExitedAfterDeadline,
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

/// A point-in-time binding between a trusted Worker registration and the
/// process instance currently owned by the Rust Supervisor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerRuntimeBinding {
    pub worker_id: String,
    pub pid: Option<u32>,
    pub generation: u64,
    pub lifecycle_state: WorkerLifecycleState,
}

/// Immutable stop authority captured by the Supervisor before sending STOP.
#[derive(Clone, Debug)]
struct WorkerStopRequest {
    worker_id: String,
    generation: u64,
    stop_correlation_id: String,
    lifecycle_attempt_id: String,
    process_identity: ProcessIdentity,
    stop_grace_deadline: Instant,
}

/// Parsed acknowledgement data. Process identity is never accepted from Worker
/// payload; validation receives the identity measured by the Supervisor.
#[derive(Clone, Debug)]
struct WorkerStopAck {
    kind: String,
    worker_id: String,
    generation: u64,
    stop_correlation_id: Option<String>,
    stop_version: Option<u64>,
    lifecycle_attempt_id: Option<String>,
    stop_payload_exact: bool,
}

fn is_unrelated_stop_ack(envelope: &IpcEnvelope, expected_correlation_id: &str) -> bool {
    envelope.kind == "stop_ack"
        && envelope.correlation_id.as_deref() != Some(expected_correlation_id)
}

impl WorkerStopAck {
    fn from_envelope(envelope: &IpcEnvelope) -> Self {
        Self {
            kind: envelope.kind.clone(),
            worker_id: envelope.worker_id.clone(),
            generation: envelope.generation,
            stop_correlation_id: envelope.correlation_id.clone(),
            stop_version: envelope.payload.get("stop_version").and_then(serde_json::Value::as_u64),
            lifecycle_attempt_id: envelope.payload.get("lifecycle_attempt_id").and_then(serde_json::Value::as_str).map(str::to_owned),
            stop_payload_exact: envelope.payload.as_object().is_some_and(|payload| {
                payload.len() == 2
                    && payload.contains_key("stop_version")
                    && payload.contains_key("lifecycle_attempt_id")
            }),
        }
    }

    fn validate_stop_ack_identity(
        &self,
        request: &WorkerStopRequest,
        observed_process_identity: &ProcessIdentity,
    ) -> bool {
        self.kind == "stop_ack"
            && self.worker_id == request.worker_id
            && self.generation == request.generation
            && self.stop_correlation_id.as_deref() == Some(request.stop_correlation_id.as_str())
            && self.stop_version == Some(1)
            && self.lifecycle_attempt_id.as_deref() == Some(request.lifecycle_attempt_id.as_str())
            && self.stop_payload_exact
            && observed_process_identity == &request.process_identity
    }
}

fn force_terminate_after_deadline(now: Instant, deadline: Instant, process_exited: bool) -> bool {
    now >= deadline && !process_exited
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartupPhase {
    NeedInitialize,
    AwaitInitialize,
    NeedConfigure,
    AwaitConfigure,
    NeedStart,
    AwaitStart,
    Complete,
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
    /// Single-consumer validated mailbox shared by watchdog and receive_frame.
    inbound_mailbox: VecDeque<Vec<u8>>,
    inbound_mailbox_bytes: usize,
    inbound_overflow: Arc<AtomicU8>,
    inbound_sequence: u64,
    outbound_sequence: u64,
    outstanding_requests: BTreeMap<String, Instant>,
    initialize_correlation_id: Option<String>,
    startup_phase: StartupPhase,
    startup_correlation_id: Option<String>,
    started: bool,
    stderr_tail: Arc<Mutex<VecDeque<u8>>>,
    lifecycle_state: WorkerLifecycleState,
    generation: WorkerGeneration,
    next_restart_at: Option<Instant>,
    startup_deadline: Option<Instant>,
    heartbeat_correlation_id: Option<String>,
    heartbeat_nonce: Option<String>,
    next_heartbeat_at: Option<Instant>,
    last_heartbeat_ack_at: Option<Instant>,
    last_stop_outcome: Option<WorkerStopOutcome>,
}

impl ManagedWorker {
    fn spawn(
        spec: WorkerSpec,
        initial_generation: WorkerGeneration,
    ) -> Result<Self, SupervisorError> {
        validate_spec(&spec)?;
        let startup_enabled = spec.initial_config.is_some();
        let io = spawn_child_io(&spec)?;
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
            inbound_mailbox: VecDeque::new(),
            inbound_mailbox_bytes: 0,
            inbound_overflow: io.inbound_overflow,
            inbound_sequence: 0,
            outbound_sequence: 0,
            outstanding_requests: BTreeMap::new(),
            initialize_correlation_id: None,
            startup_phase: if startup_enabled {
                StartupPhase::NeedInitialize
            } else {
                StartupPhase::AwaitInitialize
            },
            startup_correlation_id: None,
            started: false,
            stderr_tail: io.stderr_tail,
            lifecycle_state: WorkerLifecycleState::Registered,
            generation: initial_generation,
            next_restart_at: None,
            startup_deadline: Some(Instant::now() + DEFAULT_STARTUP_TIMEOUT),
            heartbeat_correlation_id: None,
            heartbeat_nonce: None,
            next_heartbeat_at: None,
            last_heartbeat_ack_at: None,
            last_stop_outcome: None,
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

        if envelope.kind == "error" && self.startup_phase != StartupPhase::Complete {
            return Err(SupervisorError::HandshakeRejected(
                "Worker rejected a startup lifecycle request".to_owned(),
            ));
        }

        match self.startup_phase {
            StartupPhase::AwaitInitialize => {
                if envelope.correlation_id.as_deref() != self.startup_correlation_id.as_deref() {
                    return Err(SupervisorError::HandshakeRejected(
                        "initialize response correlation mismatch".to_owned(),
                    ));
                }
                match envelope.kind.as_str() {
                    // Legacy initialized is accepted only for unregistered
                    // compatibility/test Workers. Production registry entries
                    // must prove their catalog identity through READY v1.
                    "initialized" if self.spec.initial_config.is_none() => {
                        let protocol = envelope
                            .payload
                            .get("protocol")
                            .and_then(serde_json::Value::as_str);
                        let version = envelope
                            .payload
                            .get("version")
                            .and_then(serde_json::Value::as_u64);
                        if protocol != Some("avic.driver.ipc") || version != Some(1) {
                            return Err(SupervisorError::HandshakeRejected(
                                "initialized response contract/version mismatch".to_owned(),
                            ));
                        }
                    }
                    "initialized" => {
                        return Err(SupervisorError::HandshakeRejected(
                            "registered Worker attempted to downgrade from READY handshake"
                                .to_owned(),
                        ));
                    }
                    // New workers may additionally attest their complete runtime identity.
                    "ready" => {
                        let ready = WorkerReady::parse(&envelope.payload).map_err(|error| {
                            SupervisorError::HandshakeRejected(format!("{error:?}"))
                        })?;
                        self.spec
                            .expected_identity
                            .verify_ready(&envelope.worker_id, &ready)
                            .map_err(|error| {
                                SupervisorError::HandshakeRejected(format!("{error:?}"))
                            })?;
                    }
                    _ => {
                        return Err(SupervisorError::HandshakeRejected(
                            "Worker did not acknowledge initialize".to_owned(),
                        ))
                    }
                }
                if self.lifecycle_state == WorkerLifecycleState::Starting
                    || self.lifecycle_state == WorkerLifecycleState::Recovering
                {
                    self.transition_to(WorkerLifecycleState::Ready)?;
                }
                self.startup_phase = StartupPhase::NeedConfigure;
                self.startup_deadline = Some(Instant::now() + DEFAULT_STARTUP_TIMEOUT);
            }
            StartupPhase::AwaitConfigure => {
                if envelope.correlation_id.as_deref() != self.startup_correlation_id.as_deref()
                    || envelope.kind != "configured"
                {
                    return Err(SupervisorError::HandshakeRejected(
                        "Worker did not acknowledge configure".to_owned(),
                    ));
                }
                self.startup_phase = StartupPhase::NeedStart;
                self.startup_deadline = Some(Instant::now() + DEFAULT_STARTUP_TIMEOUT);
            }
            StartupPhase::AwaitStart => {
                if envelope.correlation_id.as_deref() != self.startup_correlation_id.as_deref()
                    || envelope.kind != "status"
                    || envelope
                        .payload
                        .get("state")
                        .and_then(serde_json::Value::as_str)
                        != Some("RUNNING")
                {
                    return Err(SupervisorError::HandshakeRejected(
                        "Worker did not confirm RUNNING after start".to_owned(),
                    ));
                }
                self.started = true;
                self.startup_phase = StartupPhase::Complete;
                self.startup_deadline = None;
                self.next_heartbeat_at = Some(Instant::now() + DEFAULT_HEARTBEAT_INTERVAL);
            }
            StartupPhase::NeedInitialize
            | StartupPhase::NeedConfigure
            | StartupPhase::NeedStart => {
                return Err(SupervisorError::HandshakeRejected(
                    "Worker sent an unsolicited message during startup transition".to_owned(),
                ));
            }
            StartupPhase::Complete => {
                if envelope.kind == "ready" {
                    return Err(SupervisorError::HandshakeRejected(
                        "duplicate or unsolicited READY message".to_owned(),
                    ));
                }
            }
        }

        if let Some(correlation_id) = envelope.correlation_id.as_ref() {
            if self.heartbeat_correlation_id.as_deref() == Some(correlation_id.as_str()) {
                if envelope.kind != "heartbeat_ack" {
                    return Err(SupervisorError::Ipc(
                        "heartbeat correlation received an unexpected response kind".to_owned(),
                    ));
                }
                let version = envelope
                    .payload
                    .get("heartbeat_version")
                    .and_then(serde_json::Value::as_u64);
                let nonce = envelope
                    .payload
                    .get("nonce")
                    .and_then(serde_json::Value::as_str);
                if envelope
                    .payload
                    .as_object()
                    .is_none_or(|payload| payload.len() != 2)
                    || version != Some(1)
                    || nonce != self.heartbeat_nonce.as_deref()
                {
                    return Err(SupervisorError::Ipc(
                        "heartbeat ACK version/nonce validation failed".to_owned(),
                    ));
                }
                self.heartbeat_correlation_id = None;
                self.heartbeat_nonce = None;
                self.last_heartbeat_ack_at = Some(now);
                self.next_heartbeat_at = Some(now + DEFAULT_HEARTBEAT_INTERVAL);
            } else if envelope.kind == "heartbeat_ack" {
                return Err(SupervisorError::Ipc(
                    "unsolicited or stale heartbeat ACK".to_owned(),
                ));
            }
            self.outstanding_requests.remove(correlation_id);
        } else if envelope.kind == "heartbeat_ack" {
            return Err(SupervisorError::Ipc(
                "heartbeat ACK is missing its correlation_id".to_owned(),
            ));
        }
        self.inbound_sequence = envelope.sequence;
        Ok(())
    }

    /// Drain the sole raw inbound receiver into a bounded, validated mailbox.
    /// Both watchdog and public receive API use this dispatcher; neither reads
    /// the raw pipe queue through a separate path.
    fn dispatch_inbound(&mut self, wait: Option<Duration>) -> Result<(), SupervisorError> {
        if self.isolate_inbound_overflow()? {
            return Err(SupervisorError::Ipc(
                "worker inbound IPC queue overflow; worker process tree isolated".to_owned(),
            ));
        }
        if !self.inbound_mailbox.is_empty() && wait.is_some() {
            return Ok(());
        }

        let mut received = 0usize;
        loop {
            if received >= INBOUND_DISPATCH_BATCH {
                break;
            }
            let next = {
                let Some(inbound) = self.inbound.as_ref() else {
                    return Ok(());
                };
                if received == 0 {
                    if let Some(timeout) = wait {
                        inbound.recv_timeout(timeout).ok()
                    } else {
                        inbound.try_recv().ok()
                    }
                } else {
                    inbound.try_recv().ok()
                }
            };

            let Some(item) = next else {
                if self.isolate_inbound_overflow()? {
                    return Err(SupervisorError::Ipc(
                        "worker inbound IPC queue overflow; worker process tree isolated"
                            .to_owned(),
                    ));
                }
                break;
            };
            received += 1;
            let frame = match item {
                Ok(frame) => frame,
                Err(error) => {
                    self.quarantine()?;
                    return Err(SupervisorError::Ipc(format!(
                        "worker IPC framing violation; worker quarantined: {error}"
                    )));
                }
            };

            let is_internal_heartbeat_ack = serde_json::from_slice::<serde_json::Value>(&frame)
                .ok()
                .and_then(|value| {
                    value
                        .get("kind")
                        .and_then(serde_json::Value::as_str)
                        .map(|kind| kind == "heartbeat_ack")
                })
                .unwrap_or(false);
            match self.accept_inbound_frame(&frame) {
                Ok(()) => {}
                Err(SupervisorError::DeadlineExceeded) => {
                    return Err(SupervisorError::DeadlineExceeded);
                }
                Err(error @ SupervisorError::HandshakeRejected(_)) => {
                    self.quarantine()?;
                    return Err(error);
                }
                Err(error) => {
                    self.quarantine()?;
                    return Err(SupervisorError::Ipc(format!(
                        "worker IPC trust/protocol violation; worker quarantined: {error}"
                    )));
                }
            }

            if is_internal_heartbeat_ack {
                continue;
            }
            if self.inbound_mailbox.len() >= INBOUND_MAILBOX_CAPACITY
                || self.inbound_mailbox_bytes.saturating_add(frame.len())
                    > INBOUND_MAILBOX_MAX_BYTES
            {
                // Consumer backpressure is resource exhaustion, not a trust fault.
                // Use the established per-Worker containment/restart path.
                self.inbound_overflow.store(1, Ordering::Release);
                let _ = self.isolate_inbound_overflow()?;
                return Err(SupervisorError::QueueFull);
            }
            self.inbound_mailbox_bytes += frame.len();
            self.inbound_mailbox.push_back(frame);
        }
        Ok(())
    }

    fn take_dispatched_frame(&mut self) -> Option<Vec<u8>> {
        let frame = self.inbound_mailbox.pop_front()?;
        self.inbound_mailbox_bytes = self.inbound_mailbox_bytes.saturating_sub(frame.len());
        Some(frame)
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
                    WorkerLifecycleState::Ready => {
                        if self.started {
                            WorkerState::Running
                        } else {
                            WorkerState::Ready
                        }
                    }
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
        // Never expose buffered frames after stop, quarantine or generation teardown.
        self.inbound_mailbox.clear();
        self.inbound_mailbox_bytes = 0;
        self.heartbeat_correlation_id = None;
        self.heartbeat_nonce = None;
        self.next_heartbeat_at = None;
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
        if self
            .child
            .try_wait()
            .map_err(SupervisorError::Wait)?
            .is_none()
        {
            if let Some(containment) = self.containment.as_ref() {
                containment
                    .terminate(&mut self.child)
                    .map_err(SupervisorError::Stop)?;
            } else {
                self.child.kill().map_err(SupervisorError::Stop)?;
            }
        }
        // Mark quarantine before joining I/O threads. Even if cleanup hits its
        // bounded join deadline, the watchdog must never restart an untrusted Worker.
        self.transition_to(WorkerLifecycleState::Quarantined)?;
        self.stopped = true;
        self.containment.take();
        self.outstanding_requests.clear();
        self.initialize_correlation_id = None;
        self.last_exit = Some(self.child.wait().map_err(SupervisorError::Wait)?);
        self.close_io_threads()?;
        Ok(())
    }

    fn restore_deferred_inbound(&mut self, mut deferred: VecDeque<Vec<u8>>) {
        deferred.append(&mut self.inbound_mailbox);
        self.inbound_mailbox_bytes = deferred.iter().map(Vec::len).sum();
        self.inbound_mailbox = deferred;
    }

    fn await_stop_ack(
        &mut self,
        request: &WorkerStopRequest,
    ) -> Result<Option<WorkerStopAck>, SupervisorError> {
        let mut deferred = VecDeque::new();
        let mut deferred_bytes = 0usize;
        loop {
            while let Some(frame) = self.take_dispatched_frame() {
                let envelope = IpcEnvelope::parse(&frame).map_err(SupervisorError::Ipc)?;
                if envelope.kind == "stop_ack" {
                    if is_unrelated_stop_ack(&envelope, &request.stop_correlation_id) {
                        self.restore_deferred_inbound(deferred);
                        return Err(SupervisorError::Ipc(
                            "uncorrelated or stale STOP_ACK received during active STOP attempt".to_owned()
                        ));
                    }
                    let ack = WorkerStopAck::from_envelope(&envelope);
                    self.restore_deferred_inbound(deferred);
                    return Ok(Some(ack));
                }
                if envelope.correlation_id.as_deref() == Some(request.stop_correlation_id.as_str()) {
                    self.restore_deferred_inbound(deferred);
                    return Err(SupervisorError::Ipc(
                        "STOP response correlation matched but message kind was not stop_ack".to_owned()
                    ));
                }
                deferred_bytes = deferred_bytes.saturating_add(frame.len());
                deferred.push_back(frame);
                if deferred.len() > INBOUND_MAILBOX_CAPACITY || deferred_bytes > INBOUND_MAILBOX_MAX_BYTES {
                    self.restore_deferred_inbound(deferred);
                    return Err(SupervisorError::QueueFull);
                }
            }
            let now = Instant::now();
            if now >= request.stop_grace_deadline {
                self.restore_deferred_inbound(deferred);
                return Ok(None);
            }
            // The shared dispatcher remains the only reader of the raw IPC
            // stream. Drain the mailbox into deferred so it can wait for the
            // correlated STOP response without starving earlier events.
            if let Err(error) = self.dispatch_inbound(Some(request.stop_grace_deadline.saturating_duration_since(now))) {
                self.restore_deferred_inbound(deferred);
                return Err(error);
            }
            // A closed Worker pipe with no ACK is an exited-without-ACK outcome,
            // not a reason to spin until the grace deadline.
            if self.child.try_wait().map_err(SupervisorError::Wait)?.is_some() {
                self.restore_deferred_inbound(deferred);
                return Ok(None);
            }
        }
    }

    fn wait_for_process_exit_until(&mut self, deadline: Instant) -> Result<bool, SupervisorError> {
        loop {
            if self.child.try_wait().map_err(SupervisorError::Wait)?.is_some() {
                return Ok(true);
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(false);
            }
            thread::sleep(deadline.saturating_duration_since(now).min(Duration::from_millis(10)));
        }
    }

    fn confirm_process_reaped(&mut self) -> Result<ProcessExit, SupervisorError> {
        let exit = self.child.wait().map_err(SupervisorError::Wait)?;
        self.last_exit = Some(exit);
        Ok(exit)
    }

    fn force_stop(&mut self, outcome: WorkerStopOutcome) -> Result<(), SupervisorError> {
        if self.stopped {
            self.last_stop_outcome = Some(outcome);
            return Ok(());
        }
        if self.lifecycle_state != WorkerLifecycleState::Stopping
            && self.lifecycle_state != WorkerLifecycleState::Stopped
        {
            self.transition_to(WorkerLifecycleState::Stopping)?;
        }
        if self.child.try_wait().map_err(SupervisorError::Wait)?.is_none() {
            if let Some(containment) = self.containment.as_ref() {
                containment.terminate(&mut self.child).map_err(SupervisorError::Stop)?;
            } else {
                self.child.kill().map_err(SupervisorError::Stop)?;
            }
        }
        self.containment.take();
        self.confirm_process_reaped()?;
        self.outstanding_requests.clear();
        self.initialize_correlation_id = None;
        self.startup_correlation_id = None;
        self.close_io_threads()?;
        self.stopped = true;
        self.last_stop_outcome = Some(outcome);
        let terminal_state = if outcome == WorkerStopOutcome::ForcedOnProtocolViolation {
            WorkerLifecycleState::Quarantined
        } else {
            WorkerLifecycleState::Stopped
        };
        self.transition_to(terminal_state)?;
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

        let startup_expired = self.startup_phase != StartupPhase::Complete
            && self
                .startup_deadline
                .is_some_and(|deadline| deadline <= now);
        let heartbeat_expired = self.heartbeat_correlation_id.as_ref().is_some_and(|id| {
            self.outstanding_requests
                .get(id)
                .is_some_and(|deadline| *deadline <= now)
        });
        let response_expired = self.outstanding_requests.iter().any(|(id, deadline)| {
            self.heartbeat_correlation_id.as_deref() != Some(id.as_str()) && *deadline <= now
        });
        let exit = if startup_expired || response_expired || heartbeat_expired {
            None
        } else {
            self.child.try_wait().map_err(SupervisorError::Wait)?
        };
        if !startup_expired && !response_expired && !heartbeat_expired && exit.is_none() {
            return Ok(None);
        }

        if let Some(containment) = self.containment.as_ref() {
            containment
                .terminate(&mut self.child)
                .map_err(SupervisorError::Stop)?;
        }
        self.containment.take();
        self.last_exit = Some(self.child.wait().map_err(SupervisorError::Wait)?);
        self.close_io_threads()?;
        self.outstanding_requests.clear();
        self.heartbeat_correlation_id = None;
        self.heartbeat_nonce = None;
        self.next_heartbeat_at = None;
        self.initialize_correlation_id = None;
        self.next_restart_at = None;
        self.startup_deadline = None;
        if self.lifecycle_state != WorkerLifecycleState::Exited {
            self.transition_to(WorkerLifecycleState::Exited)?;
        }

        Ok(Some(if startup_expired {
            WatchdogAction::StartupTimedOut
        } else if heartbeat_expired {
            WatchdogAction::HeartbeatTimedOut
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
                self.inbound_mailbox.clear();
                self.inbound_mailbox_bytes = 0;
                self.inbound_overflow = io.inbound_overflow;
                self.inbound_sequence = 0;
                self.outbound_sequence = 0;
                self.outstanding_requests.clear();
                self.heartbeat_correlation_id = None;
                self.heartbeat_nonce = None;
                self.next_heartbeat_at = None;
                self.last_heartbeat_ack_at = None;
                self.initialize_correlation_id = None;
                self.startup_phase = if self.spec.initial_config.is_some() {
                    StartupPhase::NeedInitialize
                } else {
                    StartupPhase::AwaitInitialize
                };
                self.startup_correlation_id = None;
                self.started = false;
                self.stderr_tail = io.stderr_tail;
                self.last_exit = None;
                self.last_stop_outcome = None;
                self.next_restart_at = None;
                self.startup_deadline = Some(Instant::now() + DEFAULT_STARTUP_TIMEOUT);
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

    /// Compatibility API: schedule recovery; only watchdog_tick may spawn.
    /// This method is intentionally non-blocking and never sleeps.
    fn restart(&mut self) -> Result<WorkerStatus, SupervisorError> {
        if self.stopped {
            return Err(SupervisorError::UnknownWorker(self.spec.id.clone()));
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
        if self
            .child
            .try_wait()
            .map_err(SupervisorError::Wait)?
            .is_none()
        {
            return self.status();
        }
        self.last_exit = self.child.try_wait().map_err(SupervisorError::Wait)?;
        if let Some(containment) = self.containment.as_ref() {
            containment
                .terminate(&mut self.child)
                .map_err(SupervisorError::Stop)?;
        }
        self.containment.take();
        self.close_io_threads()?;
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

fn random_uuid() -> Result<String, SupervisorError> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|error| {
        SupervisorError::Ipc(format!("CSPRNG UUID generation failed: {error}"))
    })?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5],
        bytes[6], bytes[7], bytes[8], bytes[9], bytes[10], bytes[11],
        bytes[12], bytes[13], bytes[14], bytes[15]
    ))
}

fn deterministic_uuid(seed: &str) -> String {
    let digest = Sha256::digest(seed.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!("{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],bytes[1],bytes[2],bytes[3],bytes[4],bytes[5],bytes[6],bytes[7],bytes[8],bytes[9],bytes[10],bytes[11],bytes[12],bytes[13],bytes[14],bytes[15])
}

fn utc_rfc3339_now() -> String {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = duration.as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += if month <= 2 { 1 } else { 0 };
    let hour = day_seconds / 3_600;
    let minute = (day_seconds % 3_600) / 60;
    let second = day_seconds % 60;
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        duration.subsec_millis()
    )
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
    HeartbeatTimeout,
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
        | WorkerFailureClass::HeartbeatTimeout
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
    StartupTimedOut,
    HeartbeatTimedOut,
    RestartScheduled,
    HeartbeatSent,
    /// A process was spawned; this is not READY.
    ProcessSpawned,
    /// Legacy compatibility variant; new code must emit ProcessSpawned.
    Restarted,
    RestartAttemptFailed,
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
        let id = spec.id.clone();
        let previous_generation = match self.workers.get(&id) {
            Some(existing)
                if existing.stopped
                    && existing.lifecycle_state == WorkerLifecycleState::Stopped =>
            {
                existing.generation.value() & u32::MAX as u64
            }
            Some(_) => return Err(SupervisorError::DuplicateWorker(id)),
            None => 0,
        };
        let next_generation = previous_generation
            .checked_add(1)
            .filter(|counter| *counter <= u32::MAX as u64)
            .ok_or_else(|| {
                SupervisorError::Ipc("Worker generation counter exhausted".to_owned())
            })?;
        let initial_generation =
            WorkerGeneration::new(((self.supervisor_epoch as u64) << 32) | next_generation)
                .ok_or_else(|| {
                    SupervisorError::Ipc("invalid initial worker generation".to_owned())
                })?;
        let worker = ManagedWorker::spawn(spec, initial_generation)?;
        if previous_generation > 0 {
            // Replace the prior record only after the new process has spawned
            // successfully; a failed spawn leaves the final STOPPED status queryable.
            self.workers.remove(&id);
        }
        let startup_enabled = worker.spec.initial_config.is_some();
        self.workers.insert(id.clone(), worker);
        if startup_enabled {
            if let Err(error) = self.advance_worker_startup(&id) {
                if let Some(mut worker) = self.workers.remove(&id) {
                    let _ = worker.force_stop(WorkerStopOutcome::ForcedBeforeReady);
                }
                return Err(error);
            }
        }
        self.status(&id)
    }

    fn advance_worker_startup(&mut self, id: &str) -> Result<(), SupervisorError> {
        let (phase, payload, generation, sequence, scope) = {
            let worker = self
                .workers
                .get(id)
                .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
            let payload = match worker.startup_phase {
                StartupPhase::NeedInitialize => serde_json::json!({
                    "handshake_version": 1,
                    "driver_id": worker.spec.expected_identity.driver_id.as_str(),
                }),
                StartupPhase::NeedConfigure => worker
                    .spec
                    .initial_config
                    .clone()
                    .unwrap_or_else(|| serde_json::json!({})),
                StartupPhase::NeedStart => serde_json::json!({}),
                _ => return Ok(()),
            };
            (
                worker.startup_phase,
                payload,
                worker.generation.value(),
                worker.outbound_sequence.checked_add(1).ok_or_else(|| {
                    SupervisorError::Ipc("Worker startup sequence exhausted".to_owned())
                })?,
                worker.spec.expected_scope.clone(),
            )
        };
        let kind = match phase {
            StartupPhase::NeedInitialize => "initialize",
            StartupPhase::NeedConfigure => "configure",
            StartupPhase::NeedStart => "start",
            _ => return Ok(()),
        };
        let seed = format!("startup:{id}:{generation}:{sequence}:{kind}");
        let message_id = deterministic_uuid(&seed);
        let envelope = serde_json::json!({
            "contract":"avic.driver.ipc", "version":1, "message_id":message_id,
            "kind":kind, "installation_id":scope.installation_id,
            "project_id":scope.project_id, "station_id":scope.station_id,
            "driver_instance_id":scope.driver_instance_id, "worker_id":scope.worker_id,
            "generation":generation, "sequence":sequence, "sent_at":utc_rfc3339_now(),
            "correlation_id":null, "payload":payload
        });
        let body = serde_json::to_vec(&envelope).map_err(|error| {
            SupervisorError::Ipc(format!("startup request serialization failed: {error}"))
        })?;
        self.enqueue_frame(id, &body, DEFAULT_SEND_TIMEOUT)?;
        let worker = self
            .workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        worker.startup_phase = match phase {
            StartupPhase::NeedInitialize => {
                worker.initialize_correlation_id = Some(message_id.clone());
                StartupPhase::AwaitInitialize
            }
            StartupPhase::NeedConfigure => StartupPhase::AwaitConfigure,
            StartupPhase::NeedStart => StartupPhase::AwaitStart,
            _ => phase,
        };
        worker.startup_correlation_id = Some(message_id);
        worker.startup_deadline = Some(Instant::now() + DEFAULT_STARTUP_TIMEOUT);
        Ok(())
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
        let (ready, scope, generation, sequence, process_identity) = {
            let worker = self
                .workers
                .get_mut(id)
                .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
            if worker.stopped {
                let state = if worker.lifecycle_state == WorkerLifecycleState::Quarantined {
                    WorkerState::Quarantined
                } else {
                    WorkerState::Stopped
                };
                return Ok(status_from(
                    id, state, None, worker.restart_count, worker.last_exit,
                ));
            }
            let exit = worker.child.try_wait().map_err(SupervisorError::Wait)?;
            if exit.is_some() {
                worker.last_exit = exit;
                worker.force_stop(WorkerStopOutcome::AlreadyExited)?;
                return Ok(status_from(
                    id, WorkerState::Stopped, None, worker.restart_count, worker.last_exit,
                ));
            }
            let ready = worker.started
                && worker.lifecycle_state == WorkerLifecycleState::Ready
                && worker.startup_phase == StartupPhase::Complete;
            // A failed identity read is carried into the fail-closed path below;
            // it must not return early and leave a live child in Stopping.
            let identity = if ready {
                worker.child.process_identity().ok()
            } else {
                None
            };
            let sequence = worker.outbound_sequence.checked_add(1);
            if worker.lifecycle_state != WorkerLifecycleState::Stopping
                && worker.lifecycle_state != WorkerLifecycleState::Stopped
            {
                worker.transition_to(WorkerLifecycleState::Stopping)?;
            }
            (
                ready,
                worker.spec.expected_scope.clone(),
                worker.generation.value(),
                sequence,
                identity,
            )
        };

        let deadline = Instant::now() + STOP_GRACE_TIMEOUT;
        let mut ack_valid = false;
        // Missing process identity or exhausted IPC sequence is a local
        // integrity failure: isolate immediately rather than send an unbound STOP.
        let mut protocol_violation = ready && (process_identity.is_none() || sequence.is_none());

        if ready {
            if let (Some(identity), Some(sequence)) = (process_identity.clone(), sequence) {
                match (random_uuid(), random_uuid()) {
                    (Ok(stop_correlation_id), Ok(lifecycle_attempt_id)) => {
                        let stop_request = WorkerStopRequest {
                            worker_id: scope.worker_id.clone(),
                            generation,
                            stop_correlation_id: stop_correlation_id.clone(),
                            lifecycle_attempt_id: lifecycle_attempt_id.clone(),
                            process_identity: identity.clone(),
                            stop_grace_deadline: deadline,
                        };
                        let envelope = serde_json::json!({
                            "contract":"avic.driver.ipc", "version":1,
                            "message_id":stop_correlation_id, "kind":"stop",
                            "installation_id":scope.installation_id,
                            "project_id":scope.project_id, "station_id":scope.station_id,
                            "driver_instance_id":scope.driver_instance_id,
                            "worker_id":scope.worker_id, "generation":generation,
                            "sequence":sequence, "sent_at":utc_rfc3339_now(),
                            "correlation_id":null,
                            "payload":{
                                "stop_version":1,
                                "lifecycle_attempt_id":lifecycle_attempt_id
                            }
                        });
                        match serde_json::to_vec(&envelope) {
                            Ok(body) => match self.enqueue_frame(id, &body, STOP_GRACE_TIMEOUT) {
                                Ok(receipt) => match receipt.result.recv_timeout(
                                    deadline.saturating_duration_since(Instant::now())
                                ) {
                                    Ok(Ok(())) => {
                                        if let Some(worker) = self.workers.get_mut(id) {
                                            match worker.await_stop_ack(&stop_request) {
                                                Ok(Some(ack)) => {
                                                    // If the child exited, its private stdout
                                                    // pipe and retained process handle still bind
                                                    // this ACK to the original launch.
                                                    let observed_identity = match worker.child.try_wait() {
                                                        Ok(Some(_)) => Some(identity.clone()),
                                                        Ok(None) => worker.child.process_identity().ok(),
                                                        Err(_) => {
                                                            protocol_violation = true;
                                                            None
                                                        }
                                                    };
                                                    ack_valid = observed_identity.as_ref().is_some_and(|observed| {
                                                        ack.validate_stop_ack_identity(&stop_request, observed)
                                                    });
                                                    if !ack_valid {
                                                        // A present but stale, malformed or
                                                        // wrong-process ACK is a security fault.
                                                        protocol_violation = true;
                                                    }
                                                }
                                                Ok(None) => {}
                                                Err(SupervisorError::DeadlineExceeded) => {}
                                                Err(_) => protocol_violation = true,
                                            }
                                        } else {
                                            protocol_violation = true;
                                        }
                                    }
                                    Ok(Err(_)) | Err(_) => {}
                                },
                                Err(_) => {}
                            },
                            Err(_) => protocol_violation = true,
                        }
                    }
                    _ => protocol_violation = true,
                }
            } else {
                protocol_violation = true;
            }
        }

        let worker = self
            .workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        let exited_within_grace = if !protocol_violation {
            match worker.wait_for_process_exit_until(deadline) {
                Ok(exited) => exited,
                Err(_) => {
                    protocol_violation = true;
                    false
                }
            }
        } else {
            false
        };
        let exit_status = match worker.child.try_wait() {
            Ok(status) => status,
            Err(_) => {
                protocol_violation = true;
                None
            }
        };
        let process_exited = exit_status.is_some();
        if let Some(status) = exit_status {
            worker.last_exit = Some(status);
        }
        let deadline_forced = force_terminate_after_deadline(
            Instant::now(), deadline, process_exited,
        );
        if ack_valid && exited_within_grace && !protocol_violation {
            worker.force_stop(WorkerStopOutcome::GracefulAckAndExit)?;
        } else {
            let outcome = if protocol_violation {
                WorkerStopOutcome::ForcedOnProtocolViolation
            } else if process_exited {
                if ack_valid {
                    WorkerStopOutcome::ExitedAfterDeadline
                } else if ready {
                    WorkerStopOutcome::ExitedWithoutAck
                } else {
                    WorkerStopOutcome::AlreadyExited
                }
            } else if !ready {
                WorkerStopOutcome::ForcedBeforeReady
            } else if deadline_forced {
                WorkerStopOutcome::ForcedAfterDeadline
            } else {
                WorkerStopOutcome::ForcedAfterDeadline
            };
            worker.force_stop(outcome)?;
        }
        let final_state = if worker.lifecycle_state == WorkerLifecycleState::Quarantined {
            WorkerState::Quarantined
        } else {
            WorkerState::Stopped
        };
        Ok(status_from(
            id,
            final_state,
            None,
            worker.restart_count,
            worker.last_exit,
        ))
    }

    pub fn stop_outcome(&self, id: &str) -> Result<Option<WorkerStopOutcome>, SupervisorError> {
        self.workers
            .get(id)
            .map(|worker| worker.last_stop_outcome)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))
    }

    pub fn stop_all(&mut self) -> Vec<(String, Result<(), SupervisorError>)> {
        let ids: Vec<String> = self.workers.keys().cloned().collect();
        ids.into_iter()
            .map(|id| (id.clone(), self.stop(&id).map(|_| ())))
            .collect()
    }

    /// Enqueue one IPC frame and return immediately after bounded admission.
    /// Successful return means accepted by the local writer queue, not delivered
    /// to or acknowledged by the Worker.
    pub fn send_frame(&mut self, id: &str, body: &[u8]) -> Result<(), SupervisorError> {
        self.enqueue_frame(id, body, DEFAULT_SEND_TIMEOUT)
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
        let receipt = self.enqueue_frame(id, body, timeout)?;
        match receipt.result.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(SupervisorError::Ipc(error)),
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
        timeout: Duration,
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
            deadline: std::time::Instant::now() + timeout,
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
                worker.outstanding_requests.insert(
                    envelope.message_id.clone(),
                    Instant::now() + DEFAULT_RESPONSE_TIMEOUT,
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
        worker.dispatch_inbound(Some(timeout))?;
        Ok(worker.take_dispatched_frame())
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

    /// Snapshot the process identity and generation that the Supervisor
    /// currently owns. PID is obtained from the live child handle, not Worker data.
    pub fn runtime_binding(&mut self, id: &str) -> Result<WorkerRuntimeBinding, SupervisorError> {
        let status = self.status(id)?;
        let worker = self
            .workers
            .get(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        Ok(WorkerRuntimeBinding {
            worker_id: id.to_owned(),
            pid: status.pid,
            generation: worker.generation().value(),
            lifecycle_state: worker.lifecycle_state(),
        })
    }

    /// Return the process identity measured from the retained OS process
    /// handle/kernel record. This value is the only permitted source for the
    /// authenticated Station Runtime WorkerReady control frame.
    pub fn runtime_process_identity(
        &self,
        id: &str,
    ) -> Result<ProcessIdentity, SupervisorError> {
        let worker = self
            .workers
            .get(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        if worker.lifecycle_state() != WorkerLifecycleState::Ready || !worker.started {
            return Err(SupervisorError::HandshakeRejected(
                "process identity is available only after Worker READY".to_owned(),
            ));
        }
        let identity = worker.child.process_identity().map_err(SupervisorError::Wait)?;
        if identity.pid != worker.child.id()
            || !identity
                .executable_sha256
                .eq_ignore_ascii_case(&worker.spec.expected_executable_sha256)
            || !process_host::verify_process_identity(&identity).unwrap_or(false)
        {
            return Err(SupervisorError::HandshakeRejected(
                "live Worker process identity does not match the pinned launch descriptor"
                    .to_owned(),
            ));
        }
        Ok(identity)
    }

    /// Run one non-blocking watchdog cycle. The Supervisor daemon must call this
    /// from its own periodic control loop; it does not depend on Core polling or
    /// Worker IPC receive calls. One Worker entering backoff never sleeps this loop.
    pub fn watchdog_tick(&mut self) -> Vec<WatchdogEvent> {
        let now = Instant::now();
        let ids: Vec<String> = self.workers.keys().cloned().collect();
        let mut events = Vec::new();

        for id in ids {
            if let Err(error) = self.advance_worker_startup(&id) {
                events.push(WatchdogEvent {
                    worker_id: id.clone(),
                    action: WatchdogAction::Fault,
                    detail: Some(format!("Worker startup transition failed: {error}")),
                });
            }
            let Some(worker) = self.workers.get_mut(&id) else {
                continue;
            };

            // Watchdog and API consumers share one validated mailbox; there is
            // no second reader competing for the raw inbound receiver.
            if let Err(error) = worker.dispatch_inbound(None) {
                if !matches!(error, SupervisorError::DeadlineExceeded) {
                    events.push(WatchdogEvent {
                        worker_id: id.clone(),
                        action: WatchdogAction::Fault,
                        detail: Some(format!("inbound dispatcher fault: {error}")),
                    });
                }
            }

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
            match self.enqueue_due_heartbeat(&id, Instant::now()) {
                Ok(true) => events.push(WatchdogEvent {
                    worker_id: id,
                    action: WatchdogAction::HeartbeatSent,
                    detail: None,
                }),
                Ok(false) => {}
                Err(error) => events.push(WatchdogEvent {
                    worker_id: id,
                    action: WatchdogAction::Fault,
                    detail: Some(format!("heartbeat enqueue failed: {error}")),
                }),
            }
        }
        events
    }

    fn enqueue_due_heartbeat(&mut self, id: &str, now: Instant) -> Result<bool, SupervisorError> {
        let (body, message_id, nonce) = {
            let Some(worker) = self.workers.get(id) else {
                return Err(SupervisorError::UnknownWorker(id.to_owned()));
            };
            if worker.lifecycle_state != WorkerLifecycleState::Ready
                || !worker.started
                || worker.heartbeat_correlation_id.is_some()
                || worker
                    .next_heartbeat_at
                    .is_none_or(|deadline| deadline > now)
            {
                return Ok(false);
            }
            if !worker.outstanding_requests.is_empty() {
                // A normal protocol operation may legitimately take up to its
                // own bounded deadline (e.g. BACnet ReadProperty). Do not let
                // the heartbeat lease race that operation.
                return Ok(false);
            }
            let sequence = worker.outbound_sequence.checked_add(1).ok_or_else(|| {
                SupervisorError::Ipc("outbound IPC sequence exhausted".to_owned())
            })?;
            let nonce_seed = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let seed = format!(
                "{}:{}:{}:{}",
                worker.spec.expected_scope.worker_id,
                worker.generation.value(),
                sequence,
                nonce_seed
            );
            let message_id = deterministic_uuid(&format!("message:{seed}"));
            let nonce = deterministic_uuid(&format!("nonce:{seed}"));
            let scope = &worker.spec.expected_scope;
            let envelope = serde_json::json!({
                "contract":"avic.driver.ipc", "version":1, "message_id":message_id,
                "kind":"heartbeat", "installation_id":scope.installation_id,
                "project_id":scope.project_id, "station_id":scope.station_id,
                "driver_instance_id":scope.driver_instance_id, "worker_id":scope.worker_id,
                "generation":worker.generation.value(), "sequence":sequence,
                "sent_at":utc_rfc3339_now(), "correlation_id":null,
                "payload":{"heartbeat_version":1,"nonce":nonce}
            });
            (
                serde_json::to_vec(&envelope).map_err(|error| {
                    SupervisorError::Ipc(format!("heartbeat serialization failed: {error}"))
                })?,
                message_id,
                nonce,
            )
        };
        self.enqueue_frame(id, &body, DEFAULT_SEND_TIMEOUT)?;
        let worker = self
            .workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        worker
            .outstanding_requests
            .insert(message_id.clone(), now + DEFAULT_HEARTBEAT_TIMEOUT);
        worker.heartbeat_correlation_id = Some(message_id);
        worker.heartbeat_nonce = Some(nonce);
        worker.next_heartbeat_at = None;
        Ok(true)
    }

    /// Run the normal watchdog cycle and reconcile Linux Worker Data Plane
    /// endpoints against the resulting process PID, READY state and generation.
    /// This is the production orchestration path when telemetry UDS is enabled.
    #[cfg(target_os = "linux")]
    pub fn watchdog_tick_with_worker_data_plane(
        &mut self,
        manager: &mut crate::worker_uds::WorkerUdsEndpointManager,
    ) -> Vec<WatchdogEvent> {
        let mut events = self.watchdog_tick();
        for (worker_id, result) in manager.reconcile_from_supervisor(self) {
            if let Err(error) = result {
                events.push(WatchdogEvent {
                    worker_id,
                    action: WatchdogAction::Fault,
                    detail: Some(format!(
                        "Worker Data Plane endpoint reconciliation failed: {error:?}"
                    )),
                });
            }
        }
        events
    }

    /// Stop a Worker and synchronously remove its telemetry endpoint before
    /// returning, so a stopped PID can never remain an active ingress identity.
    #[cfg(target_os = "linux")]
    pub fn stop_with_worker_data_plane(
        &mut self,
        id: &str,
        manager: &mut crate::worker_uds::WorkerUdsEndpointManager,
    ) -> Result<WorkerStatus, SupervisorError> {
        // Revoke the data-plane endpoint before lifecycle shutdown. No frame
        // from a stopping/restarting Worker may remain admissible.
        manager.deactivate(id);
        self.stop(id)
    }

    /// Restart an exited Worker only after removing the previous process endpoint.
    #[cfg(target_os = "linux")]
    pub fn restart_if_exited_with_worker_data_plane(
        &mut self,
        id: &str,
        manager: &mut crate::worker_uds::WorkerUdsEndpointManager,
    ) -> Result<WorkerStatus, SupervisorError> {
        manager.deactivate(id);
        self.restart_if_exited(id)
    }

    /// Stop all Workers and remove all associated telemetry endpoints.
    #[cfg(target_os = "linux")]
    pub fn stop_all_with_worker_data_plane(
        &mut self,
        manager: &mut crate::worker_uds::WorkerUdsEndpointManager,
    ) -> Vec<(String, Result<(), SupervisorError>)> {
        // Revoke all ingress identities before stopping any process.
        manager.deactivate_all();
        self.stop_all()
    }

    /// Run the normal watchdog cycle and reconcile Windows Named Pipe
    /// endpoints against the Supervisor-owned READY PID and generation.
    #[cfg(windows)]
    pub fn watchdog_tick_with_worker_named_pipe_data_plane(
        &mut self,
        manager: &mut crate::worker_named_pipe::WorkerNamedPipeEndpointManager,
    ) -> Vec<WatchdogEvent> {
        let mut events = self.watchdog_tick();
        for (worker_id, result) in manager.reconcile_from_supervisor(self) {
            if let Err(error) = result {
                events.push(WatchdogEvent {
                    worker_id,
                    action: WatchdogAction::Fault,
                    detail: Some(format!(
                        "Worker Named Pipe endpoint reconciliation failed: {error:?}"
                    )),
                });
            }
        }
        events
    }

    /// Remove the Windows telemetry endpoint before stopping its Worker.
    #[cfg(windows)]
    pub fn stop_with_worker_named_pipe_data_plane(
        &mut self,
        id: &str,
        manager: &mut crate::worker_named_pipe::WorkerNamedPipeEndpointManager,
    ) -> Result<WorkerStatus, SupervisorError> {
        manager.deactivate(id);
        self.stop(id)
    }

    /// Remove the previous Windows endpoint before restarting an exited Worker.
    #[cfg(windows)]
    pub fn restart_if_exited_with_worker_named_pipe_data_plane(
        &mut self,
        id: &str,
        manager: &mut crate::worker_named_pipe::WorkerNamedPipeEndpointManager,
    ) -> Result<WorkerStatus, SupervisorError> {
        manager.deactivate(id);
        self.restart_if_exited(id)
    }

    /// Deactivate all Windows telemetry endpoints before stopping every Worker.
    #[cfg(windows)]
    pub fn stop_all_with_worker_named_pipe_data_plane(
        &mut self,
        manager: &mut crate::worker_named_pipe::WorkerNamedPipeEndpointManager,
    ) -> Vec<(String, Result<(), SupervisorError>)> {
        manager.deactivate_all();
        self.stop_all()
    }

    /// Return a stable, sorted snapshot of every registered worker.
    /// Status polling is performed by the single Supervisor owner.
    pub fn list_statuses(&mut self) -> Result<Vec<WorkerStatus>, SupervisorError> {
        let ids: Vec<String> = self.workers.keys().cloned().collect();
        ids.into_iter().map(|id| self.status(&id)).collect()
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
            let _ = worker.force_stop(WorkerStopOutcome::ForcedBeforeReady);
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

    fn fixture_spec(id: &str, hold: bool) -> WorkerSpec {
        // Use a quiet OS sleep process rather than the Rust test harness. The
        // harness writes status text to stdout, which is correctly treated as
        // malformed IPC by the production inbound dispatcher.
        #[cfg(windows)]
        let (executable, args) = {
            let executable = std::env::var_os("COMSPEC")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("C:\\Windows\\System32\\cmd.exe"));
            let command = if hold {
                "ping -n 10 127.0.0.1 > NUL"
            } else {
                "ping -n 2 127.0.0.1 > NUL"
            };
            (executable, vec!["/C".into(), command.into()])
        };
        #[cfg(unix)]
        let (executable, args) = (
            PathBuf::from("/bin/sleep"),
            vec![if hold { "10" } else { "0.25" }.into()],
        );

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
                worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
            },
            expected_identity: WorkerIdentity {
                worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
                driver_id: format!("test-driver-{id}"),
                package_version: "test-fixture-1.0".into(),
                package_sha256: "a".repeat(64),
                executable_sha256: expected_executable_sha256.clone(),
                ipc_contract_version: "1.0".into(),
                capabilities: ["test.echo".to_owned()].into_iter().collect(),
            },
            args,
            initial_config: None,
            restart: RestartPolicy {
                max_restarts: 1,
                initial_backoff: Duration::from_millis(10),
                maximum_backoff: Duration::from_millis(20),
            },
        }
    }

    #[test]
    fn watchdog_sends_heartbeat_to_ready_idle_worker_and_tracks_lease() {
        let mut supervisor = WorkerSupervisor::new();
        supervisor
            .start(fixture_spec("heartbeat-send", true))
            .unwrap();
        let worker = supervisor.workers.get_mut("heartbeat-send").unwrap();
        worker.transition_to(WorkerLifecycleState::Ready).unwrap();
        worker.startup_phase = StartupPhase::Complete;
        worker.started = true;
        worker.startup_deadline = None;
        // Sequence 1 is the initialize request in the production handshake.
        worker.outbound_sequence = 1;
        worker.next_heartbeat_at = Some(Instant::now() - Duration::from_millis(1));

        let events = supervisor.watchdog_tick();
        assert!(events.iter().any(|event| {
            event.worker_id == "heartbeat-send" && event.action == WatchdogAction::HeartbeatSent
        }));
        let worker = supervisor.workers.get("heartbeat-send").unwrap();
        let correlation_id = worker.heartbeat_correlation_id.as_ref().unwrap();
        assert!(worker.heartbeat_nonce.is_some());
        assert_eq!(worker.outbound_sequence, 2);
        assert!(worker.outstanding_requests.contains_key(correlation_id));
        assert!(worker
            .outstanding_requests
            .get(correlation_id)
            .is_some_and(|deadline| *deadline > Instant::now()));
        supervisor.stop("heartbeat-send").unwrap();
    }

    #[test]
    fn heartbeat_ack_requires_matching_correlation_version_and_nonce() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("heartbeat-ack-valid", true);
        supervisor.start(spec.clone()).unwrap();
        let worker = supervisor.workers.get_mut("heartbeat-ack-valid").unwrap();
        let init_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d1";
        worker.outstanding_requests.clear();
        worker.initialize_correlation_id = Some(init_id.to_owned());
        worker.startup_phase = StartupPhase::AwaitInitialize;
        worker.startup_correlation_id = Some(init_id.to_owned());
        worker
            .outstanding_requests
            .insert(init_id.to_owned(), Instant::now() + Duration::from_secs(10));
        let ready = serde_json::json!({
            "driver_id": spec.expected_identity.driver_id,
            "package_version": spec.expected_identity.package_version,
            "ipc_contract_version": spec.expected_identity.ipc_contract_version,
            "capabilities": ["test.echo"]
        });
        worker
            .accept_inbound_frame(&ready_test_frame(&spec, 1, 1, init_id, ready))
            .unwrap();
        worker.startup_phase = StartupPhase::Complete;
        worker.started = true;
        worker.startup_deadline = None;

        let heartbeat_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d2";
        let nonce = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d3";
        worker.heartbeat_correlation_id = Some(heartbeat_id.to_owned());
        worker.heartbeat_nonce = Some(nonce.to_owned());
        worker.outstanding_requests.insert(
            heartbeat_id.to_owned(),
            Instant::now() + DEFAULT_HEARTBEAT_TIMEOUT,
        );
        let ack = serde_json::json!({
            "contract":"avic.driver.ipc", "version":1, "message_id":"f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d4",
            "kind":"heartbeat_ack", "installation_id":spec.expected_scope.installation_id,
            "project_id":spec.expected_scope.project_id, "station_id":spec.expected_scope.station_id,
            "driver_instance_id":spec.expected_scope.driver_instance_id, "worker_id":spec.expected_scope.worker_id,
            "generation":1, "sequence":2, "sent_at":"2026-11-29T16:40:00.123Z",
            "correlation_id":heartbeat_id, "payload":{"heartbeat_version":1,"nonce":nonce}
        });
        worker
            .accept_inbound_frame(&serde_json::to_vec(&ack).unwrap())
            .unwrap();
        assert!(worker.heartbeat_correlation_id.is_none());
        assert!(worker.heartbeat_nonce.is_none());
        assert!(worker.last_heartbeat_ack_at.is_some());
        assert!(!worker.outstanding_requests.contains_key(heartbeat_id));
        supervisor.stop("heartbeat-ack-valid").unwrap();
    }

    #[test]
    fn heartbeat_ack_with_wrong_nonce_is_rejected() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("heartbeat-ack-invalid", true);
        supervisor.start(spec.clone()).unwrap();
        let worker = supervisor.workers.get_mut("heartbeat-ack-invalid").unwrap();
        let init_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d1";
        worker.outstanding_requests.clear();
        worker.initialize_correlation_id = Some(init_id.to_owned());
        worker.startup_phase = StartupPhase::AwaitInitialize;
        worker.startup_correlation_id = Some(init_id.to_owned());
        worker
            .outstanding_requests
            .insert(init_id.to_owned(), Instant::now() + Duration::from_secs(10));
        let ready = serde_json::json!({
            "driver_id": spec.expected_identity.driver_id,
            "package_version": spec.expected_identity.package_version,
            "ipc_contract_version": spec.expected_identity.ipc_contract_version,
            "capabilities": ["test.echo"]
        });
        worker
            .accept_inbound_frame(&ready_test_frame(&spec, 1, 1, init_id, ready))
            .unwrap();
        worker.startup_phase = StartupPhase::Complete;
        worker.started = true;
        worker.startup_deadline = None;

        let heartbeat_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d2";
        worker.heartbeat_correlation_id = Some(heartbeat_id.to_owned());
        worker.heartbeat_nonce = Some("expected_nonce".to_owned());
        worker.outstanding_requests.insert(
            heartbeat_id.to_owned(),
            Instant::now() + DEFAULT_HEARTBEAT_TIMEOUT,
        );
        let ack = serde_json::json!({
            "contract":"avic.driver.ipc", "version":1, "message_id":"f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d4",
            "kind":"heartbeat_ack", "installation_id":spec.expected_scope.installation_id,
            "project_id":spec.expected_scope.project_id, "station_id":spec.expected_scope.station_id,
            "driver_instance_id":spec.expected_scope.driver_instance_id, "worker_id":spec.expected_scope.worker_id,
            "generation":1, "sequence":2, "sent_at":"2026-11-29T16:40:00.123Z",
            "correlation_id":heartbeat_id, "payload":{"heartbeat_version":1,"nonce":"wrong_nonce"}
        });
        assert!(matches!(
            worker.accept_inbound_frame(&serde_json::to_vec(&ack).unwrap()),
            Err(SupervisorError::Ipc(_))
        ));
        worker.quarantine().unwrap();
        assert_eq!(worker.lifecycle_state(), WorkerLifecycleState::Quarantined);
    }

    #[test]
    fn heartbeat_is_suppressed_while_normal_request_is_outstanding() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("heartbeat-suppressed", true);
        supervisor.start(spec).unwrap();
        let worker = supervisor.workers.get_mut("heartbeat-suppressed").unwrap();
        worker.transition_to(WorkerLifecycleState::Ready).unwrap();
        worker.startup_phase = StartupPhase::Complete;
        worker.started = true;
        worker.startup_deadline = None;
        worker.next_heartbeat_at = Some(Instant::now() - Duration::from_millis(1));
        worker.outstanding_requests.insert(
            "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d1".to_owned(),
            Instant::now() + Duration::from_secs(20),
        );
        assert!(!supervisor
            .enqueue_due_heartbeat("heartbeat-suppressed", Instant::now())
            .unwrap());
        assert_eq!(
            supervisor.workers["heartbeat-suppressed"].outbound_sequence,
            0
        );
        supervisor.stop("heartbeat-suppressed").unwrap();
    }

    #[test]
    fn heartbeat_timeout_uses_worker_scoped_recovery() {
        let mut supervisor = WorkerSupervisor::new();
        let mut spec = fixture_spec("heartbeat-timeout", true);
        spec.restart.initial_backoff = Duration::from_secs(1);
        spec.restart.maximum_backoff = Duration::from_secs(2);
        supervisor.start(spec).unwrap();
        let worker = supervisor.workers.get_mut("heartbeat-timeout").unwrap();
        worker.transition_to(WorkerLifecycleState::Ready).unwrap();
        worker.startup_phase = StartupPhase::Complete;
        worker.started = true;
        worker.startup_deadline = None;
        let heartbeat_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d1";
        worker.heartbeat_correlation_id = Some(heartbeat_id.to_owned());
        worker.heartbeat_nonce = Some("nonce".to_owned());
        worker.outstanding_requests.insert(
            heartbeat_id.to_owned(),
            Instant::now() - Duration::from_millis(1),
        );
        let events = supervisor.watchdog_tick();
        assert!(events
            .iter()
            .any(|event| event.worker_id == "heartbeat-timeout"
                && event.action == WatchdogAction::HeartbeatTimedOut));
        assert_eq!(
            supervisor.lifecycle_state("heartbeat-timeout").unwrap(),
            WorkerLifecycleState::Backoff
        );
        supervisor.stop("heartbeat-timeout").unwrap();
    }

    #[test]
    fn ready_handshake_requires_trusted_identity_and_initialize_correlation() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("ready-worker", true);
        let initial = supervisor.start(spec.clone()).unwrap();
        assert_eq!(initial.state, WorkerState::Starting);

        let worker = supervisor.workers.get_mut("ready-worker").unwrap();
        let correlation = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d1";
        worker.outstanding_requests.clear();
        worker.initialize_correlation_id = Some(correlation.to_owned());
        worker.startup_phase = StartupPhase::AwaitInitialize;
        worker.startup_correlation_id = Some(correlation.to_owned());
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
        assert_eq!(worker.startup_phase, StartupPhase::NeedConfigure);
        assert!(worker.startup_deadline.is_some());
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
        worker.outstanding_requests.clear();
        worker.initialize_correlation_id = Some(correlation.to_owned());
        worker.startup_phase = StartupPhase::AwaitInitialize;
        worker.startup_correlation_id = Some(correlation.to_owned());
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
    fn startup_deadline_fences_only_the_worker_that_never_reaches_ready() {
        let mut supervisor = WorkerSupervisor::new();
        let mut hung_spec = fixture_spec("startup-hung", true);
        hung_spec.restart.initial_backoff = Duration::from_millis(100);
        hung_spec.restart.maximum_backoff = Duration::from_millis(200);
        supervisor.start(hung_spec).unwrap();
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

        thread::sleep(Duration::from_millis(120));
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
        assert!(supervisor
            .workers
            .get("startup-hung")
            .unwrap()
            .startup_deadline
            .is_some_and(|deadline| deadline > Instant::now()));
        assert_eq!(
            supervisor.lifecycle_state("startup-healthy").unwrap(),
            WorkerLifecycleState::Starting
        );

        supervisor.stop("startup-hung").unwrap();
        supervisor.stop("startup-healthy").unwrap();
    }

    #[test]
    fn watchdog_dispatches_validated_inbound_frame_to_shared_mailbox() {
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("inbound-dispatch", true);
        supervisor.start(spec.clone()).unwrap();

        let (sender, receiver) = mpsc::sync_channel(4);
        {
            let worker = supervisor.workers.get_mut("inbound-dispatch").unwrap();
            worker.inbound = Some(receiver);
            worker.lifecycle_state = WorkerLifecycleState::Ready;
            worker.startup_phase = StartupPhase::Complete;
            worker.started = true;
            worker.startup_deadline = None;
        }

        let frame = outbound_test_frame(&spec, "sample", 1, 0);
        sender.send(Ok(frame.clone())).unwrap();
        let events = supervisor.watchdog_tick();
        assert!(!events.iter().any(|event| {
            event.worker_id == "inbound-dispatch" && event.action == WatchdogAction::Fault
        }));

        let received = supervisor
            .receive_frame("inbound-dispatch", Duration::ZERO)
            .unwrap()
            .expect("watchdog-dispatched frame must be available to consumer");
        assert_eq!(received, frame);
        let worker = supervisor.workers.get("inbound-dispatch").unwrap();
        assert!(worker.inbound_mailbox.is_empty());
        assert_eq!(worker.inbound_mailbox_bytes, 0);

        supervisor.stop("inbound-dispatch").unwrap();
        assert!(supervisor
            .workers
            .get("inbound-dispatch")
            .unwrap()
            .inbound_mailbox
            .is_empty());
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
    fn explicit_stop_allows_a_new_worker_process_with_a_higher_generation() {
        let mut supervisor = WorkerSupervisor::new();
        let first = supervisor
            .start(fixture_spec("restart-after-stop", true))
            .unwrap();
        assert_eq!(first.state, WorkerState::Starting);
        let first_generation = supervisor.generation("restart-after-stop").unwrap();

        let stopped = supervisor.stop("restart-after-stop").unwrap();
        assert_eq!(stopped.state, WorkerState::Stopped);

        let second = supervisor
            .start(fixture_spec("restart-after-stop", true))
            .unwrap();
        assert_eq!(second.state, WorkerState::Starting);
        let second_generation = supervisor.generation("restart-after-stop").unwrap();
        assert!(second_generation > first_generation);

        supervisor.stop("restart-after-stop").unwrap();
    }

    #[test]
    fn production_registry_worker_rejects_legacy_initialized_downgrade() {
        let mut supervisor = WorkerSupervisor::new();
        let mut spec = fixture_spec("ready-downgrade", true);
        spec.initial_config = Some(serde_json::json!({"protocol":"modbus-tcp"}));
        supervisor.start(spec.clone()).unwrap();
        let correlation = supervisor.workers["ready-downgrade"]
            .startup_correlation_id
            .clone()
            .unwrap();
        let frame = serde_json::to_vec(&serde_json::json!({
            "contract":"avic.driver.ipc",
            "version":1,
            "message_id":"f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3e1",
            "kind":"initialized",
            "installation_id":spec.expected_scope.installation_id,
            "project_id":spec.expected_scope.project_id,
            "station_id":spec.expected_scope.station_id,
            "driver_instance_id":spec.expected_scope.driver_instance_id,
            "worker_id":spec.expected_scope.worker_id,
            "generation":1,
            "sequence":1,
            "sent_at":"2026-11-30T10:00:00.000Z",
            "correlation_id":correlation,
            "payload":{"protocol":"avic.driver.ipc","version":1,"worker_version":"legacy"}
        }))
        .unwrap();

        let result = supervisor
            .workers
            .get_mut("ready-downgrade")
            .unwrap()
            .accept_inbound_frame(&frame);
        assert!(matches!(result, Err(SupervisorError::HandshakeRejected(_))));
        supervisor.stop("ready-downgrade").unwrap();
    }

    #[test]
    fn legacy_restart_api_schedules_only_the_watchdog_recovery_path() {
        let spec = fixture_spec("exits", false);
        let mut supervisor = WorkerSupervisor::new();
        supervisor.start(spec).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if supervisor.status("exits").unwrap().state == WorkerState::Exited {
                break;
            }
            assert!(Instant::now() < deadline, "child fixture did not exit");
            thread::sleep(Duration::from_millis(10));
        }
        let scheduled = supervisor.restart_if_exited("exits").unwrap();
        assert_eq!(scheduled.state, WorkerState::Backoff);
        assert_eq!(scheduled.restart_count, 0);
        assert_eq!(
            supervisor.lifecycle_state("exits").unwrap(),
            WorkerLifecycleState::Backoff
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut spawned = false;
        while Instant::now() < deadline {
            let events = supervisor.watchdog_tick();
            spawned |= events.iter().any(|event| {
                event.worker_id == "exits" && event.action == WatchdogAction::ProcessSpawned
            });
            if spawned {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(spawned, "watchdog did not spawn the scheduled process");
        assert_eq!(
            supervisor.status("exits").unwrap().state,
            WorkerState::Starting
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
        let status = supervisor.status("watchdog-timeout").unwrap();
        assert_eq!(status.restart_count, 1);
        assert_eq!(
            supervisor.lifecycle_state("watchdog-timeout").unwrap(),
            WorkerLifecycleState::Starting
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
    fn recovery_policy_quarantines_protocol_and_security_faults() {
        assert_eq!(
            recovery_disposition(WorkerFailureClass::ProtocolViolation),
            RecoveryDisposition::Quarantine
        );
        assert_eq!(
            recovery_disposition(WorkerFailureClass::SecurityViolation),
            RecoveryDisposition::Quarantine
        );
        assert_eq!(
            recovery_disposition(WorkerFailureClass::ProcessExit),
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
    }

    #[test]
    fn quarantine_is_not_restarted_by_watchdog() {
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
        assert_eq!(
            supervisor.status("quarantine-policy").unwrap().state,
            WorkerState::Quarantined
        );
        for _ in 0..3 {
            let events = supervisor.watchdog_tick();
            assert!(!events
                .iter()
                .any(|event| event.worker_id == "quarantine-policy"
                    && matches!(
                        event.action,
                        WatchdogAction::ProcessSpawned | WatchdogAction::RestartScheduled
                    )));
        }
        assert_eq!(
            supervisor
                .status("quarantine-policy")
                .unwrap()
                .restart_count,
            0
        );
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
            initial_config: None,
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

    #[test]
    fn production_worker_startup_is_initialize_configure_start_and_requires_running_ack() {
        let mut supervisor = WorkerSupervisor::new();
        let mut spec = fixture_spec("staged-startup", true);
        spec.initial_config =
            Some(serde_json::json!({"protocol":"modbus-tcp","host":"192.0.2.10"}));
        supervisor.start(spec.clone()).unwrap();

        let make_response =
            |sequence: u64, kind: &str, correlation_id: String, payload: serde_json::Value| {
                serde_json::to_vec(&serde_json::json!({
                    "contract":"avic.driver.ipc", "version":1,
                    "message_id":format!("f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3e{}", sequence),
                    "kind":kind,
                    "installation_id":spec.expected_scope.installation_id,
                    "project_id":spec.expected_scope.project_id,
                    "station_id":spec.expected_scope.station_id,
                    "driver_instance_id":spec.expected_scope.driver_instance_id,
                    "worker_id":spec.expected_scope.worker_id,
                    "generation":1, "sequence":sequence,
                    "sent_at":"2026-11-30T10:00:00.000Z",
                    "correlation_id":correlation_id, "payload":payload
                }))
                .unwrap()
            };

        let init_correlation = supervisor.workers["staged-startup"]
            .startup_correlation_id
            .clone()
            .unwrap();
        supervisor
            .workers
            .get_mut("staged-startup")
            .unwrap()
            .accept_inbound_frame(&make_response(
                1,
                "ready",
                init_correlation,
                serde_json::json!({
                    "driver_id": spec.expected_identity.driver_id,
                    "package_version": spec.expected_identity.package_version,
                    "ipc_contract_version": spec.expected_identity.ipc_contract_version,
                    "capabilities": spec.expected_identity.capabilities,
                }),
            ))
            .unwrap();
        assert_eq!(
            supervisor.workers["staged-startup"].startup_phase,
            StartupPhase::NeedConfigure
        );

        supervisor.advance_worker_startup("staged-startup").unwrap();
        let configure_correlation = supervisor.workers["staged-startup"]
            .startup_correlation_id
            .clone()
            .unwrap();
        supervisor
            .workers
            .get_mut("staged-startup")
            .unwrap()
            .accept_inbound_frame(&make_response(
                2,
                "configured",
                configure_correlation,
                serde_json::json!({}),
            ))
            .unwrap();
        assert_eq!(
            supervisor.workers["staged-startup"].startup_phase,
            StartupPhase::NeedStart
        );

        supervisor.advance_worker_startup("staged-startup").unwrap();
        let start_correlation = supervisor.workers["staged-startup"]
            .startup_correlation_id
            .clone()
            .unwrap();
        supervisor
            .workers
            .get_mut("staged-startup")
            .unwrap()
            .accept_inbound_frame(&make_response(
                3,
                "status",
                start_correlation,
                serde_json::json!({"state":"RUNNING"}),
            ))
            .unwrap();

        assert_eq!(
            supervisor.status("staged-startup").unwrap().state,
            WorkerState::Running
        );
        assert_eq!(
            supervisor.workers["staged-startup"].startup_phase,
            StartupPhase::Complete
        );
        supervisor.stop("staged-startup").unwrap();
    }
    #[test]
    fn stale_stop_ack_is_a_protocol_violation_during_active_stop() {
        let expected = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6";
        let stale = IpcEnvelope::parse(serde_json::to_vec(&serde_json::json!({
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5",
            "kind": "stop_ack", "installation_id": "installation",
            "project_id": "project", "station_id": "station",
            "driver_instance_id": "driver",
            "worker_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d4",
            "generation": 9, "sequence": 4,
            "sent_at": "2026-12-01T20:00:00Z",
            "correlation_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d8",
            "payload": {"stop_version": 1, "lifecycle_attempt_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7"}
        })).unwrap().as_slice()).unwrap();
        assert!(is_unrelated_stop_ack(&stale, expected));

        let matching = IpcEnvelope::parse(serde_json::to_vec(&serde_json::json!({
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5",
            "kind": "stop_ack", "installation_id": "installation",
            "project_id": "project", "station_id": "station",
            "driver_instance_id": "driver",
            "worker_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d4",
            "generation": 9, "sequence": 4,
            "sent_at": "2026-12-01T20:00:00Z",
            "correlation_id": expected,
            "payload": {"stop_version": 1, "lifecycle_attempt_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7"}
        })).unwrap().as_slice()).unwrap();
        assert!(!is_unrelated_stop_ack(&matching, expected));
    }

    #[test]
    fn rejects_stop_ack_wrong_correlation() {
        let identity = ProcessIdentity { pid: 42, start_token: 7, executable_sha256: "a".repeat(64) };
        let request = WorkerStopRequest {
            worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
            generation: 9,
            stop_correlation_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6".into(),
            lifecycle_attempt_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7".into(),
            process_identity: identity.clone(),
            stop_grace_deadline: Instant::now() + Duration::from_secs(1),
        };
        let ack = WorkerStopAck {
            kind: "stop_ack".into(),
            worker_id: request.worker_id.clone(),
            generation: request.generation,
            stop_correlation_id: Some("f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d8".into()),
            stop_version: Some(1),
            lifecycle_attempt_id: Some(request.lifecycle_attempt_id.clone()),
            stop_payload_exact: true,
        };
        assert!(!ack.validate_stop_ack_identity(&request, &identity));
    }

    #[test]
    fn rejects_stop_ack_wrong_worker() {
        let identity = ProcessIdentity { pid: 42, start_token: 7, executable_sha256: "a".repeat(64) };
        let request = WorkerStopRequest {
            worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
            generation: 9,
            stop_correlation_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6".into(),
            lifecycle_attempt_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7".into(),
            process_identity: identity.clone(),
            stop_grace_deadline: Instant::now() + Duration::from_secs(1),
        };
        let ack = WorkerStopAck {
            kind: "stop_ack".into(),
            worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d8".into(),
            generation: request.generation,
            stop_correlation_id: Some(request.stop_correlation_id.clone()),
            stop_version: Some(1),
            lifecycle_attempt_id: Some(request.lifecycle_attempt_id.clone()),
            stop_payload_exact: true,
        };
        assert!(!ack.validate_stop_ack_identity(&request, &identity));
    }

    #[test]
    fn rejects_stop_ack_wrong_process_identity() {
        let identity = ProcessIdentity { pid: 42, start_token: 7, executable_sha256: "a".repeat(64) };
        let request = WorkerStopRequest {
            worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
            generation: 9,
            stop_correlation_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6".into(),
            lifecycle_attempt_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7".into(),
            process_identity: identity.clone(),
            stop_grace_deadline: Instant::now() + Duration::from_secs(1),
        };
        let ack = WorkerStopAck {
            kind: "stop_ack".into(),
            worker_id: request.worker_id.clone(),
            generation: request.generation,
            stop_correlation_id: Some(request.stop_correlation_id.clone()),
            stop_version: Some(1),
            lifecycle_attempt_id: Some(request.lifecycle_attempt_id.clone()),
            stop_payload_exact: true,
        };
        let replaced = ProcessIdentity { pid: 42, start_token: 8, executable_sha256: "a".repeat(64) };
        assert!(!ack.validate_stop_ack_identity(&request, &replaced));
    }

    #[test]
    fn rejects_stale_stop_ack_after_restart() {
        let identity = ProcessIdentity { pid: 42, start_token: 7, executable_sha256: "a".repeat(64) };
        let request = WorkerStopRequest {
            worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
            generation: 9,
            stop_correlation_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6".into(),
            lifecycle_attempt_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7".into(),
            process_identity: identity.clone(),
            stop_grace_deadline: Instant::now() + Duration::from_secs(1),
        };
        let ack = WorkerStopAck {
            kind: "stop_ack".into(),
            worker_id: request.worker_id.clone(),
            generation: request.generation + 1,
            stop_correlation_id: Some(request.stop_correlation_id.clone()),
            stop_version: Some(1),
            lifecycle_attempt_id: Some(request.lifecycle_attempt_id.clone()),
            stop_payload_exact: true,
        };
        assert!(!ack.validate_stop_ack_identity(&request, &identity));
    }

    #[test]
    fn rejects_stop_ack_wrong_kind_version_and_replayed_lifecycle_attempt() {
        let identity = ProcessIdentity { pid: 42, start_token: 7, executable_sha256: "a".repeat(64) };
        let request = WorkerStopRequest {
            worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
            generation: 9,
            stop_correlation_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6".into(),
            lifecycle_attempt_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7".into(),
            process_identity: identity.clone(),
            stop_grace_deadline: Instant::now() + Duration::from_secs(1),
        };
        let base = WorkerStopAck {
            kind: "stop_ack".into(),
            worker_id: request.worker_id.clone(),
            generation: request.generation,
            stop_correlation_id: Some(request.stop_correlation_id.clone()),
            stop_version: Some(1),
            lifecycle_attempt_id: Some(request.lifecycle_attempt_id.clone()),
            stop_payload_exact: true,
        };
        let mut wrong_kind = base.clone();
        wrong_kind.kind = "status".into();
        assert!(!wrong_kind.validate_stop_ack_identity(&request, &identity));
        let mut wrong_version = base.clone();
        wrong_version.stop_version = Some(2);
        assert!(!wrong_version.validate_stop_ack_identity(&request, &identity));
        let mut replayed_attempt = base.clone();
        replayed_attempt.lifecycle_attempt_id = Some("f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d9".into());
        assert!(!replayed_attempt.validate_stop_ack_identity(&request, &identity));
        let mut extra_payload_field = base;
        extra_payload_field.stop_payload_exact = false;
        assert!(!extra_payload_field.validate_stop_ack_identity(&request, &identity));
    }

    #[test]
    fn forces_termination_after_stop_deadline() {
        let now = Instant::now();
        assert!(force_terminate_after_deadline(now + Duration::from_millis(1), now, false));
    }

    #[test]
    fn does_not_force_terminate_before_stop_deadline() {
        let now = Instant::now();
        assert!(!force_terminate_after_deadline(now, now + Duration::from_secs(1), false));
    }

    #[test]
    fn reaps_original_process_identity_before_release() {
        let mut supervisor = WorkerSupervisor::new();
        supervisor.start(fixture_spec("stop-reap", true)).unwrap();
        let worker = supervisor.workers.get_mut("stop-reap").unwrap();
        worker.started = true;
        worker.startup_phase = StartupPhase::Complete;
        worker.outbound_sequence = 1;
        worker.transition_to(WorkerLifecycleState::Ready).unwrap();
        let original = worker.child.process_identity().unwrap();
        let status = supervisor.stop("stop-reap").unwrap();
        assert_eq!(status.state, WorkerState::Stopped);
        let worker = supervisor.workers.get("stop-reap").unwrap();
        assert!(worker.last_exit.is_some());
        assert_eq!(worker.last_stop_outcome, Some(WorkerStopOutcome::ForcedAfterDeadline));
        assert_eq!(original.pid, worker.child.id());
        assert!(worker.child.try_wait().unwrap().is_some());
    }

    #[test]
    fn stop_ack_lost_uses_bounded_termination() {
        let mut supervisor = WorkerSupervisor::new();
        supervisor.start(fixture_spec("stop-ack-lost", true)).unwrap();
        let worker = supervisor.workers.get_mut("stop-ack-lost").unwrap();
        worker.started = true;
        worker.startup_phase = StartupPhase::Complete;
        worker.outbound_sequence = 1;
        worker.transition_to(WorkerLifecycleState::Ready).unwrap();
        let started = Instant::now();
        supervisor.stop("stop-ack-lost").unwrap();
        assert!(started.elapsed() < STOP_GRACE_TIMEOUT + Duration::from_secs(2));
        assert_eq!(
            supervisor.stop_outcome("stop-ack-lost").unwrap(),
            Some(WorkerStopOutcome::ForcedAfterDeadline)
        );
    }

}

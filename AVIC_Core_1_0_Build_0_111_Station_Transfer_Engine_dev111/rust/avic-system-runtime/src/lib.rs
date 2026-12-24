//! AVIC Rust System Runtime: Station Runtime, FBD execution, and native Worker supervision.
//!
//! Station Runtime owns canonical Point/Signal state and bounded FBD scans.
//! Rust Supervisor owns C Worker process lifecycle and protocol-independent IPC.
//! Protocol codecs remain separate, versioned C Worker components; physical
//! commands are admitted only through the dedicated Command Gateway/Engine.

pub mod ai_point_context;
pub mod command_admission;
pub mod command_authority;
pub mod command_channel;
pub mod command_ledger;
// Physical BACnet writes enter only through Host Control after durable Station
// reservation; WorkerSupervisor keeps ordinary protocol commands read-only.
/// Bounded Station-owned outbound BACnet client COV subscription lifecycle.
pub mod bacnet_client_cov;
pub mod bacnet_device_handler_store;
/// Station-scoped BACnet/IP peer grants and service/object authorization.
pub mod bacnet_peer_registry;
/// Durable, checksummed Station-owned BACnet peer grants and revocations.
pub mod bacnet_peer_registry_store;
pub mod bacnet_priority;
pub mod bacnet_server_dispatch;
/// Typed BACnet server APDU request/response RPC envelope and fencing.
pub mod bacnet_server_rpc;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub mod command_uds;
pub mod control_protocol;
pub mod control_sync;
pub mod critical_event_journal;
pub mod critical_event_store;
pub mod driver_admission;
pub mod driver_instance;
mod epoch;
pub mod fbd_runtime;
pub mod history_archive;
pub mod host_control;
#[cfg(windows)]
pub mod host_control_named_pipe;
pub mod host_control_runtime;
#[cfg(test)]
mod host_control_staged_start_fault_injection;
pub mod host_control_transport;
#[cfg(target_os = "linux")]
pub mod host_control_uds;
pub mod host_generation_ledger;
pub mod host_instance_table;
pub mod ipc;
pub mod lifecycle;
pub mod point_class_registry;
pub mod point_freshness;
pub mod point_quality_policy;
pub mod point_sequence_tracker;
pub mod point_value_v2;
mod process_host;
pub mod serial_lease;
pub mod session_auth;
pub mod session_handshake;
pub mod startup_grace;
pub mod station_artifact_resolver;
pub mod station_bacnet_file_store;
pub mod station_command_ownership;
pub mod station_control_handshake;
#[cfg(windows)]
pub mod station_control_named_pipe;
/// Bounded versioned RPC payload contract for the authenticated Station Control channel.
pub mod station_control_rpc;
#[cfg(target_os = "linux")]
pub mod station_control_secret_store_linux;
#[cfg(windows)]
pub mod station_control_secret_store_windows;
pub mod station_control_service;
#[cfg(target_os = "linux")]
pub mod station_control_uds;
pub mod station_deployment_envelope;
pub mod station_deployment_identity;
pub mod station_deployment_journal;
pub mod station_ingress;
pub mod station_manifest_set;
pub mod station_runtime;
pub mod station_runtime_bootstrap;
pub mod station_runtime_node;
#[cfg(target_os = "linux")]
pub mod station_runtime_owner_linux;
pub mod station_transfer_preflight;
pub mod supervisor_session_authority;
#[cfg(target_os = "linux")]
pub mod supervisor_session_credentials_linux;
#[cfg(target_os = "linux")]
pub mod supervisor_station_transport_linux;
#[cfg(windows)]
pub mod supervisor_station_transport_windows;
pub mod worker_contract;
pub mod worker_ingress;
#[cfg(windows)]
pub mod worker_named_pipe;
pub mod worker_payload;
pub mod worker_registry;
pub mod worker_session;
pub mod worker_stop;
#[cfg(target_os = "linux")]
pub mod worker_uds;
use crate::command_channel::{
    BacnetWriteValue, CommandDispatchFrame, ProtocolWrite, TrustedCommandBinding,
};
use crate::control_sync::ProcessIdentity;
use crate::serial_lease::SerialLease;
use crate::worker_stop::{validate_stop_ack, StopAckExpectation};
use epoch::SupervisorEpochLock;
use ipc::{IpcEnvelope, WorkerScope};
use lifecycle::{
    transition_allowed, WorkerGeneration, WorkerIdentity, WorkerLifecycleState, WorkerReady,
};
use process_host::{ProcessContainment, ProcessExit, VerifiedExecutable, WorkerProcess};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsString;
use std::fs::File;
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
const STDERR_TAIL_CAPACITY: usize = 16 * 1024;
const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const DEFAULT_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_STOP_ACK_TIMEOUT: Duration = Duration::from_secs(5);
const INBOUND_MAILBOX_CAPACITY: usize = 128;
const INBOUND_MAILBOX_MAX_BYTES: usize = 4 * 1024 * 1024;
const INBOUND_DISPATCH_BATCH: usize = 64;

/// Maximum UTF-8 JSON body size for the stable avic.driver.ipc v1 wire format.
pub const MAX_IPC_FRAME_BYTES: usize = 1024 * 1024;

/// Read one length-prefixed IPC body. The four-byte prefix is unsigned
/// big-endian; the body is UTF-8 JSON validated against the versioned AVIC IPC schema.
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

/// Pure identity check shared by the Supervisor launch path and its tests.
fn validate_staged_worker_admission(
    staged: &crate::station_deployment_envelope::StationDeploymentRecord,
    identity: &crate::host_control::VerifiedStationArtifactIdentity,
    spec: &WorkerSpec,
) -> Result<(), &'static str> {
    if staged.phase != crate::station_deployment_envelope::StationDeploymentPhase::Staged {
        return Err("deployment_not_staged");
    }
    if staged.installation_id != identity.installation_id
        || staged.project_id != identity.project_id
        || staged.station_id != identity.station_id
        || staged.generation != identity.generation
    {
        return Err("verified_identity_does_not_match_staged_generation");
    }
    if spec.expected_scope.installation_id != identity.installation_id
        || spec.expected_scope.project_id != identity.project_id
        || spec.expected_scope.station_id != identity.station_id
        || spec.expected_scope.driver_instance_id != identity.driver_instance_id
    {
        return Err("worker_scope_does_not_match_verified_identity");
    }
    Ok(())
}

fn validate_verified_artifact_worker_admission(
    identity: &crate::host_control::VerifiedStationArtifactIdentity,
    expected_artifact_id: &str,
    expected_generation: u64,
    spec: &WorkerSpec,
) -> Result<(), &'static str> {
    if identity.artifact_id != expected_artifact_id
        || identity.generation != expected_generation
        || expected_generation == 0
    {
        return Err("verified_artifact_identity_or_generation_mismatch");
    }
    if spec.expected_scope.installation_id != identity.installation_id
        || spec.expected_scope.project_id != identity.project_id
        || spec.expected_scope.station_id != identity.station_id
        || spec.expected_scope.driver_instance_id != identity.driver_instance_id
    {
        return Err("worker_scope_does_not_match_verified_identity");
    }
    Ok(())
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
    SerialLease(io::Error),
    Wait(io::Error),
    Stop(io::Error),
    Ipc(String),
    HandshakeRejected(String),
    QueueFull,
    DeadlineExceeded,
    IoThreadJoinTimeout(String),
    DeploymentAdmissionRejected(&'static str),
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
            Self::SerialLease(e) => write!(f, "worker serial lease acquisition failed: {e}"),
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
            Self::DeploymentAdmissionRejected(reason) => {
                write!(f, "worker deployment admission rejected: {reason}")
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
    /// Retained through STOP/reap; failures and quarantine never release the port.
    serial_leases: Vec<SerialLease>,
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
    inbound_eof: bool,
    /// Single-consumer validated mailbox shared by watchdog and receive_frame.
    inbound_mailbox: VecDeque<Vec<u8>>,
    inbound_mailbox_bytes: usize,
    inbound_overflow: Arc<AtomicU8>,
    inbound_sequence: u64,
    outbound_sequence: u64,
    outstanding_requests: BTreeMap<String, Instant>,
    initialize_correlation_id: Option<String>,
    /// Correlations of startup replies already validated by the lifecycle state machine.
    completed_startup_correlations: BTreeSet<String>,
    pending_stop_ack: Option<StopAckExpectation>,
    startup_phase: StartupPhase,
    /// READY is a provisioning barrier until Host resumes configure/start.
    startup_paused_after_ready: bool,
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
}

impl ManagedWorker {
    fn spawn(
        spec: WorkerSpec,
        initial_generation: WorkerGeneration,
        serial_leases: &mut Vec<SerialLease>,
    ) -> Result<Self, SupervisorError> {
        validate_spec(&spec)?;
        let startup_enabled = spec.initial_config.is_some();
        let io = spawn_child_io(&spec, serial_leases)?;
        let mut worker = Self {
            spec,
            serial_leases: std::mem::take(serial_leases),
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
            inbound_eof: false,
            inbound_mailbox: VecDeque::new(),
            inbound_mailbox_bytes: 0,
            inbound_overflow: io.inbound_overflow,
            inbound_sequence: 0,
            outbound_sequence: 0,
            outstanding_requests: BTreeMap::new(),
            initialize_correlation_id: None,
            completed_startup_correlations: BTreeSet::new(),
            pending_stop_ack: None,
            startup_phase: if startup_enabled {
                StartupPhase::NeedInitialize
            } else {
                StartupPhase::AwaitInitialize
            },
            startup_paused_after_ready: false,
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

        let is_stop_ack = envelope.kind == "stop_ack";
        let startup_ack_correlation = (!is_stop_ack
            && self.startup_phase != StartupPhase::Complete
            && matches!(envelope.kind.as_str(), "ready" | "configured" | "status"))
        .then(|| envelope.correlation_id.clone())
        .flatten();
        if is_stop_ack {
            let expected = self
                .pending_stop_ack
                .as_ref()
                .ok_or_else(|| SupervisorError::Ipc("unsolicited STOP v1 ACK".to_owned()))?;
            validate_stop_ack(&envelope, expected)
                .map_err(|error| SupervisorError::Ipc(error.to_string()))?;
        } else {
            if envelope.kind == "error" && self.startup_phase != StartupPhase::Complete {
                return Err(SupervisorError::HandshakeRejected(
                    "Worker rejected a startup lifecycle request".to_owned(),
                ));
            }

            match self.startup_phase {
                StartupPhase::AwaitInitialize => {
                    if envelope.correlation_id.as_deref() != self.startup_correlation_id.as_deref()
                    {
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
            if let Some(startup_ack) = startup_ack_correlation {
                self.completed_startup_correlations.insert(startup_ack);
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
            // Preserve the distinction between an empty queue and stdout EOF.
            // STOP v1 must drain all frames through EOF before accepting process exit.
            let next = {
                let Some(inbound) = self.inbound.as_ref() else {
                    self.inbound_eof = true;
                    return Ok(());
                };
                let result = if received == 0 {
                    if let Some(timeout) = wait {
                        inbound.recv_timeout(timeout)
                    } else {
                        inbound.try_recv().map_err(|error| match error {
                            mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
                            mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                        })
                    }
                } else {
                    inbound.try_recv().map_err(|error| match error {
                        mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
                        mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                    })
                };
                match result {
                    Ok(item) => Some(Some(item)),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => Some(None),
                }
            };

            let item = match next {
                None => {
                    if self.isolate_inbound_overflow()? {
                        return Err(SupervisorError::Ipc(
                            "worker inbound IPC queue overflow; worker process tree isolated"
                                .to_owned(),
                        ));
                    }
                    break;
                }
                Some(None) => {
                    self.inbound_eof = true;
                    break;
                }
                Some(Some(item)) => item,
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
        // Backoff is a Supervisor-owned recovery state. The old child may
        // still be observable as exited until watchdog_start_if_due replaces
        // it; a read-only status query must never transition Backoff -> Exited
        // or consume the recovery window.
        if self.lifecycle_state == WorkerLifecycleState::Backoff {
            return Ok(status_from(
                &self.spec.id,
                WorkerState::Backoff,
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

    fn close_control_input(&mut self) -> Result<(), SupervisorError> {
        // Dropping the last outbound sender closes Worker stdin after queued
        // bytes are written. Keep stdout receiver alive so trailing frames and
        // EOF can still be validated by the Supervisor.
        self.outbound.take();
        let deadline = Instant::now() + Duration::from_secs(2);
        join_finished_thread(&mut self.writer, "stdin writer", deadline)
    }

    fn close_io_threads(&mut self) -> Result<(), SupervisorError> {
        // Never expose buffered frames after stop, quarantine or generation teardown.
        self.inbound_mailbox.clear();
        self.inbound_mailbox_bytes = 0;
        self.heartbeat_correlation_id = None;
        self.heartbeat_nonce = None;
        self.next_heartbeat_at = None;
        self.pending_stop_ack = None;
        self.close_control_input()?;
        self.inbound.take();

        // One shared deadline bounds the total wait, not each thread separately.
        let deadline = Instant::now() + Duration::from_secs(2);
        join_finished_thread(&mut self.stdout_reader, "stdout reader", deadline)?;
        join_finished_thread(&mut self.stderr_drainer, "stderr drainer", deadline)?;
        Ok(())
    }

    fn quarantine(&mut self) -> Result<(), SupervisorError> {
        if self.lifecycle_state != WorkerLifecycleState::Quarantined {
            // Fence restart before attempting OS cleanup. A failed containment
            // operation must never leave an untrusted process restart-eligible.
            self.transition_to(WorkerLifecycleState::Quarantined)?;
            self.stopped = true;
            self.outstanding_requests.clear();
            self.initialize_correlation_id = None;
            self.pending_stop_ack = None;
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
        self.containment.take();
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
        // The child is confirmed reaped and all pipe threads are joined above.
        // Only now may the exclusive serial lease be released.
        self.serial_leases.clear();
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

        match spawn_child_io(&self.spec, &self.serial_leases) {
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
                self.pending_stop_ack = None;
                self.startup_phase = if self.spec.initial_config.is_some() {
                    StartupPhase::NeedInitialize
                } else {
                    StartupPhase::AwaitInitialize
                };
                self.startup_correlation_id = None;
                self.started = false;
                self.stderr_tail = io.stderr_tail;
                self.last_exit = None;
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

fn acquire_serial_leases(
    worker_id: &str,
    endpoints: &[String],
) -> Result<Vec<SerialLease>, SupervisorError> {
    if endpoints.is_empty() || endpoints.len() > 32 {
        return Err(SupervisorError::Ipc(
            "BACnet serial endpoint set must contain 1..=32 ports".to_owned(),
        ));
    }
    let mut unique = BTreeSet::new();
    for endpoint in endpoints {
        if endpoint.trim().is_empty() || !unique.insert(endpoint) {
            return Err(SupervisorError::Ipc(
                "BACnet serial endpoint set contains an empty or duplicate endpoint".to_owned(),
            ));
        }
    }
    let mut leases = Vec::with_capacity(endpoints.len());
    for endpoint in endpoints {
        match SerialLease::acquire(worker_id, endpoint) {
            Ok(lease) => leases.push(lease),
            Err(error) => {
                // Acquired leases drop only after this function has proved no
                // Worker process was created; the whole set is rolled back.
                drop(leases);
                return Err(SupervisorError::SerialLease(error));
            }
        }
    }
    Ok(leases)
}

/// Spawn a worker and immediately service both output pipes. stdout is parsed
/// as framed IPC and delivered through a bounded queue; stderr is drained so
/// diagnostics can never deadlock the protocol stream.
fn spawn_child_io(
    spec: &WorkerSpec,
    serial_leases: &[SerialLease],
) -> Result<SpawnedWorkerIo, SupervisorError> {
    let verified = VerifiedExecutable::verify(&spec.executable, &spec.expected_executable_sha256)
        .map_err(|_| SupervisorError::InvalidExecutable)?;
    let serial_handles: Vec<&File> = serial_leases
        .iter()
        .map(SerialLease::worker_handle)
        .collect();
    let spawned = WorkerProcess::spawn_with_serial_handles(
        verified.path(),
        &spec.args,
        &serial_handles,
    );
    let (mut child, containment) = spawned.map_err(SupervisorError::Spawn)?;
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

/// Only bounded, non-mutating protocol operations may cross this path.
/// Physical writes are intentionally absent and remain Command Engine-owned.
fn is_approved_read_only_worker_command(kind: &str) -> bool {
    matches!(
        kind,
        "discover"
            | "who_has"
            | "read"
            | "poll_batch"
            | "enumerate_point_objects"
            | "discover_point_properties"
            | "discover_point_array_elements"
            | "discover_point_facets"
            | "check_point_priority_array"
            | "read_history"
    )
}

#[cfg(test)]
mod worker_command_contract_tests {
    use super::is_approved_read_only_worker_command;

    #[test]
    fn permits_only_explicit_non_mutating_discovery_and_history_commands() {
        for kind in [
            "discover",
            "who_has",
            "read",
            "poll_batch",
            "enumerate_point_objects",
            "discover_point_properties",
            "discover_point_array_elements",
            "discover_point_facets",
            "check_point_priority_array",
            "read_history",
        ] {
            assert!(is_approved_read_only_worker_command(kind), "{kind}");
        }
        for kind in [
            "",
            "write_property",
            "write_point",
            // SubscribeCOV changes remote device state. It must use a dedicated
            // Station-owned, generation-fenced lifecycle path, never this generic
            // read-only worker-command channel.
            "subscribe_cov",
            "unsubscribe_cov",
            "schedule_export",
            "reinitialize_device",
            "unknown",
        ] {
            assert!(!is_approved_read_only_worker_command(kind), "{kind}");
        }
    }
}

/// Owns isolated child processes. It never interprets protocol payloads.
pub struct WorkerSupervisor {
    workers: BTreeMap<String, ManagedWorker>,
    // If spawn setup cannot prove a clean child reap, retain the lease rather
    // than allowing another process to seize the serial endpoint.
    quarantined_serial_leases: Vec<SerialLease>,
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
            quarantined_serial_leases: Vec::new(),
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
            quarantined_serial_leases: Vec::new(),
            supervisor_epoch,
            _epoch_lock: Some(lock),
        })
    }

    pub fn supervisor_epoch(&self) -> u32 {
        self.supervisor_epoch
    }

    pub fn start(&mut self, spec: WorkerSpec) -> Result<WorkerStatus, SupervisorError> {
        self.start_with_lease(spec, Vec::new(), false)
    }

    /// Spawn and send INITIALIZE, then hold at authenticated READY for Host provisioning.
    /// The pause flag is installed before INITIALIZE is sent, so a fast Worker
    /// cannot race through CONFIGURE while the caller is still returning from spawn.
    pub fn start_deferred(&mut self, spec: WorkerSpec) -> Result<WorkerStatus, SupervisorError> {
        self.start_with_lease(spec, Vec::new(), true)
    }

    /// Production deployment entry point. A Worker may only be spawned behind
    /// the READY barrier when its resolver-minted identity matches the exact
    /// currently staged, signed deployment generation. The staged record is
    /// obtained from the durable journal, never supplied as caller-built data.
    ///
    /// The ordinary start/start_deferred methods remain low-level primitives
    /// for tests and non-deployment hosts; production Station deployment must
    /// use this gate.
    pub fn start_deferred_for_staged_deployment(
        &mut self,
        journal: &crate::station_deployment_journal::StationDeploymentJournalStore,
        identity: &crate::host_control::VerifiedStationArtifactIdentity,
        spec: WorkerSpec,
    ) -> Result<WorkerStatus, SupervisorError> {
        let staged = journal
            .staged()
            .ok_or(SupervisorError::DeploymentAdmissionRejected(
                "no_staged_deployment",
            ))?;
        validate_staged_worker_admission(staged, identity, &spec)
            .map_err(SupervisorError::DeploymentAdmissionRejected)?;
        self.start_deferred(spec)
    }

    /// Production Host Control launch gate for a resolver-verified Worker
    /// Manifest. This is the per-Worker staged-start path; Station-wide signed
    /// deployment journal admission remains a separate higher-level transaction.
    pub fn start_deferred_for_verified_artifact(
        &mut self,
        identity: &crate::host_control::VerifiedStationArtifactIdentity,
        expected_artifact_id: &str,
        expected_generation: u64,
        spec: WorkerSpec,
        serial_endpoint: Option<&str>,
    ) -> Result<WorkerStatus, SupervisorError> {
        validate_verified_artifact_worker_admission(
            identity,
            expected_artifact_id,
            expected_generation,
            &spec,
        )
        .map_err(SupervisorError::DeploymentAdmissionRejected)?;
        match serial_endpoint {
            Some(endpoint) => self.start_deferred_with_serial_endpoint(spec, endpoint),
            None => self.start_deferred(spec),
        }
    }

    /// Production Host Control launch gate for a signed BACnet Network
    /// containing several Niagara-style MS/TP ports under one C Worker.
    pub fn start_deferred_for_verified_artifact_with_serial_endpoints(
        &mut self,
        identity: &crate::host_control::VerifiedStationArtifactIdentity,
        expected_artifact_id: &str,
        expected_generation: u64,
        spec: WorkerSpec,
        serial_endpoints: &[String],
    ) -> Result<WorkerStatus, SupervisorError> {
        validate_verified_artifact_worker_admission(
            identity,
            expected_artifact_id,
            expected_generation,
            &spec,
        )
        .map_err(SupervisorError::DeploymentAdmissionRejected)?;
        let leases = acquire_serial_leases(&spec.id, serial_endpoints)?;
        self.start_with_lease(spec, leases, true)
    }

    /// Spawn a Worker behind the READY barrier while retaining an exclusive
    /// Supervisor-owned serial lease for its entire process lifetime.
    pub fn start_deferred_with_serial_endpoint(
        &mut self,
        spec: WorkerSpec,
        endpoint: &str,
    ) -> Result<WorkerStatus, SupervisorError> {
        validate_spec(&spec)?;
        let lease =
            SerialLease::acquire(&spec.id, endpoint).map_err(SupervisorError::SerialLease)?;
        self.start_with_lease(spec, vec![lease], true)
    }

    /// Start one Worker with several exclusive Supervisor-owned serial endpoints.
    /// Leases are acquired as a set and retained across restart/quarantine.
    pub fn start_deferred_with_serial_endpoints(
        &mut self,
        spec: WorkerSpec,
        endpoints: &[String],
    ) -> Result<WorkerStatus, SupervisorError> {
        let leases = acquire_serial_leases(&spec.id, endpoints)?;
        self.start_with_lease(spec, leases, true)
    }

    /// Inject the final endpoint descriptor and point manifest only at READY.
    pub fn inject_config_before_configure(
        &mut self,
        id: &str,
        config: serde_json::Value,
    ) -> Result<(), SupervisorError> {
        let worker = self
            .workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        if !worker.startup_paused_after_ready
            || worker.startup_phase != StartupPhase::NeedConfigure
            || worker.lifecycle_state != WorkerLifecycleState::Ready
            || worker.started
            || !config.is_object()
        {
            return Err(SupervisorError::HandshakeRejected(
                "configure injection requires paused authenticated READY state and an object payload".to_owned(),
            ));
        }
        worker.spec.initial_config = Some(config);
        Ok(())
    }

    /// Resume CONFIGURE → START after Runtime binding and endpoint provisioning.
    pub fn resume_startup(&mut self, id: &str) -> Result<(), SupervisorError> {
        let worker = self
            .workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        if !worker.startup_paused_after_ready
            || worker.startup_phase != StartupPhase::NeedConfigure
            || worker.lifecycle_state != WorkerLifecycleState::Ready
            || worker.spec.initial_config.is_none()
        {
            return Err(SupervisorError::HandshakeRejected(
                "startup resume requires a provisioned READY Worker".to_owned(),
            ));
        }
        worker.startup_paused_after_ready = false;
        self.advance_worker_startup(id)
    }

    /// Return the Supervisor-verified process identity at authenticated READY.
    pub fn ready_process_identity(&mut self, id: &str) -> Result<ProcessIdentity, SupervisorError> {
        let worker = self
            .workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        if worker.lifecycle_state != WorkerLifecycleState::Ready
            || worker.startup_phase != StartupPhase::NeedConfigure
        {
            return Err(SupervisorError::HandshakeRejected(
                "process identity is available only at authenticated READY".to_owned(),
            ));
        }
        // Preserve the digest measured from the live OS process handle;
        // never replace runtime evidence with the expected catalog value.
        worker
            .child
            .process_identity()
            .map_err(SupervisorError::Wait)
    }

    /// Start a serial Worker with an exclusive Supervisor-owned endpoint lease.
    /// Unix maps the existing FD as AVIC_WORKER_SERIAL_FD; Windows duplicates
    /// the existing COM HANDLE into the exact process inheritance allowlist.
    /// ManagedWorker retains the lease through restart/quarantine and releases
    /// it only after successful STOP/reap and I/O thread cleanup.
    pub fn start_with_serial_endpoint(
        &mut self,
        spec: WorkerSpec,
        endpoint: &str,
    ) -> Result<WorkerStatus, SupervisorError> {
        validate_spec(&spec)?;
        let lease =
            SerialLease::acquire(&spec.id, endpoint).map_err(SupervisorError::SerialLease)?;
        self.start_with_lease(spec, vec![lease], false)
    }

    /// Start one BACnet C Worker with multiple exclusive serial port leases.
    pub fn start_with_serial_endpoints(
        &mut self,
        spec: WorkerSpec,
        endpoints: &[String],
    ) -> Result<WorkerStatus, SupervisorError> {
        let leases = acquire_serial_leases(&spec.id, endpoints)?;
        self.start_with_lease(spec, leases, false)
    }

    fn start_with_lease(
        &mut self,
        spec: WorkerSpec,
        mut serial_leases: Vec<SerialLease>,
        deferred_start: bool,
    ) -> Result<WorkerStatus, SupervisorError> {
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
        let mut worker = match ManagedWorker::spawn(spec, initial_generation, &mut serial_leases) {
            Ok(worker) => worker,
            Err(error) => {
                // Spawn/pipe setup did not produce a ManagedWorker record. Keep
                // the endpoint fenced conservatively; do not drop the lease on
                // an error path that may have involved a partially created child.
                self.quarantined_serial_leases.append(&mut serial_leases);
                return Err(error);
            }
        };
        // Install the deferred-start barrier before the Worker is published to
        // the Supervisor and before INITIALIZE can be sent. This closes the
        // READY/CONFIGURE race for fast local Workers.
        worker.startup_paused_after_ready = deferred_start;
        if previous_generation > 0 {
            // Replace the prior record only after the new process has spawned
            // successfully; a failed spawn leaves the final STOPPED status queryable.
            self.workers.remove(&id);
        }
        let startup_enabled = worker.spec.initial_config.is_some();
        self.workers.insert(id.clone(), worker);
        if startup_enabled {
            if let Err(error) = self.advance_worker_startup(&id) {
                let cleanup = self
                    .workers
                    .get_mut(&id)
                    .map(ManagedWorker::stop)
                    .unwrap_or_else(|| Err(SupervisorError::UnknownWorker(id.clone())));
                if cleanup.is_ok() {
                    self.workers.remove(&id);
                } else if let Some(worker) = self.workers.get_mut(&id) {
                    // Retain the ManagedWorker (and its serial lease) if cleanup
                    // failed; quarantine must never turn a failed STOP into release.
                    let _ = worker.quarantine();
                }
                return Err(error);
            }
        }
        self.status(&id)
    }

    fn advance_worker_startup(&mut self, id: &str) -> Result<(), SupervisorError> {
        if self.workers.get(id).is_some_and(|worker| {
            worker.startup_paused_after_ready
                && matches!(
                    worker.startup_phase,
                    StartupPhase::NeedConfigure | StartupPhase::NeedStart
                )
        }) {
            return Ok(());
        }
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
        let requires_stop_v1 = self
            .workers
            .get(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?
            .spec
            .initial_config
            .is_some();
        if requires_stop_v1 {
            return self.stop_v1(id);
        }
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

    /// Production Workers must acknowledge one exact STOP v1 attempt before
    /// the Supervisor closes the control pipe and performs bounded reap.
    fn stop_v1(&mut self, id: &str) -> Result<WorkerStatus, SupervisorError> {
        if self.workers.get(id).is_some_and(|worker| worker.stopped) {
            return self.status(id);
        }
        let (body, expectation, identity_before, pre_stop_correlations) = {
            let worker = self
                .workers
                .get_mut(id)
                .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
            if worker.lifecycle_state != WorkerLifecycleState::Stopping {
                worker.transition_to(WorkerLifecycleState::Stopping)?;
            }
            // Preserve responses already admitted before STOP. They must be
            // drained/validated before the single STOP ACK, not silently lost.
            let mut pre_stop_correlations = worker
                .outstanding_requests
                .keys()
                .cloned()
                .collect::<BTreeSet<_>>();
            for frame in &worker.inbound_mailbox {
                let envelope = IpcEnvelope::parse(frame).map_err(|error| {
                    SupervisorError::Ipc(format!("invalid queued frame before STOP v1: {error}"))
                })?;
                if let Some(correlation_id) = envelope.correlation_id {
                    pre_stop_correlations.insert(correlation_id);
                }
            }
            let identity = worker
                .child
                .process_identity()
                .map_err(SupervisorError::Stop)?;
            let sequence = worker
                .outbound_sequence
                .checked_add(1)
                .ok_or_else(|| SupervisorError::Ipc("Worker STOP sequence exhausted".to_owned()))?;
            let message_id = deterministic_uuid(&format!(
                "stop-request:{}:{}:{}",
                worker.spec.id,
                worker.generation.value(),
                sequence
            ));
            let attempt_id = deterministic_uuid(&format!(
                "stop-attempt:{}:{}:{}",
                worker.spec.id,
                worker.generation.value(),
                sequence
            ));
            let scope = worker.spec.expected_scope.clone();
            let envelope = serde_json::json!({
                "contract":"avic.driver.ipc", "version":1,
                "message_id":message_id, "kind":"stop",
                "installation_id":scope.installation_id,
                "project_id":scope.project_id,
                "station_id":scope.station_id,
                "driver_instance_id":scope.driver_instance_id,
                "worker_id":scope.worker_id,
                "generation":worker.generation.value(),
                "sequence":sequence,
                "sent_at":utc_rfc3339_now(),
                "correlation_id":null,
                "payload":{
                    "stop_version":1,
                    "lifecycle_attempt_id":attempt_id
                }
            });
            let body = serde_json::to_vec(&envelope).map_err(|error| {
                SupervisorError::Ipc(format!("STOP v1 serialization failed: {error}"))
            })?;
            let expectation = StopAckExpectation {
                scope,
                generation: worker.generation.value(),
                correlation_id: message_id,
                lifecycle_attempt_id: attempt_id,
            };
            (body, expectation, identity, pre_stop_correlations)
        };

        if let Some(worker) = self.workers.get_mut(id) {
            worker.pending_stop_ack = Some(expectation.clone());
        }
        let receipt = match self.enqueue_frame(id, &body, DEFAULT_SEND_TIMEOUT) {
            Ok(receipt) => receipt,
            Err(error) => {
                if let Some(worker) = self.workers.get_mut(id) {
                    let _ = worker.quarantine();
                }
                return Err(error);
            }
        };
        match receipt.result.recv_timeout(DEFAULT_SEND_TIMEOUT) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                if let Some(worker) = self.workers.get_mut(id) {
                    let _ = worker.quarantine();
                }
                return Err(SupervisorError::Ipc(format!(
                    "STOP v1 write failed: {error}"
                )));
            }
            Err(RecvTimeoutError::Timeout) => {
                let _ = receipt
                    .state
                    .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire);
                if let Some(worker) = self.workers.get_mut(id) {
                    let _ = worker.quarantine();
                }
                return Err(SupervisorError::DeadlineExceeded);
            }
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(worker) = self.workers.get_mut(id) {
                    let _ = worker.quarantine();
                }
                return Err(SupervisorError::Ipc(
                    "STOP v1 writer dropped completion".to_owned(),
                ));
            }
        }

        let ack_deadline = Instant::now() + DEFAULT_STOP_ACK_TIMEOUT;
        loop {
            let worker = self
                .workers
                .get_mut(id)
                .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
            let now = Instant::now();
            if now >= ack_deadline {
                let _ = worker.quarantine();
                return Err(SupervisorError::DeadlineExceeded);
            }
            let wait = (ack_deadline - now).min(Duration::from_millis(100));
            if let Err(error) = worker.dispatch_inbound(Some(wait)) {
                let _ = worker.quarantine();
                return Err(error);
            }
            let mut ack_received = false;
            while let Some(frame) = worker.take_dispatched_frame() {
                let envelope = match IpcEnvelope::parse(&frame) {
                    Ok(envelope) => envelope,
                    Err(error) => {
                        let _ = worker.quarantine();
                        return Err(SupervisorError::Ipc(format!(
                            "invalid STOP v1 response envelope: {error}"
                        )));
                    }
                };
                let is_pending_startup_ack = envelope.correlation_id.as_deref()
                    == worker.startup_correlation_id.as_deref()
                    && matches!(envelope.kind.as_str(), "ready" | "configured" | "status");
                if is_pending_startup_ack {
                    continue;
                }
                if envelope.kind != "stop_ack"
                    && envelope
                        .correlation_id
                        .as_ref()
                        .is_some_and(|correlation_id| {
                            pre_stop_correlations.contains(correlation_id)
                        })
                {
                    // This is a response to an operation accepted before STOP.
                    // It was already scope/Generation/correlation validated by
                    // dispatch_inbound; drain it before accepting STOP ACK.
                    continue;
                }
                if let Err(error) = validate_stop_ack(&envelope, &expectation) {
                    let _ = worker.quarantine();
                    return Err(SupervisorError::Ipc(error.to_string()));
                }
                let identity_after = match worker.child.process_identity() {
                    Ok(identity) => identity,
                    Err(error) => {
                        let _ = worker.quarantine();
                        return Err(SupervisorError::Stop(error));
                    }
                };
                if identity_after != identity_before {
                    let _ = worker.quarantine();
                    return Err(SupervisorError::Ipc(
                        "Worker OS process identity changed across STOP v1 ACK".to_owned(),
                    ));
                }
                ack_received = true;
                break;
            }
            if ack_received {
                break;
            }
            match worker.child.try_wait() {
                Ok(Some(_)) => {
                    let _ = worker.quarantine();
                    return Err(SupervisorError::Ipc(
                        "Worker exited before STOP v1 ACK".to_owned(),
                    ));
                }
                Ok(None) => {}
                Err(error) => {
                    let _ = worker.quarantine();
                    return Err(SupervisorError::Wait(error));
                }
            }
        }

        let worker = self
            .workers
            .get_mut(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        if let Err(error) = worker.close_control_input() {
            let _ = worker.quarantine();
            return Err(error);
        }
        // Keep the stdout reader active until EOF. This catches late duplicate
        // ACKs that arrive after the first valid ACK but before Worker exit.
        let drain_deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let now = Instant::now();
            if now >= drain_deadline {
                let _ = worker.quarantine();
                return Err(SupervisorError::DeadlineExceeded);
            }
            if let Err(error) =
                worker.dispatch_inbound(Some((drain_deadline - now).min(Duration::from_millis(25))))
            {
                let _ = worker.quarantine();
                return Err(error);
            }
            if let Some(extra_frame) = worker.take_dispatched_frame() {
                let extra = IpcEnvelope::parse(&extra_frame).map_err(|error| {
                    SupervisorError::Ipc(format!(
                        "invalid trailing frame after STOP v1 ACK: {error}"
                    ))
                });
                match extra {
                    Ok(envelope) if validate_stop_ack(&envelope, &expectation).is_ok() => {
                        let _ = worker.quarantine();
                        return Err(SupervisorError::Ipc("duplicate STOP v1 ACK".to_owned()));
                    }
                    Ok(_) => {
                        let _ = worker.quarantine();
                        return Err(SupervisorError::Ipc(
                            "unexpected trailing Worker frame after STOP v1 ACK".to_owned(),
                        ));
                    }
                    Err(error) => {
                        let _ = worker.quarantine();
                        return Err(error);
                    }
                }
            }
            if worker.inbound_eof {
                break;
            }
        }
        if let Err(error) = Self::wait_for_process_exit(Duration::from_secs(2), || {
            worker.child.try_wait().map(|exit| exit.is_some())
        }) {
            let _ = worker.quarantine();
            return Err(SupervisorError::Stop(error));
        }
        if let Err(error) = worker.close_io_threads() {
            let _ = worker.quarantine();
            return Err(error);
        }
        worker.last_exit = Some(worker.child.wait().map_err(SupervisorError::Wait)?);
        worker.containment.take();
        worker.stopped = true;
        worker.transition_to(WorkerLifecycleState::Stopped)?;
        // STOP v1 ACK alone is not enough: release only after EOF, bounded
        // process reap, and successful I/O thread joins above.
        worker.serial_leases.clear();
        Ok(status_from(
            id,
            WorkerState::Stopped,
            None,
            worker.restart_count,
            worker.last_exit,
        ))
    }

    pub fn stop_all(&mut self) -> Vec<(String, Result<(), SupervisorError>)> {
        let ids = self.workers.keys().cloned().collect::<Vec<_>>();
        ids.into_iter()
            .map(|id| {
                let result = self.stop(&id).map(|_| ());
                (id, result)
            })
            .collect()
    }

    /// Poll process exit against one monotonic deadline. A successful STOP ACK
    /// is not process termination; EOF-triggered exit is given a bounded grace period.
    fn wait_for_process_exit<F>(timeout: Duration, mut has_exited: F) -> io::Result<()>
    where
        F: FnMut() -> io::Result<bool>,
    {
        let deadline = Instant::now() + timeout;
        loop {
            if has_exited()? {
                return Ok(());
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Worker did not exit before bounded reap deadline",
                ));
            }
            thread::sleep((deadline - now).min(Duration::from_millis(10)));
        }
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

    /// Send one bounded protocol command to an already-running Worker and wait
    /// for its correlated response. Only the non-mutating Discovery command is
    /// exposed here; field writes remain owned by the Command Engine.
    /// Send one bounded, non-mutating protocol command to a RUNNING Worker.
    /// Physical writes are excluded; they require the authorized command path below.
    pub fn request_worker_command(
        &mut self,
        id: &str,
        kind: &str,
        payload: serde_json::Value,
        timeout: Duration,
    ) -> Result<Vec<u8>, SupervisorError> {
        if !is_approved_read_only_worker_command(kind)
            || !payload.is_object()
            || timeout.is_zero()
            || timeout > Duration::from_secs(30)
        {
            return Err(SupervisorError::Ipc(
                "Worker command kind, payload or deadline is outside the approved contract"
                    .to_owned(),
            ));
        }
        self.request_worker_command_inner(id, kind, payload, timeout)
    }

    /// The only typed Worker write dispatch entry. The caller must first reserve
    /// the exact frame in the Station command ledger and pass its sequence.
    #[allow(clippy::too_many_arguments)]
    pub fn request_authorized_bacnet_write(
        &mut self,
        id: &str,
        frame: &CommandDispatchFrame,
        binding: &TrustedCommandBinding,
        reservation_sequence: u64,
        now_monotonic_ns: u64,
        payload: serde_json::Value,
        timeout: Duration,
    ) -> Result<Vec<u8>, SupervisorError> {
        let invalid = || {
            SupervisorError::Ipc(
                "BACnet WriteProperty authorization, reservation or target is invalid".to_owned(),
            )
        };
        if reservation_sequence == 0
            || frame.command_id != frame.correlation_id
            || frame.validate(binding, now_monotonic_ns).is_err()
            || timeout.as_nanos()
                > u128::from(frame.deadline_monotonic_ns.saturating_sub(now_monotonic_ns))
            || frame.worker_id != id
            || timeout.is_zero()
            || timeout > Duration::from_secs(30)
        {
            return Err(invalid());
        }
        let (
            device_instance,
            object_type,
            object_instance,
            property_id,
            array_index,
            priority,
            value,
        ) = match &frame.operation {
            ProtocolWrite::BacnetWriteProperty {
                device_instance,
                object_type,
                object_instance,
                property_id,
                array_index,
                priority,
                value,
            } => {
                let typed = match value {
                    BacnetWriteValue::Null => serde_json::json!({"kind":"null","value":null}),
                    BacnetWriteValue::Boolean(value) => {
                        serde_json::json!({"kind":"boolean","value":value})
                    }
                    BacnetWriteValue::Real(value) => {
                        serde_json::json!({"kind":"real","value":value})
                    }
                    BacnetWriteValue::Unsigned(value) => {
                        serde_json::json!({"kind":"unsigned","value":value})
                    }
                    BacnetWriteValue::Enumerated(value) => {
                        serde_json::json!({"kind":"enumerated","value":value})
                    }
                    BacnetWriteValue::Signed(_) => return Err(invalid()),
                };
                (
                    *device_instance,
                    *object_type,
                    *object_instance,
                    *property_id,
                    *array_index,
                    *priority,
                    typed,
                )
            }
            ProtocolWrite::Modbus { .. } => return Err(invalid()),
        };
        if device_instance > 4_194_302
            || object_instance > 4_194_302
            || !matches!(object_type, 1 | 2 | 4 | 5 | 14 | 19)
            || property_id != 85
            || array_index.is_some()
            || priority != 16
        {
            return Err(invalid());
        }
        let timeout_ms = payload
            .get("timeout_ms")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| (100..=30_000).contains(value))
            .ok_or_else(invalid)?;
        if timeout < Duration::from_millis(timeout_ms) {
            return Err(invalid());
        }
        let expected_payload = serde_json::json!({
            "command_id": frame.command_id,
            "reservation_sequence": reservation_sequence,
            "device_instance": device_instance,
            "object_type": object_type,
            "object_instance": object_instance,
            "property_id": property_id,
            "array_index": u32::MAX,
            "priority": priority,
            "value": value,
            "timeout_ms": timeout_ms
        });
        if payload != expected_payload {
            return Err(invalid());
        }
        let worker = self.workers.get(id).ok_or_else(invalid)?;
        if !worker.started
            || worker.startup_phase != StartupPhase::Complete
            || worker.spec.expected_scope.worker_id != binding.worker_id
            || worker.spec.expected_scope.driver_instance_id != binding.driver_instance_id
            || worker.spec.expected_scope.station_id != binding.station_id
            || worker.generation.value() != binding.generation
            || frame.generation != worker.generation.value()
        {
            return Err(invalid());
        }
        self.request_worker_command_inner(id, "write_point", payload, timeout)
    }

    fn request_worker_command_inner(
        &mut self,
        id: &str,
        kind: &str,
        payload: serde_json::Value,
        timeout: Duration,
    ) -> Result<Vec<u8>, SupervisorError> {
        let (scope, generation, sequence) = {
            let worker = self
                .workers
                .get(id)
                .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
            if !worker.started || worker.startup_phase != StartupPhase::Complete {
                return Err(SupervisorError::Ipc(
                    "protocol command requires an authenticated RUNNING Worker".to_owned(),
                ));
            }
            let sequence = worker.outbound_sequence.checked_add(1).ok_or_else(|| {
                SupervisorError::Ipc("Worker outbound sequence is exhausted".to_owned())
            })?;
            (
                worker.spec.expected_scope.clone(),
                worker.generation.value(),
                sequence,
            )
        };
        let sent_at = utc_rfc3339_now();
        let message_id = deterministic_uuid(&format!(
            "worker-command:{id}:{generation}:{sequence}:{}:{}",
            sent_at, self.supervisor_epoch
        ));
        let body = serde_json::to_vec(&serde_json::json!({
            "contract": "avic.driver.ipc",
            "version": 1,
            "message_id": message_id,
            "kind": kind,
            "installation_id": scope.installation_id,
            "project_id": scope.project_id,
            "station_id": scope.station_id,
            "driver_instance_id": scope.driver_instance_id,
            "worker_id": scope.worker_id,
            "generation": generation,
            "sequence": sequence,
            "sent_at": sent_at,
            "correlation_id": null,
            "payload": payload
        }))
        .map_err(|error| {
            SupervisorError::Ipc(format!("Worker command serialization failed: {error}"))
        })?;
        self.send_frame_with_timeout(id, &body, timeout)?;
        // The lifecycle dispatcher validates startup replies before commands run.
        // Its mailbox can still contain those already-consumed replies, so drain
        // only exact correlations accepted by that state machine.
        if let Some(worker) = self.workers.get_mut(id) {
            worker.inbound_mailbox.retain(|frame| {
                let Ok(envelope) = IpcEnvelope::parse(frame) else {
                    return true;
                };
                let is_completed_startup_reply =
                    envelope.correlation_id.as_ref().is_some_and(|correlation| {
                        worker.completed_startup_correlations.contains(correlation)
                    }) && matches!(envelope.kind.as_str(), "ready" | "configured" | "status");
                !is_completed_startup_reply
            });
            worker.inbound_mailbox_bytes = worker.inbound_mailbox.iter().map(Vec::len).sum();
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(SupervisorError::DeadlineExceeded);
            }
            let poll_timeout = remaining.min(Duration::from_millis(100));
            match self.receive_frame(id, poll_timeout)? {
                Some(frame) => {
                    let response = IpcEnvelope::parse(&frame).map_err(SupervisorError::Ipc)?;
                    if response.correlation_id.as_deref() == Some(message_id.as_str()) {
                        return Ok(frame);
                    }
                    // A lifecycle reply can still be queued in the raw reader after
                    // startup validation. Ignore only exact correlations already
                    // accepted by the startup state machine.
                    let is_completed_startup_reply = self.workers.get(id).is_some_and(|worker| {
                        response.correlation_id.as_ref().is_some_and(|correlation| {
                            worker.completed_startup_correlations.contains(correlation)
                        }) && matches!(response.kind.as_str(), "ready" | "configured" | "status")
                    });
                    if is_completed_startup_reply || response.kind == "heartbeat_ack" {
                        continue;
                    }
                    return Err(SupervisorError::Ipc(format!(
                        "Worker returned unexpected frame while {kind} was outstanding: kind={}, message_id={}, correlation_id={:?}, expected_correlation_id={}, startup_phase={:?}, startup_correlation_id={:?}",
                        response.kind,
                        response.message_id,
                        response.correlation_id,
                        message_id,
                        self.workers.get(id).map(|worker| worker.startup_phase),
                        self.workers.get(id).and_then(|worker| worker.startup_correlation_id.clone())
                    )));
                }
                None => {
                    let events = self.watchdog_tick();
                    if events
                        .iter()
                        .any(|event| event.worker_id == id && event.action == WatchdogAction::Fault)
                    {
                        return Err(SupervisorError::Ipc(
                            "Worker watchdog reported a fault during Discovery".to_owned(),
                        ));
                    }
                }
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
    pub fn runtime_process_identity(&self, id: &str) -> Result<ProcessIdentity, SupervisorError> {
        let worker = self
            .workers
            .get(id)
            .ok_or_else(|| SupervisorError::UnknownWorker(id.to_owned()))?;
        if worker.lifecycle_state() != WorkerLifecycleState::Ready || !worker.started {
            return Err(SupervisorError::HandshakeRejected(
                "process identity is available only after Worker READY".to_owned(),
            ));
        }
        let identity = worker
            .child
            .process_identity()
            .map_err(SupervisorError::Wait)?;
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
        runtime: &crate::station_runtime::StationRuntime,
        now_monotonic_ms: u64,
    ) -> Vec<WatchdogEvent> {
        let mut events = self.watchdog_tick();
        for (worker_id, result) in manager.reconcile_from_runtime(runtime, now_monotonic_ms) {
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
        // Fence the telemetry endpoint before requesting process shutdown.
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
        // Close admission for every Worker before beginning any STOP handshake.
        manager.deactivate_all();
        self.stop_all()
    }

    /// Run the normal watchdog cycle and reconcile Windows Named Pipe
    /// endpoints against the Supervisor-owned READY PID and generation.
    #[cfg(windows)]
    pub fn watchdog_tick_with_worker_named_pipe_data_plane(
        &mut self,
        manager: &mut crate::worker_named_pipe::WorkerNamedPipeEndpointManager,
        runtime: &crate::station_runtime::StationRuntime,
        now_monotonic_ms: u64,
    ) -> Vec<WatchdogEvent> {
        let mut events = self.watchdog_tick();
        for (worker_id, result) in manager.reconcile_from_runtime(runtime, now_monotonic_ms) {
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
            // Quarantined workers have already crossed the STOP fence; retry
            // containment/reap rather than letting the stopped flag bypass it.
            let cleanup = if worker.lifecycle_state == WorkerLifecycleState::Quarantined {
                worker.quarantine()
            } else {
                worker.stop()
            };
            if cleanup.is_ok() {
                // Both paths have confirmed process exit and joined I/O.
                worker.serial_leases.clear();
            } else {
                // A failed final cleanup must not release any port while the
                // process state is uncertain. Leak every OS handle until this
                // Supervisor process exits; never hand one to another Worker.
                for lease in worker.serial_leases.drain(..) {
                    std::mem::forget(lease);
                }
            }
        }
        // Spawn failures without a ManagedWorker record are also fail-closed:
        // no owner remains that could prove a safe release.
        for lease in self.quarantined_serial_leases.drain(..) {
            std::mem::forget(lease);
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
    fn bounded_reap_waits_for_delayed_exit_and_times_out() {
        let mut observations = 0usize;
        let result = WorkerSupervisor::wait_for_process_exit(Duration::from_millis(100), || {
            observations += 1;
            Ok(observations >= 3)
        });
        assert!(result.is_ok());
        assert_eq!(observations, 3);

        let started = Instant::now();
        let result =
            WorkerSupervisor::wait_for_process_exit(Duration::from_millis(25), || Ok(false));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn deferred_serial_start_hands_off_fd_and_retains_lease_until_reap() {
        use std::ffi::CStr;
        use std::os::fd::FromRawFd;

        let master_fd =
            unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
        assert!(master_fd >= 0);
        let _master = unsafe { std::fs::File::from_raw_fd(master_fd) };
        assert_eq!(unsafe { libc::grantpt(master_fd) }, 0);
        assert_eq!(unsafe { libc::unlockpt(master_fd) }, 0);
        let slave_name = unsafe { libc::ptsname(master_fd) };
        assert!(!slave_name.is_null());
        let endpoint = unsafe { CStr::from_ptr(slave_name) }
            .to_str()
            .unwrap()
            .to_owned();

        let mut spec = fixture_spec("deferred-serial-handoff", true);
        spec.executable = PathBuf::from("/bin/sh");
        spec.expected_executable_sha256 = {
            let bytes = std::fs::read(&spec.executable).unwrap();
            format!("{:x}", Sha256::digest(bytes))
        };
        // The fixture identity is cryptographically bound to the executable
        // digest as well as the WorkerSpec launch policy.
        spec.expected_identity.executable_sha256 = spec.expected_executable_sha256.clone();
        spec.args = vec![
            "-c".into(),
            "test \"$AVIC_WORKER_SERIAL_FD\" = 198 && test -t 198 && sleep 10".into(),
        ];

        let mut supervisor = WorkerSupervisor::new();
        supervisor
            .start_deferred_with_serial_endpoint(spec, &endpoint)
            .expect("deferred serial Worker must inherit Supervisor's open PTY handle");

        let second_open = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&endpoint);
        if unsafe { libc::geteuid() } == 0 {
            // CAP_SYS_ADMIN is explicitly allowed to bypass Linux TIOCEXCL.
            // This CI run is uid=0; the Supervisor still retains the lease FD
            // and transfers it to the Worker until confirmed process reap.
            drop(second_open);
        } else {
            assert!(
                second_open.is_err(),
                "the Supervisor lease must exclude another serial opener while Worker is alive"
            );
        }

        supervisor
            .stop("deferred-serial-handoff")
            .expect("Worker must be reaped before releasing the serial lease");
        let reopened = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&endpoint);
        assert!(
            reopened.is_ok(),
            "serial exclusivity must be released after confirmed Worker reap"
        );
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
        let test_worker = crate::host_generation_ledger::test_worker_path();
        let test_worker_sha256 = format!(
            "{:x}",
            Sha256::digest(std::fs::read(&test_worker).expect("read test Worker"))
        );
        spec.executable = test_worker;
        spec.expected_executable_sha256 = test_worker_sha256.clone();
        spec.expected_identity.executable_sha256 = test_worker_sha256;
        spec.expected_identity.capabilities = ["test.lifecycle".to_owned()].into_iter().collect();
        spec.args.clear();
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

    #[cfg(target_os = "linux")]
    #[test]
    fn supervisor_retains_and_releases_all_serial_leases_as_one_worker_set() {
        use std::os::fd::FromRawFd;

        fn pty_endpoint() -> (File, String) {
            let fd = unsafe {
                libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC)
            };
            assert!(
                fd >= 0,
                "posix_openpt failed: {}",
                io::Error::last_os_error()
            );
            let master = unsafe { File::from_raw_fd(fd) };
            assert_eq!(unsafe { libc::grantpt(fd) }, 0);
            assert_eq!(unsafe { libc::unlockpt(fd) }, 0);
            let name = unsafe { libc::ptsname(fd) };
            assert!(!name.is_null());
            let endpoint = unsafe { std::ffi::CStr::from_ptr(name) }
                .to_str()
                .unwrap()
                .to_owned();
            (master, endpoint)
        }

        let (_master_a, endpoint_a) = pty_endpoint();
        let (_master_b, endpoint_b) = pty_endpoint();
        let endpoints = vec![endpoint_a.clone(), endpoint_b.clone()];
        let mut supervisor = WorkerSupervisor::new();
        let spec = fixture_spec("multi-port-lease-owner", true);
        supervisor
            .start_with_serial_endpoints(spec, &endpoints)
            .unwrap();
        assert_eq!(
            supervisor.workers["multi-port-lease-owner"].serial_leases.len(),
            2,
            "both port leases must remain owned by the same ManagedWorker"
        );
        supervisor.stop("multi-port-lease-owner").unwrap();
        assert!(
            supervisor.workers["multi-port-lease-owner"].serial_leases.is_empty(),
            "leases may be released only after process reap and I/O cleanup"
        );

        let mut duplicate_supervisor = WorkerSupervisor::new();
        let duplicate_spec = fixture_spec("duplicate-multi-port-lease", true);
        assert!(matches!(
            duplicate_supervisor.start_with_serial_endpoints(
                duplicate_spec,
                &[endpoint_a.clone(), endpoint_a]
            ),
            Err(SupervisorError::Ipc(_))
        ));
        assert_eq!(duplicate_supervisor.worker_count(), 0);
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
        // This fixture uses /bin/sleep rather than a STOP v1 protocol peer;
        // keep this startup-state test scoped to startup and use the explicit
        // STOP v1 integration test for graceful production shutdown.
        supervisor
            .workers
            .get_mut("staged-startup")
            .unwrap()
            .stop()
            .unwrap();
    }
    #[test]
    fn verified_artifact_launch_gate_rejects_stale_manifest_and_foreign_worker() {
        let spec = fixture_spec("verified-artifact-gate", true);
        let identity = crate::host_control::VerifiedStationArtifactIdentity {
            installation_id: spec.expected_scope.installation_id.clone(),
            project_id: spec.expected_scope.project_id.clone(),
            station_id: spec.expected_scope.station_id.clone(),
            driver_instance_id: spec.expected_scope.driver_instance_id.clone(),
            artifact_id: "manifest-current".into(),
            generation: 22,
        };
        assert_eq!(
            validate_verified_artifact_worker_admission(&identity, "manifest-current", 22, &spec),
            Ok(())
        );
        assert_eq!(
            validate_verified_artifact_worker_admission(&identity, "manifest-old", 22, &spec),
            Err("verified_artifact_identity_or_generation_mismatch")
        );
        assert_eq!(
            validate_verified_artifact_worker_admission(&identity, "manifest-current", 21, &spec),
            Err("verified_artifact_identity_or_generation_mismatch")
        );
        let mut foreign = spec.clone();
        foreign.expected_scope.driver_instance_id = "foreign-driver".into();
        assert_eq!(
            validate_verified_artifact_worker_admission(
                &identity,
                "manifest-current",
                22,
                &foreign
            ),
            Err("worker_scope_does_not_match_verified_identity")
        );
    }

    #[test]
    fn deployment_worker_admission_requires_exact_staged_identity_and_scope() {
        let mut spec = fixture_spec("admission-worker", true);
        spec.expected_scope.installation_id = "install-a".into();
        spec.expected_scope.project_id = "project-a".into();
        spec.expected_scope.station_id = "station-a".into();
        spec.expected_scope.driver_instance_id = "driver-a".into();
        let identity = crate::host_control::VerifiedStationArtifactIdentity {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "driver-a".into(),
            artifact_id: "manifest-a".into(),
            generation: 12,
        };
        let staged = crate::station_deployment_envelope::StationDeploymentRecord {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            generation: 12,
            envelope_id: "avdep-test".into(),
            phase: crate::station_deployment_envelope::StationDeploymentPhase::Staged,
        };
        assert_eq!(
            validate_staged_worker_admission(&staged, &identity, &spec),
            Ok(())
        );

        let mut stale_identity = identity.clone();
        stale_identity.generation = 11;
        assert_eq!(
            validate_staged_worker_admission(&staged, &stale_identity, &spec),
            Err("verified_identity_does_not_match_staged_generation")
        );

        let mut wrong_worker = spec.clone();
        wrong_worker.expected_scope.driver_instance_id = "other-driver".into();
        assert_eq!(
            validate_staged_worker_admission(&staged, &identity, &wrong_worker),
            Err("worker_scope_does_not_match_verified_identity")
        );

        let mut activated = staged.clone();
        activated.phase = crate::station_deployment_envelope::StationDeploymentPhase::Activated;
        assert_eq!(
            validate_staged_worker_admission(&activated, &identity, &spec),
            Err("deployment_not_staged")
        );
    }

    #[test]
    fn deferred_start_holds_authenticated_ready_until_runtime_provisioning() {
        let mut supervisor = WorkerSupervisor::new();
        let mut spec = fixture_spec("deferred-ready-barrier", true);
        spec.initial_config = Some(serde_json::json!({"protocol":"bacnet-ip","placeholder":true}));
        supervisor.start_deferred(spec.clone()).unwrap();

        // The pause barrier must already be present when start_deferred returns,
        // before the authenticated READY frame can arrive from a fast Worker.
        assert!(supervisor.workers["deferred-ready-barrier"].startup_paused_after_ready);
        assert_eq!(
            supervisor.workers["deferred-ready-barrier"].startup_phase,
            StartupPhase::AwaitInitialize
        );

        let init_correlation = supervisor.workers["deferred-ready-barrier"]
            .startup_correlation_id
            .clone()
            .unwrap();
        let ready = ready_test_frame(
            &spec,
            1,
            1,
            &init_correlation,
            serde_json::json!({
                "driver_id": spec.expected_identity.driver_id,
                "package_version": spec.expected_identity.package_version,
                "ipc_contract_version": spec.expected_identity.ipc_contract_version,
                "capabilities": spec.expected_identity.capabilities,
            }),
        );
        supervisor
            .workers
            .get_mut("deferred-ready-barrier")
            .unwrap()
            .accept_inbound_frame(&ready)
            .unwrap();

        // Watchdog must not configure the Worker before Runtime provisioning.
        supervisor.watchdog_tick();
        assert_eq!(
            supervisor.workers["deferred-ready-barrier"].startup_phase,
            StartupPhase::NeedConfigure
        );
        assert!(supervisor.workers["deferred-ready-barrier"].startup_paused_after_ready);

        let injected = serde_json::json!({
            "protocol":"bacnet-ip",
            "data_plane":{"endpoint":"runtime-owned-endpoint"},
            "point_bindings":[{"object_type":0,"object_instance":1,"property_id":85,"point_id":"AI-1"}]
        });
        supervisor
            .inject_config_before_configure("deferred-ready-barrier", injected.clone())
            .unwrap();
        assert_eq!(
            supervisor.workers["deferred-ready-barrier"]
                .spec
                .initial_config,
            Some(injected)
        );
        supervisor.resume_startup("deferred-ready-barrier").unwrap();
        assert_eq!(
            supervisor.workers["deferred-ready-barrier"].startup_phase,
            StartupPhase::AwaitConfigure
        );

        // Test fixture is not a STOP-v1 peer; keep cleanup scoped to process reaping.
        supervisor
            .workers
            .get_mut("deferred-ready-barrier")
            .unwrap()
            .stop()
            .unwrap();
    }
}

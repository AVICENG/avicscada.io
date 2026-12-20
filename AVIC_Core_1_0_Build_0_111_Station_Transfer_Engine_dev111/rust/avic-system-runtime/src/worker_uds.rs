//! Linux per-Worker Unix-domain socket transport for Worker Data Plane v1.
//!
//! Each Worker receives a dedicated socket path and an expected OS process
//! identity. The frame's worker_id is checked against the endpoint binding,
//! but never treated as OS authentication. This transport carries telemetry
//! contract frames only; it does not dispatch commands or OWN operations.

use crate::driver_admission::DriverAdmissionApproval;
use crate::host_control::{DataPlaneEndpointLease, DataPlaneEndpointManager};
use crate::station_control_service::StationRuntimeControlClient;
use crate::station_runtime::StationRuntime;
use crate::worker_contract::{
    validate_worker_frame, WorkerFrameError, WorkerFrameHeader, WorkerFrameKind,
    WORKER_HEADER_SIZE, WORKER_MAX_PAYLOAD_BYTES,
};
use crate::worker_ingress::{
    EndpointArmError, EndpointArmState, EndpointBindingIdentity, TrustedWorkerIngressBinding,
    WorkerIngressError, WorkerIngressHub, WorkerPoint,
};
use crate::worker_payload::{decode_telemetry_batch, WorkerPayloadError};
use crate::worker_registry::PreparedWorkerInstance;
use crate::worker_session::{
    SequenceAcceptance, WorkerSequenceDiagnostics, WorkerSessionError, WorkerSessionGuard,
};
#[cfg(test)]
use crate::{WorkerLifecycleState, WorkerRuntimeBinding};
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// A service-owned private directory from which all Worker UDS paths are derived.
/// The caller supplies the expected service UID from trusted startup configuration;
/// no path or UID may be taken from a Host Control IPC request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerUdsRuntimeDirectory {
    path: PathBuf,
    owner_uid: u32,
}

impl WorkerUdsRuntimeDirectory {
    pub fn open(path: impl AsRef<Path>, owner_uid: u32) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let requested = path.as_ref();
        if !requested.is_absolute()
            || requested
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "runtime directory must be an absolute normalized path",
            ));
        }
        let link_metadata = fs::symlink_metadata(requested)?;
        if link_metadata.file_type().is_symlink() || !link_metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "runtime directory must be a real directory",
            ));
        }
        let canonical = fs::canonicalize(requested)?;
        if canonical != requested {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "runtime directory path is not canonical",
            ));
        }
        let metadata = fs::metadata(&canonical)?;
        if metadata.uid() != owner_uid || metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "runtime directory owner or permissions are unsafe",
            ));
        }
        Ok(Self {
            path: canonical,
            owner_uid,
        })
    }

    pub fn endpoint_path(&self, worker_id: &str) -> Result<PathBuf, WorkerUdsError> {
        use std::os::unix::ffi::OsStrExt;
        if !valid_worker_id(worker_id) {
            return Err(WorkerUdsError::InvalidWorkerId);
        }
        let path = self.path.join(format!("{worker_id}.sock"));
        if path.as_os_str().as_bytes().len() > 100 {
            return Err(WorkerUdsError::InvalidSocketPath);
        }
        Ok(path)
    }

    pub fn owner_uid(&self) -> u32 {
        self.owner_uid
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerIdentity {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
}

/// Read effective UID/GID from procfs only while the PID is pinned to the
/// Supervisor-measured start token. Recheck after the read to close PID reuse.
fn verified_worker_peer_identity(
    identity: &crate::control_sync::ProcessIdentity,
) -> io::Result<PeerIdentity> {
    if !crate::process_host::verify_process_identity(identity)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Worker process identity mismatch",
        ));
    }
    let status = fs::read_to_string(format!("/proc/{}/status", identity.pid))?;
    let mut uid = None;
    let mut gid = None;
    for line in status.lines() {
        if let Some(value) = line.strip_prefix("Uid:") {
            uid = value
                .split_whitespace()
                .nth(1)
                .and_then(|value| value.parse::<u32>().ok());
        } else if let Some(value) = line.strip_prefix("Gid:") {
            gid = value
                .split_whitespace()
                .nth(1)
                .and_then(|value| value.parse::<u32>().ok());
        }
    }
    if !crate::process_host::verify_process_identity(identity)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Worker process identity changed during credential query",
        ));
    }
    Ok(PeerIdentity {
        pid: identity.pid,
        uid: uid.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Worker effective UID unavailable",
            )
        })?,
        gid: gid.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Worker effective GID unavailable",
            )
        })?,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerUdsError {
    InvalidWorkerId,
    InvalidSourceId,
    InvalidTimeout,
    SocketPathExists,
    InvalidSocketPath,
    EndpointStillActive,
    UnsupportedFrameKind,
    NotTelemetryBatch,
    WorkerNotReady,
    BindingNotAdmitted,
    UnknownWorker(String),
    DuplicateWorker(String),
    AcceptTimeout,
    Io(String),
    PeerCredentialsUnavailable,
    PeerIdentityMismatch {
        expected: PeerIdentity,
        actual: PeerIdentity,
    },
    WorkerIdMismatch {
        expected: String,
        actual: String,
    },
    Frame(WorkerFrameError),
    Session(WorkerSessionError),
    Payload(WorkerPayloadError),
    Ingress(WorkerIngressError),
    RuntimeOwnerRejected,
    EndpointArm(EndpointArmError),
    BacnetServerRpc(String),
    /// A previously committed BACnet RPC sequence was replayed. The request is
    /// rejected rather than executing a Station write a second time; response
    /// replay caching is a separate future enhancement.
    DuplicateBacnetServerRequest,
}

impl From<io::Error> for WorkerUdsError {
    fn from(value: io::Error) -> Self {
        Self::Io(value.to_string())
    }
}

impl From<WorkerFrameError> for WorkerUdsError {
    fn from(value: WorkerFrameError) -> Self {
        Self::Frame(value)
    }
}

pub struct WorkerUdsEndpoint {
    worker_id: String,
    source_id: String,
    path: PathBuf,
    listener: UnixListener,
    expected_peer: PeerIdentity,
    io_timeout: Duration,
    session_guard: Mutex<WorkerSessionGuard>,
    receive_lock: Mutex<()>,
}

impl WorkerUdsEndpoint {
    /// Bind one dedicated endpoint for one trusted Worker process.
    /// The caller must place the socket in a private runtime directory and
    /// provision directory permissions before binding.
    pub fn bind(
        path: impl AsRef<Path>,
        worker_id: impl Into<String>,
        source_id: impl Into<String>,
        expected_peer: PeerIdentity,
        expected_generation: u64,
        io_timeout: Duration,
    ) -> Result<Self, WorkerUdsError> {
        let worker_id = worker_id.into();
        let source_id = source_id.into();
        if source_id.trim().is_empty() || source_id.len() > 128 {
            return Err(WorkerUdsError::InvalidSourceId);
        }
        let session_guard = WorkerSessionGuard::new(worker_id.clone(), expected_generation)
            .map_err(WorkerUdsError::Session)?;
        if !valid_worker_id(&worker_id) {
            return Err(WorkerUdsError::InvalidWorkerId);
        }
        if io_timeout.is_zero() || io_timeout > Duration::from_secs(60) {
            return Err(WorkerUdsError::InvalidTimeout);
        }
        let path = path.as_ref().to_path_buf();
        use std::os::unix::ffi::OsStrExt;
        if !path.is_absolute() || path.as_os_str().as_bytes().len() > 100 {
            return Err(WorkerUdsError::InvalidSocketPath);
        }
        let parent = path
            .parent()
            .ok_or_else(|| WorkerUdsError::Io("socket parent directory missing".into()))?;
        let parent_meta = fs::symlink_metadata(parent)?;
        use std::os::unix::fs::MetadataExt;
        if !parent_meta.file_type().is_dir()
            || parent_meta.uid() != unsafe { libc::geteuid() }
            || parent_meta.mode() & 0o077 != 0
        {
            return Err(WorkerUdsError::Io(
                "socket parent must be a Host-owned private directory (mode 0700 or stricter)"
                    .into(),
            ));
        }
        if fs::symlink_metadata(&path).is_ok() {
            return Err(WorkerUdsError::SocketPathExists);
        }
        let listener = UnixListener::bind(&path)?;
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) {
            drop(listener);
            let _ = fs::remove_file(&path);
            return Err(WorkerUdsError::Io(error.to_string()));
        }
        if let Err(error) = listener.set_nonblocking(true) {
            drop(listener);
            let _ = fs::remove_file(&path);
            return Err(WorkerUdsError::Io(error.to_string()));
        }
        Ok(Self {
            worker_id,
            source_id,
            path,
            listener,
            expected_peer,
            io_timeout,
            session_guard: Mutex::new(session_guard),
            receive_lock: Mutex::new(()),
        })
    }

    /// Accept one connection, authenticate kernel-reported peer credentials,
    /// read exactly one bounded frame and validate its Worker binding.
    #[cfg(test)]
    fn receive_one(
        &self,
    ) -> Result<(PeerIdentity, WorkerFrameHeader, SequenceAcceptance, Vec<u8>), WorkerUdsError>
    {
        let _serial = self
            .receive_lock
            .lock()
            .map_err(|_| WorkerUdsError::Io("Worker receive lock poisoned".into()))?;
        let (stream, peer, header, acceptance, frame) = self.receive_one_unlocked()?;
        drop(stream);
        self.commit_sequence(&header, &frame[WORKER_HEADER_SIZE..])?;
        Ok((peer, header, acceptance, frame))
    }

    fn receive_one_unlocked(
        &self,
    ) -> Result<
        (
            UnixStream,
            PeerIdentity,
            WorkerFrameHeader,
            SequenceAcceptance,
            Vec<u8>,
        ),
        WorkerUdsError,
    > {
        let deadline = std::time::Instant::now() + self.io_timeout;
        let (mut stream, _) = loop {
            match self.listener.accept() {
                Ok(connection) => break connection,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        return Err(WorkerUdsError::AcceptTimeout);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(WorkerUdsError::Io(error.to_string())),
            }
        };
        stream.set_read_timeout(Some(self.io_timeout))?;
        let actual = peer_identity(&stream)?;
        if actual != self.expected_peer {
            return Err(WorkerUdsError::PeerIdentityMismatch {
                expected: self.expected_peer,
                actual,
            });
        }
        let mut header = vec![0u8; WORKER_HEADER_SIZE];
        stream.read_exact(&mut header)?;
        let payload_len =
            u32::from_be_bytes(header[16..20].try_into().expect("fixed header")) as usize;
        if payload_len > WORKER_MAX_PAYLOAD_BYTES {
            return Err(WorkerUdsError::Frame(WorkerFrameError::PayloadTooLarge(
                payload_len as u32,
            )));
        }
        let mut frame = header;
        frame.resize(WORKER_HEADER_SIZE + payload_len, 0);
        stream.read_exact(&mut frame[WORKER_HEADER_SIZE..])?;
        let parsed = validate_worker_frame(&frame)?;
        if parsed.worker_id != self.worker_id {
            return Err(WorkerUdsError::WorkerIdMismatch {
                expected: self.worker_id.clone(),
                actual: parsed.worker_id,
            });
        }
        if !matches!(
            parsed.kind,
            WorkerFrameKind::TelemetryBatch | WorkerFrameKind::BacnetServerRequest
        ) {
            return Err(WorkerUdsError::UnsupportedFrameKind);
        }
        let acceptance = self
            .session_guard
            .lock()
            .map_err(|_| WorkerUdsError::Io("Worker session guard poisoned".into()))?
            .preview_with_payload(&parsed, &frame[WORKER_HEADER_SIZE..])
            .map_err(WorkerUdsError::Session)?;
        Ok((stream, actual, parsed, acceptance, frame))
    }

    /// Production admission path: an opaque binding issued by Station
    /// Runtime is revalidated before duplicate ACK or new-batch admission.
    /// Runtime publication performs a second independent binding/lease check.
    pub fn receive_and_enqueue_trusted(
        &self,
        hub: &mut WorkerIngressHub,
        runtime: &mut StationRuntime,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
    ) -> Result<(PeerIdentity, WorkerFrameHeader, SequenceAcceptance, usize), WorkerUdsError> {
        let _serial = self
            .receive_lock
            .lock()
            .map_err(|_| WorkerUdsError::Io("Worker receive lock poisoned".into()))?;
        let (mut stream, peer, header, sequence, frame) = self.receive_one_unlocked()?;
        if binding.worker_id() != self.worker_id
            || binding.generation() != header.station_generation
            || binding.process_identity().pid != peer.pid
            || !crate::process_host::verify_process_start_token(binding.process_identity())
                .unwrap_or(false)
            || !runtime.validate_worker_ingress_binding(binding, now_monotonic_ms)
        {
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        if sequence.duplicate {
            // Duplicate ACK is safe only after current lease/revoke validation.
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Ack, 0)?;
            return Ok((peer, header, sequence, 0));
        }
        let decoded = match decode_telemetry_batch(
            &frame[WORKER_HEADER_SIZE..],
            &self.source_id,
            header.station_generation,
            receive_timestamp_ns,
            server_timestamp_ns,
        ) {
            Ok(value) => value,
            Err(error) => {
                self.write_delivery_reply(
                                &mut stream,
                                &header,
                                WorkerFrameKind::Nack,
                                2,
                            )?;
                return Err(WorkerUdsError::Payload(error));
            }
        };
        let count = decoded.len();
        let items = decoded
            .into_iter()
            .map(|(point_id, point)| WorkerPoint { point_id, point })
            .collect();
        if let Err(error) = hub.enqueue_trusted_batch(binding, items) {
            self.write_delivery_reply(
                &mut stream,
                &header,
                WorkerFrameKind::Nack,
                ingress_nack_code(&error),
            )?;
            return Err(WorkerUdsError::Ingress(error));
        }
        self.commit_sequence(&header, &frame[WORKER_HEADER_SIZE..])?;
        self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Ack, 0)?;
        Ok((peer, header, sequence, count))
    }

    /// Receive one authenticated BACnet server APDU request and return its
    /// correlated Rust decision on the same connection. The dispatcher is
    /// expected to submit the request to the Station Runtime owner; it must
    /// return ACK only after any write and audit have been durably committed.
    pub fn receive_bacnet_server_rpc_and_respond<F>(
        &self,
        client: &StationRuntimeControlClient,
        expected_identity: &EndpointBindingIdentity,
        owner_timeout: Duration,
        dispatch: F,
    ) -> Result<(PeerIdentity, WorkerFrameHeader), WorkerUdsError>
    where
        F: FnOnce(
            &crate::bacnet_server_rpc::BacnetServerRpcRequest,
            &TrustedWorkerIngressBinding,
        )
            -> Result<crate::bacnet_server_rpc::BacnetServerRpcResponse, WorkerUdsError>,
    {
        let _serial = self
            .receive_lock
            .lock()
            .map_err(|_| WorkerUdsError::Io("Worker receive lock poisoned".into()))?;
        let (mut stream, peer, header, sequence, frame) = self.receive_one_unlocked()?;
        if header.kind != WorkerFrameKind::BacnetServerRequest {
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 4)?;
            return Err(WorkerUdsError::UnsupportedFrameKind);
        }
        // Unlike telemetry, a BACnet request can mutate Station state. A
        // duplicate frame must never be dispatched again: if its earlier
        // response was lost, fail closed until a bounded response cache exists.
        if sequence.duplicate {
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 5)?;
            return Err(WorkerUdsError::DuplicateBacnetServerRequest);
        }
        let binding = match client.active_ingress_binding(&self.worker_id, owner_timeout) {
            Ok(Some(binding)) => binding,
            _ => {
                self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
                return Err(WorkerUdsError::BindingNotAdmitted);
            }
        };
        if binding.endpoint_identity() != *expected_identity
            || binding.worker_id() != self.worker_id
            || binding.generation() != header.station_generation
            || binding.process_identity().pid != peer.pid
            || !crate::process_host::verify_process_start_token(binding.process_identity())
                .unwrap_or(false)
        {
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        let request: crate::bacnet_server_rpc::BacnetServerRpcRequest =
            serde_json::from_slice(&frame[WORKER_HEADER_SIZE..])
                .map_err(|error| WorkerUdsError::BacnetServerRpc(error.to_string()))?;
        request
            .validate()
            .map_err(|error| WorkerUdsError::BacnetServerRpc(format!("{error:?}")))?;
        if request.station_generation != header.station_generation
            || request.worker_epoch != binding.epoch()
        {
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        let response = dispatch(&request, &binding)?;
        response
            .validate_for(&request)
            .map_err(|error| WorkerUdsError::BacnetServerRpc(format!("{error:?}")))?;
        let payload = serde_json::to_vec(&response)
            .map_err(|error| WorkerUdsError::BacnetServerRpc(error.to_string()))?;
        if payload.len() > WORKER_MAX_PAYLOAD_BYTES {
            return Err(WorkerUdsError::BacnetServerRpc(
                "response payload exceeds Worker frame limit".into(),
            ));
        }
        let mut reply = vec![0u8; WORKER_HEADER_SIZE + payload.len()];
        reply[0..4].copy_from_slice(&crate::worker_contract::WORKER_FRAME_MAGIC.to_be_bytes());
        reply[4..6].copy_from_slice(&crate::worker_contract::WORKER_PROTOCOL_MAJOR.to_be_bytes());
        reply[6..8].copy_from_slice(&crate::worker_contract::WORKER_PROTOCOL_MINOR.to_be_bytes());
        reply[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
        reply[10..12]
            .copy_from_slice(&(WorkerFrameKind::BacnetServerResponse as u16).to_be_bytes());
        reply[16..20].copy_from_slice(&(payload.len() as u32).to_be_bytes());
        reply[20..20 + header.worker_id.len()].copy_from_slice(header.worker_id.as_bytes());
        reply[84..92].copy_from_slice(&header.station_generation.to_be_bytes());
        reply[92..100].copy_from_slice(&header.sequence.to_be_bytes());
        reply[100..108].copy_from_slice(&header.correlation_id.to_be_bytes());
        reply[WORKER_HEADER_SIZE..].copy_from_slice(&payload);
        validate_worker_frame(&reply)?;
        self.commit_sequence(&header, &frame[WORKER_HEADER_SIZE..])?;
        stream.set_write_timeout(Some(self.io_timeout))?;
        stream.write_all(&reply)?;
        Ok((peer, header))
    }

    /// Single receive pump for the shared Worker channel. It multiplexes
    /// telemetry batches and BACnet server RPC on the same authenticated
    /// connection so neither message class can steal the other's frames.
    pub fn receive_and_dispatch(
        &self,
        client: &StationRuntimeControlClient,
        expected_identity: &EndpointBindingIdentity,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
        owner_timeout: Duration,
    ) -> Result<(PeerIdentity, WorkerFrameHeader, usize), WorkerUdsError> {
        let _serial = self
            .receive_lock
            .lock()
            .map_err(|_| WorkerUdsError::Io("Worker receive lock poisoned".into()))?;
        let (mut stream, peer, header, sequence, frame) = self.receive_one_unlocked()?;
        let binding = match client.active_ingress_binding(&self.worker_id, owner_timeout) {
            Ok(Some(binding)) => binding,
            _ => {
                self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
                return Err(WorkerUdsError::BindingNotAdmitted);
            }
        };
        if binding.endpoint_identity() != *expected_identity
            || binding.worker_id() != self.worker_id
            || binding.generation() != header.station_generation
            || binding.process_identity().pid != peer.pid
            || !crate::process_host::verify_process_start_token(binding.process_identity())
                .unwrap_or(false)
        {
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        match header.kind {
            WorkerFrameKind::TelemetryBatch => {
                if sequence.duplicate {
                    self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Ack, 0)?;
                    return Ok((peer, header, 0));
                }
                let decoded = match decode_telemetry_batch(
                    &frame[WORKER_HEADER_SIZE..],
                    &self.source_id,
                    header.station_generation,
                    receive_timestamp_ns,
                    server_timestamp_ns,
                ) {
                    Ok(value) => value,
                    Err(error) => {
                        self.write_delivery_reply(
                                &mut stream,
                                &header,
                                WorkerFrameKind::Nack,
                                2,
                            )?;
                        return Err(WorkerUdsError::Payload(error));
                    }
                };
                let count = decoded.len();
                let items = decoded
                    .into_iter()
                    .map(|(point_id, point)| WorkerPoint { point_id, point })
                    .collect();
                if client
                    .enqueue_authenticated_batch(
                        &self.worker_id,
                        binding.clone(),
                        items,
                        owner_timeout,
                    )
                    .is_err()
                {
                    self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
                    return Err(WorkerUdsError::RuntimeOwnerRejected);
                }
                self.commit_sequence(&header, &frame[WORKER_HEADER_SIZE..])?;
                self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Ack, 0)?;
                Ok((peer, header, count))
            }
            WorkerFrameKind::BacnetCovDeliveryRequest => {
                if sequence.duplicate {
                    self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 5)?;
                    return Err(WorkerUdsError::DuplicateBacnetServerRequest);
                }
                let request: crate::bacnet_server_rpc::BacnetCovDeliveryRequest =
                    match serde_json::from_slice(&frame[WORKER_HEADER_SIZE..]) {
                        Ok(value) => value,
                        Err(error) => {
                            self.write_delivery_reply(
                                &mut stream,
                                &header,
                                WorkerFrameKind::Nack,
                                2,
                            )?;
                            return Err(WorkerUdsError::BacnetServerRpc(error.to_string()));
                        }
                    };
                if request.validate().is_err()
                    || request.station_generation != header.station_generation
                    || request.worker_epoch != binding.epoch()
                {
                    self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
                    return Err(WorkerUdsError::BindingNotAdmitted);
                }
                use crate::bacnet_server_rpc::BacnetCovDeliveryAction;
                let lease = match request.action {
                    BacnetCovDeliveryAction::Claim => client
                        .claim_next_bacnet_cov_delivery(
                            binding.clone(),
                            request.lease_ms.unwrap_or_default(),
                            owner_timeout,
                        )
                        .map_err(|_| WorkerUdsError::RuntimeOwnerRejected)?,
                    BacnetCovDeliveryAction::Complete => {
                        client
                            .complete_bacnet_cov_delivery(
                                binding.clone(),
                                request.delivery_id.unwrap_or_default(),
                                owner_timeout,
                            )
                            .map_err(|_| WorkerUdsError::RuntimeOwnerRejected)?;
                        None
                    }
                    BacnetCovDeliveryAction::Fail => {
                        client
                            .fail_bacnet_cov_delivery(
                                binding.clone(),
                                request.delivery_id.unwrap_or_default(),
                                owner_timeout,
                            )
                            .map_err(|_| WorkerUdsError::RuntimeOwnerRejected)?;
                        None
                    }
                };
                let response = crate::bacnet_server_rpc::BacnetCovDeliveryResponse {
                    schema_version:
                        crate::bacnet_server_rpc::BACNET_COV_DELIVERY_RPC_SCHEMA_VERSION,
                    rpc_id: request.rpc_id.clone(),
                    action: request.action,
                    station_generation: request.station_generation,
                    worker_epoch: request.worker_epoch,
                    lease,
                };
                response
                    .validate_for(&request)
                    .map_err(|error| WorkerUdsError::BacnetServerRpc(format!("{error:?}")))?;
                let payload = serde_json::to_vec(&response)
                    .map_err(|error| WorkerUdsError::BacnetServerRpc(error.to_string()))?;
                if payload.len() > WORKER_MAX_PAYLOAD_BYTES {
                    self.write_delivery_reply(
                                &mut stream,
                                &header,
                                WorkerFrameKind::Nack,
                                2,
                            )?;
                    return Err(WorkerUdsError::BacnetServerRpc(
                        "COV delivery response exceeds Worker frame limit".into(),
                    ));
                }
                let mut reply = vec![0u8; WORKER_HEADER_SIZE + payload.len()];
                reply[0..4]
                    .copy_from_slice(&crate::worker_contract::WORKER_FRAME_MAGIC.to_be_bytes());
                reply[4..6]
                    .copy_from_slice(&crate::worker_contract::WORKER_PROTOCOL_MAJOR.to_be_bytes());
                reply[6..8]
                    .copy_from_slice(&crate::worker_contract::WORKER_PROTOCOL_MINOR.to_be_bytes());
                reply[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
                reply[10..12].copy_from_slice(
                    &(WorkerFrameKind::BacnetCovDeliveryResponse as u16).to_be_bytes(),
                );
                reply[16..20].copy_from_slice(&(payload.len() as u32).to_be_bytes());
                reply[20..20 + header.worker_id.len()].copy_from_slice(header.worker_id.as_bytes());
                reply[84..92].copy_from_slice(&header.station_generation.to_be_bytes());
                reply[92..100].copy_from_slice(&header.sequence.to_be_bytes());
                reply[100..108].copy_from_slice(&header.correlation_id.to_be_bytes());
                reply[WORKER_HEADER_SIZE..].copy_from_slice(&payload);
                validate_worker_frame(&reply)?;
                self.commit_sequence(&header, &frame[WORKER_HEADER_SIZE..])?;
                stream.set_write_timeout(Some(self.io_timeout))?;
                stream.write_all(&reply)?;
                Ok((peer, header, 1))
            }
            WorkerFrameKind::BacnetServerRequest => {
                // A duplicate mutation is never re-executed. Until the
                // durable response cache exists, fail closed rather than
                // risk a second Station FileStore commit.
                if sequence.duplicate {
                    self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 5)?;
                    return Err(WorkerUdsError::DuplicateBacnetServerRequest);
                }
                let request: crate::bacnet_server_rpc::BacnetServerRpcRequest =
                    match serde_json::from_slice(&frame[WORKER_HEADER_SIZE..]) {
                        Ok(value) => value,
                        Err(error) => {
                            self.write_delivery_reply(
                                &mut stream,
                                &header,
                                WorkerFrameKind::Nack,
                                2,
                            )?;
                            return Err(WorkerUdsError::BacnetServerRpc(error.to_string()));
                        }
                    };
                if request.validate().is_err()
                    || request.station_generation != header.station_generation
                    || request.worker_epoch != binding.epoch()
                {
                    self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
                    return Err(WorkerUdsError::BindingNotAdmitted);
                }
                let response = match client.dispatch_bacnet_server_rpc(
                    request.clone(),
                    binding,
                    owner_timeout,
                ) {
                    Ok(value) => value,
                    Err(_) => {
                        self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
                        return Err(WorkerUdsError::RuntimeOwnerRejected);
                    }
                };
                if response.validate_for(&request).is_err() {
                    self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
                    return Err(WorkerUdsError::BindingNotAdmitted);
                }
                let payload = serde_json::to_vec(&response)
                    .map_err(|error| WorkerUdsError::BacnetServerRpc(error.to_string()))?;
                if payload.len() > WORKER_MAX_PAYLOAD_BYTES {
                    self.write_delivery_reply(
                                &mut stream,
                                &header,
                                WorkerFrameKind::Nack,
                                2,
                            )?;
                    return Err(WorkerUdsError::BacnetServerRpc(
                        "response payload exceeds Worker frame limit".into(),
                    ));
                }
                let mut reply = vec![0u8; WORKER_HEADER_SIZE + payload.len()];
                reply[0..4]
                    .copy_from_slice(&crate::worker_contract::WORKER_FRAME_MAGIC.to_be_bytes());
                reply[4..6]
                    .copy_from_slice(&crate::worker_contract::WORKER_PROTOCOL_MAJOR.to_be_bytes());
                reply[6..8]
                    .copy_from_slice(&crate::worker_contract::WORKER_PROTOCOL_MINOR.to_be_bytes());
                reply[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
                reply[10..12]
                    .copy_from_slice(&(WorkerFrameKind::BacnetServerResponse as u16).to_be_bytes());
                reply[16..20].copy_from_slice(&(payload.len() as u32).to_be_bytes());
                reply[20..20 + header.worker_id.len()].copy_from_slice(header.worker_id.as_bytes());
                reply[84..92].copy_from_slice(&header.station_generation.to_be_bytes());
                reply[92..100].copy_from_slice(&header.sequence.to_be_bytes());
                reply[100..108].copy_from_slice(&header.correlation_id.to_be_bytes());
                reply[WORKER_HEADER_SIZE..].copy_from_slice(&payload);
                validate_worker_frame(&reply)?;
                self.commit_sequence(&header, &frame[WORKER_HEADER_SIZE..])?;
                stream.set_write_timeout(Some(self.io_timeout))?;
                stream.write_all(&reply)?;
                Ok((peer, header, 1))
            }
            _ => {
                self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 4)?;
                Err(WorkerUdsError::UnsupportedFrameKind)
            }
        }
    }

    /// Production endpoint-thread path. Socket I/O and OS peer verification
    /// stay on this thread; decoded events are forwarded through the bounded
    /// Station Runtime owner queue. No mutable Runtime or ingress reference is
    /// shared with the endpoint thread.
    pub fn receive_and_forward(
        &self,
        client: &StationRuntimeControlClient,
        expected_identity: &EndpointBindingIdentity,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
        owner_timeout: Duration,
    ) -> Result<(PeerIdentity, WorkerFrameHeader, SequenceAcceptance, usize), WorkerUdsError> {
        let _serial = self
            .receive_lock
            .lock()
            .map_err(|_| WorkerUdsError::Io("Worker receive lock poisoned".into()))?;
        let (mut stream, peer, header, sequence, frame) = self.receive_one_unlocked()?;
        if header.kind != WorkerFrameKind::TelemetryBatch {
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 4)?;
            return Err(WorkerUdsError::UnsupportedFrameKind);
        }
        let binding = match client.active_ingress_binding(&self.worker_id, owner_timeout) {
            Ok(Some(binding)) => binding,
            _ => {
                self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
                return Err(WorkerUdsError::BindingNotAdmitted);
            }
        };
        if binding.endpoint_identity() != *expected_identity
            || binding.worker_id() != self.worker_id
            || binding.generation() != header.station_generation
            || binding.process_identity().pid != peer.pid
            || !crate::process_host::verify_process_start_token(binding.process_identity())
                .unwrap_or(false)
        {
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        if sequence.duplicate {
            // The owner-issued ACTIVE snapshot was just re-read; the owner will
            // revalidate it again for every new enqueue.
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Ack, 0)?;
            return Ok((peer, header, sequence, 0));
        }
        let decoded = match decode_telemetry_batch(
            &frame[WORKER_HEADER_SIZE..],
            &self.source_id,
            header.station_generation,
            receive_timestamp_ns,
            server_timestamp_ns,
        ) {
            Ok(value) => value,
            Err(error) => {
                self.write_delivery_reply(
                                &mut stream,
                                &header,
                                WorkerFrameKind::Nack,
                                2,
                            )?;
                return Err(WorkerUdsError::Payload(error));
            }
        };
        let count = decoded.len();
        let items = decoded
            .into_iter()
            .map(|(point_id, point)| WorkerPoint { point_id, point })
            .collect();
        if client
            .enqueue_authenticated_batch(&self.worker_id, binding.clone(), items, owner_timeout)
            .is_err()
        {
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Nack, 3)?;
            return Err(WorkerUdsError::RuntimeOwnerRejected);
        }
        self.commit_sequence(&header, &frame[WORKER_HEADER_SIZE..])?;
        self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Ack, 0)?;
        Ok((peer, header, sequence, count))
    }

    /// Legacy unbound ingress. Do not use for production Worker admission;
    /// production endpoints must call receive_and_enqueue_trusted.
    #[cfg(test)]
    pub fn receive_and_enqueue(
        &self,
        hub: &mut WorkerIngressHub,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
    ) -> Result<(PeerIdentity, WorkerFrameHeader, SequenceAcceptance, usize), WorkerUdsError> {
        let _serial = self
            .receive_lock
            .lock()
            .map_err(|_| WorkerUdsError::Io("Worker receive lock poisoned".into()))?;
        let (mut stream, peer, header, sequence, frame) = self.receive_one_unlocked()?;
        if header.kind != WorkerFrameKind::TelemetryBatch {
            return Err(WorkerUdsError::NotTelemetryBatch);
        }
        if sequence.duplicate {
            // The original complete batch was already admitted. Its ACK may
            // have been lost; acknowledge the retry without a second enqueue.
            self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Ack, 0)?;
            return Ok((peer, header, sequence, 0));
        }
        let decoded = match decode_telemetry_batch(
            &frame[WORKER_HEADER_SIZE..],
            &self.source_id,
            header.station_generation,
            receive_timestamp_ns,
            server_timestamp_ns,
        ) {
            Ok(value) => value,
            Err(error) => {
                self.write_delivery_reply(
                                &mut stream,
                                &header,
                                WorkerFrameKind::Nack,
                                2,
                            )?;
                return Err(WorkerUdsError::Payload(error));
            }
        };
        let count = decoded.len();
        let items = decoded
            .into_iter()
            .map(|(point_id, point)| WorkerPoint { point_id, point })
            .collect();
        if let Err(error) = hub.enqueue_batch(&self.worker_id, items) {
            self.write_delivery_reply(
                &mut stream,
                &header,
                WorkerFrameKind::Nack,
                ingress_nack_code(&error),
            )?;
            return Err(WorkerUdsError::Ingress(error));
        }
        self.commit_sequence(&header, &frame[WORKER_HEADER_SIZE..])?;
        self.write_delivery_reply(&mut stream, &header, WorkerFrameKind::Ack, 0)?;
        Ok((peer, header, sequence, count))
    }

    /// Send a bounded delivery result on the same authenticated one-frame connection.
    /// ACK means the complete batch entered the Host ingress lane, not that field I/O
    /// completed or that a physical value was read back.
    fn write_delivery_reply(
        &self,
        stream: &mut UnixStream,
        request: &WorkerFrameHeader,
        kind: WorkerFrameKind,
        error_code: u16,
    ) -> Result<(), WorkerUdsError> {
        let payload = if kind == WorkerFrameKind::Nack {
            error_code.to_be_bytes().to_vec()
        } else {
            Vec::new()
        };
        let mut frame = vec![0u8; WORKER_HEADER_SIZE + payload.len()];
        frame[0..4].copy_from_slice(&crate::worker_contract::WORKER_FRAME_MAGIC.to_be_bytes());
        frame[4..6].copy_from_slice(&crate::worker_contract::WORKER_PROTOCOL_MAJOR.to_be_bytes());
        frame[6..8].copy_from_slice(&crate::worker_contract::WORKER_PROTOCOL_MINOR.to_be_bytes());
        frame[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
        frame[10..12].copy_from_slice(&(kind as u16).to_be_bytes());
        frame[16..20].copy_from_slice(&(payload.len() as u32).to_be_bytes());
        frame[20..20 + request.worker_id.len()].copy_from_slice(request.worker_id.as_bytes());
        frame[84..92].copy_from_slice(&request.station_generation.to_be_bytes());
        frame[92..100].copy_from_slice(&request.sequence.to_be_bytes());
        frame[100..108].copy_from_slice(&request.correlation_id.to_be_bytes());
        frame[WORKER_HEADER_SIZE..].copy_from_slice(&payload);
        validate_worker_frame(&frame)?;
        stream.set_write_timeout(Some(self.io_timeout))?;
        stream.write_all(&frame)?;
        Ok(())
    }

    fn commit_sequence(
        &self,
        header: &WorkerFrameHeader,
        payload: &[u8],
    ) -> Result<(), WorkerUdsError> {
        self.session_guard
            .lock()
            .map_err(|_| WorkerUdsError::Io("Worker session guard poisoned".into()))?
            .commit_with_payload(header, payload)
            .map_err(WorkerUdsError::Session)?;
        Ok(())
    }

    pub fn worker_id(&self) -> &str {
        &self.worker_id
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn sequence_diagnostics(&self) -> Result<WorkerSequenceDiagnostics, WorkerUdsError> {
        self.session_guard
            .lock()
            .map(|guard| guard.diagnostics())
            .map_err(|_| WorkerUdsError::Io("Worker session guard poisoned".into()))
    }
}

impl Drop for WorkerUdsEndpoint {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn ingress_nack_code(error: &WorkerIngressError) -> u16 {
    match error {
        WorkerIngressError::LaneFull | WorkerIngressError::GlobalBudgetFull => 1,
        _ => 3,
    }
}

/// Outcome of reconciling one endpoint with its Supervisor-owned process identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerUdsReconcileOutcome {
    Inactive,
    Bound,
    Rebound,
    Unbound,
    Unchanged,
}

struct WorkerUdsRegistration {
    source_id: String,
    path: PathBuf,
    io_timeout: Duration,
}

struct ActiveWorkerUdsEndpoint {
    endpoint: Arc<WorkerUdsEndpoint>,
    pid: u32,
    generation: u64,
    binding_identity: Option<EndpointBindingIdentity>,
}

/// Single-owner registry that binds telemetry endpoints only to the exact
/// process identity and Generation admitted by Station Runtime. It never
/// starts or stops processes and does not access Supervisor process state.
pub struct WorkerUdsEndpointManager {
    registrations: std::collections::BTreeMap<String, WorkerUdsRegistration>,
    endpoints: std::collections::BTreeMap<String, ActiveWorkerUdsEndpoint>,
    arm_states: std::collections::BTreeMap<String, EndpointArmState>,
    runtime_directory: Option<WorkerUdsRuntimeDirectory>,
}

/// Host Control adapter over the single-owner UDS endpoint registry.
/// The registry must be pre-registered by the Station Runtime owner; this
/// adapter never receives or mutates WorkerIngressHub directly.
type WorkerUdsPump = (Arc<AtomicBool>, JoinHandle<()>);
type WorkerUdsPumpRegistry = Arc<Mutex<std::collections::BTreeMap<String, WorkerUdsPump>>>;

fn stop_receive_pump(pumps: &WorkerUdsPumpRegistry, worker_id: &str) -> Result<(), &'static str> {
    let pump = pumps
        .lock()
        .map_err(|_| "uds_receive_pump_registry_poisoned")?
        .remove(worker_id);
    if let Some((stop, thread)) = pump {
        stop.store(true, Ordering::Release);
        thread
            .join()
            .map_err(|_| "uds_receive_pump_thread_panicked")?;
    }
    Ok(())
}

pub struct WorkerUdsDataPlaneEndpointAdapter {
    manager: Arc<Mutex<WorkerUdsEndpointManager>>,
    station_client: Option<StationRuntimeControlClient>,
    committed: Mutex<std::collections::BTreeMap<String, Box<dyn DataPlaneEndpointLease>>>,
    pumps: WorkerUdsPumpRegistry,
}

struct WorkerUdsDataPlaneEndpointLease {
    manager: Arc<Mutex<WorkerUdsEndpointManager>>,
    pumps: WorkerUdsPumpRegistry,
    worker_id: String,
    identity: EndpointBindingIdentity,
    descriptor: serde_json::Value,
}

impl DataPlaneEndpointLease for WorkerUdsDataPlaneEndpointLease {
    fn descriptor(&self) -> serde_json::Value {
        self.descriptor.clone()
    }

    fn cleanup(self: Box<Self>) -> Result<(), &'static str> {
        let pump_result = stop_receive_pump(&self.pumps, &self.worker_id);
        let revoke_result = self
            .manager
            .lock()
            .map_err(|_| "uds_endpoint_manager_poisoned")?
            .revoke(&self.worker_id, &self.identity)
            .map_err(|_| "uds_endpoint_revoke_failed");
        pump_result?;
        revoke_result?;
        Ok(())
    }
}

impl WorkerUdsDataPlaneEndpointAdapter {
    /// Production constructor: starts the shared telemetry/BACnet receive pump
    /// whenever an endpoint is armed. A Station owner client is mandatory.
    pub fn new(
        manager: Arc<Mutex<WorkerUdsEndpointManager>>,
        station_client: StationRuntimeControlClient,
    ) -> Self {
        Self {
            manager,
            station_client: Some(station_client),
            committed: Mutex::new(std::collections::BTreeMap::new()),
            pumps: Arc::new(Mutex::new(std::collections::BTreeMap::new())),
        }
    }
}

impl Drop for WorkerUdsDataPlaneEndpointAdapter {
    fn drop(&mut self) {
        let pumps = self
            .pumps
            .lock()
            .map(|mut pumps| std::mem::take(&mut *pumps))
            .unwrap_or_default();
        for (stop, _) in pumps.values() {
            stop.store(true, Ordering::Release);
        }
        for (_, thread) in pumps.into_values() {
            let _ = thread.join();
        }
    }
}

impl DataPlaneEndpointManager for WorkerUdsDataPlaneEndpointAdapter {
    fn prepare_endpoint_config(
        &self,
        worker_id: &str,
        source_id: &str,
        process_identity: &crate::control_sync::ProcessIdentity,
    ) -> Result<(), &'static str> {
        let peer = verified_worker_peer_identity(process_identity)
            .map_err(|_| "uds_worker_os_identity_unverified")?;
        if peer.uid != unsafe { libc::geteuid() } || peer.gid != unsafe { libc::getegid() } {
            return Err("uds_worker_credentials_differ_from_host_service");
        }
        let mut manager = self
            .manager
            .lock()
            .map_err(|_| "uds_endpoint_manager_poisoned")?;
        let path = manager
            .endpoint_path_for_worker(worker_id)
            .map_err(|_| "uds_runtime_directory_policy_unavailable")?;
        manager
            .register_endpoint_config(worker_id, source_id, path, Duration::from_secs(5))
            .map_err(|_| "uds_endpoint_config_registration_failed")
    }

    fn release_endpoint_config(&self, worker_id: &str) -> Result<(), &'static str> {
        self.manager
            .lock()
            .map_err(|_| "uds_endpoint_manager_poisoned")?
            .unregister_endpoint_config(worker_id)
            .map_err(|_| "uds_endpoint_config_release_failed")
    }

    fn create_and_arm_endpoint(
        &self,
        prepared: &PreparedWorkerInstance,
        runtime_generation: u64,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<Box<dyn DataPlaneEndpointLease>, &'static str> {
        if self
            .committed
            .lock()
            .map_err(|_| "uds_endpoint_lease_map_poisoned")?
            .contains_key(&prepared.spec.id)
            || self
                .pumps
                .lock()
                .map_err(|_| "uds_receive_pump_registry_poisoned")?
                .contains_key(&prepared.spec.id)
        {
            return Err("uds_previous_endpoint_lease_not_released");
        }
        let mut manager = self
            .manager
            .lock()
            .map_err(|_| "uds_endpoint_manager_poisoned")?;
        manager
            .create_and_arm_endpoint(
                &prepared.spec.id,
                prepared.artifact_generation,
                runtime_generation,
                binding,
                now_monotonic_ms,
            )
            .map_err(|_| "uds_endpoint_activation_failed")?;
        let descriptor = match manager.active_data_plane_descriptor(
            &prepared.spec.id,
            prepared.artifact_generation,
            runtime_generation,
            binding,
            now_monotonic_ms,
        ) {
            Some(descriptor) => descriptor,
            None => {
                let identity = binding.endpoint_identity();
                let _ = manager.revoke(&prepared.spec.id, &identity);
                return Err("uds_endpoint_descriptor_unavailable");
            }
        };
        let endpoint = manager
            .endpoints
            .get(&prepared.spec.id)
            .map(|active| active.endpoint.clone())
            .ok_or("uds_endpoint_listener_unavailable")?;
        drop(manager);

        let identity = binding.endpoint_identity();
        if let Some(client) = self.station_client.clone() {
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = stop.clone();
            let worker_id = prepared.spec.id.clone();
            let pump_identity = identity.clone();
            let thread = match std::thread::Builder::new()
                .name(format!("avic-bacnet-uds-{worker_id}"))
                .spawn(move || {
                    while !thread_stop.load(Ordering::Acquire) {
                        let now_ns = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos()
                            .min(u64::MAX as u128) as u64;
                        match endpoint.receive_and_dispatch(
                            &client,
                            &pump_identity,
                            now_ns,
                            now_ns,
                            Duration::from_secs(5),
                        ) {
                            Ok(_) | Err(WorkerUdsError::AcceptTimeout) => {}
                            Err(_) => std::thread::sleep(Duration::from_millis(10)),
                        }
                    }
                }) {
                Ok(thread) => thread,
                Err(_) => {
                    let _ = self
                        .manager
                        .lock()
                        .map_err(|_| "uds_endpoint_manager_poisoned")?
                        .revoke(&prepared.spec.id, &identity);
                    return Err("uds_receive_pump_start_failed");
                }
            };
            let mut pumps = self
                .pumps
                .lock()
                .map_err(|_| "uds_receive_pump_registry_poisoned")?;
            if pumps.contains_key(&prepared.spec.id) {
                stop.store(true, Ordering::Release);
                let _ = thread.join();
                let _ = self
                    .manager
                    .lock()
                    .map_err(|_| "uds_endpoint_manager_poisoned")?
                    .revoke(&prepared.spec.id, &identity);
                return Err("uds_receive_pump_already_registered");
            }
            pumps.insert(prepared.spec.id.clone(), (stop, thread));
        }
        Ok(Box::new(WorkerUdsDataPlaneEndpointLease {
            manager: self.manager.clone(),
            pumps: self.pumps.clone(),
            worker_id: prepared.spec.id.clone(),
            identity,
            descriptor,
        }))
    }

    fn disarm(&self, worker_id: &str) -> Result<(), &'static str> {
        let pump_result = stop_receive_pump(&self.pumps, worker_id);
        self.manager
            .lock()
            .map_err(|_| "uds_endpoint_manager_poisoned")?
            .disarm(worker_id);
        self.committed
            .lock()
            .map_err(|_| "uds_endpoint_lease_map_poisoned")?
            .remove(worker_id);
        pump_result
    }

    fn revoke(
        &self,
        worker_id: &str,
        identity: &EndpointBindingIdentity,
    ) -> Result<(), &'static str> {
        let pump_result = stop_receive_pump(&self.pumps, worker_id);
        let revoke_result = self
            .manager
            .lock()
            .map_err(|_| "uds_endpoint_manager_poisoned")?
            .revoke(worker_id, identity)
            .map_err(|_| "uds_endpoint_revoke_failed");
        self.committed
            .lock()
            .map_err(|_| "uds_endpoint_lease_map_poisoned")?
            .remove(worker_id);
        pump_result?;
        revoke_result?;
        Ok(())
    }

    fn commit(&self, worker_id: &str, lease: Box<dyn DataPlaneEndpointLease>) {
        self.committed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(worker_id.to_owned(), lease);
    }
}

impl WorkerUdsEndpointManager {
    pub fn new() -> Self {
        Self {
            registrations: std::collections::BTreeMap::new(),
            endpoints: std::collections::BTreeMap::new(),
            arm_states: std::collections::BTreeMap::new(),
            runtime_directory: None,
        }
    }

    /// Production constructor. The runtime directory is pinned and checked once
    /// at service startup; endpoint names are derived internally from Worker IDs.
    pub fn new_with_runtime_directory(directory: WorkerUdsRuntimeDirectory) -> Self {
        Self {
            registrations: std::collections::BTreeMap::new(),
            endpoints: std::collections::BTreeMap::new(),
            arm_states: std::collections::BTreeMap::new(),
            runtime_directory: Some(directory),
        }
    }

    pub fn endpoint_path_for_worker(&self, worker_id: &str) -> Result<PathBuf, WorkerUdsError> {
        self.runtime_directory
            .as_ref()
            .ok_or(WorkerUdsError::InvalidSocketPath)?
            .endpoint_path(worker_id)
    }

    /// Install only the immutable OS endpoint configuration. The Worker lane
    /// itself must already have been admitted by the Station Runtime owner.
    /// This crate-private path is used by Host provisioning after owner-side
    /// lane registration; it does not create or authorize an ingress lane.
    pub(crate) fn register_endpoint_config(
        &mut self,
        worker_id: &str,
        source_id: impl Into<String>,
        socket_path: impl Into<PathBuf>,
        io_timeout: Duration,
    ) -> Result<(), WorkerUdsError> {
        let source_id = source_id.into();
        let path = socket_path.into();
        if !valid_worker_id(worker_id) {
            return Err(WorkerUdsError::InvalidWorkerId);
        }
        if source_id.trim().is_empty() || source_id.len() > 128 {
            return Err(WorkerUdsError::InvalidSourceId);
        }
        if io_timeout.is_zero() || io_timeout > Duration::from_secs(60) {
            return Err(WorkerUdsError::InvalidTimeout);
        }
        use std::os::unix::ffi::OsStrExt;
        if !path.is_absolute() || path.as_os_str().as_bytes().len() > 100 {
            return Err(WorkerUdsError::InvalidSocketPath);
        }
        let directory = self
            .runtime_directory
            .as_ref()
            .ok_or(WorkerUdsError::InvalidSocketPath)?;
        if path.parent() != Some(directory.path.as_path())
            || !directory
                .endpoint_path(worker_id)
                .is_ok_and(|expected| expected == path)
        {
            return Err(WorkerUdsError::InvalidSocketPath);
        }
        if self.registrations.contains_key(worker_id) {
            return Err(WorkerUdsError::DuplicateWorker(worker_id.to_owned()));
        }
        self.arm_states
            .entry(worker_id.to_owned())
            .or_insert_with(EndpointArmState::disarmed);
        self.registrations.insert(
            worker_id.to_owned(),
            WorkerUdsRegistration {
                source_id,
                path,
                io_timeout,
            },
        );
        Ok(())
    }

    /// Release only the immutable OS endpoint configuration. Arm-state fencing
    /// is deliberately retained across unregister/re-register so an old epoch
    /// cannot be revived by reusing the same Worker ID.
    pub(crate) fn unregister_endpoint_config(
        &mut self,
        worker_id: &str,
    ) -> Result<(), WorkerUdsError> {
        if !valid_worker_id(worker_id) {
            return Err(WorkerUdsError::InvalidWorkerId);
        }
        if self.endpoints.contains_key(worker_id) {
            return Err(WorkerUdsError::EndpointStillActive);
        }
        self.registrations.remove(worker_id);
        Ok(())
    }

    /// Register the Worker lane and its immutable endpoint configuration.
    /// Admission approval is consumed by the ingress hub and cannot be forged
    /// by the Worker or by the endpoint manager.
    pub fn register_worker(
        &mut self,
        hub: &mut WorkerIngressHub,
        approval: DriverAdmissionApproval,
        source_id: impl Into<String>,
        socket_path: impl Into<PathBuf>,
        io_timeout: Duration,
        allowed_point_ids: impl IntoIterator<Item = String>,
    ) -> Result<(), WorkerUdsError> {
        let worker_id = approval.worker_id().to_owned();
        let source_id = source_id.into();
        let path = socket_path.into();
        if !valid_worker_id(&worker_id) {
            return Err(WorkerUdsError::InvalidWorkerId);
        }
        if source_id.trim().is_empty() || source_id.len() > 128 {
            return Err(WorkerUdsError::InvalidSourceId);
        }
        if io_timeout.is_zero() || io_timeout > Duration::from_secs(60) {
            return Err(WorkerUdsError::InvalidTimeout);
        }
        use std::os::unix::ffi::OsStrExt;
        if !path.is_absolute() || path.as_os_str().as_bytes().len() > 100 {
            return Err(WorkerUdsError::InvalidSocketPath);
        }
        if self.registrations.contains_key(&worker_id) {
            return Err(WorkerUdsError::DuplicateWorker(worker_id));
        }
        hub.register_worker_with_point_allowlist(approval, source_id.clone(), allowed_point_ids)
            .map_err(WorkerUdsError::Ingress)?;
        self.arm_states
            .insert(worker_id.clone(), EndpointArmState::disarmed());
        self.registrations.insert(
            worker_id,
            WorkerUdsRegistration {
                source_id,
                path,
                io_timeout,
            },
        );
        Ok(())
    }

    /// Register the endpoint and its point allowlist through the Station owner.
    /// The endpoint manager does not receive or mutate WorkerIngressHub.
    #[allow(clippy::too_many_arguments)] // Worker admission carries endpoint identity and owner policy as one transaction.
    pub fn register_worker_with_owner(
        &mut self,
        client: &StationRuntimeControlClient,
        approval: DriverAdmissionApproval,
        source_id: impl Into<String>,
        socket_path: impl Into<PathBuf>,
        io_timeout: Duration,
        allowed_point_ids: Vec<String>,
        owner_timeout: Duration,
    ) -> Result<(), WorkerUdsError> {
        let worker_id = approval.worker_id().to_owned();
        let source_id = source_id.into();
        let path = socket_path.into();
        if !valid_worker_id(&worker_id) {
            return Err(WorkerUdsError::InvalidWorkerId);
        }
        if source_id.trim().is_empty() || source_id.len() > 128 {
            return Err(WorkerUdsError::InvalidSourceId);
        }
        if io_timeout.is_zero() || io_timeout > Duration::from_secs(60) {
            return Err(WorkerUdsError::InvalidTimeout);
        }
        use std::os::unix::ffi::OsStrExt;
        if !path.is_absolute() || path.as_os_str().as_bytes().len() > 100 {
            return Err(WorkerUdsError::InvalidSocketPath);
        }
        if self.registrations.contains_key(&worker_id) {
            return Err(WorkerUdsError::DuplicateWorker(worker_id));
        }
        client
            .register_worker_lane(
                approval,
                source_id.clone(),
                allowed_point_ids,
                owner_timeout,
            )
            .map_err(|_| WorkerUdsError::RuntimeOwnerRejected)?;
        self.arm_states
            .insert(worker_id.clone(), EndpointArmState::disarmed());
        self.registrations.insert(
            worker_id,
            WorkerUdsRegistration {
                source_id,
                path,
                io_timeout,
            },
        );
        Ok(())
    }

    /// Build the Host-owned client descriptor injected into the authenticated
    /// Supervisor configure envelope. The descriptor is scoped to one Worker
    /// and Generation; the C client independently verifies the Runtime peer PID
    /// and UID/GID when it connects.
    pub fn client_descriptor(
        &self,
        worker_id: &str,
        generation: u64,
        connect_timeout: Duration,
    ) -> Result<serde_json::Value, WorkerUdsError> {
        let registration = self
            .registrations
            .get(worker_id)
            .ok_or_else(|| WorkerUdsError::UnknownWorker(worker_id.to_owned()))?;
        if !valid_worker_id(worker_id) || generation == 0 {
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        if connect_timeout.is_zero() || connect_timeout > Duration::from_secs(60) {
            return Err(WorkerUdsError::InvalidTimeout);
        }
        let endpoint = registration
            .path
            .to_str()
            .filter(|value| !value.is_empty() && value.len() <= 100)
            .ok_or(WorkerUdsError::InvalidSocketPath)?;
        let connect_timeout_ms = u32::try_from(connect_timeout.as_millis())
            .ok()
            .filter(|value| *value > 0)
            .ok_or(WorkerUdsError::InvalidTimeout)?;
        let io_timeout_ms = u32::try_from(registration.io_timeout.as_millis())
            .ok()
            .filter(|value| *value > 0)
            .ok_or(WorkerUdsError::InvalidTimeout)?;
        Ok(serde_json::json!({
            "endpoint": endpoint,
            "expected_server_pid": std::process::id(),
            "expected_server_uid": unsafe { libc::geteuid() },
            "expected_server_gid": unsafe { libc::getegid() },
            "connect_timeout_ms": connect_timeout_ms,
            "io_timeout_ms": io_timeout_ms,
            "worker_id": worker_id,
            "generation": generation,
        }))
    }

    /// Test-only reconciliation helper for synthetic Supervisor lifecycle fixtures.
    #[cfg(test)]
    fn reconcile(
        &mut self,
        binding: &WorkerRuntimeBinding,
    ) -> Result<WorkerUdsReconcileOutcome, WorkerUdsError> {
        let registration = self
            .registrations
            .get(&binding.worker_id)
            .ok_or_else(|| WorkerUdsError::UnknownWorker(binding.worker_id.clone()))?;
        let active = binding.lifecycle_state == WorkerLifecycleState::Ready;
        let Some(pid) = binding.pid.filter(|_| active) else {
            let removed = self.endpoints.remove(&binding.worker_id).is_some();
            return Ok(if removed {
                WorkerUdsReconcileOutcome::Unbound
            } else {
                WorkerUdsReconcileOutcome::Inactive
            });
        };
        if let Some(current) = self.endpoints.get(&binding.worker_id) {
            if current.pid == pid && current.generation == binding.generation {
                return Ok(WorkerUdsReconcileOutcome::Unchanged);
            }
        }
        let was_active = self.endpoints.remove(&binding.worker_id).is_some();
        let expected_peer = PeerIdentity {
            pid,
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = Arc::new(WorkerUdsEndpoint::bind(
            &registration.path,
            binding.worker_id.clone(),
            registration.source_id.clone(),
            expected_peer,
            binding.generation,
            registration.io_timeout,
        )?);
        self.endpoints.insert(
            binding.worker_id.clone(),
            ActiveWorkerUdsEndpoint {
                endpoint,
                pid,
                generation: binding.generation,
                binding_identity: None,
            },
        );
        Ok(if was_active {
            WorkerUdsReconcileOutcome::Rebound
        } else {
            WorkerUdsReconcileOutcome::Bound
        })
    }

    /// Reconcile endpoints solely from Station Runtime's authenticated
    /// ACTIVE binding snapshot. Supervisor remains outside the telemetry path;
    /// the process identity arrives through the control-plane lifecycle frame.
    pub fn reconcile_from_runtime(
        &mut self,
        runtime: &StationRuntime,
        now_monotonic_ms: u64,
    ) -> Vec<(String, Result<WorkerUdsReconcileOutcome, WorkerUdsError>)> {
        let worker_ids: Vec<String> = self.registrations.keys().cloned().collect();
        worker_ids
            .into_iter()
            .map(|worker_id| {
                let result = match runtime
                    .active_worker_ingress_binding(&worker_id, now_monotonic_ms)
                {
                    Some(binding) => {
                        if !crate::process_host::verify_process_identity(binding.process_identity())
                            .unwrap_or(false)
                        {
                            self.deactivate(&worker_id);
                            Err(WorkerUdsError::BindingNotAdmitted)
                        } else {
                            self.reconcile_active(&worker_id, &binding, now_monotonic_ms)
                        }
                    }
                    None => {
                        self.deactivate(&worker_id);
                        Ok(WorkerUdsReconcileOutcome::Inactive)
                    }
                };
                (worker_id, result)
            })
            .collect()
    }

    /// Reconcile from opaque bindings issued by the Station Runtime owner.
    /// Endpoint lifecycle remains local; no mutable Runtime reference escapes.
    pub fn reconcile_from_owner(
        &mut self,
        client: &StationRuntimeControlClient,
        owner_timeout: Duration,
        now_monotonic_ms: u64,
    ) -> Vec<(String, Result<WorkerUdsReconcileOutcome, WorkerUdsError>)> {
        let worker_ids: Vec<String> = self.registrations.keys().cloned().collect();
        worker_ids
            .into_iter()
            .map(|worker_id| {
                let result = match client.active_ingress_binding(&worker_id, owner_timeout) {
                    Ok(Some(binding)) => {
                        if !crate::process_host::verify_process_identity(binding.process_identity())
                            .unwrap_or(false)
                        {
                            self.deactivate(&worker_id);
                            Err(WorkerUdsError::BindingNotAdmitted)
                        } else {
                            self.reconcile_active(&worker_id, &binding, now_monotonic_ms)
                        }
                    }
                    Ok(None) => {
                        self.deactivate(&worker_id);
                        Ok(WorkerUdsReconcileOutcome::Inactive)
                    }
                    Err(_) => {
                        self.deactivate(&worker_id);
                        Err(WorkerUdsError::RuntimeOwnerRejected)
                    }
                };
                (worker_id, result)
            })
            .collect()
    }

    /// Initial arm: only an untouched Disarmed registration can be armed.
    /// The binding is minted by Station Runtime only after READY and ACTIVE lease.
    /// Create and arm the UDS listener only for the exact artifact and
    /// Runtime generations activated by Station Runtime.
    pub fn create_and_arm_endpoint(
        &mut self,
        worker_id: &str,
        artifact_generation: u64,
        runtime_generation: u64,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<WorkerUdsReconcileOutcome, WorkerUdsError> {
        binding
            .validate_endpoint_activation(
                worker_id,
                artifact_generation,
                runtime_generation,
                now_monotonic_ms,
            )
            .map_err(WorkerUdsError::EndpointArm)?;
        let restart = matches!(
            self.arm_states.get(worker_id),
            Some(EndpointArmState::Revoked(_))
                | Some(EndpointArmState::Disarmed {
                    last_binding: Some(_)
                })
        );
        if restart {
            self.rearm_for_new_session(worker_id, binding, now_monotonic_ms)
        } else {
            self.arm(worker_id, binding, now_monotonic_ms)
        }
    }

    /// Restart path. The endpoint manager retains the previous identity and
    /// requires both a newer Runtime generation and a new process/session.
    pub fn rearm_endpoint_for_new_session(
        &mut self,
        worker_id: &str,
        artifact_generation: u64,
        runtime_generation: u64,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<WorkerUdsReconcileOutcome, WorkerUdsError> {
        binding
            .validate_endpoint_activation(
                worker_id,
                artifact_generation,
                runtime_generation,
                now_monotonic_ms,
            )
            .map_err(WorkerUdsError::EndpointArm)?;
        self.rearm_for_new_session(worker_id, binding, now_monotonic_ms)
    }

    pub fn arm(
        &mut self,
        worker_id: &str,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<WorkerUdsReconcileOutcome, WorkerUdsError> {
        if !matches!(
            self.arm_states.get(worker_id),
            Some(EndpointArmState::Disarmed { last_binding: None })
        ) {
            return Err(WorkerUdsError::EndpointArm(
                EndpointArmError::RequiresExplicitRearm,
            ));
        }
        if !crate::process_host::verify_process_identity(binding.process_identity())
            .unwrap_or(false)
        {
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        self.reconcile_active(worker_id, binding, now_monotonic_ms)
    }

    /// Restart arm: requires a different session/process and a strictly newer epoch.
    pub fn rearm_for_new_session(
        &mut self,
        worker_id: &str,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<WorkerUdsReconcileOutcome, WorkerUdsError> {
        if !matches!(
            self.arm_states.get(worker_id),
            Some(EndpointArmState::Revoked(_))
                | Some(EndpointArmState::Disarmed {
                    last_binding: Some(_)
                })
        ) {
            return Err(WorkerUdsError::EndpointArm(
                EndpointArmError::RequiresExplicitRearm,
            ));
        }
        if !crate::process_host::verify_process_identity(binding.process_identity())
            .unwrap_or(false)
        {
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        self.reconcile_active(worker_id, binding, now_monotonic_ms)
    }

    /// Build the exact Worker configure descriptor only for the endpoint
    /// currently armed to this ACTIVE Runtime binding.
    pub fn active_data_plane_descriptor(
        &self,
        worker_id: &str,
        artifact_generation: u64,
        runtime_generation: u64,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Option<serde_json::Value> {
        binding
            .validate_endpoint_activation(
                worker_id,
                artifact_generation,
                runtime_generation,
                now_monotonic_ms,
            )
            .ok()?;
        let registration = self.registrations.get(worker_id)?;
        let active = self.endpoints.get(worker_id)?;
        if active.binding_identity.as_ref() != Some(&binding.endpoint_identity())
            || active.pid != binding.process_identity().pid
            || active.generation != binding.generation()
        {
            return None;
        }
        let endpoint = active.endpoint.path().to_str()?;
        let timeout_ms = u64::try_from(registration.io_timeout.as_millis())
            .ok()?
            .max(1);
        Some(serde_json::json!({
            "endpoint": endpoint,
            "expected_server_pid": std::process::id(),
            "expected_server_uid": unsafe { libc::geteuid() },
            "expected_server_gid": unsafe { libc::getegid() },
            "connect_timeout_ms": timeout_ms,
            "io_timeout_ms": timeout_ms,
            "worker_id": worker_id,
            "generation": binding.generation(),
            "runtime_generation": binding.runtime_generation(),
            "epoch": binding.epoch(),
            "session_id": binding.session_id(),
        }))
    }

    /// Disarm closes the listener immediately but preserves the previous
    /// identity; the same epoch cannot be armed again.
    pub fn disarm(&mut self, worker_id: &str) -> bool {
        let removed = self.endpoints.remove(worker_id).is_some();
        if let Some(state) = self.arm_states.get_mut(worker_id) {
            state.disarm();
        }
        removed
    }

    /// Revoke only the exact armed endpoint identity.
    pub fn revoke(
        &mut self,
        worker_id: &str,
        identity: &EndpointBindingIdentity,
    ) -> Result<bool, WorkerUdsError> {
        let state = self
            .arm_states
            .get_mut(worker_id)
            .ok_or_else(|| WorkerUdsError::UnknownWorker(worker_id.to_owned()))?;
        match state {
            EndpointArmState::Armed(current) if current == identity => {
                let removed = self.endpoints.remove(worker_id).is_some();
                state.revoke();
                Ok(removed)
            }
            EndpointArmState::Revoked(current) if current == identity => Ok(false),
            EndpointArmState::Disarmed {
                last_binding: Some(current),
            } if current == identity => {
                state.revoke();
                Ok(false)
            }
            _ => Err(WorkerUdsError::BindingNotAdmitted),
        }
    }

    fn reconcile_active(
        &mut self,
        worker_id: &str,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<WorkerUdsReconcileOutcome, WorkerUdsError> {
        let registration = self
            .registrations
            .get(worker_id)
            .ok_or_else(|| WorkerUdsError::UnknownWorker(worker_id.to_owned()))?;
        let identity = binding.endpoint_identity();
        let pid = binding.process_identity().pid;
        let generation = binding.generation();
        if pid == 0 || generation == 0 || identity.epoch() == 0 {
            self.deactivate(worker_id);
            return Ok(WorkerUdsReconcileOutcome::Inactive);
        }
        if let Some(current) = self.endpoints.get(worker_id) {
            if current.binding_identity.as_ref() == Some(&identity) {
                return Ok(WorkerUdsReconcileOutcome::Unchanged);
            }
        }
        let was_active = self.endpoints.remove(worker_id).is_some();
        let state = self
            .arm_states
            .entry(worker_id.to_owned())
            .or_insert_with(EndpointArmState::disarmed);
        if was_active || matches!(state, EndpointArmState::Armed(current) if current != &identity) {
            state.revoke();
        }
        let previous_state = state.clone();
        let arm_result = match state {
            EndpointArmState::Disarmed { last_binding: None } => {
                state.arm(binding, now_monotonic_ms)
            }
            _ => state.rearm_for_new_session(binding, now_monotonic_ms),
        };
        arm_result.map_err(WorkerUdsError::EndpointArm)?;
        let expected_peer = PeerIdentity {
            pid,
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = match WorkerUdsEndpoint::bind(
            &registration.path,
            worker_id.to_owned(),
            registration.source_id.clone(),
            expected_peer,
            generation,
            registration.io_timeout,
        ) {
            Ok(endpoint) => Arc::new(endpoint),
            Err(error) => {
                *state = previous_state;
                return Err(error);
            }
        };
        self.endpoints.insert(
            worker_id.to_owned(),
            ActiveWorkerUdsEndpoint {
                endpoint,
                pid,
                generation,
                binding_identity: Some(identity),
            },
        );
        Ok(if was_active {
            WorkerUdsReconcileOutcome::Rebound
        } else {
            WorkerUdsReconcileOutcome::Bound
        })
    }

    /// Route one confirmed BACnet server RPC through the active endpoint.
    /// The callback is the Station-owner adapter; this manager never treats a
    /// Worker-supplied identity or payload as authority.
    pub fn receive_bacnet_server_rpc_and_respond<F>(
        &mut self,
        worker_id: &str,
        client: &StationRuntimeControlClient,
        owner_timeout: Duration,
        dispatch: F,
    ) -> Result<(PeerIdentity, WorkerFrameHeader), WorkerUdsError>
    where
        F: FnOnce(
            &crate::bacnet_server_rpc::BacnetServerRpcRequest,
            &TrustedWorkerIngressBinding,
        )
            -> Result<crate::bacnet_server_rpc::BacnetServerRpcResponse, WorkerUdsError>,
    {
        let binding = match client.active_ingress_binding(worker_id, owner_timeout) {
            Ok(Some(binding)) => binding,
            Ok(None) => {
                self.deactivate(worker_id);
                return Err(WorkerUdsError::BindingNotAdmitted);
            }
            Err(_) => return Err(WorkerUdsError::RuntimeOwnerRejected),
        };
        let identity = binding.endpoint_identity();
        if self.active_endpoint_identity(worker_id) != Some(&identity) {
            self.deactivate(worker_id);
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        let active = self
            .endpoints
            .get(worker_id)
            .ok_or(WorkerUdsError::WorkerNotReady)?;
        active.endpoint.receive_bacnet_server_rpc_and_respond(
            client,
            &identity,
            owner_timeout,
            dispatch,
        )
    }

    /// Complete the UDS -> Station owner -> UDS response path using the
    /// configured Station BACnet dispatcher. No caller-supplied principal is used.
    pub fn receive_bacnet_server_rpc_via_station(
        &mut self,
        worker_id: &str,
        client: &StationRuntimeControlClient,
        owner_timeout: Duration,
    ) -> Result<(PeerIdentity, WorkerFrameHeader), WorkerUdsError> {
        self.receive_bacnet_server_rpc_and_respond(
            worker_id,
            client,
            owner_timeout,
            |request, binding| {
                client
                    .dispatch_bacnet_server_rpc(request.clone(), binding.clone(), owner_timeout)
                    .map_err(|_| WorkerUdsError::RuntimeOwnerRejected)
            },
        )
    }

    /// Receive one authenticated batch without borrowing StationRuntime or
    /// WorkerIngressHub. The owner client performs the final lease and identity
    /// revalidation before this endpoint sends ACK.
    pub fn receive_and_forward(
        &mut self,
        worker_id: &str,
        client: &StationRuntimeControlClient,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
        owner_timeout: Duration,
    ) -> Result<(PeerIdentity, WorkerFrameHeader, SequenceAcceptance, usize), WorkerUdsError> {
        let binding = match client.active_ingress_binding(worker_id, owner_timeout) {
            Ok(Some(binding)) => binding,
            Ok(None) => {
                self.deactivate(worker_id);
                return Err(WorkerUdsError::BindingNotAdmitted);
            }
            Err(_) => {
                return Err(WorkerUdsError::RuntimeOwnerRejected);
            }
        };
        let identity = binding.endpoint_identity();
        if self.active_endpoint_identity(worker_id) != Some(&identity) {
            self.deactivate(worker_id);
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        let active = self
            .endpoints
            .get(worker_id)
            .ok_or(WorkerUdsError::WorkerNotReady)?;
        active.endpoint.receive_and_forward(
            client,
            &identity,
            receive_timestamp_ns,
            server_timestamp_ns,
            owner_timeout,
        )
    }

    pub fn receive_and_enqueue(
        &mut self,
        worker_id: &str,
        hub: &mut WorkerIngressHub,
        runtime: &mut StationRuntime,
        now_monotonic_ms: u64,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
    ) -> Result<(PeerIdentity, WorkerFrameHeader, SequenceAcceptance, usize), WorkerUdsError> {
        let binding = match runtime.active_worker_ingress_binding(worker_id, now_monotonic_ms) {
            Some(binding) => binding,
            None => {
                self.deactivate(worker_id);
                return Err(WorkerUdsError::BindingNotAdmitted);
            }
        };
        let matches = self.endpoints.get(worker_id).is_some_and(|active| {
            binding.process_identity().pid == active.pid
                && binding.generation() == active.generation
                && active.binding_identity.as_ref() == Some(&binding.endpoint_identity())
        });
        if !matches {
            self.deactivate(worker_id);
            return Err(WorkerUdsError::BindingNotAdmitted);
        }
        let active = self
            .endpoints
            .get(worker_id)
            .ok_or(WorkerUdsError::WorkerNotReady)?;
        active.endpoint.receive_and_enqueue_trusted(
            hub,
            runtime,
            &binding,
            now_monotonic_ms,
            receive_timestamp_ns,
            server_timestamp_ns,
        )
    }

    /// Synchronously remove one endpoint before a Worker stop/restart operation.
    pub fn deactivate(&mut self, worker_id: &str) -> bool {
        let removed = self.endpoints.remove(worker_id).is_some();
        if let Some(state) = self.arm_states.get_mut(worker_id) {
            state.revoke();
        }
        removed
    }

    pub fn deactivate_all(&mut self) {
        self.endpoints.clear();
        for state in self.arm_states.values_mut() {
            state.revoke();
        }
    }

    pub fn endpoint_arm_state(&self, worker_id: &str) -> Option<&EndpointArmState> {
        self.arm_states.get(worker_id)
    }

    pub fn active_endpoint_identity(&self, worker_id: &str) -> Option<&EndpointBindingIdentity> {
        self.endpoints.get(worker_id)?.binding_identity.as_ref()
    }

    pub fn active_binding(&self, worker_id: &str) -> Option<(u32, u64)> {
        self.endpoints
            .get(worker_id)
            .map(|active| (active.pid, active.generation))
    }

    pub fn registered_worker_ids(&self) -> Vec<String> {
        self.registrations.keys().cloned().collect()
    }

    pub fn sequence_diagnostics(
        &self,
        worker_id: &str,
    ) -> Result<WorkerSequenceDiagnostics, WorkerUdsError> {
        self.endpoints
            .get(worker_id)
            .ok_or(WorkerUdsError::WorkerNotReady)?
            .endpoint
            .sequence_diagnostics()
    }
}

impl Default for WorkerUdsEndpointManager {
    fn default() -> Self {
        Self::new()
    }
}

fn valid_worker_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() < 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

#[cfg(target_os = "linux")]
fn peer_identity(stream: &UnixStream) -> Result<PeerIdentity, WorkerUdsError> {
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut credentials as *mut _ as *mut libc::c_void,
            &mut length,
        )
    };
    if result != 0 || length as usize != std::mem::size_of::<libc::ucred>() {
        return Err(WorkerUdsError::PeerCredentialsUnavailable);
    }
    Ok(PeerIdentity {
        pid: credentials.pid as u32,
        uid: credentials.uid,
        gid: credentials.gid,
    })
}

#[cfg(not(target_os = "linux"))]
fn peer_identity(_stream: &UnixStream) -> Result<PeerIdentity, WorkerUdsError> {
    Err(WorkerUdsError::PeerCredentialsUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker_contract::{
        WORKER_FRAME_MAGIC, WORKER_PROTOCOL_MAJOR, WORKER_PROTOCOL_MINOR,
    };

    fn private_test_dir(label: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("avic-uds-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn endpoint_config_release_is_idempotent_and_preserves_fencing_state() {
        let dir = private_test_dir("runtime-release");
        let owner = unsafe { libc::geteuid() };
        let policy = WorkerUdsRuntimeDirectory::open(&dir, owner).unwrap();
        let mut manager = WorkerUdsEndpointManager::new_with_runtime_directory(policy);
        manager
            .register_endpoint_config(
                "bacnet-a",
                "trusted:bacnet-site-a",
                dir.join("bacnet-a.sock"),
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(manager.arm_states.contains_key("bacnet-a"));
        manager.unregister_endpoint_config("bacnet-a").unwrap();
        assert!(!manager.registrations.contains_key("bacnet-a"));
        assert!(manager.arm_states.contains_key("bacnet-a"));
        manager.unregister_endpoint_config("bacnet-a").unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn runtime_directory_requires_canonical_private_service_owned_directory() {
        use std::os::unix::fs::PermissionsExt;
        let dir = private_test_dir("runtime-policy");
        let owner = unsafe { libc::geteuid() };
        let policy = WorkerUdsRuntimeDirectory::open(&dir, owner).unwrap();
        assert_eq!(
            policy.endpoint_path("bacnet-a").unwrap(),
            dir.join("bacnet-a.sock")
        );
        let mut unconfigured = WorkerUdsEndpointManager::new();
        assert!(unconfigured
            .register_endpoint_config(
                "bacnet-a",
                "trusted:bacnet-site-a",
                dir.join("bacnet-a.sock"),
                Duration::from_secs(2),
            )
            .is_err());
        let mut manager = WorkerUdsEndpointManager::new_with_runtime_directory(policy);
        let expected = dir.join("bacnet-a.sock");
        assert_eq!(
            manager.endpoint_path_for_worker("bacnet-a").unwrap(),
            expected
        );
        assert!(manager.endpoint_path_for_worker("../escape").is_err());
        assert!(manager
            .register_endpoint_config(
                "bacnet-a",
                "trusted:bacnet-site-a",
                dir.join("attacker.sock"),
                Duration::from_secs(2),
            )
            .is_err());
        manager
            .register_endpoint_config(
                "bacnet-a",
                "trusted:bacnet-site-a",
                expected,
                Duration::from_secs(2),
            )
            .unwrap();

        let public_dir = dir.join("public");
        fs::create_dir(&public_dir).unwrap();
        fs::set_permissions(&public_dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(WorkerUdsRuntimeDirectory::open(&public_dir, owner).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    fn frame(worker_id: &str) -> Vec<u8> {
        let mut bytes = vec![0u8; WORKER_HEADER_SIZE];
        bytes[0..4].copy_from_slice(&WORKER_FRAME_MAGIC.to_be_bytes());
        bytes[4..6].copy_from_slice(&WORKER_PROTOCOL_MAJOR.to_be_bytes());
        bytes[6..8].copy_from_slice(&WORKER_PROTOCOL_MINOR.to_be_bytes());
        bytes[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
        bytes[10..12].copy_from_slice(&3u16.to_be_bytes()); // TELEMETRY_BATCH
        bytes[16..20].copy_from_slice(&0u32.to_be_bytes());
        bytes[20..20 + worker_id.len()].copy_from_slice(worker_id.as_bytes());
        bytes[84..92].copy_from_slice(&1u64.to_be_bytes());
        bytes[92..100].copy_from_slice(&1u64.to_be_bytes());
        bytes[100..108].copy_from_slice(&1u64.to_be_bytes());
        bytes
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dedicated_endpoint_authenticates_current_process_and_worker_frame() {
        use std::os::unix::net::UnixStream;
        use std::thread;
        let dir = private_test_dir("valid");
        let path = dir.join("bacnet-a.sock");
        let peer = PeerIdentity {
            pid: std::process::id(),
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = WorkerUdsEndpoint::bind(
            &path,
            "bacnet-a",
            "source:bacnet-a",
            peer,
            1,
            Duration::from_secs(2),
        )
        .unwrap();
        let send_path = path.clone();
        let sender = thread::spawn(move || {
            let mut stream = UnixStream::connect(send_path).unwrap();
            use std::io::Write;
            stream.write_all(&frame("bacnet-a")).unwrap();
        });
        let (actual, header, acceptance, _) = endpoint.receive_one().unwrap();
        assert_eq!(acceptance.gap, None);
        sender.join().unwrap();
        assert_eq!(actual, peer);
        assert_eq!(header.worker_id, "bacnet-a");
        drop(endpoint);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn endpoint_decodes_telemetry_with_host_bound_source_and_generation() {
        use crate::driver_admission::{
            test_complete_evidence, DriverAdmissionGate, DriverProtocol,
        };
        use crate::station_runtime::StationRuntime;
        use crate::worker_ingress::{WorkerIngressLimits, WorkerLaneLimits};
        use std::os::unix::net::UnixStream;
        use std::thread;
        let dir = private_test_dir("decode");
        let path = dir.join("bacnet-a.sock");
        let peer = PeerIdentity {
            pid: std::process::id(),
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = WorkerUdsEndpoint::bind(
            &path,
            "bacnet-a",
            "trusted:bacnet-site-a",
            peer,
            1,
            Duration::from_secs(2),
        )
        .unwrap();
        let mut hub = WorkerIngressHub::new(WorkerIngressLimits {
            max_workers: 2,
            per_worker: WorkerLaneLimits {
                max_items: 4,
                max_bytes: 4096,
            },
            total_items: 8,
            total_bytes: 8192,
        })
        .unwrap();
        let approval = DriverAdmissionGate::evaluate(
            "bacnet-a",
            DriverProtocol::BacnetIp,
            test_complete_evidence(),
        )
        .unwrap();
        hub.register_worker_with_point_allowlist(
            approval,
            "trusted:bacnet-site-a",
            vec!["ahu.supply_temp".to_owned()],
        )
        .unwrap();
        let send_path = path.clone();
        let sender = thread::spawn(move || {
            let payload = br#"{"schema_version":1,"items":[{"point_id":"ahu.supply_temp","value":22.25,"quality":"GOOD","sequence":9}]}"#;
            let mut bytes = vec![0u8; WORKER_HEADER_SIZE + payload.len()];
            bytes[0..4].copy_from_slice(&WORKER_FRAME_MAGIC.to_be_bytes());
            bytes[4..6].copy_from_slice(&WORKER_PROTOCOL_MAJOR.to_be_bytes());
            bytes[6..8].copy_from_slice(&WORKER_PROTOCOL_MINOR.to_be_bytes());
            bytes[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
            bytes[10..12].copy_from_slice(&3u16.to_be_bytes());
            bytes[16..20].copy_from_slice(&(payload.len() as u32).to_be_bytes());
            bytes[20..28].copy_from_slice(b"bacnet-a");
            bytes[84..92].copy_from_slice(&1u64.to_be_bytes());
            bytes[92..100].copy_from_slice(&1u64.to_be_bytes());
            bytes[100..108].copy_from_slice(&77u64.to_be_bytes());
            bytes[WORKER_HEADER_SIZE..].copy_from_slice(payload);
            let mut stream = UnixStream::connect(send_path).unwrap();
            use std::io::{Read, Write};
            stream.write_all(&bytes).unwrap();
            let mut reply = vec![0u8; WORKER_HEADER_SIZE];
            stream.read_exact(&mut reply).unwrap();
            reply
        });
        let (actual, header, _, count) = endpoint.receive_and_enqueue(&mut hub, 100, 101).unwrap();
        let reply = sender.join().unwrap();
        let reply_header = validate_worker_frame(&reply).unwrap();
        assert_eq!(reply_header.kind, WorkerFrameKind::Ack);
        assert_eq!(reply_header.correlation_id, 77);
        assert_eq!(actual, peer);
        assert_eq!(header.worker_id, "bacnet-a");
        assert_eq!(count, 1);
        let mut runtime = StationRuntime::new("site-a", 1).unwrap();
        runtime.start().unwrap();
        assert!(matches!(
            hub.publish_next(&mut runtime, 100),
            crate::worker_ingress::WorkerPublishOutcome::Quarantined {
                worker_id,
                error: crate::station_runtime::PointPublishError::SessionNotAdmitted,
            } if worker_id == "bacnet-a"
        ));
        assert!(runtime.point_snapshot("ahu.supply_temp").is_none());
        assert_eq!(hub.stats().quarantined_items, 1);
        drop(endpoint);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn full_lane_does_not_commit_sequence_and_same_frame_can_retry() {
        use crate::driver_admission::{
            test_complete_evidence, DriverAdmissionGate, DriverProtocol,
        };
        use crate::worker_ingress::{WorkerIngressLimits, WorkerLaneLimits};
        use std::os::unix::net::UnixStream;
        use std::thread;

        let dir = private_test_dir("retry");
        let path = dir.join("bacnet-a.sock");
        let peer = PeerIdentity {
            pid: std::process::id(),
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = WorkerUdsEndpoint::bind(
            &path,
            "bacnet-a",
            "trusted:bacnet-site-a",
            peer,
            1,
            Duration::from_secs(2),
        )
        .unwrap();
        let payload = br#"{"schema_version":1,"items":[{"point_id":"p1","value":1,"quality":"GOOD","sequence":1},{"point_id":"p2","value":2,"quality":"GOOD","sequence":1}]}"#;
        let mut frame_bytes = vec![0u8; WORKER_HEADER_SIZE + payload.len()];
        frame_bytes[0..4].copy_from_slice(&WORKER_FRAME_MAGIC.to_be_bytes());
        frame_bytes[4..6].copy_from_slice(&WORKER_PROTOCOL_MAJOR.to_be_bytes());
        frame_bytes[6..8].copy_from_slice(&WORKER_PROTOCOL_MINOR.to_be_bytes());
        frame_bytes[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
        frame_bytes[10..12].copy_from_slice(&3u16.to_be_bytes());
        frame_bytes[16..20].copy_from_slice(&(payload.len() as u32).to_be_bytes());
        frame_bytes[20..28].copy_from_slice(b"bacnet-a");
        frame_bytes[84..92].copy_from_slice(&1u64.to_be_bytes());
        frame_bytes[92..100].copy_from_slice(&1u64.to_be_bytes());
        frame_bytes[100..108].copy_from_slice(&77u64.to_be_bytes());
        frame_bytes[WORKER_HEADER_SIZE..].copy_from_slice(payload);

        let make_hub = |max_items| {
            let mut hub = WorkerIngressHub::new(WorkerIngressLimits {
                max_workers: 2,
                per_worker: WorkerLaneLimits {
                    max_items,
                    max_bytes: 4096,
                },
                total_items: 4,
                total_bytes: 8192,
            })
            .unwrap();
            let approval = DriverAdmissionGate::evaluate(
                "bacnet-a",
                DriverProtocol::BacnetIp,
                test_complete_evidence(),
            )
            .unwrap();
            hub.register_worker_with_point_allowlist(
                approval,
                "trusted:bacnet-site-a",
                vec!["ahu.supply_temp".to_owned()],
            )
            .unwrap();
            hub
        };
        let send = |bytes: Vec<u8>, socket: PathBuf| {
            thread::spawn(move || {
                let mut stream = UnixStream::connect(socket).unwrap();
                use std::io::{Read, Write};
                stream.write_all(&bytes).unwrap();
                let mut reply = vec![0u8; WORKER_HEADER_SIZE];
                stream.read_exact(&mut reply).unwrap();
                let payload_len = u32::from_be_bytes(reply[16..20].try_into().unwrap()) as usize;
                reply.resize(WORKER_HEADER_SIZE + payload_len, 0);
                stream.read_exact(&mut reply[WORKER_HEADER_SIZE..]).unwrap();
                reply
            })
        };

        let mut too_small = make_hub(1);
        let first_sender = send(frame_bytes.clone(), path.clone());
        assert!(matches!(
            endpoint.receive_and_enqueue(&mut too_small, 100, 101),
            Err(WorkerUdsError::Ingress(WorkerIngressError::LaneFull))
        ));
        let nack = first_sender.join().unwrap();
        let nack_header = validate_worker_frame(&nack).unwrap();
        assert_eq!(nack_header.kind, WorkerFrameKind::Nack);
        assert_eq!(nack_header.correlation_id, 77);
        assert_eq!(&nack[WORKER_HEADER_SIZE..], &1u16.to_be_bytes());
        assert_eq!(too_small.stats().queued_items, 0);

        let mut recovered = make_hub(2);
        let retry_sender = send(frame_bytes, path.clone());
        let (_, header, _, count) = endpoint
            .receive_and_enqueue(&mut recovered, 102, 103)
            .unwrap();
        let ack = retry_sender.join().unwrap();
        assert_eq!(
            validate_worker_frame(&ack).unwrap().kind,
            WorkerFrameKind::Ack
        );
        assert_eq!(header.sequence, 1);
        assert_eq!(count, 2);
        assert_eq!(recovered.stats().queued_items, 2);
        drop(endpoint);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn endpoint_manager_deactivates_when_supervisor_identity_cannot_be_read() {
        use crate::driver_admission::{
            test_complete_evidence, DriverAdmissionGate, DriverProtocol,
        };
        use crate::worker_ingress::{WorkerIngressLimits, WorkerLaneLimits};
        let dir = private_test_dir("manager-fail-closed");
        let path = dir.join("worker.sock");
        let mut hub = WorkerIngressHub::new(WorkerIngressLimits {
            max_workers: 1,
            per_worker: WorkerLaneLimits {
                max_items: 4,
                max_bytes: 4096,
            },
            total_items: 4,
            total_bytes: 4096,
        })
        .unwrap();
        let approval = DriverAdmissionGate::evaluate(
            "bacnet-fail-closed",
            DriverProtocol::BacnetIp,
            test_complete_evidence(),
        )
        .unwrap();
        let mut manager = WorkerUdsEndpointManager::new();
        manager
            .register_worker(
                &mut hub,
                approval,
                "trusted:bacnet-fail-closed",
                path.clone(),
                Duration::from_secs(2),
                vec!["ahu.supply_temp".to_owned()],
            )
            .unwrap();
        let descriptor = manager
            .client_descriptor("bacnet-fail-closed", 1, Duration::from_secs(1))
            .unwrap();
        assert_eq!(descriptor["worker_id"], "bacnet-fail-closed");
        assert_eq!(descriptor["generation"], 1);
        assert_eq!(descriptor["expected_server_pid"], std::process::id());
        assert_eq!(descriptor["endpoint"], path.to_string_lossy().as_ref());
        let ready = WorkerRuntimeBinding {
            worker_id: "bacnet-fail-closed".into(),
            pid: Some(std::process::id()),
            generation: 1,
            lifecycle_state: WorkerLifecycleState::Ready,
        };
        assert_eq!(
            manager.reconcile(&ready),
            Ok(WorkerUdsReconcileOutcome::Bound)
        );
        assert!(path.exists());

        let mut runtime = StationRuntime::new("test-station", 1).unwrap();
        runtime.start().unwrap();
        let results = manager.reconcile_from_runtime(&runtime, 0);
        assert!(matches!(
            results.as_slice(),
            [(_, Ok(WorkerUdsReconcileOutcome::Inactive))]
        ));
        assert_eq!(manager.active_binding("bacnet-fail-closed"), None);
        assert!(!path.exists());
        drop(manager);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn endpoint_manager_binds_only_ready_and_rebinds_on_generation_change() {
        use crate::driver_admission::{
            test_complete_evidence, DriverAdmissionGate, DriverProtocol,
        };
        use crate::worker_ingress::{WorkerIngressLimits, WorkerLaneLimits};
        let dir = private_test_dir("manager-lifecycle");
        let path = dir.join("worker.sock");
        let mut hub = WorkerIngressHub::new(WorkerIngressLimits {
            max_workers: 2,
            per_worker: WorkerLaneLimits {
                max_items: 8,
                max_bytes: 4096,
            },
            total_items: 16,
            total_bytes: 8192,
        })
        .unwrap();
        let approval = DriverAdmissionGate::evaluate(
            "bacnet-a",
            DriverProtocol::BacnetIp,
            test_complete_evidence(),
        )
        .unwrap();
        let mut manager = WorkerUdsEndpointManager::new();
        manager
            .register_worker(
                &mut hub,
                approval,
                "trusted:bacnet-site-a",
                path.clone(),
                Duration::from_secs(2),
                vec!["ahu.supply_temp".to_owned()],
            )
            .unwrap();
        let starting = WorkerRuntimeBinding {
            worker_id: "bacnet-a".into(),
            pid: Some(std::process::id()),
            generation: 1,
            lifecycle_state: WorkerLifecycleState::Starting,
        };
        assert_eq!(
            manager.reconcile(&starting),
            Ok(WorkerUdsReconcileOutcome::Inactive)
        );
        assert!(!path.exists());

        let ready = WorkerRuntimeBinding {
            lifecycle_state: WorkerLifecycleState::Ready,
            ..starting.clone()
        };
        assert_eq!(
            manager.reconcile(&ready),
            Ok(WorkerUdsReconcileOutcome::Bound)
        );
        assert!(path.exists());
        assert_eq!(
            manager.active_binding("bacnet-a"),
            Some((std::process::id(), 1))
        );
        assert_eq!(
            manager.reconcile(&ready),
            Ok(WorkerUdsReconcileOutcome::Unchanged)
        );

        let next_generation = WorkerRuntimeBinding {
            generation: 2,
            ..ready.clone()
        };
        assert_eq!(
            manager.reconcile(&next_generation),
            Ok(WorkerUdsReconcileOutcome::Rebound)
        );
        assert_eq!(
            manager.active_binding("bacnet-a"),
            Some((std::process::id(), 2))
        );

        assert_eq!(
            manager.reconcile(&starting),
            Ok(WorkerUdsReconcileOutcome::Unbound)
        );
        assert!(!path.exists());
        drop(manager);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn endpoint_socket_file_is_private() {
        use std::os::unix::fs::MetadataExt;
        let dir = private_test_dir("socket-mode");
        let path = dir.join("worker.sock");
        let peer = PeerIdentity {
            pid: std::process::id(),
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = WorkerUdsEndpoint::bind(
            &path,
            "worker-a",
            "source:worker-a",
            peer,
            1,
            Duration::from_secs(1),
        )
        .unwrap();
        let metadata = fs::symlink_metadata(&path).unwrap();
        assert_eq!(metadata.mode() & 0o777, 0o600);
        drop(endpoint);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn endpoint_rejects_wrong_kernel_peer_pid() {
        use std::os::unix::net::UnixStream;
        use std::thread;
        let dir = private_test_dir("peer-mismatch");
        let path = dir.join("worker.sock");
        let expected = PeerIdentity {
            pid: std::process::id().saturating_add(1),
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = WorkerUdsEndpoint::bind(
            &path,
            "worker-a",
            "source:worker-a",
            expected,
            1,
            Duration::from_secs(2),
        )
        .unwrap();
        let send_path = path.clone();
        let sender = thread::spawn(move || {
            let _stream = UnixStream::connect(send_path).unwrap();
        });
        assert!(matches!(
            endpoint.receive_one(),
            Err(WorkerUdsError::PeerIdentityMismatch { .. })
        ));
        sender.join().unwrap();
        drop(endpoint);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn endpoint_rejects_non_private_parent_directory() {
        let path =
            std::env::temp_dir().join(format!("avic-uds-insecure-{}.sock", std::process::id()));
        let peer = PeerIdentity {
            pid: std::process::id(),
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        assert!(matches!(
            WorkerUdsEndpoint::bind(
                &path,
                "worker-a",
                "source:worker-a",
                peer,
                1,
                Duration::from_secs(1)
            ),
            Err(WorkerUdsError::Io(_))
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn idle_endpoint_has_a_bounded_accept_deadline() {
        let dir = private_test_dir("timeout");
        let path = dir.join("bacnet-a.sock");
        let peer = PeerIdentity {
            pid: std::process::id(),
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = WorkerUdsEndpoint::bind(
            &path,
            "bacnet-a",
            "source:bacnet-a",
            peer,
            1,
            Duration::from_millis(20),
        )
        .unwrap();
        let started = std::time::Instant::now();
        assert_eq!(endpoint.receive_one(), Err(WorkerUdsError::AcceptTimeout));
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(endpoint);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn endpoint_rejects_replayed_sequence_across_connections() {
        use std::os::unix::net::UnixStream;
        use std::thread;
        let dir = private_test_dir("replay");
        let path = dir.join("worker.sock");
        let peer = PeerIdentity {
            pid: std::process::id(),
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = WorkerUdsEndpoint::bind(
            &path,
            "bacnet-a",
            "source:bacnet-a",
            peer,
            1,
            Duration::from_secs(2),
        )
        .unwrap();
        let send = |socket: PathBuf, correlation_id: u64| {
            thread::spawn(move || {
                let mut bytes = frame("bacnet-a");
                bytes[100..108].copy_from_slice(&correlation_id.to_be_bytes());
                let mut stream = UnixStream::connect(socket).unwrap();
                use std::io::Write;
                stream.write_all(&bytes).unwrap();
            })
        };
        send(path.clone(), 1).join().unwrap();
        assert!(endpoint.receive_one().is_ok());
        // Same frame sequence with a different correlation is not an exact retry.
        send(path.clone(), 2).join().unwrap();
        assert!(matches!(
            endpoint.receive_one(),
            Err(WorkerUdsError::Session(
                WorkerSessionError::ReplayOrOutOfOrder { .. }
            ))
        ));
        drop(endpoint);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn endpoint_rejects_frame_for_another_worker() {
        use std::os::unix::net::UnixStream;
        use std::thread;
        let dir = private_test_dir("mismatch");
        let path = dir.join("bacnet-a.sock");
        let peer = PeerIdentity {
            pid: std::process::id(),
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = WorkerUdsEndpoint::bind(
            &path,
            "bacnet-a",
            "source:bacnet-a",
            peer,
            1,
            Duration::from_secs(2),
        )
        .unwrap();
        let send_path = path.clone();
        let sender = thread::spawn(move || {
            let mut stream = UnixStream::connect(send_path).unwrap();
            use std::io::Write;
            stream.write_all(&frame("modbus-b")).unwrap();
        });
        assert!(matches!(
            endpoint.receive_one(),
            Err(WorkerUdsError::WorkerIdMismatch { .. })
        ));
        sender.join().unwrap();
        drop(endpoint);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn c_uds_client_interoperates_with_rust_worker_endpoint_end_to_end() {
        use crate::driver_admission::{
            test_complete_evidence, DriverAdmissionGate, DriverProtocol,
        };
        use crate::station_runtime::StationRuntime;
        use crate::worker_ingress::{WorkerIngressLimits, WorkerLaneLimits};
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::unix::fs::PermissionsExt;
        use std::process::{Command, Stdio};

        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let sdk = manifest.join("../../native-workers/worker-data-plane-v1");
        let executable =
            std::env::temp_dir().join(format!("avic-c-uds-e2e-{}", std::process::id()));
        let compile = Command::new("cc")
            .arg("-std=c11")
            .arg("-Wall")
            .arg("-Wextra")
            .arg("-Wpedantic")
            .arg("-Werror")
            .arg("-I")
            .arg(sdk.join("include"))
            .arg("-I")
            .arg(sdk.join("transport"))
            .arg("-o")
            .arg(&executable)
            .arg(sdk.join("tests/rust_uds_e2e_client.c"))
            .arg(sdk.join("src/avic_worker_data_v1.c"))
            .arg(sdk.join("transport/avic_worker_uds_client.c"))
            .arg(sdk.join("transport/avic_worker_retry.c"))
            .output()
            .expect("invoke the platform C compiler for the C/Rust transport test");
        assert!(
            compile.status.success(),
            "C helper compile failed: {}",
            String::from_utf8_lossy(&compile.stderr)
        );

        let dir = private_test_dir("c-rust-e2e");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("bacnet-a.sock");
        let mut child = Command::new(&executable)
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the C Worker Data Plane client");
        let stdout = child.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut pid_line = String::new();
        reader.read_line(&mut pid_line).unwrap();
        let client_pid: u32 = pid_line.trim().parse().unwrap();

        let peer = PeerIdentity {
            pid: client_pid,
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let endpoint = WorkerUdsEndpoint::bind(
            &path,
            "bacnet-a",
            "trusted:bacnet-site-a",
            peer,
            1,
            Duration::from_secs(3),
        )
        .unwrap();
        let mut hub = WorkerIngressHub::new(WorkerIngressLimits {
            max_workers: 2,
            per_worker: WorkerLaneLimits {
                max_items: 4,
                max_bytes: 4096,
            },
            total_items: 8,
            total_bytes: 8192,
        })
        .unwrap();
        let approval = DriverAdmissionGate::evaluate(
            "bacnet-a",
            DriverProtocol::BacnetIp,
            test_complete_evidence(),
        )
        .unwrap();
        hub.register_worker(approval, "trusted:bacnet-site-a")
            .unwrap();

        writeln!(child.stdin.as_mut().unwrap(), "go").unwrap();
        drop(child.stdin.take());
        let (actual, header, _, count) = endpoint.receive_and_enqueue(&mut hub, 100, 101).unwrap();
        let mut child_output = String::new();
        reader.read_to_string(&mut child_output).unwrap();
        let exit = child.wait().unwrap();
        assert!(exit.success(), "C client failed: {child_output}");
        assert_eq!(child_output.trim(), "0 0");
        assert_eq!(actual, peer);
        assert_eq!(header.worker_id, "bacnet-a");
        assert_eq!(header.correlation_id, 77);
        assert_eq!(count, 1);
        assert_eq!(hub.stats().queued_items, 1);

        let mut runtime = StationRuntime::new("site-a", 1).unwrap();
        runtime.start().unwrap();
        assert!(matches!(
            hub.publish_next(&mut runtime, 100),
            crate::worker_ingress::WorkerPublishOutcome::Quarantined {
                worker_id,
                error: crate::station_runtime::PointPublishError::SessionNotAdmitted,
            } if worker_id == "bacnet-a"
        ));
        assert!(runtime.point_snapshot("ahu.supply_temp").is_none());
        assert_eq!(hub.stats().quarantined_items, 1);

        drop(endpoint);
        fs::remove_dir_all(dir).unwrap();
        let _ = fs::remove_file(executable);
    }
}

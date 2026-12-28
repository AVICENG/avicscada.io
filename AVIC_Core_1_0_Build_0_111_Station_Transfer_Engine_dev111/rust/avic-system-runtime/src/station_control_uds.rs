//! Linux-only Station Runtime Control Plane UDS endpoint.
//!
//! This endpoint is distinct from Host Control UDS (Python Core -> Supervisor).
//! It authenticates the peer with SO_PEERCRED, completes the mutual session
//! handshake, then submits bounded AVCS v1 frames through the Runtime owner.
//! The legacy serve_one_control_stream path is intentionally not used here.

use crate::control_protocol::{
    read_control_stream_frame, write_control_stream_frame, ControlEnvelope, ControlMessageType,
};
use crate::session_auth::{generate_nonce, SessionContext, SessionReplayGuard};
use crate::station_control_handshake::{
    perform_supervisor_handshake_with_key, serve_authenticated_control_stream_until,
    StationControlCredentialProvider,
};
use crate::station_control_rpc::{
    StationControlRpcOperation, StationControlRpcRequest, StationControlRpcResponse,
    StationControlRpcStatus, StationControlRuntimeIdentity, STATION_CONTROL_RPC_VERSION,
};
use crate::station_control_service::StationRuntimeControlClient;
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Component, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_CONNECTION_WORKERS: usize = 32;
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StationUdsPeerCredentials {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StationUdsPeerPolicy {
    pub uid: u32,
    pub gid: u32,
    pub expected_pid: Option<u32>,
}

impl StationUdsPeerPolicy {
    fn allows(&self, peer: &StationUdsPeerCredentials) -> bool {
        peer.pid > 0
            && peer.uid == self.uid
            && peer.gid == self.gid
            && self.expected_pid.is_none_or(|pid| pid == peer.pid)
    }
}

#[derive(Clone)]
pub struct StationControlUdsConfig {
    pub socket_path: PathBuf,
    pub host_uid: u32,
    pub allowed_peers: Vec<StationUdsPeerPolicy>,
    /// Trusted SecretStore/OS credential bridge. No default provider exists.
    pub credentials: Arc<dyn StationControlCredentialProvider>,
    pub connection_workers: usize,
    pub request_timeout: Duration,
}

impl StationControlUdsConfig {
    fn validate(&self) -> io::Result<()> {
        if !self.socket_path.is_absolute()
            || self
                .socket_path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station UDS path must be absolute and contain no parent traversal",
            ));
        }
        if self.allowed_peers.is_empty()
            || self
                .allowed_peers
                .iter()
                .any(|peer| peer.expected_pid == Some(0) || peer.gid != self.allowed_peers[0].gid)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station UDS peer allowlist must use one non-empty GID scope",
            ));
        }
        if !(1..=MAX_CONNECTION_WORKERS).contains(&self.connection_workers) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station UDS worker count must be in 1..=32",
            ));
        }
        if self.request_timeout.is_zero() || self.request_timeout > Duration::from_secs(30) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station UDS deadline must be in 1ms..=30s",
            ));
        }
        Ok(())
    }
}

struct SocketIdentity {
    device: u64,
    inode: u64,
    uid: u32,
    gid: u32,
}

struct SocketPathGuard {
    path: PathBuf,
    identity: SocketIdentity,
}

impl Drop for SocketPathGuard {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.path) {
            if metadata.file_type().is_socket()
                && metadata.dev() == self.identity.device
                && metadata.ino() == self.identity.inode
                && metadata.uid() == self.identity.uid
                && metadata.gid() == self.identity.gid
            {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

pub struct StationControlUdsServer {
    listener: UnixListener,
    _socket_guard: SocketPathGuard,
    config: StationControlUdsConfig,
}

enum ConnectionWork {
    Stream {
        stream: UnixStream,
        deadline: Instant,
    },
    Shutdown,
}

impl StationControlUdsServer {
    pub fn bind(config: StationControlUdsConfig) -> io::Result<Self> {
        config.validate()?;
        let parent = config.socket_path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station UDS socket parent is missing",
            )
        })?;
        let canonical_parent = fs::canonicalize(parent)?;
        if canonical_parent.as_path() != parent {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station UDS parent must be canonical and must not traverse symlinks",
            ));
        }
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(parent)?;
        let parent_metadata = directory.metadata()?;
        let path_metadata = fs::symlink_metadata(parent)?;
        let allowed_gid = config.allowed_peers[0].gid;
        if !parent_metadata.is_dir()
            || parent_metadata.uid() != config.host_uid
            || parent_metadata.dev() != path_metadata.dev()
            || parent_metadata.ino() != path_metadata.ino()
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station UDS parent must be the verified real directory owned by Host UID",
            ));
        }
        if parent_metadata.mode() & 0o777 == 0o700 {
            if unsafe { libc::fchown(directory.as_raw_fd(), config.host_uid, allowed_gid) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if unsafe { libc::fchmod(directory.as_raw_fd(), 0o710) } != 0 {
                return Err(io::Error::last_os_error());
            }
        } else if parent_metadata.mode() & 0o777 != 0o710 || parent_metadata.gid() != allowed_gid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station UDS parent must be mode 0710 and grouped to the authorized Runtime GID",
            ));
        }
        let secured_parent = directory.metadata()?;
        if secured_parent.uid() != config.host_uid
            || secured_parent.gid() != allowed_gid
            || secured_parent.mode() & 0o777 != 0o710
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station UDS parent did not retain the required owner/group/mode",
            ));
        }
        match fs::symlink_metadata(&config.socket_path) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "Station UDS socket already exists; refusing stale-path cleanup",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(&config.socket_path)?;
        let created = fs::symlink_metadata(&config.socket_path)?;
        let mut guard = SocketPathGuard {
            path: config.socket_path.clone(),
            identity: SocketIdentity {
                device: created.dev(),
                inode: created.ino(),
                uid: created.uid(),
                gid: created.gid(),
            },
        };
        // Pin the filesystem socket inode itself. A UnixListener descriptor is
        // a socket endpoint, not a stable descriptor for chmod/chown of the
        // directory entry. O_PATH + O_NOFOLLOW prevents following a swapped
        // symlink, while openat keeps lookup relative to the verified parent.
        let socket_name = config.socket_path.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station UDS socket filename is missing",
            )
        })?;
        let socket_name = CString::new(socket_name.as_bytes()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station UDS socket filename contains a NUL byte",
            )
        })?;
        let socket_fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                socket_name.as_ptr(),
                libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if socket_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returned a new descriptor owned by this scope.
        let socket_inode = unsafe { std::fs::File::from_raw_fd(socket_fd) };
        let opened = socket_inode.metadata()?;
        if !opened.file_type().is_socket()
            || opened.dev() != created.dev()
            || opened.ino() != created.ino()
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station UDS socket inode changed during secure open",
            ));
        }

        // AT_EMPTY_PATH applies both operations to the pinned inode, not to a
        // path that an attacker could replace between verification and chmod.
        let empty_path = c"".as_ptr() as *const libc::c_char;
        if unsafe {
            libc::fchownat(
                socket_inode.as_raw_fd(),
                empty_path,
                config.host_uid,
                allowed_gid,
                libc::AT_EMPTY_PATH,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        if unsafe {
            libc::fchmodat(
                socket_inode.as_raw_fd(),
                empty_path,
                0o660,
                libc::AT_EMPTY_PATH,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }

        let secured_socket = socket_inode.metadata()?;
        if !secured_socket.file_type().is_socket()
            || secured_socket.dev() != created.dev()
            || secured_socket.ino() != created.ino()
            || secured_socket.uid() != config.host_uid
            || secured_socket.gid() != allowed_gid
            || secured_socket.mode() & 0o777 != 0o660
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station UDS pinned socket inode failed owner/group/mode verification",
            ));
        }
        // Cleanup may unlink only this exact inode, and only if the path still
        // names it when the guard is dropped.
        guard.identity = SocketIdentity {
            device: secured_socket.dev(),
            inode: secured_socket.ino(),
            uid: secured_socket.uid(),
            gid: secured_socket.gid(),
        };

        // Final path verification detects replacement after the inode was
        // secured; it never changes the identity adopted by the cleanup guard.
        let metadata = fs::symlink_metadata(&config.socket_path)?;
        if !metadata.file_type().is_socket()
            || metadata.dev() != secured_socket.dev()
            || metadata.ino() != secured_socket.ino()
            || metadata.uid() != config.host_uid
            || metadata.gid() != allowed_gid
            || metadata.mode() & 0o777 != 0o660
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station UDS socket path no longer names the verified inode",
            ));
        }
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            _socket_guard: guard,
            config,
        })
    }

    pub fn run(
        self,
        client: StationRuntimeControlClient,
        shutdown: Arc<AtomicBool>,
        replay_guard: Arc<Mutex<SessionReplayGuard>>,
    ) -> io::Result<()> {
        let (sender, receiver) =
            mpsc::sync_channel::<ConnectionWork>(self.config.connection_workers * 2);
        let receiver = Arc::new(Mutex::new(receiver));
        let mut workers: Vec<JoinHandle<()>> = Vec::with_capacity(self.config.connection_workers);
        for index in 0..self.config.connection_workers {
            let worker_receiver = Arc::clone(&receiver);
            let worker_client = client.clone();
            let credentials = Arc::clone(&self.config.credentials);
            let worker_replay_guard = Arc::clone(&replay_guard);
            match thread::Builder::new()
                .name(format!("avic-station-control-uds-{index}"))
                .spawn(move || {
                    connection_worker(
                        worker_receiver,
                        worker_client,
                        credentials,
                        worker_replay_guard,
                    )
                }) {
                Ok(worker) => workers.push(worker),
                Err(error) => {
                    for _ in 0..workers.len() {
                        let _ = sender.send(ConnectionWork::Shutdown);
                    }
                    for worker in workers {
                        let _ = worker.join();
                    }
                    return Err(error);
                }
            }
        }
        let result = self.accept_loop(&sender, &shutdown);
        for _ in 0..workers.len() {
            let _ = sender.send(ConnectionWork::Shutdown);
        }
        for worker in workers {
            if worker.join().is_err() && result.is_ok() {
                return Err(io::Error::other("Station UDS worker thread panicked"));
            }
        }
        result
    }

    fn accept_loop(
        &self,
        sender: &SyncSender<ConnectionWork>,
        shutdown: &AtomicBool,
    ) -> io::Result<()> {
        while !shutdown.load(Ordering::Acquire) {
            match self.listener.accept() {
                Ok((stream, _address)) => {
                    let peer = match peer_credentials(&stream) {
                        Ok(peer) => peer,
                        Err(_) => continue,
                    };
                    if !self
                        .config
                        .allowed_peers
                        .iter()
                        .any(|policy| policy.allows(&peer))
                    {
                        continue;
                    }
                    if stream.set_nonblocking(true).is_err() {
                        continue;
                    }
                    let deadline = Instant::now() + self.config.request_timeout;
                    match sender.try_send(ConnectionWork::Stream { stream, deadline }) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                            // Bounded overload behavior: reject the connection.
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(ACCEPT_POLL_INTERVAL);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

fn connection_worker(
    receiver: Arc<Mutex<Receiver<ConnectionWork>>>,
    client: StationRuntimeControlClient,
    credentials: Arc<dyn StationControlCredentialProvider>,
    replay_guard: Arc<Mutex<SessionReplayGuard>>,
) {
    loop {
        let work = {
            let guard = match receiver.lock() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            guard.recv()
        };
        match work {
            Ok(ConnectionWork::Stream {
                mut stream,
                deadline,
            }) => {
                let mut io = DeadlineUnixStream {
                    stream: &mut stream,
                    deadline,
                };
                let _result = serve_authenticated_control_stream_until(
                    &mut io,
                    &client,
                    credentials.as_ref(),
                    &replay_guard,
                    deadline,
                );
                #[cfg(test)]
                if let Err(error) = _result {
                    eprintln!("Station UDS test connection rejected: {error:?}");
                }
            }
            Ok(ConnectionWork::Shutdown) | Err(_) => return,
        }
    }
}

/// Perform one authenticated read-only Station Runtime identity RPC over
/// the existing UDS/AVCS channel. The caller owns the replay guard for the
/// lifetime of the Supervisor process; session key material never leaves the
/// zeroizing handshake object and is used only to authenticate this frame.
#[cfg(target_os = "linux")]
pub fn call_station_runtime_identity_uds(
    socket_path: &std::path::Path,
    key_id: &str,
    secret: Vec<u8>,
    context: SessionContext,
    capability_digest: [u8; 32],
    replay_guard: &mut SessionReplayGuard,
    timeout: Duration,
) -> io::Result<StationControlRuntimeIdentity> {
    let response = call_station_runtime_rpc_uds(
        socket_path,
        key_id,
        secret,
        context.clone(),
        capability_digest,
        replay_guard,
        timeout,
        StationControlRpcOperation::RuntimeIdentity,
        Vec::new(),
    )?;
    let identity: StationControlRuntimeIdentity =
        serde_json::from_slice(&response.body).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Station Runtime identity response body",
            )
        })?;
    if identity.station_id != context.station_id || identity.generation != context.generation {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Runtime identity response is outside authenticated generation",
        ));
    }
    Ok(identity)
}

/// Send one bounded BACnet poll timing measurement over the existing authenticated
/// Station UDS/AVCS channel. The Station owner remains the only scheduler writer.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
pub fn call_station_runtime_record_bacnet_poll_duration_uds(
    socket_path: &std::path::Path,
    key_id: &str,
    secret: Vec<u8>,
    context: SessionContext,
    capability_digest: [u8; 32],
    replay_guard: &mut SessionReplayGuard,
    timeout: Duration,
    frequency: &str,
    duration_ms: u64,
) -> io::Result<()> {
    let body = serde_json::to_vec(
        &crate::station_control_rpc::StationControlRecordPollDuration {
            frequency: frequency.to_owned(),
            duration_ms,
        },
    )
    .map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot encode BACnet poll timing",
        )
    })?;
    let response = call_station_runtime_rpc_uds(
        socket_path,
        key_id,
        secret,
        context,
        capability_digest,
        replay_guard,
        timeout,
        StationControlRpcOperation::RecordBacnetPollDuration,
        body,
    )?;
    if !response.body.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected BACnet poll timing response body",
        ));
    }
    Ok(())
}

/// Register the Worker lane using the signed Station-side admission catalog.
/// Worker identity is taken from the authenticated session. Station resolves
/// source ID and the complete point allowlist from its sealed manifest identity.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
pub fn call_station_runtime_register_worker_lane_uds(
    socket_path: &std::path::Path,
    key_id: &str,
    secret: Vec<u8>,
    context: SessionContext,
    capability_digest: [u8; 32],
    replay_guard: &mut SessionReplayGuard,
    timeout: Duration,
    profile_id: &str,
    protocol: &str,
    executable_sha256: &str,
) -> io::Result<()> {
    let dto = crate::station_control_rpc::StationControlRegisterWorkerLane {
        profile_id: profile_id.to_owned(),
        protocol: protocol.to_owned(),
        executable_sha256: executable_sha256.to_owned(),
    };
    let body = serde_json::to_vec(&dto).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot encode Worker lane registration",
        )
    })?;
    let response = call_station_runtime_rpc_uds(
        socket_path,
        key_id,
        secret,
        context,
        capability_digest,
        replay_guard,
        timeout,
        StationControlRpcOperation::RegisterWorkerLane,
        body,
    )?;
    if !response.body.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected Worker lane registration response body",
        ));
    }
    Ok(())
}

/// Remove the Worker lane bound to the authenticated Station session.
/// The worker identity is taken from SessionContext, never from caller input.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
pub fn call_station_runtime_unregister_worker_lane_uds(
    socket_path: &std::path::Path,
    key_id: &str,
    secret: Vec<u8>,
    context: SessionContext,
    capability_digest: [u8; 32],
    replay_guard: &mut SessionReplayGuard,
    timeout: Duration,
) -> io::Result<()> {
    let response = call_station_runtime_rpc_uds(
        socket_path,
        key_id,
        secret,
        context,
        capability_digest,
        replay_guard,
        timeout,
        StationControlRpcOperation::UnregisterWorkerLane,
        Vec::new(),
    )?;
    if !response.body.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected Worker lane unregister response body",
        ));
    }
    Ok(())
}

/// Open a fresh UDS connection, mutually authenticate, and submit one bounded
/// Station RPC. The response is accepted only when every AVCS fencing field
/// matches the authenticated request context.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn call_station_runtime_rpc_uds(
    socket_path: &std::path::Path,
    key_id: &str,
    secret: Vec<u8>,
    context: SessionContext,
    capability_digest: [u8; 32],
    replay_guard: &mut SessionReplayGuard,
    timeout: Duration,
    operation: StationControlRpcOperation,
    body: Vec<u8>,
) -> io::Result<StationControlRpcResponse> {
    if timeout.is_zero() || timeout > Duration::from_secs(30) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Station RPC timeout",
        ));
    }
    let mut stream = UnixStream::connect(socket_path)?;
    stream.set_nonblocking(true)?;
    let deadline = Instant::now() + timeout;
    let mut io = DeadlineUnixStream {
        stream: &mut stream,
        deadline,
    };
    call_station_runtime_rpc_on_stream(
        &mut io,
        key_id,
        secret,
        context,
        capability_digest,
        replay_guard,
        timeout,
        operation,
        body,
    )
}

/// Stream-level implementation shared by the UDS client and deterministic
/// authenticated transport tests. The stream must already enforce the same
/// absolute I/O deadline as the caller.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn call_station_runtime_rpc_on_stream<S: Read + Write>(
    io: &mut S,
    key_id: &str,
    secret: Vec<u8>,
    context: SessionContext,
    capability_digest: [u8; 32],
    replay_guard: &mut SessionReplayGuard,
    timeout: Duration,
    operation: StationControlRpcOperation,
    body: Vec<u8>,
) -> io::Result<StationControlRpcResponse> {
    if timeout.is_zero()
        || timeout > Duration::from_secs(30)
        || capability_digest.iter().all(|b| *b == 0)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Station RPC timeout or capability scope",
        ));
    }
    let (verified, session_key) =
        perform_supervisor_handshake_with_key(io, key_id, secret, context.clone(), replay_guard)?;
    if verified.context() != &context || session_key.context() != &context {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station RPC handshake context changed",
        ));
    }

    let nonce = generate_nonce()
        .map_err(|_| io::Error::other("Station RPC request entropy unavailable"))?;
    let mut request_id = [0u8; 16];
    request_id.copy_from_slice(&nonce[..16]);
    if request_id.iter().all(|byte| *byte == 0) {
        return Err(io::Error::other("Station RPC request identifier is zero"));
    }
    let now_ns = station_control_monotonic_ns()?;
    let deadline_ns = now_ns
        .checked_add(timeout.as_nanos().min(u64::MAX as u128) as u64)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Station RPC deadline overflow")
        })?;
    let request = StationControlRpcRequest {
        version: STATION_CONTROL_RPC_VERSION,
        request_id,
        sequence: 1,
        deadline_monotonic_ns: deadline_ns,
        station_id: context.station_id.clone(),
        generation: context.generation,
        epoch: context.epoch,
        operation,
        body,
    };
    let envelope = ControlEnvelope {
        message_type: ControlMessageType::StationRpcRequest,
        message_id: request_id,
        correlation_id: request_id,
        control_revision: context.control_revision,
        sequence: 1,
        deadline_monotonic_ns: deadline_ns,
        station_id: context.station_id.clone(),
        worker_id: context.worker_id.clone(),
        driver_instance_id: context.driver_instance_id.clone(),
        artifact_id: context.artifact_id.clone(),
        generation: context.generation,
        epoch: context.epoch,
        session_id: context.session_id.clone(),
        key_id: key_id.to_owned(),
        capability_digest,
        payload: request.encode()?,
    };
    let frame = envelope.encode_authenticated(&session_key).map_err(|_| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station RPC request authentication failed",
        )
    })?;
    write_control_stream_frame(io, &frame)?;
    io.flush()?;

    let reply = read_control_stream_frame(io)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Station Runtime closed before RPC response",
        )
    })?;
    let reply = ControlEnvelope::decode_authenticated(
        &reply,
        &session_key,
        station_control_monotonic_ns()?,
    )
    .map_err(|_| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station RPC response authentication failed",
        )
    })?;
    if reply.message_type != ControlMessageType::StationRpcResponse
        || reply.correlation_id != request_id
        || reply.sequence != 1
        || reply.control_revision != context.control_revision
        || reply.capability_digest != capability_digest
        || reply.station_id != context.station_id
        || reply.worker_id != context.worker_id
        || reply.driver_instance_id != context.driver_instance_id
        || reply.artifact_id != context.artifact_id
        || reply.generation != context.generation
        || reply.epoch != context.epoch
        || reply.session_id != context.session_id
        || reply.key_id != key_id
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station RPC response correlation or fencing mismatch",
        ));
    }
    let response = StationControlRpcResponse::decode(&reply.payload)?;
    if response.request_id != request_id
        || response.sequence != 1
        || response.status != StationControlRpcStatus::Ok
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            response
                .error_code
                .unwrap_or_else(|| "Station Runtime RPC rejected".to_owned()),
        ));
    }
    Ok(response)
}

#[cfg(target_os = "linux")]
fn station_control_monotonic_ns() -> io::Result<u64> {
    let mut value: libc::timespec = unsafe { std::mem::zeroed() };
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut value) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if value.tv_sec < 0 || value.tv_nsec < 0 || value.tv_nsec >= 1_000_000_000 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid monotonic clock value",
        ));
    }
    (value.tv_sec as u64)
        .checked_mul(1_000_000_000)
        .and_then(|seconds| seconds.checked_add(value.tv_nsec as u64))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "monotonic clock overflow"))
}

fn peer_credentials(stream: &UnixStream) -> io::Result<StationUdsPeerCredentials> {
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
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if length as usize != std::mem::size_of::<libc::ucred>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected SO_PEERCRED size on Station UDS",
        ));
    }
    if credentials.pid <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "SO_PEERCRED returned a non-positive peer PID",
        ));
    }
    Ok(StationUdsPeerCredentials {
        pid: credentials.pid as u32,
        uid: credentials.uid,
        gid: credentials.gid,
    })
}

struct DeadlineUnixStream<'a> {
    stream: &'a mut UnixStream,
    deadline: Instant,
}

impl DeadlineUnixStream<'_> {
    fn wait_ready(&self, events: i16) -> io::Result<()> {
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Station UDS control deadline exceeded",
                ));
            }
            let millis = remaining
                .as_millis()
                .saturating_add(1)
                .min(i32::MAX as u128) as i32;
            let mut descriptor = libc::pollfd {
                fd: self.stream.as_raw_fd(),
                events,
                revents: 0,
            };
            let result = unsafe { libc::poll(&mut descriptor, 1, millis) };
            if result > 0 {
                if descriptor.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "Station UDS peer disconnected",
                    ));
                }
                if descriptor.revents & (events | libc::POLLHUP) != 0 {
                    return Ok(());
                }
            } else if result == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Station UDS control deadline exceeded",
                ));
            } else {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
}

impl Read for DeadlineUnixStream<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            self.wait_ready(libc::POLLIN)?;
            match self.stream.read(buffer) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                result => return result,
            }
        }
    }
}

impl Write for DeadlineUnixStream<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        loop {
            self.wait_ready(libc::POLLOUT)?;
            match self.stream.write(buffer) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_auth::{SessionContext, SessionReplayGuard};
    use crate::station_control_handshake::StationControlCredential;
    use crate::station_control_service::{StationMonotonicClock, StationRuntimeControlService};
    use crate::station_runtime::StationRuntime;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestCredentials {
        key_id: String,
        secret: Vec<u8>,
    }
    impl StationControlCredentialProvider for TestCredentials {
        fn resolve(
            &self,
            key_id: &str,
            requested: &SessionContext,
        ) -> io::Result<StationControlCredential> {
            if key_id != self.key_id {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "unknown key",
                ));
            }
            Ok(StationControlCredential::new(
                requested.clone(),
                [0x66; 32],
                self.secret.clone(),
            ))
        }
    }

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-uds-test".into(),
            worker_id: "worker-uds-test".into(),
            driver_instance_id: "modbus-uds-segment".into(),
            artifact_id: "artifact-uds-test".into(),
            generation: 4,
            epoch: 2,
            session_id: "session-uds-test".into(),
            lease_id: "lease-uds-test".into(),
            control_revision: 1,
            protocol_version: 1,
        }
    }

    fn config(
        base: &std::path::Path,
        credentials: Arc<dyn StationControlCredentialProvider>,
    ) -> StationControlUdsConfig {
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        StationControlUdsConfig {
            socket_path: base.join("station-control.sock"),
            host_uid: uid,
            allowed_peers: vec![StationUdsPeerPolicy {
                uid,
                gid,
                expected_pid: Some(std::process::id()),
            }],
            credentials,
            connection_workers: 2,
            request_timeout: Duration::from_secs(3),
        }
    }

    #[test]
    fn uds_control_requires_mutual_handshake_before_accepting_control_frames() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "avic-station-control-uds-auth-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&base).unwrap();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
        let ctx = context();
        let provider: Arc<dyn StationControlCredentialProvider> = Arc::new(TestCredentials {
            key_id: "uds-test-key-v1".into(),
            secret: vec![0x4a; 32],
        });
        let socket_path = base.join("station-control.sock");
        let server = StationControlUdsServer::bind(config(&base, provider)).unwrap();
        let socket_metadata = fs::symlink_metadata(&socket_path).unwrap();
        assert!(socket_metadata.file_type().is_socket());
        assert_eq!(socket_metadata.uid(), unsafe { libc::geteuid() });
        assert_eq!(socket_metadata.gid(), unsafe { libc::getegid() });
        assert_eq!(socket_metadata.mode() & 0o777, 0o660);
        let mut runtime = StationRuntime::new(ctx.station_id.clone(), ctx.generation).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let client = service.client();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let server_replay_guard = Arc::new(Mutex::new(SessionReplayGuard::new(4096).unwrap()));
        let worker_replay_guard = Arc::clone(&server_replay_guard);
        let join = thread::spawn(move || {
            server
                .run(client, server_shutdown, worker_replay_guard)
                .unwrap()
        });
        let mut client_guard = SessionReplayGuard::new(16).unwrap();
        let identity = call_station_runtime_identity_uds(
            &base.join("station-control.sock"),
            "uds-test-key-v1",
            vec![0x4a; 32],
            ctx.clone(),
            [0x66; 32],
            &mut client_guard,
            Duration::from_secs(3),
        )
        .unwrap();
        assert_eq!(identity.station_id, ctx.station_id);
        assert_eq!(identity.generation, ctx.generation);
        assert_eq!(identity.runtime_state, "Running");
        assert!(identity
            .capabilities
            .iter()
            .any(|capability| capability == "station-control.v1"));
        call_station_runtime_record_bacnet_poll_duration_uds(
            &base.join("station-control.sock"),
            "uds-test-key-v1",
            vec![0x4a; 32],
            ctx.clone(),
            [0x66; 32],
            &mut client_guard,
            Duration::from_secs(3),
            "fast",
            125,
        )
        .unwrap();
        shutdown.store(true, Ordering::Release);
        join.join().unwrap();
        service.shutdown().unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn uds_peer_policy_checks_pid_uid_and_gid_before_handshake() {
        let p = StationUdsPeerPolicy {
            uid: 1000,
            gid: 1000,
            expected_pid: Some(42),
        };
        assert!(p.allows(&StationUdsPeerCredentials {
            pid: 42,
            uid: 1000,
            gid: 1000,
        }));
        assert!(!p.allows(&StationUdsPeerCredentials {
            pid: 43,
            uid: 1000,
            gid: 1000,
        }));
        assert!(!p.allows(&StationUdsPeerCredentials {
            pid: 42,
            uid: 1001,
            gid: 1000,
        }));
        assert!(!p.allows(&StationUdsPeerCredentials {
            pid: 42,
            uid: 1000,
            gid: 1001,
        }));
        assert!(!p.allows(&StationUdsPeerCredentials {
            pid: 0,
            uid: 1000,
            gid: 1000,
        }));
    }

    #[test]
    fn one_shared_replay_guard_rejects_the_same_transcript_across_connections() {
        let shared = Arc::new(Mutex::new(SessionReplayGuard::new(8).unwrap()));
        let ctx = context();
        {
            let mut first_connection = shared.lock().unwrap();
            first_connection
                .record(&ctx, &[0x11; 32], &[0x22; 32])
                .unwrap();
        }
        {
            let mut second_connection = shared.lock().unwrap();
            assert!(second_connection
                .record(&ctx, &[0x11; 32], &[0x22; 32])
                .is_err());
        }
    }

    #[test]
    fn uds_config_rejects_bad_path_worker_count_timeout_and_pid() {
        let base = std::env::temp_dir().join(format!(
            "avic-station-control-uds-config-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let provider: Arc<dyn StationControlCredentialProvider> = Arc::new(TestCredentials {
            key_id: "key".into(),
            secret: vec![0x4a; 32],
        });
        let mut cfg = config(&base, provider);
        assert!(cfg.validate().is_ok());
        cfg.connection_workers = 0;
        assert!(cfg.validate().is_err());
        cfg.connection_workers = 2;
        cfg.request_timeout = Duration::ZERO;
        assert!(cfg.validate().is_err());
        cfg.request_timeout = Duration::from_secs(2);
        cfg.allowed_peers[0].expected_pid = Some(0);
        assert!(cfg.validate().is_err());
        cfg.allowed_peers = vec![StationUdsPeerPolicy {
            uid,
            gid,
            expected_pid: None,
        }];
        cfg.socket_path = PathBuf::from("relative.sock");
        assert!(cfg.validate().is_err());
        let _ = fs::remove_dir_all(&base);
    }
}

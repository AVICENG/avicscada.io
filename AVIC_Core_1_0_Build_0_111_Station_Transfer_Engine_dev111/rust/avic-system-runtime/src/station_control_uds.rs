//! Linux-only Station Runtime Control Plane UDS endpoint.
//!
//! This endpoint is distinct from Host Control UDS (Python Core -> Supervisor).
//! It authenticates the peer with SO_PEERCRED, accepts bounded AVCS v1 frames
//! and submits only through the StationRuntimeControlClient owner queue.

#![cfg(target_os = "linux")]

use crate::control_protocol::ControlEnvelope;
#[cfg(test)]
use crate::session_auth::SessionDirection;
use crate::session_auth::SessionTransport;
use crate::station_control_handshake::{StationControlAdmission, SupervisorStationControlClient};
#[cfg(test)]
use crate::station_control_service::serve_one_control_stream;
use crate::station_control_service::StationRuntimeControlClient;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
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
    pub uid: u32,
    pub gid: u32,
}

/// Supervisor-side UDS connector. It verifies the connected Runtime's
/// SO_PEERCRED identity before sending the first handshake byte.
pub struct StationControlUdsClient {
    socket_path: PathBuf,
    allowed_server_peers: Vec<StationUdsPeerCredentials>,
    request_timeout: Duration,
    client: SupervisorStationControlClient,
}

impl StationControlUdsClient {
    pub fn new(
        socket_path: PathBuf,
        allowed_server_peers: Vec<StationUdsPeerCredentials>,
        request_timeout: Duration,
        client: SupervisorStationControlClient,
    ) -> io::Result<Self> {
        if !socket_path.is_absolute()
            || allowed_server_peers.is_empty()
            || allowed_server_peers.len() > 32
            || request_timeout.is_zero()
            || request_timeout > Duration::from_secs(300)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Supervisor Station UDS client configuration",
            ));
        }
        Ok(Self {
            socket_path,
            allowed_server_peers,
            request_timeout,
            client,
        })
    }

    fn connect_checked(&self, deadline: Instant) -> io::Result<UnixStream> {
        let stream = connect_unix_stream_until(&self.socket_path, deadline)?;
        let peer = peer_credentials(&stream)?;
        if !self.allowed_server_peers.contains(&peer) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station UDS server SO_PEERCRED identity is not allowlisted",
            ));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Station UDS control deadline exceeded during peer admission",
            ));
        }
        stream.set_nonblocking(true)?;
        Ok(stream)
    }

    pub fn execute(
        &self,
        request: &ControlEnvelope,
        now_monotonic_ns: u64,
    ) -> io::Result<ControlEnvelope> {
        // One absolute deadline covers connect, OS peer verification, handshake,
        // authenticated request and reply. Connect must never block outside it.
        let deadline = Instant::now() + self.request_timeout;
        let mut stream = self.connect_checked(deadline)?;
        let mut io = DeadlineUnixStream {
            stream: &mut stream,
            deadline,
        };
        self.client
            .execute(&mut io, request, now_monotonic_ns, self.request_timeout)
    }
}

/// Establish a nonblocking AF_UNIX connection under the caller's absolute
/// deadline. UnixStream::connect is intentionally avoided because it can block
/// before the authenticated exchange's I/O deadline is installed.
fn connect_unix_stream_until(path: &std::path::Path, deadline: Instant) -> io::Result<UnixStream> {
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Station UDS connect deadline exceeded before socket creation",
        ));
    }
    let path_bytes = path.as_os_str().as_bytes();
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path_bytes.is_empty() || path_bytes.len() >= address.sun_path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Station UDS socket path is empty or exceeds sockaddr_un capacity",
        ));
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (target, source) in address.sun_path.iter_mut().zip(path_bytes.iter().copied()) {
        if source == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station UDS socket path contains an interior NUL",
            ));
        }
        *target = source as libc::c_char;
    }
    let address_len =
        (std::mem::size_of::<libc::sa_family_t>() + path_bytes.len() + 1) as libc::socklen_t;
    let raw_fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if raw_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let owned = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw_fd) };
    let result = unsafe {
        libc::connect(
            owned.as_raw_fd(),
            &address as *const libc::sockaddr_un as *const libc::sockaddr,
            address_len,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        if !matches!(
            error.raw_os_error(),
            Some(libc::EINPROGRESS) | Some(libc::EAGAIN)
        ) {
            return Err(error);
        }
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Station UDS connect deadline exceeded",
                ));
            }
            let millis = remaining
                .as_millis()
                .saturating_add(1)
                .min(i32::MAX as u128) as i32;
            let mut descriptor = libc::pollfd {
                fd: owned.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            let polled = unsafe { libc::poll(&mut descriptor, 1, millis) };
            if polled == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Station UDS connect deadline exceeded",
                ));
            }
            if polled < 0 {
                let poll_error = io::Error::last_os_error();
                if poll_error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(poll_error);
            }
            if descriptor.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
                || descriptor.revents & libc::POLLOUT != 0
            {
                let mut socket_error: libc::c_int = 0;
                let mut length = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
                if unsafe {
                    libc::getsockopt(
                        owned.as_raw_fd(),
                        libc::SOL_SOCKET,
                        libc::SO_ERROR,
                        &mut socket_error as *mut _ as *mut libc::c_void,
                        &mut length,
                    )
                } != 0
                {
                    return Err(io::Error::last_os_error());
                }
                if socket_error != 0 {
                    return Err(io::Error::from_raw_os_error(socket_error));
                }
                break;
            }
        }
    }
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Station UDS connect deadline exceeded",
        ));
    }
    let fd = owned.into_raw_fd();
    Ok(unsafe { UnixStream::from_raw_fd(fd) })
}

#[derive(Clone, Debug)]
pub struct StationControlUdsConfig {
    pub socket_path: PathBuf,
    pub host_uid: u32,
    pub allowed_peers: Vec<StationUdsPeerCredentials>,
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
                .any(|peer| peer.gid != self.allowed_peers[0].gid)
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
    Stream(UnixStream),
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
        // Change ownership and mode through the bound listener descriptor, not
        // by re-opening the path (which could be replaced between checks).
        if unsafe { libc::fchown(listener.as_raw_fd(), config.host_uid, allowed_gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { libc::fchmod(listener.as_raw_fd(), 0o660) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let metadata = fs::symlink_metadata(&config.socket_path)?;
        if metadata.file_type().is_socket()
            && metadata.dev() == created.dev()
            && metadata.ino() == created.ino()
        {
            // Refresh only the identity of the socket we just created; never
            // adopt a replacement path into the cleanup guard.
            guard.identity = SocketIdentity {
                device: metadata.dev(),
                inode: metadata.ino(),
                uid: metadata.uid(),
                gid: metadata.gid(),
            };
        }
        if !metadata.file_type().is_socket()
            || metadata.dev() != created.dev()
            || metadata.ino() != created.ino()
            || metadata.uid() != config.host_uid
            || metadata.gid() != allowed_gid
            || metadata.mode() & 0o777 != 0o660
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station UDS socket identity or permissions failed verification",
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
        admission: Arc<StationControlAdmission>,
        shutdown: Arc<AtomicBool>,
    ) -> io::Result<()> {
        let (sender, receiver) =
            mpsc::sync_channel::<ConnectionWork>(self.config.connection_workers * 2);
        let receiver = Arc::new(Mutex::new(receiver));
        let mut workers: Vec<JoinHandle<()>> = Vec::with_capacity(self.config.connection_workers);
        for index in 0..self.config.connection_workers {
            let worker_receiver = Arc::clone(&receiver);
            let worker_client = client.clone();
            let worker_admission = Arc::clone(&admission);
            let timeout = self.config.request_timeout;
            match thread::Builder::new()
                .name(format!("avic-station-control-uds-{index}"))
                .spawn(move || {
                    connection_worker_authenticated(
                        worker_receiver,
                        worker_client,
                        worker_admission,
                        timeout,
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

    #[cfg(test)]
    fn run_legacy_for_tests(
        self,
        client: StationRuntimeControlClient,
        shutdown: Arc<AtomicBool>,
    ) -> io::Result<()> {
        let (sender, receiver) =
            mpsc::sync_channel::<ConnectionWork>(self.config.connection_workers * 2);
        let receiver = Arc::new(Mutex::new(receiver));
        let mut workers: Vec<JoinHandle<()>> = Vec::with_capacity(self.config.connection_workers);
        for index in 0..self.config.connection_workers {
            let worker_receiver = Arc::clone(&receiver);
            let worker_client = client.clone();
            let timeout = self.config.request_timeout;
            match thread::Builder::new()
                .name(format!("avic-station-control-uds-{index}"))
                .spawn(move || connection_worker(worker_receiver, worker_client, timeout))
            {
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
                    if !self.config.allowed_peers.contains(&peer) {
                        continue;
                    }
                    if stream.set_nonblocking(true).is_err() {
                        continue;
                    }
                    match sender.try_send(ConnectionWork::Stream(stream)) {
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

fn connection_worker_authenticated(
    receiver: Arc<Mutex<Receiver<ConnectionWork>>>,
    client: StationRuntimeControlClient,
    admission: Arc<StationControlAdmission>,
    timeout: Duration,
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
            Ok(ConnectionWork::Stream(mut stream)) => {
                let deadline = Instant::now() + timeout;
                let mut io = DeadlineUnixStream {
                    stream: &mut stream,
                    deadline,
                };
                let _ = admission.serve(&mut io, &client, timeout, SessionTransport::LinuxUds);
            }
            Ok(ConnectionWork::Shutdown) | Err(_) => return,
        }
    }
}

#[cfg(test)]
fn connection_worker(
    receiver: Arc<Mutex<Receiver<ConnectionWork>>>,
    client: StationRuntimeControlClient,
    timeout: Duration,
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
            Ok(ConnectionWork::Stream(mut stream)) => {
                let deadline = Instant::now() + timeout;
                let mut io = DeadlineUnixStream {
                    stream: &mut stream,
                    deadline,
                };
                let _ = serve_one_control_stream(&mut io, &client, timeout);
            }
            Ok(ConnectionWork::Shutdown) | Err(_) => return,
        }
    }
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
    Ok(StationUdsPeerCredentials {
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
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn uds_nonblocking_connect_rejects_an_expired_absolute_deadline() {
        let path = std::env::temp_dir().join("avic-uds-expired-deadline.sock");
        let error = connect_unix_stream_until(&path, Instant::now()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn supervisor_uds_client_rejects_unallowlisted_server_before_handshake() {
        use crate::session_auth::SessionContext;
        use std::os::unix::net::UnixListener;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("avic-station-control-uds-client-{nonce}"));
        fs::create_dir_all(&base).unwrap();
        let socket_path = base.join("runtime.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let accepted = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut byte = [0u8; 1];
            stream.read(&mut byte).unwrap()
        });

        let context = SessionContext {
            station_id: "station-uds-client-test".into(),
            worker_id: "worker-uds-client-test".into(),
            driver_instance_id: "driver-uds-client-test".into(),
            artifact_id: "artifact-uds-client-test".into(),
            generation: 1,
            epoch: 1,
            session_id: "session-uds-client-test".into(),
            control_revision: 1,
            protocol_version: 1,
        };
        let client = SupervisorStationControlClient::new(
            "uds-client-test-key".into(),
            vec![0x5a; 32],
            context,
            SessionTransport::LinuxUds,
            16,
        )
        .unwrap();
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let uds_client = StationControlUdsClient::new(
            socket_path,
            vec![StationUdsPeerCredentials {
                uid: uid ^ 0x8000_0000,
                gid: gid ^ 0x8000_0000,
            }],
            Duration::from_secs(2),
            client,
        )
        .unwrap();

        let error = uds_client
            .connect_checked(Instant::now() + Duration::from_secs(2))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(accepted.join().unwrap(), 0);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn separate_uds_endpoint_uses_peer_credentials_and_signed_station_reply() {
        use crate::control_protocol::{
            read_control_stream_frame, write_control_stream_frame, ControlEnvelope,
            ControlMessageType,
        };
        use crate::session_auth::{derive_session_key, SessionContext};
        use crate::station_control_service::{StationMonotonicClock, StationRuntimeControlService};
        use crate::station_runtime::StationRuntime;
        use std::os::unix::net::UnixStream;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "avic-station-control-uds-e2e-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&base).unwrap();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let socket_path = base.join("station-control.sock");
        let config = StationControlUdsConfig {
            socket_path: socket_path.clone(),
            host_uid: uid,
            allowed_peers: vec![StationUdsPeerCredentials { uid, gid }],
            connection_workers: 2,
            request_timeout: Duration::from_secs(3),
        };
        let server = StationControlUdsServer::bind(config).unwrap();

        let context = SessionContext {
            station_id: "station-uds-test".into(),
            worker_id: "worker-uds-test".into(),
            driver_instance_id: "modbus-uds-segment".into(),
            artifact_id: "artifact-uds-test".into(),
            generation: 4,
            epoch: 2,
            session_id: "session-uds-test".into(),
            control_revision: 1,
            protocol_version: 1,
        };
        let key = derive_session_key(
            "uds-test-key-v1",
            &[0x4a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
            SessionTransport::LinuxUds,
        )
        .unwrap();
        let verification_key = derive_session_key(
            "uds-test-key-v1",
            &[0x4a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
            SessionTransport::LinuxUds,
        )
        .unwrap();
        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime
            .register_control_session_key(key, &context, [0x66; 32])
            .unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let client = service.client();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let join = thread::spawn(move || {
            server
                .run_legacy_for_tests(client, server_shutdown)
                .unwrap()
        });

        let mut stream = UnixStream::connect(&socket_path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let frame = ControlEnvelope {
            message_type: ControlMessageType::PrepareBinding,
            message_id: [0x11; 16],
            correlation_id: [0x12; 16],
            control_revision: context.control_revision,
            sequence: 1,
            deadline_monotonic_ns: u64::MAX,
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            key_id: verification_key.key_id().to_owned(),
            capability_digest: [0x66; 32],
            payload: 1_000u64.to_be_bytes().to_vec(),
        }
        .encode_authenticated(&verification_key, SessionDirection::SupervisorToRuntime)
        .unwrap();
        write_control_stream_frame(&mut stream, &frame).unwrap();
        let reply = read_control_stream_frame(&mut stream).unwrap().unwrap();
        let decoded = ControlEnvelope::decode_authenticated(
            &reply,
            &verification_key,
            0,
            SessionDirection::RuntimeToSupervisor,
        )
        .unwrap();
        assert_eq!(decoded.message_type, ControlMessageType::BindingPrepared);
        assert_eq!(decoded.correlation_id, [0x11; 16]);
        assert_eq!(decoded.sequence, 1);

        shutdown.store(true, Ordering::Release);
        join.join().unwrap();
        service.shutdown().unwrap();
        drop(stream);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn authenticated_reconnects_complete_full_binding_lifecycle_over_uds() {
        use crate::control_protocol::{ControlEnvelope, ControlMessageType};
        use crate::session_auth::{SessionContext, SessionTransport};
        use crate::station_control_handshake::{
            ProvisionedStationControlCredential, SupervisorEpochSource,
            SupervisorStationControlClient,
        };
        use crate::station_control_service::StationMonotonicClock;
        use crate::station_runtime::StationRuntime;
        use crate::station_runtime_node::StationRuntimeNode;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("avic-authenticated-lifecycle-uds-{nonce}"));
        fs::create_dir_all(&base).unwrap();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();

        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let socket_path = base.join("station-control.sock");
        let config = StationControlUdsConfig {
            socket_path: socket_path.clone(),
            host_uid: uid,
            allowed_peers: vec![StationUdsPeerCredentials { uid, gid }],
            connection_workers: 2,
            request_timeout: Duration::from_secs(3),
        };
        let key_id = "lifecycle-uds-key".to_owned();
        let secret = vec![0x5a; 32];
        let capability_digest = [0x33; 32];
        let mut context_template = SessionContext {
            station_id: "station-lifecycle-uds".into(),
            worker_id: "worker-lifecycle-uds".into(),
            driver_instance_id: "driver-lifecycle-uds".into(),
            artifact_id: "artifact-lifecycle-uds".into(),
            generation: 7,
            epoch: 0,
            session_id: "session-lifecycle-uds".into(),
            control_revision: 1,
            protocol_version: 1,
        };
        let provision = ProvisionedStationControlCredential::new(
            key_id.clone(),
            context_template.clone(),
            capability_digest,
            secret.clone(),
        )
        .unwrap();
        context_template.epoch = 1;
        let epoch_source: Arc<dyn SupervisorEpochSource> = Arc::new(|| Ok(1));
        let mut runtime = StationRuntime::new(
            context_template.station_id.clone(),
            context_template.generation,
        )
        .unwrap();
        runtime.start().unwrap();
        let node = StationRuntimeNode::start_uds_with_provisioned_credentials(
            runtime,
            StationMonotonicClock::new(),
            config,
            vec![provision],
            epoch_source,
            128,
        )
        .unwrap();

        let supervisor = SupervisorStationControlClient::new(
            key_id.clone(),
            secret,
            context_template.clone(),
            SessionTransport::LinuxUds,
            128,
        )
        .unwrap();
        let client = StationControlUdsClient::new(
            socket_path,
            vec![StationUdsPeerCredentials { uid, gid }],
            Duration::from_secs(3),
            supervisor,
        )
        .unwrap();

        let make_request = |message_type, sequence: u64, payload: Vec<u8>| ControlEnvelope {
            message_type,
            message_id: [sequence as u8; 16],
            correlation_id: [0xa5; 16],
            control_revision: context_template.control_revision,
            sequence,
            deadline_monotonic_ns: u64::MAX,
            station_id: context_template.station_id.clone(),
            worker_id: context_template.worker_id.clone(),
            driver_instance_id: context_template.driver_instance_id.clone(),
            artifact_id: context_template.artifact_id.clone(),
            generation: context_template.generation,
            epoch: context_template.epoch,
            session_id: context_template.session_id.clone(),
            key_id: key_id.clone(),
            capability_digest,
            payload,
        };

        let prepare = client
            .execute(
                &make_request(
                    ControlMessageType::PrepareBinding,
                    1,
                    10_000u64.to_be_bytes().to_vec(),
                ),
                0,
            )
            .unwrap();
        assert_eq!(prepare.message_type, ControlMessageType::BindingPrepared);

        let mut identity_payload = Vec::with_capacity(44);
        identity_payload.extend_from_slice(&1234u32.to_be_bytes());
        identity_payload.extend_from_slice(&77u64.to_be_bytes());
        identity_payload.extend_from_slice(&[0xabu8; 32]);
        let ready = client
            .execute(
                &make_request(ControlMessageType::WorkerReady, 2, identity_payload.clone()),
                0,
            )
            .unwrap();
        assert_eq!(ready.message_type, ControlMessageType::WorkerReadyAccepted);

        let active = client
            .execute(
                &make_request(ControlMessageType::ActivateBinding, 3, Vec::new()),
                0,
            )
            .unwrap();
        assert_eq!(active.message_type, ControlMessageType::BindingActive);

        let renewed = client
            .execute(
                &make_request(ControlMessageType::RenewBinding, 4, Vec::new()),
                0,
            )
            .unwrap();
        assert_eq!(renewed.message_type, ControlMessageType::LeaseRenewed);

        let revoking = client
            .execute(
                &make_request(ControlMessageType::RevokeBinding, 5, Vec::new()),
                0,
            )
            .unwrap();
        assert_eq!(revoking.message_type, ControlMessageType::BindingRevoking);

        let revoked = client
            .execute(
                &make_request(ControlMessageType::BindingRevoked, 6, identity_payload),
                0,
            )
            .unwrap();
        assert_eq!(revoked.message_type, ControlMessageType::BindingRevoked);

        node.shutdown().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn uds_config_rejects_bad_path_worker_count_and_timeout() {
        let base = std::env::temp_dir().join(format!(
            "avic-station-control-uds-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let mut config = StationControlUdsConfig {
            socket_path: base.join("station-control.sock"),
            host_uid: uid,
            allowed_peers: vec![StationUdsPeerCredentials { uid, gid }],
            connection_workers: 2,
            request_timeout: Duration::from_secs(2),
        };
        assert!(config.validate().is_ok());
        config.connection_workers = 0;
        assert!(config.validate().is_err());
        config.connection_workers = 2;
        config.request_timeout = Duration::ZERO;
        assert!(config.validate().is_err());
        let _ = fs::remove_dir_all(&base);
    }
}

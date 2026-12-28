//! Linux Unix Domain Socket transport for the local Runtime Host control plane.
//!
//! The listener authenticates SO_PEERCRED before reading a request, applies
//! bounded framing/deadlines, and submits only through HostControlClient.
//! It never accesses WorkerSupervisor directly. One request is served per
//! connection in this first transport increment.

use crate::host_control::HostControlRequest;
use crate::host_control_runtime::{
    HostControlClient, HostControlRequestClient, HostControlSubmitError,
};
use crate::host_control_transport::{read_host_control_frame, write_host_control_frame};
use serde_json::json;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Component, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const ACCEPT_QUEUE_CAPACITY: usize = 1;
const MAX_CONNECTION_WORKERS: usize = 32;
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UdsPeerCredentials {
    pub uid: u32,
    pub gid: u32,
}

/// Authenticated client for the Runtime Host UDS endpoint. It verifies both
/// the socket inode metadata and SO_PEERCRED before sending any Host Control
/// request; the configured UID/GID must match the service identity.
#[derive(Clone, Debug)]
pub struct UdsHostControlClient {
    socket_path: PathBuf,
    expected_peer: UdsPeerCredentials,
}

impl UdsHostControlClient {
    pub fn new(socket_path: PathBuf, expected_peer: UdsPeerCredentials) -> io::Result<Self> {
        if !socket_path.is_absolute()
            || socket_path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "UDS client path must be absolute and contain no parent traversal",
            ));
        }
        Ok(Self {
            socket_path,
            expected_peer,
        })
    }
}

impl HostControlRequestClient for UdsHostControlClient {
    fn request(&self, body: Vec<u8>, timeout: Duration) -> io::Result<Vec<u8>> {
        if body.is_empty() || body.len() > crate::host_control::MAX_HOST_CONTROL_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Host Control request size is invalid",
            ));
        }
        let parent = self.socket_path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "UDS socket parent is missing")
        })?;
        let canonical_parent = fs::canonicalize(parent)?;
        if canonical_parent.as_path() != parent {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "UDS parent traverses a symlink",
            ));
        }
        let parent_metadata = fs::symlink_metadata(parent)?;
        let socket_metadata = fs::symlink_metadata(&self.socket_path)?;
        if !parent_metadata.file_type().is_dir()
            || parent_metadata.file_type().is_symlink()
            || parent_metadata.uid() != self.expected_peer.uid
            || parent_metadata.mode() & 0o777 != 0o710
            || socket_metadata.file_type().is_symlink()
            || !socket_metadata.file_type().is_socket()
            || socket_metadata.uid() != self.expected_peer.uid
            || socket_metadata.mode() & 0o777 != 0o660
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "UDS Host endpoint identity or ownership is invalid",
            ));
        }
        let mut stream = UnixStream::connect(&self.socket_path)?;
        let peer = peer_credentials(&stream)?;
        if peer != self.expected_peer {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "UDS peer credentials do not match the trusted Runtime Host",
            ));
        }
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        write_host_control_frame(&mut stream, &body)?;
        stream.flush()?;
        match read_host_control_frame(&mut stream)? {
            Some(response) => Ok(response),
            None => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Runtime Host closed without a response",
            )),
        }
    }
}

#[derive(Clone, Debug)]
pub struct UdsHostControlConfig {
    /// Absolute path inside a dedicated, non-symlink runtime directory.
    pub socket_path: PathBuf,
    /// Expected owner UID of the protected runtime directory and socket.
    pub host_uid: u32,
    /// Exact UID/GID allowlist for authorized Core service peers.
    pub allowed_peers: Vec<UdsPeerCredentials>,
    /// Fixed number of connection worker threads (1..=32).
    pub connection_workers: usize,
    /// Absolute deadline for reading, dispatching and writing one request.
    pub request_timeout: Duration,
}

impl UdsHostControlConfig {
    fn validate(&self) -> io::Result<()> {
        if !self.socket_path.is_absolute()
            || self
                .socket_path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "UDS path must be absolute and contain no parent traversal",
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
                "UDS peer UID allowlist must not be empty",
            ));
        }
        if !(1..=MAX_CONNECTION_WORKERS).contains(&self.connection_workers) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "UDS connection worker count is outside 1..=32",
            ));
        }
        if self.request_timeout.is_zero() || self.request_timeout > Duration::from_secs(30) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "UDS request timeout must be in 1ms..=30s",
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
        // Remove only the exact socket inode created by this server. Never
        // unlink a replacement, symlink, regular file, or another owner's path.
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

pub struct UdsHostControlServer {
    listener: UnixListener,
    _socket_guard: SocketPathGuard,
    config: UdsHostControlConfig,
}

enum ConnectionWork {
    Stream(UnixStream),
    Shutdown,
}

impl UdsHostControlServer {
    /// Bind a new socket. Existing paths are rejected; stale-socket cleanup is
    /// deliberately not attempted here because it requires the exclusive
    /// Supervisor epoch/installation lock to be held by the service host.
    pub fn bind(config: UdsHostControlConfig) -> io::Result<Self> {
        config.validate()?;
        let parent = config.socket_path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "UDS socket parent directory is missing",
            )
        })?;
        let canonical_parent = fs::canonicalize(parent)?;
        if canonical_parent.as_path() != parent {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "UDS runtime directory path must not traverse symlinks",
            ));
        }
        let parent_metadata = fs::symlink_metadata(parent)?;
        let allowed_gid = config.allowed_peers[0].gid;
        if !parent_metadata.file_type().is_dir()
            || parent_metadata.file_type().is_symlink()
            || parent_metadata.uid() != config.host_uid
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "UDS runtime directory must be a real directory owned by Host UID",
            ));
        }
        // Permit the authenticated Core service account to traverse the
        // directory and connect to the socket, while denying directory listing.
        if parent_metadata.mode() & 0o777 == 0o700 {
            let path_bytes = std::os::unix::ffi::OsStrExt::as_bytes(parent.as_os_str());
            let c_path = std::ffi::CString::new(path_bytes).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "UDS runtime directory path contains NUL",
                )
            })?;
            // SAFETY: c_path is a valid NUL-terminated path; ownership is already verified.
            if unsafe { libc::chown(c_path.as_ptr(), config.host_uid, allowed_gid) } != 0 {
                return Err(io::Error::last_os_error());
            }
            fs::set_permissions(parent, fs::Permissions::from_mode(0o710))?;
        } else if parent_metadata.mode() & 0o777 != 0o710 || parent_metadata.gid() != allowed_gid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "UDS runtime directory must be mode 0710 and grouped to the authorized Core GID",
            ));
        }
        match fs::symlink_metadata(&config.socket_path) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "UDS socket path already exists; refusing unsafe stale-path cleanup",
                ))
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
        // Construct the inode guard immediately after bind so every later
        // setup/verification error cleans up only the socket we created.
        let socket_bytes = std::os::unix::ffi::OsStrExt::as_bytes(config.socket_path.as_os_str());
        let socket_c_path = std::ffi::CString::new(socket_bytes).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "UDS socket path contains NUL")
        })?;
        // SAFETY: this is the exact newly-bound socket inode owned by Host.
        if unsafe { libc::chown(socket_c_path.as_ptr(), config.host_uid, allowed_gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        guard.identity.gid = allowed_gid;
        fs::set_permissions(&config.socket_path, fs::Permissions::from_mode(0o660))?;
        let metadata = fs::symlink_metadata(&config.socket_path)?;
        if !metadata.file_type().is_socket()
            || metadata.uid() != config.host_uid
            || metadata.gid() != allowed_gid
            || metadata.dev() != created.dev()
            || metadata.ino() != created.ino()
            || metadata.mode() & 0o777 != 0o660
        {
            drop(guard);
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "UDS socket owner/type/mode verification failed",
            ));
        }
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            _socket_guard: guard,
            config,
        })
    }

    /// Run a fixed-size connection pool until shutdown is requested.
    /// Full connection queues fail closed by dropping the newly accepted stream.
    pub fn run(self, client: HostControlClient, shutdown: Arc<AtomicBool>) -> io::Result<()> {
        let (sender, receiver) = mpsc::sync_channel(ACCEPT_QUEUE_CAPACITY);
        let receiver = Arc::new(Mutex::new(receiver));
        let mut workers = Vec::with_capacity(self.config.connection_workers);

        for index in 0..self.config.connection_workers {
            let worker_receiver = Arc::clone(&receiver);
            let worker_client = client.clone();
            let timeout = self.config.request_timeout;
            let handle = thread::Builder::new()
                .name(format!("avic-host-uds-{index}"))
                .spawn(move || connection_worker(worker_receiver, worker_client, timeout));
            match handle {
                Ok(handle) => workers.push(handle),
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
                return Err(io::Error::other("UDS connection worker panicked"));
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
                        Err(_) => {
                            drop(stream);
                            continue;
                        }
                    };
                    if !self.config.allowed_peers.contains(&peer) {
                        drop(stream);
                        continue;
                    }
                    if stream.set_nonblocking(true).is_err() {
                        drop(stream);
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

fn connection_worker(
    receiver: Arc<Mutex<Receiver<ConnectionWork>>>,
    client: HostControlClient,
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
            Ok(ConnectionWork::Stream(stream)) => {
                let _ = serve_one_request(stream, &client, timeout);
            }
            Ok(ConnectionWork::Shutdown) | Err(_) => return,
        }
    }
}

fn serve_one_request(
    mut stream: UnixStream,
    client: &HostControlClient,
    timeout: Duration,
) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let mut io = DeadlineIo {
        stream: &mut stream,
        deadline,
    };
    let body = match read_host_control_frame(&mut io)? {
        Some(body) => body,
        None => return Ok(()),
    };
    // Validate before enqueueing and retain the correlation ID for bounded
    // overload/timeout responses. The owner thread validates again on dispatch.
    let request = match HostControlRequest::parse(&body) {
        Ok(request) => request,
        Err(_) => return Ok(()),
    };
    let request_id = request.request_id;

    let response = match client.submit(body) {
        Ok(receiver) => {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                error_response(&request_id, "deadline_exceeded")
            } else {
                match receiver.recv_timeout(remaining) {
                    Ok(Ok(response)) => response,
                    Ok(Err(_)) => return Ok(()),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        error_response(&request_id, "deadline_exceeded")
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        error_response(&request_id, "host_unavailable")
                    }
                }
            }
        }
        Err(HostControlSubmitError::QueueFull) => error_response(&request_id, "host_busy"),
        Err(HostControlSubmitError::ServiceStopped) => {
            error_response(&request_id, "host_unavailable")
        }
        Err(HostControlSubmitError::InvalidPayload) => {
            error_response(&request_id, "invalid_payload")
        }
        Err(HostControlSubmitError::EmptyFrame | HostControlSubmitError::FrameTooLarge) => {
            return Ok(());
        }
    };

    let mut io = DeadlineIo {
        stream: &mut stream,
        deadline,
    };
    write_host_control_frame(&mut io, &response)?;
    io.flush()
}

fn error_response(request_id: &str, code: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "contract": crate::host_control::HOST_CONTROL_CONTRACT,
        "version": crate::host_control::HOST_CONTROL_VERSION,
        "request_id": request_id,
        "ok": false,
        "error": {"code": code}
    }))
    .unwrap_or_else(|_| b"{}".to_vec())
}

fn peer_credentials(stream: &UnixStream) -> io::Result<UdsPeerCredentials> {
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: credentials and length are valid writable buffers for SO_PEERCRED.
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
            "unexpected SO_PEERCRED size",
        ));
    }
    Ok(UdsPeerCredentials {
        uid: credentials.uid,
        gid: credentials.gid,
    })
}

struct DeadlineIo<'a> {
    stream: &'a mut UnixStream,
    deadline: Instant,
}

impl DeadlineIo<'_> {
    fn wait_ready(&self, events: i16) -> io::Result<()> {
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Host Control request deadline exceeded",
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
            // SAFETY: descriptor points to one initialized pollfd for this call.
            let result = unsafe { libc::poll(&mut descriptor, 1, millis) };
            if result > 0 {
                if descriptor.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "Host Control peer disconnected",
                    ));
                }
                if descriptor.revents & (events | libc::POLLHUP) != 0 {
                    return Ok(());
                }
            } else if result == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Host Control request deadline exceeded",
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

impl Read for DeadlineIo<'_> {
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

impl Write for DeadlineIo<'_> {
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
    use crate::host_control_runtime::HostControlRuntime;
    use std::os::unix::fs::DirBuilderExt;
    use std::path::Path;
    use std::time::SystemTime;

    fn test_directory(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("avic-uds-{name}-{}-{unique}", std::process::id()));
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&path).unwrap();
        path
    }

    fn config(directory: &Path) -> UdsHostControlConfig {
        UdsHostControlConfig {
            socket_path: directory.join("runtime.sock"),
            host_uid: unsafe { libc::geteuid() },
            allowed_peers: vec![UdsPeerCredentials {
                uid: unsafe { libc::geteuid() },
                gid: unsafe { libc::getegid() },
            }],
            connection_workers: 2,
            request_timeout: Duration::from_secs(2),
        }
    }

    #[test]
    fn binds_private_socket_and_removes_only_its_inode_on_drop() {
        let directory = test_directory("lifecycle");
        let socket = directory.join("runtime.sock");
        let server = UdsHostControlServer::bind(config(&directory)).unwrap();
        let metadata = fs::symlink_metadata(&socket).unwrap();
        assert!(metadata.file_type().is_socket());
        assert_eq!(metadata.mode() & 0o777, 0o660);
        assert_eq!(
            fs::symlink_metadata(&directory).unwrap().mode() & 0o777,
            0o710
        );
        drop(server);
        assert!(fs::symlink_metadata(&socket).is_err());
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn rejects_existing_socket_path_without_unlinking_it() {
        let directory = test_directory("existing");
        let socket = directory.join("runtime.sock");
        let _existing = UnixListener::bind(&socket).unwrap();
        let error = UdsHostControlServer::bind(config(&directory))
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
        assert!(fs::symlink_metadata(&socket)
            .unwrap()
            .file_type()
            .is_socket());
        drop(_existing);
        fs::remove_file(socket).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn rejects_runtime_directory_with_group_or_other_permissions() {
        let directory = test_directory("permissions");
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o750)).unwrap();
        let error = UdsHostControlServer::bind(config(&directory))
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn read_only_ping_uses_authenticated_peer_and_bounded_dispatcher() {
        let directory = test_directory("roundtrip");
        let server = UdsHostControlServer::bind(config(&directory)).unwrap();
        let runtime = HostControlRuntime::start(|| Ok(crate::WorkerSupervisor::new())).unwrap();
        let client = runtime.client();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let join = thread::spawn(move || server.run(client, server_shutdown).unwrap());

        let body = serde_json::to_vec(&json!({
            "contract": crate::host_control::HOST_CONTROL_CONTRACT,
            "version": crate::host_control::HOST_CONTROL_VERSION,
            "request_id": "uds-test-01",
            "operation": "ping",
            "payload": {}
        }))
        .unwrap();
        let expected_peer = UdsPeerCredentials {
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let remote =
            UdsHostControlClient::new(directory.join("runtime.sock"), expected_peer).unwrap();
        let response = remote.request(body, Duration::from_secs(2)).unwrap();
        let response: serde_json::Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(response["request_id"], "uds-test-01");
        assert_eq!(response["ok"], true);

        shutdown.store(true, Ordering::Release);
        join.join().unwrap();
        runtime.shutdown().unwrap();
        assert!(!directory.join("runtime.sock").exists());
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn rejects_symlink_runtime_directory() {
        let directory = test_directory("symlink-target");
        let link_parent = directory.with_extension("link");
        std::os::unix::fs::symlink(&directory, &link_parent).unwrap();
        let error = UdsHostControlServer::bind(config(&link_parent))
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        fs::remove_file(link_parent).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}

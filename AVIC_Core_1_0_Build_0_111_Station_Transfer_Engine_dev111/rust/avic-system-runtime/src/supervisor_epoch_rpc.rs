//! Fail-closed per-request epoch RPC for a separate Station Runtime process.
//!
//! The connector must establish a local OS-authenticated channel (Linux
//! SO_PEERCRED or Windows Named Pipe server-token SID) before returning a
//! stream, and the returned stream must enforce the supplied absolute deadline.
//! This module never caches the epoch and never accepts the caller's epoch.

use crate::host_control::{HOST_CONTROL_CONTRACT, HOST_CONTROL_VERSION};
use crate::host_control_transport::{read_host_control_frame, write_host_control_frame};
use crate::station_control_handshake::SupervisorEpochSource;
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub trait EpochRpcStream: Read + Write + Send {}
impl<T: Read + Write + Send> EpochRpcStream for T {}

/// OS connector contract for a one-shot Supervisor epoch query.
/// Implementations must authenticate the Supervisor peer before returning.
pub trait SupervisorEpochRpcConnector: Send + Sync {
    fn connect_authenticated(
        &self,
        deadline: Instant,
        request_id: &str,
    ) -> io::Result<Box<dyn EpochRpcStream>>;
}

/// A live remote epoch source. A fresh authenticated connection and owner
/// query are performed on every call; any timeout, malformed response,
/// correlation mismatch, unavailable Supervisor, or zero epoch fails closed.
pub struct SupervisorEpochRpcSource<C> {
    connector: C,
    timeout: Duration,
}

impl<C: SupervisorEpochRpcConnector> SupervisorEpochRpcSource<C> {
    pub fn new(connector: C, timeout: Duration) -> io::Result<Self> {
        if timeout.is_zero() || timeout > Duration::from_secs(30) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Supervisor epoch RPC timeout must be in 1ms..=30s",
            ));
        }
        Ok(Self { connector, timeout })
    }

    fn query(&self) -> io::Result<u64> {
        static REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);
        let sequence = REQUEST_SEQUENCE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current.checked_add(1)
            })
            .map_err(|_| io::Error::other("Supervisor epoch RPC sequence exhausted"))?;
        let request_id = format!("epoch-rpc-{sequence}");
        let deadline = Instant::now() + self.timeout;
        let mut stream = self
            .connector
            .connect_authenticated(deadline, &request_id)?;
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Supervisor epoch RPC deadline exceeded during peer admission",
            ));
        }

        let request = serde_json::to_vec(&json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_VERSION,
            "request_id": request_id,
            "operation": "supervisor_epoch",
            "payload": {}
        }))
        .map_err(io::Error::other)?;
        write_host_control_frame(&mut stream, &request)?;
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Supervisor epoch RPC deadline exceeded while sending request",
            ));
        }
        let response = read_host_control_frame(&mut stream)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "Supervisor closed epoch RPC")
        })?;
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Supervisor epoch RPC deadline exceeded while reading response",
            ));
        }
        let value: Value = serde_json::from_slice(&response).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Supervisor epoch RPC returned invalid JSON",
            )
        })?;
        if value.get("contract").and_then(Value::as_str) != Some(HOST_CONTROL_CONTRACT)
            || value.get("version").and_then(Value::as_u64) != Some(HOST_CONTROL_VERSION)
            || value.get("request_id").and_then(Value::as_str) != Some(request_id.as_str())
            || value.get("ok").and_then(Value::as_bool) != Some(true)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Supervisor epoch RPC response authentication/correlation failed",
            ));
        }
        value
            .pointer("/result/epoch")
            .and_then(Value::as_u64)
            .filter(|epoch| *epoch != 0)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Supervisor returned no live durable epoch",
                )
            })
    }
}

impl<C: SupervisorEpochRpcConnector> SupervisorEpochSource for SupervisorEpochRpcSource<C> {
    fn current_epoch(&self) -> io::Result<u64> {
        self.query()
    }
}

#[cfg(target_os = "linux")]
pub mod linux_uds {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct PeerIdentity {
        pub uid: u32,
        pub gid: u32,
    }

    /// Linux connector for Runtime -> Supervisor epoch queries. SO_PEERCRED
    /// is checked before the stream is returned and before any request bytes.
    pub struct LinuxUdsEpochConnector {
        socket_path: PathBuf,
        allowed_peers: Vec<PeerIdentity>,
    }

    impl LinuxUdsEpochConnector {
        pub fn new(socket_path: PathBuf, allowed_peers: Vec<PeerIdentity>) -> io::Result<Self> {
            if !socket_path.is_absolute() || allowed_peers.is_empty() || allowed_peers.len() > 32 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid Supervisor epoch UDS peer policy",
                ));
            }
            Ok(Self {
                socket_path,
                allowed_peers,
            })
        }
    }

    struct DeadlineStream {
        stream: UnixStream,
        deadline: Instant,
    }

    impl DeadlineStream {
        fn wait(&self, events: i16) -> io::Result<()> {
            loop {
                let remaining = self.deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Supervisor epoch UDS deadline exceeded",
                    ));
                }
                let millis = remaining
                    .as_millis()
                    .saturating_add(1)
                    .min(i32::MAX as u128) as i32;
                let mut pfd = libc::pollfd {
                    fd: self.stream.as_raw_fd(),
                    events,
                    revents: 0,
                };
                let result = unsafe { libc::poll(&mut pfd, 1, millis) };
                if result > 0 {
                    if pfd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "Supervisor epoch UDS peer failed",
                        ));
                    }
                    if pfd.revents & (events | libc::POLLHUP) != 0 {
                        return Ok(());
                    }
                } else if result == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Supervisor epoch UDS deadline exceeded",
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

    impl Read for DeadlineStream {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            loop {
                self.wait(libc::POLLIN)?;
                match self.stream.read(buffer) {
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                    result => return result,
                }
            }
        }
    }

    impl Write for DeadlineStream {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            loop {
                self.wait(libc::POLLOUT)?;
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

    impl SupervisorEpochRpcConnector for LinuxUdsEpochConnector {
        fn connect_authenticated(
            &self,
            deadline: Instant,
            _request_id: &str,
        ) -> io::Result<Box<dyn EpochRpcStream>> {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Supervisor epoch UDS connect deadline expired",
                ));
            }
            let path = self.socket_path.as_os_str().as_bytes();
            let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
            if path.is_empty() || path.len() >= address.sun_path.len() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Supervisor epoch UDS path length invalid",
                ));
            }
            address.sun_family = libc::AF_UNIX as libc::sa_family_t;
            for (slot, byte) in address.sun_path.iter_mut().zip(path.iter().copied()) {
                if byte == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Supervisor epoch UDS path contains NUL",
                    ));
                }
                *slot = byte as libc::c_char;
            }
            let raw = unsafe {
                libc::socket(
                    libc::AF_UNIX,
                    libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                    0,
                )
            };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
            let length =
                (std::mem::size_of::<libc::sa_family_t>() + path.len() + 1) as libc::socklen_t;
            let result = unsafe {
                libc::connect(
                    fd.as_raw_fd(),
                    &address as *const _ as *const libc::sockaddr,
                    length,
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
                            "Supervisor epoch UDS connect timed out",
                        ));
                    }
                    let millis = remaining
                        .as_millis()
                        .saturating_add(1)
                        .min(i32::MAX as u128) as i32;
                    let mut pfd = libc::pollfd {
                        fd: fd.as_raw_fd(),
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    let polled = unsafe { libc::poll(&mut pfd, 1, millis) };
                    if polled == 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Supervisor epoch UDS connect timed out",
                        ));
                    }
                    if polled < 0 {
                        let error = io::Error::last_os_error();
                        if error.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        return Err(error);
                    }
                    let mut socket_error: libc::c_int = 0;
                    let mut size = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
                    if unsafe {
                        libc::getsockopt(
                            fd.as_raw_fd(),
                            libc::SOL_SOCKET,
                            libc::SO_ERROR,
                            &mut socket_error as *mut _ as *mut libc::c_void,
                            &mut size,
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
            let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
            let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            if unsafe {
                libc::getsockopt(
                    fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    &mut credentials as *mut _ as *mut libc::c_void,
                    &mut size,
                )
            } != 0
            {
                return Err(io::Error::last_os_error());
            }
            if size as usize != std::mem::size_of::<libc::ucred>()
                || !self.allowed_peers.contains(&PeerIdentity {
                    uid: credentials.uid,
                    gid: credentials.gid,
                })
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Supervisor epoch UDS peer identity rejected",
                ));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Supervisor epoch UDS peer admission timed out",
                ));
            }
            let raw = std::os::fd::IntoRawFd::into_raw_fd(fd);
            let stream = unsafe { UnixStream::from_raw_fd(raw) };
            stream.set_nonblocking(true)?;
            Ok(Box::new(DeadlineStream { stream, deadline }))
        }
    }
}

#[cfg(windows)]
pub mod windows_named_pipe {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::ptr;
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED};
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
    use windows_sys::Win32::System::Threading::CreateEventW;

    /// Windows connector for Runtime -> Supervisor epoch queries. The
    /// connected server process-token SID is checked before the first byte.
    pub struct WindowsNamedPipeEpochConnector {
        pipe_name: Vec<u16>,
        allowed_server_sids: Vec<String>,
    }

    impl WindowsNamedPipeEpochConnector {
        pub fn new(pipe_name: &str, allowed_server_sids: Vec<String>) -> io::Result<Self> {
            const PREFIX: &str = r"\\.\pipe\avic-runtime-host-";
            let suffix = pipe_name.strip_prefix(PREFIX);
            if suffix.is_none()
                || suffix.is_some_and(|value| {
                    value.is_empty()
                        || value.len() > 96
                        || !value.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                        })
                })
                || allowed_server_sids.is_empty()
                || allowed_server_sids.len() > 32
                || allowed_server_sids.iter().any(|sid| !valid_sid(sid))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid Supervisor epoch Named Pipe policy",
                ));
            }
            Ok(Self {
                pipe_name: pipe_name.encode_utf16().chain(Some(0)).collect(),
                allowed_server_sids,
            })
        }
    }

    fn valid_sid(value: &str) -> bool {
        value.starts_with("S-1-")
            && value.len() >= 7
            && value.len() <= 184
            && value.is_ascii()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    }

    struct OwnedPipeDeadlineStream {
        pipe: OwnedHandle,
        event: OwnedHandle,
        deadline: Instant,
    }

    impl Read for OwnedPipeDeadlineStream {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let mut io = crate::station_control_named_pipe::PipeDeadlineIo {
                pipe: self.pipe.as_raw_handle() as HANDLE,
                shutdown_event: self.event.as_raw_handle() as HANDLE,
                deadline: self.deadline,
            };
            io.read(buffer)
        }
    }

    impl Write for OwnedPipeDeadlineStream {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            let mut io = crate::station_control_named_pipe::PipeDeadlineIo {
                pipe: self.pipe.as_raw_handle() as HANDLE,
                shutdown_event: self.event.as_raw_handle() as HANDLE,
                deadline: self.deadline,
            };
            io.write(buffer)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl SupervisorEpochRpcConnector for WindowsNamedPipeEpochConnector {
        fn connect_authenticated(
            &self,
            deadline: Instant,
            _request_id: &str,
        ) -> io::Result<Box<dyn EpochRpcStream>> {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Supervisor epoch pipe deadline expired",
                ));
            }
            let wait_ms = remaining
                .as_millis()
                .saturating_add(1)
                .min(u32::MAX as u128) as u32;
            if unsafe { WaitNamedPipeW(self.pipe_name.as_ptr(), wait_ms) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let raw_pipe = unsafe {
                CreateFileW(
                    self.pipe_name.as_ptr(),
                    0x8000_0000 | 0x4000_0000,
                    0,
                    ptr::null(),
                    3,
                    FILE_FLAG_OVERLAPPED,
                    ptr::null_mut(),
                )
            };
            if raw_pipe == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let pipe = unsafe { OwnedHandle::from_raw_handle(raw_pipe as RawHandle) };
            let server_sid = crate::station_control_named_pipe::authenticated_server_sid(raw_pipe)?;
            if !self
                .allowed_server_sids
                .iter()
                .any(|sid| sid.eq_ignore_ascii_case(&server_sid))
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Supervisor Named Pipe server SID rejected",
                ));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Supervisor epoch pipe peer admission timed out",
                ));
            }
            let raw_event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            if raw_event.is_null() {
                return Err(io::Error::last_os_error());
            }
            let event = unsafe { OwnedHandle::from_raw_handle(raw_event as RawHandle) };
            Ok(Box::new(OwnedPipeDeadlineStream {
                pipe,
                event,
                deadline,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ResponseStream(Cursor<Vec<u8>>);

    impl Read for ResponseStream {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.read(buffer)
        }
    }

    impl Write for ResponseStream {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            Ok(buffer.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct CorrelatedErrorConnector;

    impl SupervisorEpochRpcConnector for CorrelatedErrorConnector {
        fn connect_authenticated(
            &self,
            _deadline: Instant,
            request_id: &str,
        ) -> io::Result<Box<dyn EpochRpcStream>> {
            let response = serde_json::to_vec(&json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_VERSION,
                "request_id": request_id,
                "ok": false,
                "error": {"code": "supervisor_epoch_unavailable"}
            }))
            .unwrap();
            let mut framed = Vec::new();
            write_host_control_frame(&mut framed, &response)?;
            Ok(Box::new(ResponseStream(Cursor::new(framed))))
        }
    }

    struct FixedConnector(Vec<u8>);

    impl SupervisorEpochRpcConnector for FixedConnector {
        fn connect_authenticated(
            &self,
            _deadline: Instant,
            _request_id: &str,
        ) -> io::Result<Box<dyn EpochRpcStream>> {
            Ok(Box::new(ResponseStream(Cursor::new(self.0.clone()))))
        }
    }

    struct TestConnector {
        epoch: u64,
        calls: AtomicUsize,
    }

    impl SupervisorEpochRpcConnector for TestConnector {
        fn connect_authenticated(
            &self,
            _deadline: Instant,
            request_id: &str,
        ) -> io::Result<Box<dyn EpochRpcStream>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let response = serde_json::to_vec(&json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_VERSION,
                "request_id": request_id,
                "ok": true,
                "result": {"epoch": self.epoch}
            }))
            .unwrap();
            let mut framed = Vec::new();
            write_host_control_frame(&mut framed, &response).unwrap();
            Ok(Box::new(ResponseStream(Cursor::new(framed))))
        }
    }

    #[test]
    fn epoch_source_queries_on_every_resolve_and_rejects_zero() {
        let connector = TestConnector {
            epoch: 17,
            calls: AtomicUsize::new(0),
        };
        let source = SupervisorEpochRpcSource::new(connector, Duration::from_secs(1)).unwrap();
        assert_eq!(source.current_epoch().unwrap(), 17);
        assert_eq!(source.current_epoch().unwrap(), 17);
        assert_eq!(source.connector.calls.load(Ordering::Relaxed), 2);

        let zero = TestConnector {
            epoch: 0,
            calls: AtomicUsize::new(0),
        };
        let source = SupervisorEpochRpcSource::new(zero, Duration::from_secs(1)).unwrap();
        assert_eq!(
            source.current_epoch().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn epoch_rpc_rejects_wrong_correlation_and_malformed_owner_responses() {
        let wrong = serde_json::to_vec(&json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_VERSION,
            "request_id": "not-the-request",
            "ok": true,
            "result": {"epoch": 7}
        }))
        .unwrap();
        let mut framed = Vec::new();
        write_host_control_frame(&mut framed, &wrong).unwrap();
        let source =
            SupervisorEpochRpcSource::new(FixedConnector(framed), Duration::from_secs(1)).unwrap();
        assert_eq!(
            source.current_epoch().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );

        let mut malformed = Vec::new();
        write_host_control_frame(&mut malformed, b"not-json").unwrap();
        let source =
            SupervisorEpochRpcSource::new(FixedConnector(malformed), Duration::from_secs(1))
                .unwrap();
        assert_eq!(
            source.current_epoch().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn epoch_rpc_rejects_owner_error_and_unexpected_eof() {
        let source =
            SupervisorEpochRpcSource::new(CorrelatedErrorConnector, Duration::from_secs(1))
                .unwrap();
        assert_eq!(
            source.current_epoch().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );

        let source =
            SupervisorEpochRpcSource::new(FixedConnector(Vec::new()), Duration::from_secs(1))
                .unwrap();
        assert_eq!(
            source.current_epoch().unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_uds_epoch_rpc_reads_live_durable_epoch_from_supervisor_owner() {
        use super::linux_uds::{LinuxUdsEpochConnector, PeerIdentity};
        use crate::host_control_runtime::HostControlRuntime;
        use crate::host_control_uds::{
            UdsHostControlConfig, UdsHostControlServer, UdsPeerCredentials,
        };
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        use std::thread;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("avic-live-epoch-e2e-{nonce}"));
        let socket_dir = root.join("ipc");
        let state_dir = root.join("supervisor-state");
        std::fs::create_dir_all(&socket_dir).unwrap();
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::set_permissions(&socket_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let shutdown = Arc::new(AtomicBool::new(false));
        let host = HostControlRuntime::start({
            let state_dir = state_dir.clone();
            move || {
                crate::WorkerSupervisor::new_with_state_dir(state_dir)
                    .map_err(|error| io::Error::other(error.to_string()))
            }
        })
        .unwrap();
        let server = UdsHostControlServer::bind(UdsHostControlConfig {
            socket_path: socket_dir.join("supervisor.sock"),
            host_uid: uid,
            allowed_peers: vec![UdsPeerCredentials { uid, gid }],
            connection_workers: 1,
            request_timeout: Duration::from_secs(2),
        })
        .unwrap();
        let server_shutdown = Arc::clone(&shutdown);
        let client = host.client();
        let server_thread = thread::spawn(move || server.run(client, server_shutdown).unwrap());

        let source = SupervisorEpochRpcSource::new(
            LinuxUdsEpochConnector::new(
                socket_dir.join("supervisor.sock"),
                vec![PeerIdentity { uid, gid }],
            )
            .unwrap(),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(source.current_epoch().unwrap(), 1);

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        host.shutdown().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_uds_epoch_connector_rejects_unallowlisted_peer_before_request_bytes() {
        use super::linux_uds::{LinuxUdsEpochConnector, PeerIdentity};
        use std::os::unix::net::UnixListener;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("avic-epoch-uds-{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("supervisor.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let accepted = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut byte = [0u8; 1];
            stream.read(&mut byte).unwrap()
        });
        let connector = LinuxUdsEpochConnector::new(
            path.clone(),
            vec![PeerIdentity {
                uid: unsafe { libc::geteuid() } ^ 0x4000_0000,
                gid: unsafe { libc::getegid() } ^ 0x4000_0000,
            }],
        )
        .unwrap();
        let error = connector
            .connect_authenticated(
                Instant::now() + Duration::from_secs(2),
                "epoch-rpc-negative",
            )
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(accepted.join().unwrap(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_named_pipe_epoch_rpc_reads_live_durable_epoch_from_supervisor_owner() {
        use super::windows_named_pipe::WindowsNamedPipeEpochConnector;
        use crate::host_control_named_pipe::{
            NamedPipeHostControlConfig, NamedPipeHostControlServer,
        };
        use crate::host_control_runtime::HostControlRuntime;
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        use std::thread;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let state_dir = std::env::temp_dir().join(format!("avic-live-epoch-pipe-{nonce}"));
        std::fs::create_dir_all(&state_dir).unwrap();
        let sid = crate::station_control_named_pipe::current_process_sid().unwrap();
        let pipe_name = format!(r"\\.\pipe\avic-runtime-host-epoch-live-{nonce}");
        let host = HostControlRuntime::start({
            let state_dir = state_dir.clone();
            move || {
                crate::WorkerSupervisor::new_with_state_dir(state_dir)
                    .map_err(|error| io::Error::other(error.to_string()))
            }
        })
        .unwrap();
        let server = NamedPipeHostControlServer::bind(NamedPipeHostControlConfig {
            pipe_name: pipe_name.clone(),
            host_sid: sid.clone(),
            allowed_client_sids: vec![sid.clone()],
            connection_workers: 1,
            request_timeout: Duration::from_secs(2),
        })
        .unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let client = host.client();
        let server_thread = thread::spawn(move || server.run(client, server_shutdown).unwrap());

        let source = SupervisorEpochRpcSource::new(
            WindowsNamedPipeEpochConnector::new(&pipe_name, vec![sid]).unwrap(),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(source.current_epoch().unwrap(), 1);

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        host.shutdown().unwrap();
        std::fs::remove_dir_all(state_dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_named_pipe_epoch_connector_rejects_unallowlisted_server_before_request() {
        use super::windows_named_pipe::WindowsNamedPipeEpochConnector;
        use crate::host_control_named_pipe::{
            NamedPipeHostControlConfig, NamedPipeHostControlServer,
        };
        use crate::host_control_runtime::HostControlRuntime;
        use std::sync::atomic::AtomicBool;
        use std::thread;
        use std::time::{SystemTime, UNIX_EPOCH};

        let sid = crate::station_control_named_pipe::current_process_sid().unwrap();
        let rejected_sid = if sid.eq_ignore_ascii_case("S-1-5-18") {
            "S-1-5-19"
        } else {
            "S-1-5-18"
        };
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let pipe_name = format!(r"\\.\pipe\avic-runtime-host-epoch-test-{nonce}");
        let server = NamedPipeHostControlServer::bind(NamedPipeHostControlConfig {
            pipe_name: pipe_name.clone(),
            host_sid: sid.clone(),
            allowed_client_sids: vec![sid],
            connection_workers: 1,
            request_timeout: Duration::from_secs(2),
        })
        .unwrap();
        let host = HostControlRuntime::start(|| Ok(crate::WorkerSupervisor::new())).unwrap();
        let shutdown = std::sync::Arc::new(AtomicBool::new(false));
        let server_shutdown = std::sync::Arc::clone(&shutdown);
        let client = host.client();
        let server_thread = thread::spawn(move || server.run(client, server_shutdown).unwrap());

        let connector =
            WindowsNamedPipeEpochConnector::new(&pipe_name, vec![rejected_sid.into()]).unwrap();
        let source = SupervisorEpochRpcSource::new(connector, Duration::from_secs(2)).unwrap();
        let error = source.current_epoch().err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        drop(host);
    }

    #[test]
    fn rejects_invalid_timeout() {
        assert!(SupervisorEpochRpcSource::new(
            TestConnector {
                epoch: 1,
                calls: AtomicUsize::new(0)
            },
            Duration::ZERO,
        )
        .is_err());
        assert!(SupervisorEpochRpcSource::new(
            TestConnector {
                epoch: 1,
                calls: AtomicUsize::new(0)
            },
            Duration::from_secs(31),
        )
        .is_err());
    }
}

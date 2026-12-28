//! Linux Supervisor -> Station Runtime authenticated UDS transport.
//!
//! The connector verifies kernel SO_PEERCRED and the Runtime process start
//! token before returning a stream, and applies one absolute deadline to the
//! complete handshake I/O lifetime.

use crate::control_sync::ProcessIdentity;
use crate::session_auth::SessionContext;
use crate::supervisor_session_authority::{StationControlIo, StationRuntimeTransportConnector};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct LinuxStationRuntimeTransportConfig {
    pub socket_path: PathBuf,
    pub expected_runtime_pid: u32,
    /// Linux /proc starttime token captured from the trusted Runtime process.
    pub expected_runtime_start_token: u64,
    pub expected_runtime_uid: u32,
    pub expected_runtime_gid: u32,
    pub absolute_deadline: Duration,
}

impl LinuxStationRuntimeTransportConfig {
    fn validate(&self) -> io::Result<()> {
        if !self.socket_path.is_absolute()
            || self.expected_runtime_pid == 0
            || self.expected_runtime_start_token == 0
            || self.absolute_deadline.is_zero()
            || self.absolute_deadline > Duration::from_secs(30)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Supervisor Station UDS transport configuration",
            ));
        }
        Ok(())
    }
}

pub struct LinuxStationRuntimeTransportConnector {
    config: LinuxStationRuntimeTransportConfig,
}

impl LinuxStationRuntimeTransportConnector {
    pub fn new(config: LinuxStationRuntimeTransportConfig) -> io::Result<Self> {
        config.validate()?;
        Ok(Self { config })
    }
}

impl StationRuntimeTransportConnector for LinuxStationRuntimeTransportConnector {
    fn connect(
        &self,
        context: &SessionContext,
        worker_process: &ProcessIdentity,
    ) -> io::Result<Box<dyn StationControlIo>> {
        context.validate().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Station session context",
            )
        })?;
        worker_process.validate().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid measured Worker process identity",
            )
        })?;
        let deadline = Instant::now() + self.config.absolute_deadline;
        let stream = connect_unix_stream(&self.config.socket_path, deadline)?;
        let mut peer: libc::ucred = unsafe { std::mem::zeroed() };
        let mut peer_len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let result = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut peer as *mut _ as *mut libc::c_void,
                &mut peer_len,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        if peer_len as usize != std::mem::size_of::<libc::ucred>()
            || peer.pid <= 0
            || peer.pid as u32 != self.config.expected_runtime_pid
            || peer.uid != self.config.expected_runtime_uid
            || peer.gid != self.config.expected_runtime_gid
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime SO_PEERCRED identity mismatch",
            ));
        }
        // SO_PEERCRED pins the peer PID/UID/GID at connect time. Bind that PID
        // to the expected kernel starttime as well, so PID reuse cannot satisfy
        // the Runtime identity check.
        let runtime_identity = ProcessIdentity {
            pid: peer.pid as u32,
            start_token: self.config.expected_runtime_start_token,
            executable_sha256: "0".repeat(64),
        };
        if !crate::process_host::verify_process_start_token(&runtime_identity)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime process-generation identity mismatch",
            ));
        }
        stream.set_nonblocking(true)?;
        Ok(Box::new(DeadlineUnixStream { stream, deadline }))
    }
}

fn deadline_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "Supervisor Station UDS absolute deadline exceeded",
    )
}

/// Wait for descriptor readiness without allowing EINTR or millisecond
/// rounding to extend the single absolute connection/handshake deadline.
fn poll_until(fd: libc::c_int, events: i16, deadline: Instant) -> io::Result<i16> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(deadline_error());
        }
        let millis = remaining
            .as_millis()
            .saturating_add(1)
            .min(i32::MAX as u128) as i32;
        let mut descriptor = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let result = unsafe { libc::poll(&mut descriptor, 1, millis) };
        if result > 0 {
            // poll() rounds its millisecond timeout up; readiness arriving
            // after the absolute deadline must not be accepted.
            if Instant::now() >= deadline {
                return Err(deadline_error());
            }
            if descriptor.revents & libc::POLLNVAL != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid Station Runtime UDS descriptor",
                ));
            }
            return Ok(descriptor.revents);
        }
        if result == 0 {
            return Err(deadline_error());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Establish a nonblocking AF_UNIX connection. In particular, connect(2)
/// itself is covered by the same deadline as all subsequent handshake I/O.
fn connect_unix_stream(path: &std::path::Path, deadline: Instant) -> io::Result<UnixStream> {
    let path_bytes = path.as_os_str().as_bytes();
    let path_c = std::ffi::CString::new(path_bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "UDS path contains a NUL byte"))?;
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path_bytes.len() >= address.sun_path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "UDS path exceeds the platform socket path limit",
        ));
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (slot, byte) in address.sun_path.iter_mut().zip(path_c.as_bytes_with_nul()) {
        *slot = *byte as libc::c_char;
    }
    let address_len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + path_bytes.len() + 1)
        as libc::socklen_t;
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    let result = unsafe {
        libc::connect(
            stream.as_raw_fd(),
            &address as *const _ as *const libc::sockaddr,
            address_len,
        )
    };
    if result == 0 {
        return Ok(stream);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(libc::EINPROGRESS)
        && error.raw_os_error() != Some(libc::EAGAIN)
        && error.kind() != io::ErrorKind::Interrupted
    {
        return Err(error);
    }
    let events = poll_until(stream.as_raw_fd(), libc::POLLOUT, deadline)?;
    if events & libc::POLLNVAL != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Station Runtime UDS descriptor",
        ));
    }
    let mut socket_error: libc::c_int = 0;
    let mut socket_error_len = std::mem::size_of_val(&socket_error) as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_ERROR,
            &mut socket_error as *mut _ as *mut libc::c_void,
            &mut socket_error_len,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if socket_error_len as usize != std::mem::size_of_val(&socket_error) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected UDS connect error length",
        ));
    }
    if socket_error != 0 {
        return Err(io::Error::from_raw_os_error(socket_error));
    }
    Ok(stream)
}

struct DeadlineUnixStream {
    stream: UnixStream,
    deadline: Instant,
}

impl DeadlineUnixStream {
    fn wait_ready(&self, events: i16) -> io::Result<()> {
        let revents = poll_until(self.stream.as_raw_fd(), events, self.deadline)?;
        if revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Station Runtime UDS peer disconnected",
            ));
        }
        if revents & (events | libc::POLLHUP) != 0 {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "Station Runtime UDS descriptor is not ready",
        ))
    }
}

impl Read for DeadlineUnixStream {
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

impl Write for DeadlineUnixStream {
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
    use std::os::unix::net::{UnixListener, UnixStream as StdUnixStream};
    use std::thread;

    fn current_process_start_token() -> u64 {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", std::process::id())).unwrap();
        let close = stat.rfind(')').unwrap();
        stat[close + 1..]
            .split_whitespace()
            .nth(19)
            .unwrap()
            .parse()
            .unwrap()
    }

    #[test]
    fn poll_readiness_obeys_absolute_deadline() {
        let (stream, _peer) = StdUnixStream::pair().unwrap();
        let deadline = Instant::now() + Duration::from_millis(25);
        let error = poll_until(stream.as_raw_fd(), libc::POLLIN, deadline).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn nonblocking_connector_rejects_missing_socket_without_blocking() {
        let path = std::env::temp_dir().join(format!(
            "avic-supervisor-station-transport-missing-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let error = connect_unix_stream(&path, Instant::now() + Duration::from_secs(1))
            .expect_err("missing UDS endpoint must be rejected");
        assert!(matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
        ));
    }

    #[test]
    fn connector_accepts_only_the_expected_kernel_peer_identity() {
        let path = std::env::temp_dir().join(format!(
            "avic-supervisor-station-transport-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
        });
        let config = LinuxStationRuntimeTransportConfig {
            socket_path: path.clone(),
            expected_runtime_pid: std::process::id(),
            expected_runtime_start_token: current_process_start_token(),
            expected_runtime_uid: unsafe { libc::geteuid() },
            expected_runtime_gid: unsafe { libc::getegid() },
            absolute_deadline: Duration::from_secs(2),
        };
        let connector = LinuxStationRuntimeTransportConnector::new(config).unwrap();
        let context = SessionContext {
            station_id: "station-1".into(),
            worker_id: "123e4567-e89b-12d3-a456-426614174000".into(),
            driver_instance_id: "driver-1".into(),
            artifact_id: "artifact-1".into(),
            generation: 1,
            epoch: 1,
            session_id: "session-1".into(),
            lease_id: "lease-1".into(),
            control_revision: 1,
            protocol_version: 1,
        };
        let process = ProcessIdentity {
            pid: std::process::id(),
            start_token: 1,
            executable_sha256: "a".repeat(64),
        };
        assert!(connector.connect(&context, &process).is_ok());
        server.join().unwrap();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn connector_rejects_reused_runtime_pid_with_wrong_start_token() {
        let path = std::env::temp_dir().join(format!(
            "avic-supervisor-station-transport-generation-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
        });
        let config = LinuxStationRuntimeTransportConfig {
            socket_path: path.clone(),
            expected_runtime_pid: std::process::id(),
            expected_runtime_start_token: current_process_start_token().saturating_add(1),
            expected_runtime_uid: unsafe { libc::geteuid() },
            expected_runtime_gid: unsafe { libc::getegid() },
            absolute_deadline: Duration::from_secs(2),
        };
        let connector = LinuxStationRuntimeTransportConnector::new(config).unwrap();
        let context = SessionContext {
            station_id: "station-1".into(),
            worker_id: "123e4567-e89b-12d3-a456-426614174000".into(),
            driver_instance_id: "driver-1".into(),
            artifact_id: "artifact-1".into(),
            generation: 1,
            epoch: 1,
            session_id: "session-1".into(),
            lease_id: "lease-1".into(),
            control_revision: 1,
            protocol_version: 1,
        };
        let process = ProcessIdentity {
            pid: std::process::id(),
            start_token: 1,
            executable_sha256: "a".repeat(64),
        };
        let error = match connector.connect(&context, &process) {
            Err(error) => error,
            Ok(_) => panic!("connector must reject a mismatched Runtime process generation"),
        };
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        server.join().unwrap();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn connector_rejects_wrong_runtime_pid() {
        let path = std::env::temp_dir().join(format!(
            "avic-supervisor-station-transport-deny-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
        });
        let config = LinuxStationRuntimeTransportConfig {
            socket_path: path.clone(),
            expected_runtime_pid: std::process::id().saturating_add(1),
            expected_runtime_start_token: current_process_start_token(),
            expected_runtime_uid: unsafe { libc::geteuid() },
            expected_runtime_gid: unsafe { libc::getegid() },
            absolute_deadline: Duration::from_secs(2),
        };
        let connector = LinuxStationRuntimeTransportConnector::new(config).unwrap();
        let context = SessionContext {
            station_id: "station-1".into(),
            worker_id: "123e4567-e89b-12d3-a456-426614174000".into(),
            driver_instance_id: "driver-1".into(),
            artifact_id: "artifact-1".into(),
            generation: 1,
            epoch: 1,
            session_id: "session-1".into(),
            lease_id: "lease-1".into(),
            control_revision: 1,
            protocol_version: 1,
        };
        let process = ProcessIdentity {
            pid: std::process::id(),
            start_token: 1,
            executable_sha256: "a".repeat(64),
        };
        assert!(connector.connect(&context, &process).is_err());
        server.join().unwrap();
        let _ = std::fs::remove_file(path);
    }
}

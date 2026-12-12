//! Linux authenticated command lane from Station Runtime to one C Worker.
//!
//! This socket is deliberately separate from Worker telemetry UDS and Host
//! Control. The Host accepts one Worker connection, verifies SO_PEERCRED and
//! the Supervisor-pinned process identity, then sends one typed command and
//! validates the correlated device result. The caller must durably reserve
//! the command in StationRuntime before invoking dispatch_one.
#![cfg(target_os = "linux")]

use crate::command_admission::{AdmittedCommand, CommandValue};
use crate::command_channel::{
    read_device_result_frame, write_command_frame, BacnetWriteValue, CommandChannelError,
    CommandDeviceResult, CommandDispatchFrame, ModbusWriteValue, ProtocolWrite,
    TrustedCommandBinding,
};
use crate::control_sync::ProcessIdentity;
use crate::station_runtime::{RuntimeCommandLedgerError, StationRuntime};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

const ACCEPT_POLL: Duration = Duration::from_millis(5);
const MAX_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct CommandUdsConfig {
    /// Absolute socket path in a private, service-owned directory.
    pub socket_path: PathBuf,
    pub host_uid: u32,
    pub worker_uid: u32,
    pub worker_gid: u32,
    /// Exact PID/start-token/executable digest measured by Rust Supervisor.
    pub worker_process: ProcessIdentity,
    /// Trusted session binding obtained from the active Worker Registry.
    pub binding: TrustedCommandBinding,
    pub io_timeout: Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CommandUdsError {
    InvalidConfiguration,
    UnsafeRuntimeDirectory,
    SocketAlreadyExists,
    PeerCredentialsUnavailable,
    PeerIdentityMismatch,
    ProcessIdentityMismatch,
    AcceptTimeout,
    UnexpectedEof,
    Io(io::ErrorKind),
    Channel(CommandChannelError),
    RuntimeAdmission(RuntimeCommandLedgerError),
}

impl std::fmt::Display for CommandUdsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "authenticated command UDS error: {self:?}")
    }
}
impl std::error::Error for CommandUdsError {}

fn io_error(error: io::Error) -> CommandUdsError {
    CommandUdsError::Io(error.kind())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SocketIdentity {
    device: u64,
    inode: u64,
    uid: u32,
}

pub struct CommandUdsServer {
    listener: UnixListener,
    socket_path: PathBuf,
    socket_identity: SocketIdentity,
    worker_process: ProcessIdentity,
    binding: TrustedCommandBinding,
    worker_uid: u32,
    worker_gid: u32,
    io_timeout: Duration,
}

impl CommandUdsServer {
    /// Bind only from trusted provisioning data. Socket parent must already
    /// exist, be canonical, owned by Host UID, and group-searchable only by the
    /// provisioned Worker GID (0710); the socket is group-connectable (0660).
    pub fn bind(config: CommandUdsConfig) -> Result<Self, CommandUdsError> {
        if !config.socket_path.is_absolute()
            || config
                .socket_path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
            || config.io_timeout.is_zero()
            || config.io_timeout > MAX_COMMAND_TIMEOUT
            || config.worker_process.pid == 0
            || config.worker_process.start_token == 0
            || config.worker_process.executable_sha256.len() != 64
            || !config
                .worker_process
                .executable_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
            || config.binding.worker_id.trim().is_empty()
            || config.binding.station_id.trim().is_empty()
            || config.binding.generation == 0
            || config.binding.fencing_epoch == 0
        {
            return Err(CommandUdsError::InvalidConfiguration);
        }
        let parent = config
            .socket_path
            .parent()
            .ok_or(CommandUdsError::InvalidConfiguration)?;
        let canonical_parent = fs::canonicalize(parent).map_err(io_error)?;
        if canonical_parent.as_path() != parent {
            return Err(CommandUdsError::UnsafeRuntimeDirectory);
        }
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(parent)
            .map_err(io_error)?;
        let metadata = directory.metadata().map_err(io_error)?;
        let path_metadata = fs::symlink_metadata(parent).map_err(io_error)?;
        if !metadata.is_dir()
            || metadata.uid() != config.host_uid
            || metadata.gid() != config.worker_gid
            || metadata.mode() & 0o007 != 0
            || metadata.mode() & 0o010 == 0
            || metadata.dev() != path_metadata.dev()
            || metadata.ino() != path_metadata.ino()
        {
            return Err(CommandUdsError::UnsafeRuntimeDirectory);
        }
        if fs::symlink_metadata(&config.socket_path).is_ok() {
            return Err(CommandUdsError::SocketAlreadyExists);
        }
        let listener = UnixListener::bind(&config.socket_path).map_err(io_error)?;
        let socket_c = std::ffi::CString::new(config.socket_path.as_os_str().as_encoded_bytes())
            .map_err(|_| CommandUdsError::InvalidConfiguration)?;
        if unsafe { libc::chown(socket_c.as_ptr(), config.host_uid, config.worker_gid) } != 0 {
            let error = io::Error::last_os_error();
            let _ = fs::remove_file(&config.socket_path);
            return Err(io_error(error));
        }
        fs::set_permissions(&config.socket_path, fs::Permissions::from_mode(0o660))
            .map_err(io_error)?;
        let socket = fs::symlink_metadata(&config.socket_path).map_err(io_error)?;
        if !socket.file_type().is_socket()
            || socket.uid() != config.host_uid
            || socket.gid() != config.worker_gid
            || socket.mode() & 0o007 != 0
        {
            let _ = fs::remove_file(&config.socket_path);
            return Err(CommandUdsError::UnsafeRuntimeDirectory);
        }
        listener.set_nonblocking(true).map_err(io_error)?;
        Ok(Self {
            listener,
            socket_path: config.socket_path,
            socket_identity: SocketIdentity {
                device: socket.dev(),
                inode: socket.ino(),
                uid: socket.uid(),
            },
            worker_process: config.worker_process,
            binding: config.binding,
            worker_uid: config.worker_uid,
            worker_gid: config.worker_gid,
            io_timeout: config.io_timeout,
        })
    }

    /// Accept one connection from the provisioned Worker, authenticate the
    /// kernel peer credentials and pinned process identity, send one command,
    /// and validate the exact correlated ACK/NACK response.
    /// Internal-only until the public Command Gateway wires RBAC, LEASE → ARB → VALID,
    /// interlocks, audit and physical-write acceptance gates. The admission result
    /// must be produced by the Runtime Command Engine for this exact frame.
    pub(crate) fn dispatch_from_runtime(
        &self,
        runtime: &mut StationRuntime,
        admitted: &AdmittedCommand,
        frame: &CommandDispatchFrame,
        now_monotonic_ns: u64,
    ) -> Result<(u64, CommandDeviceResult), CommandUdsError> {
        if admitted.command_id != frame.command_id
            || admitted.lease_id != frame.lease_id
            || admitted.station_id != frame.station_id
            || admitted.point_id != frame.point_id
            || admitted.generation != frame.generation
            || admitted.fencing_epoch != frame.fencing_epoch
            || !admitted_value_matches_protocol(admitted.value, &frame.operation)
        {
            return Err(CommandUdsError::Channel(
                CommandChannelError::BindingMismatch,
            ));
        }
        let reservation = runtime
            .reserve_command_before_dispatch(frame, &self.binding, now_monotonic_ns)
            .map_err(CommandUdsError::RuntimeAdmission)?;
        let result = self.dispatch_reserved(frame, now_monotonic_ns)?;
        Ok((reservation, result))
    }

    fn dispatch_reserved(
        &self,
        frame: &CommandDispatchFrame,
        now_monotonic_ns: u64,
    ) -> Result<CommandDeviceResult, CommandUdsError> {
        frame
            .validate(&self.binding, now_monotonic_ns)
            .map_err(CommandUdsError::Channel)?;
        if !crate::process_host::verify_process_identity(&self.worker_process).map_err(io_error)? {
            return Err(CommandUdsError::ProcessIdentityMismatch);
        }
        let started = Instant::now();
        let deadline = started + self.io_timeout;
        let (mut stream, _) = loop {
            match self.listener.accept() {
                Ok(pair) => break pair,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(CommandUdsError::AcceptTimeout);
                    }
                    thread::sleep(ACCEPT_POLL);
                }
                Err(error) => return Err(io_error(error)),
            }
        };
        let peer =
            peer_credentials(&stream).map_err(|_| CommandUdsError::PeerCredentialsUnavailable)?;
        if u32::try_from(peer.pid).ok() != Some(self.worker_process.pid)
            || peer.uid != self.worker_uid
            || peer.gid != self.worker_gid
        {
            return Err(CommandUdsError::PeerIdentityMismatch);
        }
        if !crate::process_host::verify_process_identity(&self.worker_process).map_err(io_error)? {
            return Err(CommandUdsError::ProcessIdentityMismatch);
        }
        let elapsed_ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        let current_monotonic_ns = now_monotonic_ns.saturating_add(elapsed_ns);
        frame
            .validate(&self.binding, current_monotonic_ns)
            .map_err(CommandUdsError::Channel)?;
        let deadline_remaining_ns = frame
            .deadline_monotonic_ns
            .saturating_sub(current_monotonic_ns);
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_nanos(deadline_remaining_ns));
        if remaining.is_zero() {
            return Err(CommandUdsError::Channel(
                CommandChannelError::DeadlineExpired,
            ));
        }
        stream.set_read_timeout(Some(remaining)).map_err(io_error)?;
        stream
            .set_write_timeout(Some(remaining))
            .map_err(io_error)?;
        write_command_frame(&mut stream, frame).map_err(CommandUdsError::Channel)?;
        stream.flush().map_err(io_error)?;
        let result = read_device_result_frame(&mut stream)
            .map_err(CommandUdsError::Channel)?
            .ok_or(CommandUdsError::UnexpectedEof)?;
        result
            .validate_for(frame)
            .map_err(CommandUdsError::Channel)?;
        let elapsed_ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        if now_monotonic_ns.saturating_add(elapsed_ns) >= frame.deadline_monotonic_ns {
            return Err(CommandUdsError::Channel(
                CommandChannelError::DeadlineExpired,
            ));
        }
        Ok(result)
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }
    pub fn binding(&self) -> &TrustedCommandBinding {
        &self.binding
    }
}

fn admitted_value_matches_protocol(value: CommandValue, operation: &ProtocolWrite) -> bool {
    match (value, operation) {
        (
            CommandValue::Boolean(expected),
            ProtocolWrite::Modbus {
                value: ModbusWriteValue::Coil(actual),
                function_code: 5,
                ..
            },
        ) => expected == *actual,
        (
            CommandValue::Unsigned(expected),
            ProtocolWrite::Modbus {
                value: ModbusWriteValue::Register(actual),
                function_code: 6,
                ..
            },
        ) => expected <= u16::MAX as u64 && expected as u16 == *actual,
        (
            CommandValue::Boolean(expected),
            ProtocolWrite::BacnetWriteProperty {
                value: BacnetWriteValue::Boolean(actual),
                ..
            },
        ) => expected == *actual,
        (
            CommandValue::Signed(expected),
            ProtocolWrite::BacnetWriteProperty {
                value: BacnetWriteValue::Signed(actual),
                ..
            },
        ) => expected == *actual,
        (
            CommandValue::Unsigned(expected),
            ProtocolWrite::BacnetWriteProperty {
                value: BacnetWriteValue::Unsigned(actual),
                ..
            },
        ) => expected == *actual,
        (
            CommandValue::Number(expected),
            ProtocolWrite::BacnetWriteProperty {
                value: BacnetWriteValue::Real(actual),
                ..
            },
        ) => expected.is_finite() && expected == *actual,
        _ => false,
    }
}

fn peer_credentials(stream: &UnixStream) -> io::Result<libc::ucred> {
    let mut credentials = std::mem::MaybeUninit::<libc::ucred>::zeroed();
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if result != 0 || length as usize != std::mem::size_of::<libc::ucred>() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { credentials.assume_init() })
}

impl Drop for CommandUdsServer {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.socket_path) {
            if metadata.file_type().is_socket()
                && metadata.dev() == self.socket_identity.device
                && metadata.ino() == self.socket_identity.inode
                && metadata.uid() == self.socket_identity.uid
            {
                let _ = fs::remove_file(&self.socket_path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn binding() -> TrustedCommandBinding {
        TrustedCommandBinding {
            worker_id: "worker-1".into(),
            driver_instance_id: "driver-1".into(),
            station_id: "station-1".into(),
            artifact_id: "artifact-1".into(),
            lease_id: "lease-1".into(),
            generation: 7,
            fencing_epoch: 3,
        }
    }

    #[test]
    fn command_endpoint_requires_private_host_directory_and_exact_binding() {
        let root =
            std::env::temp_dir().join(format!("avic-command-uds-{}-{}", std::process::id(), 73));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o710)).unwrap();
        let config = CommandUdsConfig {
            socket_path: root.join("worker-1.command.sock"),
            host_uid: unsafe { libc::geteuid() },
            worker_uid: unsafe { libc::geteuid() },
            worker_gid: unsafe { libc::getegid() },
            worker_process: ProcessIdentity {
                pid: std::process::id(),
                start_token: 1,
                executable_sha256: "a".repeat(64),
            },
            binding: binding(),
            io_timeout: Duration::from_secs(2),
        };
        let server = CommandUdsServer::bind(config.clone()).unwrap();
        assert_eq!(server.binding(), &binding());
        assert!(matches!(
            CommandUdsServer::bind(config),
            Err(CommandUdsError::SocketAlreadyExists)
        ));
        drop(server);
        assert!(!root.join("worker-1.command.sock").exists());
        fs::remove_dir_all(root).unwrap();
    }
}

//! Windows named-pipe transport for the Station Runtime Control plane.
//!
//! The server uses an explicit protected DACL, first-instance protection,
//! remote-client rejection, client-token SID verification and overlapped I/O.
//! One read-only request is handled per connection. Transport threads submit
//! only through StationRuntimeControlClient and never access WorkerSupervisor directly.

#![cfg(windows)]

#[cfg(test)]
use crate::control_protocol::read_control_stream_frame;
use crate::control_protocol::{write_control_stream_frame, ControlEnvelope};
#[cfg(test)]
use crate::session_auth::SessionDirection;
use crate::session_auth::SessionTransport;
use crate::station_control_handshake::{StationControlAdmission, SupervisorStationControlClient};
use crate::station_control_service::StationRuntimeControlClient;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING,
    ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    ImpersonateNamedPipeClient,
    GetNamedPipeServerProcessId, PeekNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThread, OpenProcess, OpenProcessToken,
    OpenThreadToken, RevertToSelf, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const SDDL_REVISION_1: u32 = 1;
const MAX_CONNECTION_WORKERS: usize = 16;
const PIPE_BUFFER_BYTES: u32 = (64 * 1024) + 4;
const SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Clone, Debug)]
pub struct StationControlNamedPipeConfig {
    /// Local named-pipe path; remote UNC paths are rejected.
    pub pipe_name: String,
    /// SID of the Station Runtime process account, granted access to the pipe object.
    pub host_sid: String,
    /// Exact user SIDs allowed to connect as the Supervisor Control Plane service.
    pub allowed_client_sids: Vec<String>,
    /// Fixed number of pipe instances/connection workers (1..=16).
    pub connection_workers: usize,
    /// Absolute deadline for one request (1ms..=30s).
    pub request_timeout: Duration,
}

impl StationControlNamedPipeConfig {
    fn validate(&self) -> io::Result<()> {
        const PREFIX: &str = r"\\.\pipe\avic-station-control-";
        let suffix = self.pipe_name.strip_prefix(PREFIX).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "pipe name must use the local AVIC Station Control prefix",
            )
        })?;
        if suffix.is_empty()
            || suffix.len() > 96
            || !suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pipe name suffix is invalid",
            ));
        }
        if !valid_sid(&self.host_sid)
            || self.allowed_client_sids.is_empty()
            || self.allowed_client_sids.iter().any(|sid| !valid_sid(sid))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station Runtime and client SID allowlists must contain valid S-1-... identifiers",
            ));
        }
        if !(1..=MAX_CONNECTION_WORKERS).contains(&self.connection_workers) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "named-pipe worker count is outside 1..=16",
            ));
        }
        if self.request_timeout.is_zero() || self.request_timeout > Duration::from_secs(30) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "named-pipe request timeout must be in 1ms..=30s",
            ));
        }
        Ok(())
    }

    fn security_sddl(&self) -> String {
        let mut sddl = format!("D:P(A;;GA;;;{})", self.host_sid);
        for sid in &self.allowed_client_sids {
            if sid != &self.host_sid {
                sddl.push_str(&format!("(A;;GA;;;{sid})"));
            }
        }
        sddl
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

/// Supervisor-side Named Pipe connector. It validates the connected server
/// process token SID before sending the first authenticated handshake byte.
pub struct StationControlNamedPipeClient {
    pipe_name: Vec<u16>,
    allowed_server_sids: Vec<String>,
    request_timeout: Duration,
    client: SupervisorStationControlClient,
}

impl StationControlNamedPipeClient {
    pub fn new(
        pipe_name: &str,
        allowed_server_sids: Vec<String>,
        request_timeout: Duration,
        client: SupervisorStationControlClient,
    ) -> io::Result<Self> {
        const PREFIX: &str = r"\\.\pipe\avic-station-control-";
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
            || request_timeout.is_zero()
            || request_timeout > Duration::from_secs(30)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Supervisor Station Named Pipe client configuration",
            ));
        }
        let mut wide_name: Vec<u16> = pipe_name.encode_utf16().collect();
        wide_name.push(0);
        Ok(Self {
            pipe_name: wide_name,
            allowed_server_sids,
            request_timeout,
            client,
        })
    }

    fn connect_checked(&self) -> io::Result<OwnedHandle> {
        let wait_ms = self
            .request_timeout
            .as_millis()
            .max(1)
            .min(u32::MAX as u128) as u32;
        if unsafe { WaitNamedPipeW(self.pipe_name.as_ptr(), wait_ms) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let pipe = unsafe {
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
        if pipe == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let owned = unsafe { OwnedHandle::from_raw_handle(pipe as RawHandle) };
        let server_sid = authenticated_server_sid(pipe)?;
        if !self
            .allowed_server_sids
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&server_sid))
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Named Pipe server SID is not allowlisted",
            ));
        }
        Ok(owned)
    }

    pub fn execute(
        &self,
        request: &ControlEnvelope,
        now_monotonic_ns: u64,
    ) -> io::Result<ControlEnvelope> {
        let pipe = self.connect_checked()?;
        let shutdown_event = create_event()?;
        let shutdown_handle = shutdown_event.as_raw_handle() as HANDLE;
        let deadline = Instant::now() + self.request_timeout;
        let mut io = PipeDeadlineIo {
            pipe: pipe.as_raw_handle() as HANDLE,
            shutdown_event: shutdown_handle,
            deadline,
        };
        self.client
            .execute(&mut io, request, now_monotonic_ns, self.request_timeout)
    }
}

pub struct StationControlNamedPipeServer {
    first_instance: Option<OwnedHandle>,
    config: StationControlNamedPipeConfig,
}

impl StationControlNamedPipeServer {
    /// Reserve the first pipe instance. FILE_FLAG_FIRST_PIPE_INSTANCE prevents
    /// another process from pre-creating the Station Control pipe name.
    pub fn bind(config: StationControlNamedPipeConfig) -> io::Result<Self> {
        config.validate()?;
        let actual_host_sid = current_process_sid()?;
        if !actual_host_sid.eq_ignore_ascii_case(&config.host_sid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "configured Station Runtime SID does not match the Station Runtime process token",
            ));
        }
        let first_instance = create_pipe_instance(&config, true)?;
        Ok(Self {
            first_instance: Some(first_instance),
            config,
        })
    }

    /// Run a fixed number of overlapped pipe instances until shutdown.
    pub fn run(
        mut self,
        client: StationRuntimeControlClient,
        admission: Arc<StationControlAdmission>,
        shutdown: Arc<AtomicBool>,
    ) -> io::Result<()> {
        let shutdown_event = create_event()?;
        let shutdown_handle = shutdown_event.as_raw_handle() as usize;
        let (failure_tx, failure_rx) = mpsc::channel::<io::Error>();
        let mut workers: Vec<thread::JoinHandle<()>> =
            Vec::with_capacity(self.config.connection_workers);

        for index in 0..self.config.connection_workers {
            let pipe = if index == 0 {
                self.first_instance.take().ok_or_else(|| {
                    io::Error::other("first named-pipe instance was already consumed")
                })?
            } else {
                match create_pipe_instance(&self.config, false) {
                    Ok(pipe) => pipe,
                    Err(error) => {
                        unsafe { SetEvent(shutdown_handle as HANDLE) };
                        for worker in workers {
                            let _ = worker.join();
                        }
                        return Err(error);
                    }
                }
            };
            let worker_config = self.config.clone();
            let worker_client = client.clone();
            let worker_admission = Arc::clone(&admission);
            let worker_shutdown = Arc::clone(&shutdown);
            let worker_failure = failure_tx.clone();
            let handle = thread::Builder::new()
                .name(format!("avic-station-control-pipe-{index}"))
                .spawn(move || {
                    if let Err(error) = connection_worker_authenticated(
                        pipe,
                        worker_config,
                        worker_client,
                        worker_admission,
                        shutdown_handle as HANDLE,
                        worker_shutdown.as_ref(),
                    ) {
                        if !worker_shutdown.load(Ordering::Acquire) {
                            let _ = worker_failure.send(error);
                        }
                    }
                });
            match handle {
                Ok(handle) => workers.push(handle),
                Err(error) => {
                    unsafe { SetEvent(shutdown_handle as HANDLE) };
                    for worker in workers {
                        let _ = worker.join();
                    }
                    return Err(error);
                }
            }
        }
        drop(failure_tx);

        let result = loop {
            if shutdown.load(Ordering::Acquire) {
                break Ok(());
            }
            match failure_rx.try_recv() {
                Ok(error) => break Err(error),
                Err(mpsc::TryRecvError::Disconnected) => {
                    break Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "all Station Control named-pipe workers stopped",
                    ));
                }
                Err(mpsc::TryRecvError::Empty) => thread::sleep(SHUTDOWN_POLL_INTERVAL),
            }
        };

        unsafe { SetEvent(shutdown_handle as HANDLE) };
        for worker in workers {
            if worker.join().is_err() && result.is_ok() {
                return Err(io::Error::other("named-pipe connection worker panicked"));
            }
        }
        result
    }
    #[cfg(test)]
    fn run_legacy_for_tests(
        mut self,
        client: StationRuntimeControlClient,
        shutdown: Arc<AtomicBool>,
    ) -> io::Result<()> {
        let shutdown_event = create_event()?;
        let shutdown_handle = shutdown_event.as_raw_handle() as usize;
        let (failure_tx, failure_rx) = mpsc::channel::<io::Error>();
        let mut workers: Vec<thread::JoinHandle<()>> =
            Vec::with_capacity(self.config.connection_workers);

        for index in 0..self.config.connection_workers {
            let pipe = if index == 0 {
                self.first_instance.take().ok_or_else(|| {
                    io::Error::other("first named-pipe instance was already consumed")
                })?
            } else {
                match create_pipe_instance(&self.config, false) {
                    Ok(pipe) => pipe,
                    Err(error) => {
                        unsafe { SetEvent(shutdown_handle as HANDLE) };
                        for worker in workers {
                            let _ = worker.join();
                        }
                        return Err(error);
                    }
                }
            };
            let worker_config = self.config.clone();
            let worker_client = client.clone();
            let worker_shutdown = Arc::clone(&shutdown);
            let worker_failure = failure_tx.clone();
            let handle = thread::Builder::new()
                .name(format!("avic-station-control-pipe-{index}"))
                .spawn(move || {
                    if let Err(error) = connection_worker(
                        pipe,
                        worker_config,
                        worker_client,
                        shutdown_handle as HANDLE,
                        worker_shutdown.as_ref(),
                    ) {
                        if !worker_shutdown.load(Ordering::Acquire) {
                            let _ = worker_failure.send(error);
                        }
                    }
                });
            match handle {
                Ok(handle) => workers.push(handle),
                Err(error) => {
                    unsafe { SetEvent(shutdown_handle as HANDLE) };
                    for worker in workers {
                        let _ = worker.join();
                    }
                    return Err(error);
                }
            }
        }
        drop(failure_tx);

        let result = loop {
            if shutdown.load(Ordering::Acquire) {
                break Ok(());
            }
            match failure_rx.try_recv() {
                Ok(error) => break Err(error),
                Err(mpsc::TryRecvError::Disconnected) => {
                    break Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "all Station Control named-pipe workers stopped",
                    ));
                }
                Err(mpsc::TryRecvError::Empty) => thread::sleep(SHUTDOWN_POLL_INTERVAL),
            }
        };

        unsafe { SetEvent(shutdown_handle as HANDLE) };
        for worker in workers {
            if worker.join().is_err() && result.is_ok() {
                return Err(io::Error::other("named-pipe connection worker panicked"));
            }
        }
        result
    }
}

fn create_event() -> io::Result<OwnedHandle> {
    let handle = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateEventW returned a new owned kernel handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) })
}

fn create_pipe_instance(
    config: &StationControlNamedPipeConfig,
    first_instance: bool,
) -> io::Result<OwnedHandle> {
    let pipe_name: Vec<u16> = config.pipe_name.encode_utf16().chain(Some(0)).collect();
    let sddl: Vec<u16> = config
        .security_sddl()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut descriptor = ptr::null_mut();
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    };
    if converted == 0 {
        return Err(io::Error::last_os_error());
    }

    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first_instance {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let pipe = unsafe {
        CreateNamedPipeW(
            pipe_name.as_ptr(),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            config.connection_workers as u32,
            PIPE_BUFFER_BYTES,
            PIPE_BUFFER_BYTES,
            0,
            &attributes,
        )
    };
    unsafe { LocalFree(descriptor as HLOCAL) };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateNamedPipeW returned a new owned pipe handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe as RawHandle) })
}

fn connection_worker_authenticated(
    pipe: OwnedHandle,
    config: StationControlNamedPipeConfig,
    client: StationRuntimeControlClient,
    admission: Arc<StationControlAdmission>,
    shutdown_event: HANDLE,
    shutdown: &AtomicBool,
) -> io::Result<()> {
    let pipe_handle = pipe.as_raw_handle() as HANDLE;
    while !shutdown.load(Ordering::Acquire) {
        match connect_pipe(pipe_handle, shutdown_event) {
            Ok(()) => {}
            Err(error)
                if error.kind() == io::ErrorKind::Interrupted
                    && shutdown.load(Ordering::Acquire) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error),
        }

        if let Err(error) = serve_authenticated_one_request(
            pipe_handle,
            shutdown_event,
            &client,
            &admission,
            &config.allowed_client_sids,
            config.request_timeout,
        ) {
            if !matches!(
                error.kind(),
                io::ErrorKind::TimedOut
                    | io::ErrorKind::Interrupted
                    | io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::InvalidData
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::PermissionDenied
            ) {
                return Err(error);
            }
        }

        unsafe { DisconnectNamedPipe(pipe_handle) };
    }
    Ok(())
}

#[cfg(test)]
fn connection_worker(
    pipe: OwnedHandle,
    config: StationControlNamedPipeConfig,
    client: StationRuntimeControlClient,
    shutdown_event: HANDLE,
    shutdown: &AtomicBool,
) -> io::Result<()> {
    let pipe_handle = pipe.as_raw_handle() as HANDLE;
    while !shutdown.load(Ordering::Acquire) {
        connect_pipe(pipe_handle, shutdown_event)?;
        if let Err(error) = serve_one_request(
            pipe_handle,
            shutdown_event,
            &client,
            &config.allowed_client_sids,
            config.request_timeout,
        ) {
            if !matches!(
                error.kind(),
                io::ErrorKind::TimedOut
                    | io::ErrorKind::Interrupted
                    | io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::InvalidData
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::PermissionDenied
            ) {
                return Err(error);
            }
        }
        unsafe { DisconnectNamedPipe(pipe_handle) };
    }
    Ok(())
}

fn connect_pipe(pipe: HANDLE, shutdown_event: HANDLE) -> io::Result<()> {
    let event = create_event()?;
    let event_handle = event.as_raw_handle() as HANDLE;
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event_handle;
    let connected = unsafe { ConnectNamedPipe(pipe, &mut overlapped) };
    if connected != 0 {
        return Ok(());
    }
    let error = unsafe { GetLastError() };
    if error == ERROR_PIPE_CONNECTED {
        unsafe { SetEvent(event_handle) };
        return Ok(());
    }
    if error != ERROR_IO_PENDING {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    wait_overlapped(pipe, &mut overlapped, event_handle, shutdown_event, None).map(|_| ())
}

fn serve_authenticated_one_request(
    pipe: HANDLE,
    shutdown_event: HANDLE,
    client: &StationRuntimeControlClient,
    admission: &StationControlAdmission,
    allowed_client_sids: &[String],
    timeout: Duration,
) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let client_sid = authenticated_client_sid(pipe).map_err(|_| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Control client process identity or token unavailable",
        )
    })?;
    if !allowed_client_sids
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&client_sid))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Control client SID is not allowlisted",
        ));
    }

    let mut io = PipeDeadlineIo {
        pipe,
        shutdown_event,
        deadline,
    };
    admission.serve(&mut io, client, timeout, SessionTransport::WindowsNamedPipe)
}

#[cfg(test)]
fn serve_one_request(
    pipe: HANDLE,
    shutdown_event: HANDLE,
    client: &StationRuntimeControlClient,
    allowed_client_sids: &[String],
    timeout: Duration,
) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    // Authenticate the connected OS peer before reading even the handshake
    // length prefix. The process-token SID is cross-checked against the token
    // obtained by impersonating this exact pipe connection, closing the PID
    // lookup/reuse gap before any untrusted bytes are consumed.
    let client_sid = authenticated_client_sid(pipe).map_err(|_| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Control client process identity or token unavailable",
        )
    })?;
    if !allowed_client_sids
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&client_sid))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Control client SID is not allowlisted",
        ));
    }

    let mut io = PipeDeadlineIo {
        pipe,
        shutdown_event,
        deadline,
    };
    let frame = match read_control_stream_frame(&mut io)? {
        Some(frame) => frame,
        None => return Ok(()),
    };

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Station Control request deadline exceeded",
        ));
    }
    let (_, response) = client
        .submit_frame(frame, remaining)
        .map_err(|error| match error {
            crate::station_control_service::StationControlServiceError::InvalidFrame => {
                io::Error::new(io::ErrorKind::InvalidData, "invalid AVCS control frame")
            }
            crate::station_control_service::StationControlServiceError::QueueFull => {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Station Runtime control queue full",
                )
            }
            crate::station_control_service::StationControlServiceError::Stopped => io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Station Runtime control owner stopped",
            ),
            crate::station_control_service::StationControlServiceError::Timeout => io::Error::new(
                io::ErrorKind::TimedOut,
                "Station Runtime control request timed out",
            ),
            crate::station_control_service::StationControlServiceError::Runtime(_) => {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station Runtime rejected AVCS frame",
                )
            }
        })?;

    let mut io = PipeDeadlineIo {
        pipe,
        shutdown_event,
        deadline,
    };
    write_control_stream_frame(&mut io, &response)?;
    io.flush()?;
    wait_until_client_consumes_response(pipe, deadline)
}

fn wait_until_client_consumes_response(pipe: HANDLE, deadline: Instant) -> io::Result<()> {
    loop {
        let mut bytes_available = 0u32;
        if unsafe {
            PeekNamedPipe(
                pipe,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut bytes_available,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if bytes_available == 0 {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "client did not consume the Station Runtime Control response before the deadline",
            ));
        }
        thread::sleep(Duration::from_millis(1));
    }
}

pub(crate) fn authenticated_server_sid(pipe: HANDLE) -> io::Result<String> {
    let mut server_pid = 0u32;
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut server_pid) } == 0 || server_pid == 0 {
        return Err(io::Error::last_os_error());
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, server_pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        if unsafe { WaitForSingleObject(process, 0) } != WAIT_TIMEOUT {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "named-pipe server process exited during peer authentication",
            ));
        }
        let mut confirmed_pid = 0u32;
        if unsafe { GetNamedPipeServerProcessId(pipe, &mut confirmed_pid) } == 0
            || confirmed_pid != server_pid
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "named-pipe server process identity changed during authentication",
            ));
        }
        let mut token: HANDLE = ptr::null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let sid = token_user_sid_string(token);
        unsafe { CloseHandle(token) };
        sid
    })();
    unsafe { CloseHandle(process) };
    result
}

fn authenticated_client_sid(pipe: HANDLE) -> io::Result<String> {
    let mut client_pid = 0u32;
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut client_pid) } == 0 || client_pid == 0 {
        return Err(io::Error::last_os_error());
    }

    // Hold the process object while inspecting its token. Recheck the PID
    // reported by the connected pipe and reject an exited process handle;
    // PID alone is never persisted as the worker identity.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, client_pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        if unsafe { WaitForSingleObject(process, 0) } != WAIT_TIMEOUT {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "named-pipe client process exited during peer authentication",
            ));
        }
        let mut confirmed_pid = 0u32;
        if unsafe { GetNamedPipeClientProcessId(pipe, &mut confirmed_pid) } == 0
            || confirmed_pid != client_pid
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "named-pipe client process identity changed during authentication",
            ));
        }
        let mut token: HANDLE = ptr::null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let process_sid = token_user_sid_string(token);
        unsafe { CloseHandle(token) };
        let process_sid = process_sid?;

        // The impersonated thread token is bound by the kernel to this exact
        // pipe connection. Compare it with the PID-derived process token SID;
        // neither a caller-supplied PID nor a PID-only lookup is sufficient.
        if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let pipe_sid = (|| {
            let mut pipe_token: HANDLE = ptr::null_mut();
            if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut pipe_token) } == 0
            {
                return Err(io::Error::last_os_error());
            }
            let sid = token_user_sid_string(pipe_token);
            unsafe { CloseHandle(pipe_token) };
            sid
        })();
        let reverted = unsafe { RevertToSelf() };
        if reverted == 0 {
            return Err(io::Error::last_os_error());
        }
        let pipe_sid = pipe_sid?;
        if !process_sid.eq_ignore_ascii_case(&pipe_sid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "process token SID does not match the connected named-pipe peer SID",
            ));
        }
        Ok(pipe_sid)
    })();
    unsafe { CloseHandle(process) };
    result
}

fn token_user_sid_string(token: HANDLE) -> io::Result<String> {
    let mut required = 0u32;
    unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut required) };
    if required == 0 || required > 64 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid TOKEN_USER size",
        ));
    }
    let words = (required as usize).div_ceil(std::mem::size_of::<usize>());
    let mut storage = vec![0usize; words];
    if unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            storage.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let user = unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() };
    let mut sid_text = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid_text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut length = 0usize;
    unsafe {
        while *sid_text.add(length) != 0 {
            length += 1;
        }
    }
    let sid = unsafe { String::from_utf16(std::slice::from_raw_parts(sid_text, length)) }
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "client SID is not valid UTF-16"));
    unsafe { LocalFree(sid_text as HLOCAL) };
    sid
}

fn wait_overlapped(
    pipe: HANDLE,
    overlapped: &mut OVERLAPPED,
    event: HANDLE,
    shutdown_event: HANDLE,
    deadline: Option<Instant>,
) -> io::Result<u32> {
    let handles = [event, shutdown_event];
    let timeout = match deadline {
        Some(deadline) => {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                unsafe {
                    CancelIoEx(pipe, overlapped);
                    WaitForSingleObject(event, u32::MAX);
                }
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "named-pipe request deadline exceeded",
                ));
            }
            remaining
                .as_millis()
                .saturating_add(1)
                .min(u32::MAX as u128 - 1) as u32
        }
        None => u32::MAX,
    };
    let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout) };
    if result == WAIT_OBJECT_0 {
        let mut transferred = 0u32;
        if unsafe { GetOverlappedResult(pipe, overlapped, &mut transferred, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        return Ok(transferred);
    }
    if result == WAIT_OBJECT_0 + 1 {
        unsafe {
            CancelIoEx(pipe, overlapped);
            WaitForSingleObject(event, u32::MAX);
        }
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Runtime Host is shutting down",
        ));
    }
    if result == WAIT_TIMEOUT {
        unsafe {
            CancelIoEx(pipe, overlapped);
            WaitForSingleObject(event, u32::MAX);
        }
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "named-pipe request deadline exceeded",
        ));
    }
    Err(io::Error::last_os_error())
}

fn read_pipe(
    pipe: HANDLE,
    shutdown_event: HANDLE,
    buffer: &mut [u8],
    deadline: Instant,
) -> io::Result<usize> {
    if buffer.is_empty() {
        return Ok(0);
    }
    let event = create_event()?;
    let event_handle = event.as_raw_handle() as HANDLE;
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event_handle;
    let mut transferred = 0u32;
    let read = unsafe {
        ReadFile(
            pipe,
            buffer.as_mut_ptr(),
            buffer.len().min(u32::MAX as usize) as u32,
            &mut transferred,
            &mut overlapped,
        )
    };
    if read != 0 {
        return Ok(transferred as usize);
    }
    let error = unsafe { GetLastError() };
    if error == ERROR_BROKEN_PIPE {
        return Ok(0);
    }
    if error != ERROR_IO_PENDING {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    wait_overlapped(
        pipe,
        &mut overlapped,
        event_handle,
        shutdown_event,
        Some(deadline),
    )
    .map(|count| count as usize)
}

fn write_pipe(
    pipe: HANDLE,
    shutdown_event: HANDLE,
    buffer: &[u8],
    deadline: Instant,
) -> io::Result<usize> {
    if buffer.is_empty() {
        return Ok(0);
    }
    let event = create_event()?;
    let event_handle = event.as_raw_handle() as HANDLE;
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event_handle;
    let mut transferred = 0u32;
    let written = unsafe {
        WriteFile(
            pipe,
            buffer.as_ptr(),
            buffer.len().min(u32::MAX as usize) as u32,
            &mut transferred,
            &mut overlapped,
        )
    };
    if written != 0 {
        return Ok(transferred as usize);
    }
    let error = unsafe { GetLastError() };
    if error != ERROR_IO_PENDING {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    wait_overlapped(
        pipe,
        &mut overlapped,
        event_handle,
        shutdown_event,
        Some(deadline),
    )
    .map(|count| count as usize)
}

pub(crate) struct PipeDeadlineIo {
    pub(crate) pipe: HANDLE,
    pub(crate) shutdown_event: HANDLE,
    pub(crate) deadline: Instant,
}

impl Read for PipeDeadlineIo {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        read_pipe(self.pipe, self.shutdown_event, buffer, self.deadline)
    }
}

impl Write for PipeDeadlineIo {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        write_pipe(self.pipe, self.shutdown_event, buffer, self.deadline)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn current_process_sid() -> io::Result<String> {
    let mut token: HANDLE = ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = token_user_sid_string(token);
    unsafe { CloseHandle(token) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_protocol::{ControlEnvelope, ControlMessageType};
    use crate::session_auth::{derive_session_key, SessionContext};
    use crate::station_control_service::{StationMonotonicClock, StationRuntimeControlService};
    use crate::station_runtime::StationRuntime;
    use std::fs::File;

    #[test]
    fn supervisor_named_pipe_client_requires_local_namespace_and_valid_server_sid() {
        let context = session_context();
        let client = SupervisorStationControlClient::new(
            "pipe-client-test-key".into(),
            vec![0x5a; 32],
            context,
            SessionTransport::WindowsNamedPipe,
            16,
        )
        .unwrap();
        let sid = current_process_sid().unwrap();
        assert!(StationControlNamedPipeClient::new(
            r"\\.\pipe\avic-station-control-client-test",
            vec![sid],
            Duration::from_secs(2),
            client,
        )
        .is_ok());

        let client = SupervisorStationControlClient::new(
            "pipe-client-test-key".into(),
            vec![0x5a; 32],
            session_context(),
            SessionTransport::WindowsNamedPipe,
            16,
        )
        .unwrap();
        assert!(StationControlNamedPipeClient::new(
            r"\\.\pipe\not-an-avic-pipe",
            vec!["S-1-5-18".into()],
            Duration::from_secs(2),
            client,
        )
        .is_err());
    }

    fn config(
        pipe_name: String,
        allowed_client_sids: Vec<String>,
    ) -> StationControlNamedPipeConfig {
        let sid = current_process_sid().unwrap();
        StationControlNamedPipeConfig {
            pipe_name,
            host_sid: sid,
            allowed_client_sids,
            connection_workers: 2,
            request_timeout: Duration::from_secs(10),
        }
    }

    fn unique_pipe_name() -> String {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!(
            r"\\.\pipe\avic-station-control-test-{}-{nonce}",
            std::process::id()
        )
    }

    fn open_pipe(name: &str) -> io::Result<File> {
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let available =
            unsafe { windows_sys::Win32::System::Pipes::WaitNamedPipeW(wide.as_ptr(), 10_000) };
        if available == 0 {
            return Err(io::Error::last_os_error());
        }
        let handle = unsafe {
            windows_sys::Win32::Storage::FileSystem::CreateFileW(
                wide.as_ptr(),
                0x8000_0000 | 0x4000_0000,
                0,
                ptr::null(),
                3,
                0x0000_0080 | 0x0010_0000 | 0x0002_0000,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_handle(handle as RawHandle) })
    }

    fn session_context() -> SessionContext {
        SessionContext {
            station_id: "station-windows-pipe-test".into(),
            worker_id: "worker-bacnet-windows".into(),
            driver_instance_id: "bacnet-segment-windows".into(),
            artifact_id: "artifact-windows".into(),
            generation: 8,
            epoch: 3,
            session_id: "session-windows-pipe".into(),
            control_revision: 1,
            protocol_version: 1,
        }
    }

    struct CountingRejectCredentialProvider(Arc<std::sync::atomic::AtomicUsize>);

    impl crate::station_control_handshake::StationControlCredentialProvider
        for CountingRejectCredentialProvider
    {
        fn resolve(
            &self,
            _key_id: &str,
            _requested: &SessionContext,
        ) -> io::Result<crate::station_control_handshake::StationControlCredential> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "test provider must not be reached before peer admission",
            ))
        }
    }

    #[test]
    fn supervisor_named_pipe_client_rejects_server_sid_before_handshake() {
        let server_sid = current_process_sid().unwrap();
        if server_sid == "S-1-5-18" {
            return;
        }
        let name = unique_pipe_name();
        let mut pipe_config = config(name.clone(), vec![server_sid.clone()]);
        pipe_config.connection_workers = 1;
        let server = StationControlNamedPipeServer::bind(pipe_config).unwrap();

        let mut runtime = StationRuntime::new("station-pipe-client-test", 1).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let station_client = service.client();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let provider_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let admission = Arc::new(StationControlAdmission::new(
            Arc::new(CountingRejectCredentialProvider(Arc::clone(
                &provider_calls,
            ))),
            crate::session_auth::SessionReplayGuard::new(16).unwrap(),
        ));
        let server_thread = thread::spawn(move || {
            server
                .run(station_client, admission, server_shutdown)
                .unwrap()
        });

        let supervisor = SupervisorStationControlClient::new(
            "pipe-client-test-key".into(),
            vec![0x5a; 32],
            session_context(),
            SessionTransport::WindowsNamedPipe,
            16,
        )
        .unwrap();
        let client = StationControlNamedPipeClient::new(
            &name,
            vec!["S-1-5-18".into()],
            Duration::from_secs(2),
            supervisor,
        )
        .unwrap();
        let error = client.connect_checked().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(provider_calls.load(Ordering::SeqCst), 0);

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        service.shutdown().unwrap();
    }

    #[test]
    fn first_pipe_instance_prevents_name_precreation() {
        let name = unique_pipe_name();
        let sid = current_process_sid().unwrap();
        let server =
            StationControlNamedPipeServer::bind(config(name.clone(), vec![sid.clone()])).unwrap();
        let second = StationControlNamedPipeServer::bind(config(name, vec![sid]));
        assert!(second.is_err());
        drop(server);
    }

    #[test]
    fn avcs_control_frame_uses_dacl_sid_authentication_and_runtime_reply() {
        let name = unique_pipe_name();
        let sid = current_process_sid().unwrap();
        let mut pipe_config = config(name.clone(), vec![sid]);
        pipe_config.connection_workers = 1;
        let server = StationControlNamedPipeServer::bind(pipe_config).unwrap();

        let context = session_context();
        let key = derive_session_key(
            "station-windows-key-v1",
            &[0x5a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
            SessionTransport::WindowsNamedPipe,
        )
        .unwrap();
        let verification_key = derive_session_key(
            "station-windows-key-v1",
            &[0x5a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
            SessionTransport::WindowsNamedPipe,
        )
        .unwrap();
        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime
            .register_control_session_key(key, &context, [0x55; 32])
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

        let mut pipe = open_pipe(&name).unwrap();
        let frame = ControlEnvelope {
            message_type: ControlMessageType::PrepareBinding,
            message_id: [0x31; 16],
            correlation_id: [0x32; 16],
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
            capability_digest: [0x55; 32],
            payload: 1_000u64.to_be_bytes().to_vec(),
        }
        .encode_authenticated(&verification_key, SessionDirection::SupervisorToRuntime)
        .unwrap();
        write_control_stream_frame(&mut pipe, &frame).unwrap();
        let reply = read_control_stream_frame(&mut pipe).unwrap().unwrap();
        let decoded = ControlEnvelope::decode_authenticated(
            &reply,
            &verification_key,
            0,
            SessionDirection::RuntimeToSupervisor,
        )
        .unwrap();
        assert_eq!(decoded.message_type, ControlMessageType::BindingPrepared);
        assert_eq!(decoded.correlation_id, [0x31; 16]);

        shutdown.store(true, Ordering::Release);
        join.join().unwrap();
        service.shutdown().unwrap();
    }

    #[test]
    fn authenticated_reconnects_complete_full_binding_lifecycle_over_named_pipe() {
        use crate::station_control_handshake::{
            ProvisionedStationControlCredential, SupervisorEpochSource,
        };
        use crate::station_runtime_node::StationRuntimeNode;

        let name = unique_pipe_name();
        let sid = current_process_sid().unwrap();
        let pipe_config = config(name.clone(), vec![sid.clone()]);
        let key_id = "lifecycle-pipe-key".to_owned();
        let secret = vec![0x5a; 32];
        let capability_digest = [0x33; 32];
        let mut context_template = SessionContext {
            station_id: "station-lifecycle-pipe".into(),
            worker_id: "worker-lifecycle-pipe".into(),
            driver_instance_id: "driver-lifecycle-pipe".into(),
            artifact_id: "artifact-lifecycle-pipe".into(),
            generation: 9,
            epoch: 0,
            session_id: "session-lifecycle-pipe".into(),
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
        let node = StationRuntimeNode::start_named_pipe_with_provisioned_credentials(
            runtime,
            StationMonotonicClock::new(),
            pipe_config,
            vec![provision],
            epoch_source,
            128,
        )
        .unwrap();

        let supervisor = SupervisorStationControlClient::new(
            key_id.clone(),
            secret,
            context_template.clone(),
            SessionTransport::WindowsNamedPipe,
            128,
        )
        .unwrap();
        let client = StationControlNamedPipeClient::new(
            &name,
            vec![sid],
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

        assert_eq!(
            client
                .execute(
                    &make_request(
                        ControlMessageType::PrepareBinding,
                        1,
                        10_000u64.to_be_bytes().to_vec()
                    ),
                    0,
                )
                .unwrap()
                .message_type,
            ControlMessageType::BindingPrepared
        );

        let mut identity_payload = Vec::with_capacity(44);
        identity_payload.extend_from_slice(&4321u32.to_be_bytes());
        identity_payload.extend_from_slice(&88u64.to_be_bytes());
        identity_payload.extend_from_slice(&[0xbcu8; 32]);
        assert_eq!(
            client
                .execute(
                    &make_request(ControlMessageType::WorkerReady, 2, identity_payload.clone()),
                    0,
                )
                .unwrap()
                .message_type,
            ControlMessageType::WorkerReadyAccepted
        );
        assert_eq!(
            client
                .execute(
                    &make_request(ControlMessageType::ActivateBinding, 3, Vec::new()),
                    0,
                )
                .unwrap()
                .message_type,
            ControlMessageType::BindingActive
        );
        assert_eq!(
            client
                .execute(
                    &make_request(ControlMessageType::RenewBinding, 4, Vec::new()),
                    0,
                )
                .unwrap()
                .message_type,
            ControlMessageType::LeaseRenewed
        );
        assert_eq!(
            client
                .execute(
                    &make_request(ControlMessageType::RevokeBinding, 5, Vec::new()),
                    0,
                )
                .unwrap()
                .message_type,
            ControlMessageType::BindingRevoking
        );
        assert_eq!(
            client
                .execute(
                    &make_request(ControlMessageType::BindingRevoked, 6, identity_payload),
                    0,
                )
                .unwrap()
                .message_type,
            ControlMessageType::BindingRevoked
        );

        node.shutdown().unwrap();
    }

    #[test]
    fn rejects_unallowlisted_sid_at_dacl_or_connection_boundary() {
        let name = unique_pipe_name();
        let host_sid = current_process_sid().unwrap();
        if host_sid == "S-1-5-18" {
            return;
        }
        let server =
            StationControlNamedPipeServer::bind(config(name.clone(), vec!["S-1-5-18".to_string()]))
                .unwrap();
        let context = session_context();
        let key = derive_session_key(
            "station-windows-key-v1",
            &[0x5a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
            SessionTransport::WindowsNamedPipe,
        )
        .unwrap();
        let mut runtime =
            StationRuntime::new(context.station_id.clone(), context.generation).unwrap();
        runtime
            .register_control_session_key(key, &context, [0x55; 32])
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

        match open_pipe(&name) {
            Ok(mut pipe) => {
                let mut byte = [0u8; 1];
                match pipe.read(&mut byte) {
                    Ok(0) => {}
                    Err(error) if error.raw_os_error() == Some(233) => {}
                    other => panic!("unauthorized Station Control SID was not rejected: {other:?}"),
                }
            }
            Err(error) if error.raw_os_error() == Some(5) => {}
            Err(error) => panic!("unexpected Station Control pipe failure: {error:?}"),
        }

        shutdown.store(true, Ordering::Release);
        join.join().unwrap();
        service.shutdown().unwrap();
    }

    #[test]
    fn rejects_invalid_sid_and_non_local_pipe_names() {
        let mut invalid = config(unique_pipe_name(), vec!["Everyone".to_string()]);
        assert!(StationControlNamedPipeServer::bind(invalid.clone()).is_err());
        invalid.allowed_client_sids = vec![current_process_sid().unwrap()];
        invalid.pipe_name = r"\server\pipe\avic-station-control-remote".to_string();
        assert!(StationControlNamedPipeServer::bind(invalid).is_err());
    }
}

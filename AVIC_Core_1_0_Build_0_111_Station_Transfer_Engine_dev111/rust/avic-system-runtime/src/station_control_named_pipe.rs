//! Windows named-pipe transport for the Station Runtime Control plane.
//!
//! The server uses an explicit protected DACL, first-instance protection,
//! remote-client rejection, client-token SID verification and overlapped I/O.
//! One read-only request is handled per connection. Transport threads submit
//! only through StationRuntimeControlClient and never access WorkerSupervisor directly.

#![cfg(windows)]

use crate::session_auth::SessionReplayGuard;
use crate::station_control_handshake::{
    serve_authenticated_control_stream_until, StationControlCredentialProvider,
};
use crate::station_control_service::StationRuntimeControlClient;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING,
    ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    ConvertStringSidToSidW,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, IsValidSid, RevertToSelf, TokenUser, SECURITY_ATTRIBUTES,
    TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    ImpersonateNamedPipeClient, PeekNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const SDDL_REVISION_1: u32 = 1;
const MAX_CONNECTION_WORKERS: usize = 16;
const PIPE_BUFFER_BYTES: u32 = (64 * 1024) + 4;
const SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Clone)]
pub struct StationNamedPipePeerPolicy {
    /// Exact TokenUser SID allowed to connect as the Supervisor service.
    pub expected_client_sid: String,
    /// Optional pin to one already provisioned Supervisor process.
    pub expected_client_pid: Option<u32>,
}

#[derive(Clone)]
pub struct StationControlNamedPipeConfig {
    pub pipe_name: String,
    pub host_sid: String,
    pub peer_policy: StationNamedPipePeerPolicy,
    /// Trusted SecretStore/secure-OS credential bridge. No default provider exists.
    pub credentials: Arc<dyn StationControlCredentialProvider>,
    pub connection_workers: usize,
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
            || !valid_sid(&self.peer_policy.expected_client_sid)
            || self.peer_policy.expected_client_pid == Some(0)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station Runtime and expected client identity must contain valid S-1-... identifiers",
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
        if self.peer_policy.expected_client_sid != self.host_sid {
            sddl.push_str(&format!(
                "(A;;GA;;;{})",
                self.peer_policy.expected_client_sid
            ));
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
        shutdown: Arc<AtomicBool>,
        replay_guard: Arc<Mutex<SessionReplayGuard>>,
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
            let worker_credentials = Arc::clone(&self.config.credentials);
            let worker_replay_guard = Arc::clone(&replay_guard);
            let worker_shutdown = Arc::clone(&shutdown);
            let worker_failure = failure_tx.clone();
            let handle = thread::Builder::new()
                .name(format!("avic-station-control-pipe-{index}"))
                .spawn(move || {
                    if let Err(error) = connection_worker(
                        pipe,
                        worker_config,
                        worker_client,
                        worker_credentials,
                        worker_replay_guard,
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

fn connection_worker(
    pipe: OwnedHandle,
    config: StationControlNamedPipeConfig,
    client: StationRuntimeControlClient,
    credentials: Arc<dyn StationControlCredentialProvider>,
    replay_guard: Arc<Mutex<SessionReplayGuard>>,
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

        let deadline = Instant::now() + config.request_timeout;
        if let Err(error) = serve_authenticated_request(
            pipe_handle,
            shutdown_event,
            &client,
            credentials.as_ref(),
            &replay_guard,
            &config.peer_policy,
            deadline,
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

        // Disconnect the client before the OwnedHandle is dropped (CloseHandle).
        // ERROR_PIPE_NOT_CONNECTED is benign when the peer already closed its end.
        if unsafe { DisconnectNamedPipe(pipe_handle) } == 0 {
            let error = unsafe { GetLastError() };
            if error != ERROR_PIPE_NOT_CONNECTED {
                return Err(io::Error::from_raw_os_error(error as i32));
            }
        }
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

fn serve_authenticated_request(
    pipe: HANDLE,
    shutdown_event: HANDLE,
    client: &StationRuntimeControlClient,
    credentials: &dyn StationControlCredentialProvider,
    replay_guard: &Arc<Mutex<SessionReplayGuard>>,
    policy: &StationNamedPipePeerPolicy,
    deadline: Instant,
) -> io::Result<()> {
    authenticate_named_pipe_peer(pipe, policy, shutdown_event, deadline)?;
    if deadline <= Instant::now() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Station Control deadline expired before handshake",
        ));
    }
    let mut stream = PipeDeadlineIo {
        pipe,
        shutdown_event,
        deadline,
    };
    serve_authenticated_control_stream_until(
        &mut stream,
        client,
        credentials,
        replay_guard,
        deadline,
    )?;

    // Keep the server endpoint connected until the client closes its handle.
    // This prevents a premature DisconnectNamedPipe while the reply is buffered.
    // Client closure is only a transport-lifetime barrier: it is not proof that
    // the client consumed the response or a protocol-level delivery ACK.
    #[cfg(test)]
    notify_authenticated_response_sent();

    wait_for_client_disconnect(pipe, shutdown_event, deadline)
}

fn wait_for_client_disconnect(
    pipe: HANDLE,
    shutdown_event: HANDLE,
    deadline: Instant,
) -> io::Result<()> {
    let mut trailing_byte = [0u8; 1];
    match read_pipe(pipe, shutdown_event, &mut trailing_byte, deadline) {
        Ok(0) => Ok(()),
        Ok(1) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected trailing bytes on single-request Station Control pipe",
        )),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected read length while awaiting Station Control client closure",
        )),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(error),
    }
}

fn authenticate_named_pipe_peer(
    pipe: HANDLE,
    policy: &StationNamedPipePeerPolicy,
    shutdown_event: HANDLE,
    deadline: Instant,
) -> io::Result<()> {
    let mut client_pid = 0u32;
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut client_pid) } == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cannot obtain kernel-authenticated Named Pipe client PID",
        ));
    }
    if client_pid == 0
        || policy
            .expected_client_pid
            .is_some_and(|expected| expected != client_pid)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Named Pipe client PID is not authorized",
        ));
    }

    // Windows permits impersonation once the client has written its Hello.
    // Peek waits for that first byte without consuming it; no server-side read
    // occurs until the PID and TokenUser SID have both been authenticated.
    loop {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Named Pipe peer did not send Hello before deadline",
            ));
        }
        let mut available = 0u32;
        if unsafe {
            PeekNamedPipe(
                pipe,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if available > 0 {
            break;
        }
        if unsafe { WaitForSingleObject(shutdown_event, 0) } == WAIT_OBJECT_0 {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Station Runtime is shutting down",
            ));
        }
        thread::sleep(Duration::from_millis(1));
    }
    let impersonation = ImpersonationGuard::begin(pipe)?;
    let mut token: HANDLE = ptr::null_mut();
    if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) } == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cannot open impersonated Named Pipe client token",
        ));
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    let matches =
        token_user_matches_sid(token.as_raw_handle() as HANDLE, &policy.expected_client_sid)?;
    drop(token);
    impersonation.revert()?;
    if !matches {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Named Pipe TokenUser SID is not authorized",
        ));
    }
    Ok(())
}

struct ImpersonationGuard {
    active: bool,
}

impl ImpersonationGuard {
    fn begin(pipe: HANDLE) -> io::Result<Self> {
        if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "ImpersonateNamedPipeClient failed",
            ));
        }
        Ok(Self { active: true })
    }

    fn revert(mut self) -> io::Result<()> {
        if unsafe { RevertToSelf() } == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "RevertToSelf failed after peer inspection",
            ));
        }
        self.active = false;
        Ok(())
    }
}

impl Drop for ImpersonationGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe { RevertToSelf() };
            self.active = false;
        }
    }
}

fn token_user_matches_sid(token: HANDLE, expected_sid: &str) -> io::Result<bool> {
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
    if user.User.Sid.is_null() || unsafe { IsValidSid(user.User.Sid) } == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "client TokenUser SID is invalid",
        ));
    }
    let expected_wide: Vec<u16> = expected_sid.encode_utf16().chain(Some(0)).collect();
    let mut expected = ptr::null_mut();
    if unsafe { ConvertStringSidToSidW(expected_wide.as_ptr(), &mut expected) } == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "configured client SID cannot be parsed",
        ));
    }
    let valid_expected = unsafe { IsValidSid(expected) } != 0;
    let equal = valid_expected && unsafe { EqualSid(user.User.Sid, expected) } != 0;
    unsafe { LocalFree(expected as HLOCAL) };
    Ok(equal)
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
    match wait_overlapped(
        pipe,
        &mut overlapped,
        event_handle,
        shutdown_event,
        Some(deadline),
    ) {
        Ok(count) => Ok(count as usize),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
        Err(error) => Err(error),
    }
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

struct PipeDeadlineIo {
    pipe: HANDLE,
    shutdown_event: HANDLE,
    deadline: Instant,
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
static AUTHENTICATED_RESPONSE_SENT_HOOK: std::sync::OnceLock<Mutex<Option<mpsc::Sender<()>>>> =
    std::sync::OnceLock::new();

#[cfg(test)]
fn notify_authenticated_response_sent() {
    if let Some(hook) = AUTHENTICATED_RESPONSE_SENT_HOOK.get() {
        if let Ok(mut sender) = hook.lock() {
            if let Some(sender) = sender.take() {
                let _ = sender.send(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_protocol::{
        read_control_stream_frame, write_control_stream_frame, ControlEnvelope, ControlMessageType,
    };
    use crate::session_auth::{SessionContext, SessionReplayGuard};
    #[cfg(unix)]
    use crate::session_handshake::HandshakeFinish;
    use crate::session_handshake::{HandshakeChallenge, HandshakeConfirm, SupervisorHandshake};
    use crate::station_control_handshake::StationControlCredential;
    use crate::station_control_service::{StationMonotonicClock, StationRuntimeControlService};
    use crate::station_runtime::StationRuntime;
    use std::fs::File;

    struct TestCredentials {
        context: SessionContext,
        secret: Vec<u8>,
    }
    impl StationControlCredentialProvider for TestCredentials {
        fn resolve(
            &self,
            key_id: &str,
            requested: &SessionContext,
        ) -> io::Result<StationControlCredential> {
            if key_id != "station-windows-key-v1" || requested != &self.context {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "test credential scope mismatch",
                ));
            }
            Ok(StationControlCredential::new(
                self.context.clone(),
                [0x55; 32],
                self.secret.clone(),
            ))
        }
    }

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-windows-pipe-test".into(),
            worker_id: "worker-bacnet-windows".into(),
            driver_instance_id: "bacnet-segment-windows".into(),
            artifact_id: "artifact-windows".into(),
            generation: 8,
            epoch: 3,
            session_id: "session-windows-pipe".into(),
            lease_id: "lease-windows-pipe".into(),
            control_revision: 1,
            protocol_version: 1,
        }
    }

    fn credentials() -> Arc<dyn StationControlCredentialProvider> {
        Arc::new(TestCredentials {
            context: context(),
            secret: vec![0x5a; 32],
        })
    }

    fn config(name: String, expected_pid: Option<u32>) -> StationControlNamedPipeConfig {
        let sid = current_process_sid().unwrap();
        StationControlNamedPipeConfig {
            pipe_name: name,
            host_sid: sid.clone(),
            peer_policy: StationNamedPipePeerPolicy {
                expected_client_sid: sid,
                expected_client_pid: expected_pid,
            },
            credentials: credentials(),
            connection_workers: 1,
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
        if unsafe { windows_sys::Win32::System::Pipes::WaitNamedPipeW(wide.as_ptr(), 10_000) } == 0
        {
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

    #[test]
    fn first_pipe_instance_prevents_name_precreation() {
        let name = unique_pipe_name();
        let server = StationControlNamedPipeServer::bind(config(name.clone(), None)).unwrap();
        assert!(StationControlNamedPipeServer::bind(config(name, None)).is_err());
        drop(server);
    }

    #[test]
    fn handshake_first_authenticates_os_peer_before_control_stream() {
        let name = unique_pipe_name();
        let server =
            StationControlNamedPipeServer::bind(config(name.clone(), Some(std::process::id())))
                .unwrap();
        let mut runtime =
            StationRuntime::new(context().station_id.clone(), context().generation).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let replay_guard = Arc::new(Mutex::new(SessionReplayGuard::new(64).unwrap()));
        let (response_sent_tx, response_sent_rx) = mpsc::channel();
        *AUTHENTICATED_RESPONSE_SENT_HOOK
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap() = Some(response_sent_tx);
        let join = {
            let client = service.client();
            let stop = Arc::clone(&shutdown);
            let replay = Arc::clone(&replay_guard);
            thread::spawn(move || server.run(client, stop, replay).unwrap())
        };

        let mut pipe = open_pipe(&name).unwrap();
        let ctx = context();
        let mut supervisor_replay = SessionReplayGuard::new(64).unwrap();
        let (handshake, hello) =
            SupervisorHandshake::begin("station-windows-key-v1", vec![0x5a; 32], ctx.clone())
                .unwrap();
        write_control_stream_frame(&mut pipe, &hello.encode().unwrap()).unwrap();
        let challenge =
            HandshakeChallenge::decode(&read_control_stream_frame(&mut pipe).unwrap().unwrap())
                .unwrap();
        let (finish, pending) = handshake
            .accept_challenge(challenge, &mut supervisor_replay)
            .unwrap();
        write_control_stream_frame(&mut pipe, &finish.encode().unwrap()).unwrap();
        let confirm =
            HandshakeConfirm::decode(&read_control_stream_frame(&mut pipe).unwrap().unwrap())
                .unwrap();
        let (session_key, verified) = pending.accept_confirm(confirm).unwrap();
        assert_eq!(verified.context(), &ctx);

        let frame = ControlEnvelope {
            message_type: ControlMessageType::PrepareBinding,
            message_id: [0x31; 16],
            correlation_id: [0x32; 16],
            control_revision: ctx.control_revision,
            sequence: 1,
            deadline_monotonic_ns: u64::MAX,
            station_id: ctx.station_id.clone(),
            worker_id: ctx.worker_id.clone(),
            driver_instance_id: ctx.driver_instance_id.clone(),
            artifact_id: ctx.artifact_id.clone(),
            generation: ctx.generation,
            epoch: ctx.epoch,
            session_id: ctx.session_id.clone(),
            key_id: session_key.key_id().to_owned(),
            capability_digest: [0x55; 32],
            payload: 1_000u64.to_be_bytes().to_vec(),
        }
        .encode_authenticated(&session_key)
        .unwrap();
        write_control_stream_frame(&mut pipe, &frame).unwrap();
        response_sent_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("server did not finish writing the authenticated response");
        // Delay the client read only after the server has flushed the response.
        // The server must keep the pipe connected until this handle is closed.
        thread::sleep(Duration::from_millis(25));
        let reply = read_control_stream_frame(&mut pipe).unwrap().unwrap();
        let decoded = ControlEnvelope::decode_authenticated(&reply, &session_key, 0).unwrap();
        assert_eq!(decoded.message_type, ControlMessageType::BindingPrepared);
        assert_eq!(decoded.correlation_id, [0x31; 16]);

        drop(pipe);
        shutdown.store(true, Ordering::Release);
        join.join().unwrap();
        service.shutdown().unwrap();
    }

    #[test]
    fn rejects_wrong_expected_client_pid_before_handshake_read() {
        let name = unique_pipe_name();
        let wrong_pid = std::process::id().saturating_add(1).max(1);
        let server =
            StationControlNamedPipeServer::bind(config(name.clone(), Some(wrong_pid))).unwrap();
        let mut runtime =
            StationRuntime::new(context().station_id.clone(), context().generation).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let join = {
            let client = service.client();
            let stop = Arc::clone(&shutdown);
            let replay = Arc::new(Mutex::new(SessionReplayGuard::new(64).unwrap()));
            thread::spawn(move || server.run(client, stop, replay).unwrap())
        };
        let mut pipe = open_pipe(&name).unwrap();
        let mut byte = [0u8; 1];
        let result = pipe.read(&mut byte);
        assert!(
            matches!(result, Ok(0))
                || result
                    .as_ref()
                    .is_err_and(|error| matches!(error.raw_os_error(), Some(109 | 233))),
            "client did not observe server DisconnectNamedPipe before handle close: result={result:?}, raw_os_error={:?}",
            result.as_ref().err().and_then(|error| error.raw_os_error())
        );
        drop(pipe);
        shutdown.store(true, Ordering::Release);
        join.join().unwrap();
        service.shutdown().unwrap();
    }

    #[test]
    fn shared_node_replay_guard_rejects_reused_transcript_across_pipe_connections() {
        let shared = Arc::new(Mutex::new(SessionReplayGuard::new(8).unwrap()));
        let ctx = context();
        {
            let mut first_pipe_connection = shared.lock().unwrap();
            first_pipe_connection
                .record(&ctx, &[0x11; 32], &[0x22; 32])
                .unwrap();
        }
        {
            let mut second_pipe_connection = shared.lock().unwrap();
            assert!(second_pipe_connection
                .record(&ctx, &[0x11; 32], &[0x22; 32])
                .is_err());
        }
    }

    #[test]
    fn rejects_invalid_sid_and_non_local_pipe_names() {
        let mut invalid = config(unique_pipe_name(), None);
        invalid.peer_policy.expected_client_sid = "Everyone".to_string();
        assert!(StationControlNamedPipeServer::bind(invalid.clone()).is_err());
        invalid.peer_policy.expected_client_sid = current_process_sid().unwrap();
        invalid.pipe_name = r"\\server\pipe\avic-station-control-remote".to_string();
        assert!(StationControlNamedPipeServer::bind(invalid).is_err());
    }
}

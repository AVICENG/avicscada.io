//! Windows named-pipe transport for the local Runtime Host Control plane.
//!
//! The server uses an explicit protected DACL, first-instance protection,
//! remote-client rejection, client-token SID verification and overlapped I/O.
//! One read-only request is handled per connection. Transport threads submit
//! only through HostControlClient and never access WorkerSupervisor directly.

#![cfg(windows)]

use crate::host_control::HostControlRequest;
use crate::host_control_runtime::{
    HostControlClient, HostControlRequestClient, HostControlSubmitError,
};
use crate::host_control_transport::{read_host_control_frame, write_host_control_frame};
use serde_json::json;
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
    GetTokenInformation, RevertToSelf, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    ImpersonateNamedPipeClient, SetNamedPipeHandleState, WaitNamedPipeW, PIPE_NOWAIT,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThread, OpenProcess, OpenProcessToken,
    OpenThreadToken, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const SDDL_REVISION_1: u32 = 1;
const MAX_CONNECTION_WORKERS: usize = 16;
const PIPE_BUFFER_BYTES: u32 = (64 * 1024) + 4;
const SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Authenticated client for the standalone Windows Runtime Host process.
/// Every request opens a fresh local pipe, verifies the server process token SID,
/// applies a bounded nonblocking I/O deadline, and closes the connection.
#[derive(Clone, Debug)]
pub struct NamedPipeHostControlClient {
    pipe_name: String,
    expected_host_sid: String,
}

impl NamedPipeHostControlClient {
    pub fn new(pipe_name: String, expected_host_sid: String) -> io::Result<Self> {
        let config = NamedPipeHostControlConfig {
            pipe_name: pipe_name.clone(),
            host_sid: expected_host_sid.clone(),
            allowed_client_sids: vec![expected_host_sid.clone()],
            connection_workers: 1,
            request_timeout: Duration::from_secs(5),
        };
        config.validate()?;
        Ok(Self {
            pipe_name,
            expected_host_sid,
        })
    }
}

impl HostControlRequestClient for NamedPipeHostControlClient {
    fn request(&self, body: Vec<u8>, timeout: Duration) -> io::Result<Vec<u8>> {
        if body.is_empty() || body.len() > crate::host_control::MAX_HOST_CONTROL_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Host Control request size is invalid",
            ));
        }
        let wide: Vec<u16> = self.pipe_name.encode_utf16().chain(Some(0)).collect();
        let deadline = Instant::now() + timeout;
        let mut file = loop {
            let _ = unsafe { WaitNamedPipeW(wide.as_ptr(), 50) };
            let handle = unsafe {
                windows_sys::Win32::Storage::FileSystem::CreateFileW(
                    wide.as_ptr(),
                    0x8000_0000 | 0x4000_0000,
                    0,
                    ptr::null(),
                    3,
                    0x0010_0000 | 0x0002_0000,
                    ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                #[cfg(test)]
                eprintln!("AVIC named-pipe client trace: connected to server instance");
                // SAFETY: CreateFileW returned a new synchronous pipe handle.
                break unsafe { std::fs::File::from_raw_handle(handle as RawHandle) };
            }
            let error = io::Error::last_os_error();
            if !matches!(error.raw_os_error(), Some(2 | 121 | 231 | 232 | 233)) {
                return Err(error);
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Runtime Host named pipe connect deadline exceeded",
                ));
            }
            thread::sleep(Duration::from_millis(5));
        };

        let pipe = file.as_raw_handle() as HANDLE;
        let mut server_pid = 0u32;
        if unsafe { GetNamedPipeServerProcessId(pipe, &mut server_pid) } == 0 || server_pid == 0 {
            return Err(io::Error::last_os_error());
        }
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, server_pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process_handle = unsafe { OwnedHandle::from_raw_handle(process as RawHandle) };
        let mut token: HANDLE = ptr::null_mut();
        if unsafe {
            OpenProcessToken(
                process_handle.as_raw_handle() as HANDLE,
                TOKEN_QUERY,
                &mut token,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let token_handle = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
        let server_sid = token_user_sid_string(token_handle.as_raw_handle() as HANDLE)?;
        #[cfg(test)]
        eprintln!("AVIC named-pipe client trace: server PID={server_pid}, SID={server_sid}");
        if !server_sid.eq_ignore_ascii_case(&self.expected_host_sid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Runtime Host process SID does not match the trusted Host SID",
            ));
        }

        let mode = PIPE_READMODE_BYTE | PIPE_NOWAIT;
        if unsafe { SetNamedPipeHandleState(pipe, &mode, ptr::null_mut(), ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut frame = Vec::new();
        write_host_control_frame(&mut frame, &body)?;
        write_pipe_nonblocking(&mut file, &frame, deadline)?;
        #[cfg(test)]
        eprintln!(
            "AVIC named-pipe client trace: request frame written bytes={}",
            frame.len()
        );
        let header = read_pipe_exact_nonblocking(&mut file, 4, deadline)?;
        let length =
            u32::from_be_bytes(header.try_into().expect("four-byte frame header")) as usize;
        if length == 0 || length > crate::host_control::MAX_HOST_CONTROL_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Host Control response frame length is invalid",
            ));
        }
        let response = read_pipe_exact_nonblocking(&mut file, length, deadline)?;
        std::str::from_utf8(&response).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Host Control response is not UTF-8",
            )
        })?;
        Ok(response)
    }
}

fn write_pipe_nonblocking(
    file: &mut std::fs::File,
    bytes: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        match file.write(&bytes[offset..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "Runtime Host pipe write returned zero",
                ))
            }
            Ok(count) => offset += count,
            Err(error) if matches!(error.raw_os_error(), Some(232 | 997)) => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Runtime Host pipe write deadline exceeded",
                    ));
                }
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => return Err(error),
        }
        if Instant::now() >= deadline && offset < bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Runtime Host pipe write deadline exceeded",
            ));
        }
    }
    Ok(())
}

fn read_pipe_exact_nonblocking(
    file: &mut std::fs::File,
    length: usize,
    deadline: Instant,
) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0u8; length];
    let mut offset = 0;
    while offset < length {
        match file.read(&mut bytes[offset..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Runtime Host closed the named pipe",
                ))
            }
            Ok(count) => offset += count,
            Err(error) if matches!(error.raw_os_error(), Some(232 | 997)) => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Runtime Host pipe read deadline exceeded",
                    ));
                }
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => return Err(error),
        }
        if Instant::now() >= deadline && offset < length {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Runtime Host pipe read deadline exceeded",
            ));
        }
    }
    Ok(bytes)
}

#[derive(Clone, Debug)]
pub struct NamedPipeHostControlConfig {
    /// Local named-pipe path; remote UNC paths are rejected.
    pub pipe_name: String,
    /// SID of the Host service account, granted access to the pipe object.
    pub host_sid: String,
    /// Exact user SIDs allowed to connect as the AVIC Core service.
    pub allowed_client_sids: Vec<String>,
    /// Fixed number of pipe instances/connection workers (1..=16).
    pub connection_workers: usize,
    /// Absolute deadline for one request (1ms..=30s).
    pub request_timeout: Duration,
}

impl NamedPipeHostControlConfig {
    fn validate(&self) -> io::Result<()> {
        const PREFIX: &str = r"\\.\pipe\avic-runtime-host-";
        let suffix = self.pipe_name.strip_prefix(PREFIX).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "pipe name must use the local AVIC Runtime Host prefix",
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
                "Host and client SID allowlists must contain valid S-1-... identifiers",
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

pub struct NamedPipeHostControlServer {
    first_instance: Option<OwnedHandle>,
    config: NamedPipeHostControlConfig,
}

impl NamedPipeHostControlServer {
    /// Reserve the first pipe instance. FILE_FLAG_FIRST_PIPE_INSTANCE prevents
    /// another process from pre-creating the same pipe name.
    pub fn bind(config: NamedPipeHostControlConfig) -> io::Result<Self> {
        config.validate()?;
        let actual_host_sid = current_process_sid()?;
        if !actual_host_sid.eq_ignore_ascii_case(&config.host_sid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "configured Host SID does not match the Runtime Host process token",
            ));
        }
        let first_instance = create_pipe_instance(&config, true)?;
        Ok(Self {
            first_instance: Some(first_instance),
            config,
        })
    }

    /// Run a fixed number of overlapped pipe instances until shutdown.
    pub fn run(mut self, client: HostControlClient, shutdown: Arc<AtomicBool>) -> io::Result<()> {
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
                .name(format!("avic-host-pipe-{index}"))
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
                        "all named-pipe workers stopped",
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
    config: &NamedPipeHostControlConfig,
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
    config: NamedPipeHostControlConfig,
    client: HostControlClient,
    shutdown_event: HANDLE,
    shutdown: &AtomicBool,
) -> io::Result<()> {
    let pipe_handle = pipe.as_raw_handle() as HANDLE;
    while !shutdown.load(Ordering::Acquire) {
        match connect_pipe(pipe_handle, shutdown_event) {
            Ok(()) => {
                #[cfg(test)]
                eprintln!("AVIC named-pipe test trace: listener accepted a client connection");
            }
            Err(error)
                if error.kind() == io::ErrorKind::Interrupted
                    && shutdown.load(Ordering::Acquire) =>
            {
                return Ok(());
            }
            // A client may open the pipe and close it before ConnectNamedPipe
            // completes (for example, after independently rejecting the Host
            // process SID). Windows reports ERROR_NO_DATA / ERROR_BROKEN_PIPE
            // for that raced connection. It is a peer disconnect, not a Host
            // listener failure: reset this instance and accept the next peer.
            // ERROR_BROKEN_PIPE (109) is also returned by GetOverlappedResult
            // when a client disconnects while ConnectNamedPipe is pending.
            Err(error) if matches!(error.raw_os_error(), Some(109 | 232 | 233)) => {
                #[cfg(test)]
                eprintln!(
                    "AVIC named-pipe test trace: transient connect disconnect raw={:?}",
                    error.raw_os_error()
                );
                unsafe { DisconnectNamedPipe(pipe_handle) };
                continue;
            }
            Err(error) => {
                #[cfg(test)]
                eprintln!(
                    "AVIC named-pipe test trace: listener connect failed kind={:?}, raw={:?}, message={}",
                    error.kind(),
                    error.raw_os_error(),
                    error
                );
                return Err(error);
            }
        }

        if let Err(error) = serve_one_request(
            pipe_handle,
            shutdown_event,
            &client,
            &config.allowed_client_sids,
            config.request_timeout,
        ) {
            #[cfg(test)]
            eprintln!(
                "AVIC named-pipe connection rejected/closed: kind={:?}, raw_os_error={:?}, message={}",
                error.kind(),
                error.raw_os_error(),
                error
            );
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

fn serve_one_request(
    pipe: HANDLE,
    shutdown_event: HANDLE,
    client: &HostControlClient,
    allowed_client_sids: &[String],
    timeout: Duration,
) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let mut io = PipeDeadlineIo {
        pipe,
        shutdown_event,
        deadline,
    };
    // Windows only permits reliable named-pipe client impersonation after the
    // client has written to the pipe. Read one strictly bounded, deadline-
    // limited frame first, but do not parse or dispatch it before SID auth.
    let body = match read_host_control_frame(&mut io) {
        Ok(Some(body)) => body,
        Ok(None) => {
            #[cfg(test)]
            eprintln!("AVIC named-pipe test trace: peer closed before request frame");
            return Ok(());
        }
        Err(error) => {
            #[cfg(test)]
            eprintln!(
                "AVIC named-pipe test trace: request frame read failed kind={:?}, raw={:?}, message={}",
                error.kind(),
                error.raw_os_error(),
                error
            );
            return Err(error);
        }
    };
    #[cfg(test)]
    eprintln!(
        "AVIC named-pipe test trace: received request frame bytes={}",
        body.len()
    );
    let client_sid = impersonated_client_sid(pipe)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "client token unavailable"))?;
    #[cfg(test)]
    eprintln!("AVIC named-pipe test trace: authenticated client SID={client_sid}");
    if !allowed_client_sids
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&client_sid))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "named-pipe client SID is not allowlisted",
        ));
    }

    // Only an authenticated peer reaches JSON parsing and Host Control dispatch.
    let request = match HostControlRequest::parse(&body) {
        Ok(request) => request,
        Err(_error) => {
            #[cfg(test)]
            eprintln!("AVIC named-pipe test trace: request parse rejected: {_error:?}");
            return Ok(());
        }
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
        Err(HostControlSubmitError::EmptyFrame | HostControlSubmitError::FrameTooLarge) => {
            return Ok(())
        }
    };

    let mut io = PipeDeadlineIo {
        pipe,
        shutdown_event,
        deadline,
    };
    #[cfg(test)]
    eprintln!(
        "AVIC named-pipe test trace: writing response bytes={}",
        response.len()
    );
    write_host_control_frame(&mut io, &response)?;
    io.flush()?;
    wait_for_client_close(pipe, shutdown_event, deadline)
}

/// The server-side PeekNamedPipe count is for bytes arriving from the client,
/// not the response bytes waiting for the client. Wait for the one-request
/// client to close instead; this keeps the response available until it is read.
fn wait_for_client_close(
    pipe: HANDLE,
    shutdown_event: HANDLE,
    deadline: Instant,
) -> io::Result<()> {
    let mut trailing = [0u8; 1];
    match read_pipe(pipe, shutdown_event, &mut trailing, deadline)? {
        0 => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "client sent trailing bytes after the Host Control response",
        )),
    }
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

fn impersonated_client_sid(pipe: HANDLE) -> io::Result<String> {
    if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        let mut token: HANDLE = ptr::null_mut();
        if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let sid_result = token_user_sid_string(token);
        unsafe { CloseHandle(token) };
        sid_result
    })();
    if unsafe { RevertToSelf() } == 0 {
        return Err(io::Error::last_os_error());
    }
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

fn current_process_sid() -> io::Result<String> {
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
    use std::fs::File;

    fn config(pipe_name: String, allowed_client_sids: Vec<String>) -> NamedPipeHostControlConfig {
        let sid = current_process_sid().unwrap();
        NamedPipeHostControlConfig {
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
            r"\\.\pipe\avic-runtime-host-test-{}-{nonce}",
            std::process::id()
        )
    }

    fn open_pipe(name: &str) -> io::Result<File> {
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let available =
                unsafe { windows_sys::Win32::System::Pipes::WaitNamedPipeW(wide.as_ptr(), 100) };
            if available != 0 {
                let handle = unsafe {
                    windows_sys::Win32::Storage::FileSystem::CreateFileW(
                        wide.as_ptr(),
                        0x8000_0000 | 0x4000_0000,
                        0,
                        ptr::null(),
                        3,
                        // Request an impersonation-capable client token explicitly; the
                        // server authenticates this SID before parsing or dispatching.
                        0x0010_0000 | 0x0002_0000,
                        ptr::null_mut(),
                    )
                };
                if handle != INVALID_HANDLE_VALUE {
                    // SAFETY: CreateFileW returned a new owned synchronous pipe handle.
                    return Ok(unsafe { File::from_raw_handle(handle as RawHandle) });
                }
                let error = io::Error::last_os_error();
                // The listener thread may have created an instance just before
                // it begins accepting. Retry only documented transient pipe
                // states; ACL/authentication failures remain immediate errors.
                if !matches!(error.raw_os_error(), Some(2 | 121 | 231 | 232 | 233)) {
                    return Err(error);
                }
            } else {
                let error = io::Error::last_os_error();
                if !matches!(error.raw_os_error(), Some(2 | 121 | 231 | 232 | 233)) {
                    return Err(error);
                }
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "named pipe listener did not become connectable before deadline",
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn first_pipe_instance_prevents_name_precreation() {
        let name = unique_pipe_name();
        let sid = current_process_sid().unwrap();
        let server =
            NamedPipeHostControlServer::bind(config(name.clone(), vec![sid.clone()])).unwrap();
        let second = NamedPipeHostControlServer::bind(config(name, vec![sid]));
        assert!(second.is_err());
        drop(server);
    }

    #[test]
    fn read_only_ping_uses_dacl_and_authenticated_client_token() {
        let name = unique_pipe_name();
        let sid = current_process_sid().unwrap();
        // The wrong-identity client opens the pipe but deliberately sends no
        // frame. Keep a second bounded worker available for the valid client
        // while the first worker enforces its request deadline.
        let host_config = config(name.clone(), vec![sid.clone()]);
        let server = NamedPipeHostControlServer::bind(host_config).unwrap();
        let runtime = crate::host_control_runtime::HostControlRuntime::start(|| {
            Ok(crate::WorkerSupervisor::new())
        })
        .unwrap();
        let client = runtime.client();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let join = thread::spawn(move || server.run(client, server_shutdown).unwrap());

        let body = serde_json::to_vec(&json!({
            "contract": crate::host_control::HOST_CONTROL_CONTRACT,
            "version": crate::host_control::HOST_CONTROL_VERSION,
            "request_id": "named-pipe-test-01",
            "operation": "ping",
            "payload": {}
        }))
        .unwrap();
        let remote = NamedPipeHostControlClient::new(name.clone(), sid.clone()).unwrap();
        let response = remote
            .request(body.clone(), Duration::from_secs(10))
            .unwrap();
        let response: serde_json::Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(response["request_id"], "named-pipe-test-01");
        assert_eq!(response["ok"], true);

        let wrong_host_sid = if sid == "S-1-5-18" {
            "S-1-5-19"
        } else {
            "S-1-5-18"
        };
        let wrong_identity =
            NamedPipeHostControlClient::new(name, wrong_host_sid.to_owned()).unwrap();
        assert_eq!(
            wrong_identity
                .request(body, Duration::from_secs(10))
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );

        shutdown.store(true, Ordering::Release);
        join.join().unwrap();
        runtime.shutdown().unwrap();
    }

    #[test]
    fn rejects_unallowlisted_sid_at_dacl_or_connection_boundary() {
        let name = unique_pipe_name();
        let host_sid = current_process_sid().unwrap();
        if host_sid == "S-1-5-18" {
            return;
        }
        let server =
            NamedPipeHostControlServer::bind(config(name.clone(), vec!["S-1-5-18".to_string()]))
                .unwrap();
        let runtime = crate::host_control_runtime::HostControlRuntime::start(|| {
            Ok(crate::WorkerSupervisor::new())
        })
        .unwrap();
        let client = runtime.client();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let join = thread::spawn(move || server.run(client, server_shutdown).unwrap());

        match open_pipe(&name) {
            Ok(mut pipe) => {
                let mut byte = [0u8; 1];
                match pipe.read(&mut byte) {
                    Ok(0) => {}
                    Err(error) if error.raw_os_error() == Some(233) => {
                        // ERROR_NO_DATA: server disconnected the unauthorized client.
                    }
                    other => panic!("unauthorized named-pipe client was not rejected: {other:?}"),
                }
            }
            Err(error) if error.raw_os_error() == Some(5) => {
                // ERROR_ACCESS_DENIED: the pipe DACL rejected the client before
                // a connection was established. This is an equally valid
                // fail-closed outcome and stronger than post-connect rejection.
            }
            Err(error) => panic!("unexpected named-pipe open failure: {error:?}"),
        }

        shutdown.store(true, Ordering::Release);
        join.join().unwrap();
        runtime.shutdown().unwrap();
    }

    #[test]
    fn rejects_invalid_sid_and_non_local_pipe_names() {
        let mut invalid = config(unique_pipe_name(), vec!["Everyone".to_string()]);
        assert!(NamedPipeHostControlServer::bind(invalid.clone()).is_err());
        invalid.allowed_client_sids = vec![current_process_sid().unwrap()];
        invalid.pipe_name = r"\serverpipeavic-runtime-host-remote".to_string();
        assert!(NamedPipeHostControlServer::bind(invalid).is_err());
    }
}

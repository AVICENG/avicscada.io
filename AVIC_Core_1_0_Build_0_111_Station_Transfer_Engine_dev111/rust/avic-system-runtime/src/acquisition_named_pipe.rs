//! Windows AVAQ acquisition endpoint and per-Worker dispatch task.
//!
//! This is the Windows transport counterpart of acquisition_uds.rs. It uses a
//! protected local Named Pipe, Supervisor-pinned PID/process-start identity,
//! and impersonated TokenUser SID before creating an authenticated AVAQ binding.
//! Socket/pipe I/O is confined to one bounded transport thread per Worker.

#![cfg(windows)]

use crate::acquisition_binding::{AcquisitionSessionIdentity, AuthenticatedAcquisitionBinding};
use crate::acquisition_channel::{
    AcquisitionChannelError, AcquisitionChannelEvent, AcquisitionChannelSession,
};
use crate::acquisition_contract::AcquisitionReadRequest;
use crate::acquisition_frame::{ACQUISITION_FRAME_HEADER_SIZE, ACQUISITION_FRAME_MAX_PAYLOAD};
use crate::acquisition_runtime_owner::AcquisitionDispatchRequest;
use crate::acquisition_runtime_queue::{
    AcquisitionRuntimeIngress, AcquisitionRuntimePublishError,
};
use crate::control_sync::ProcessIdentity;
use crate::station_control_service::{StationDataPlaneError, StationRuntimeControlClient};
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED,
    HANDLE, HLOCAL, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, OpenProcess, OpenProcessToken, SetEvent, WaitForSingleObject, PROCESS_QUERY_INFORMATION,
};
use windows_sys::Win32::Security::TOKEN_QUERY;

const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const SDDL_REVISION_1: u32 = 1;
const DISPATCH_IDLE_POLL: Duration = Duration::from_millis(10);
const RUNTIME_BINDING_TIMEOUT: Duration = Duration::from_secs(2);
const PIPE_PREFIX: &str = r"\\.\pipe\avic-avaq-";

#[derive(Clone, Debug)]
pub struct AcquisitionNamedPipeConfig {
    pub pipe_name: String,
    pub host_sid: String,
    pub worker_sid: String,
    pub process_identity: ProcessIdentity,
    pub session_identity: AcquisitionSessionIdentity,
    pub io_timeout: Duration,
}

#[derive(Debug)]
pub enum AcquisitionNamedPipeError {
    Io(String),
    InvalidConfiguration,
    PeerIdentityMismatch,
    ProcessIdentityChanged,
    AcceptTimeout,
    InvalidFrameLength,
    Channel(AcquisitionChannelError),
    RuntimeQueue(AcquisitionRuntimePublishError),
}

impl From<io::Error> for AcquisitionNamedPipeError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

pub struct AcquisitionNamedPipeEndpoint {
    pipe: Option<OwnedHandle>,
    config: AcquisitionNamedPipeConfig,
}

impl AcquisitionNamedPipeEndpoint {
    pub fn bind(config: AcquisitionNamedPipeConfig) -> Result<Self, AcquisitionNamedPipeError> {
        validate_config(&config)?;
        let current_sid = crate::worker_named_pipe::current_process_sid()
            .map_err(|error| AcquisitionNamedPipeError::Io(error.to_string()))?;
        if !current_sid.eq_ignore_ascii_case(&config.host_sid) {
            return Err(AcquisitionNamedPipeError::PeerIdentityMismatch);
        }
        if !crate::process_host::verify_process_start_token(&config.process_identity)
            .unwrap_or(false)
        {
            return Err(AcquisitionNamedPipeError::ProcessIdentityChanged);
        }

        let name: Vec<u16> = config.pipe_name.encode_utf16().chain(Some(0)).collect();
        let sddl = format!("D:P(A;;GA;;;{})(A;;GA;;;{})", config.host_sid, config.worker_sid);
        let sddl: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
        let mut descriptor = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let pipe = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                (ACQUISITION_FRAME_HEADER_SIZE + 64 * 1024) as u32,
                (ACQUISITION_FRAME_HEADER_SIZE + ACQUISITION_FRAME_MAX_PAYLOAD) as u32,
                0,
                &attributes,
            )
        };
        unsafe { LocalFree(descriptor as HLOCAL) };
        if pipe == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self {
            // SAFETY: CreateNamedPipeW returned a new owned kernel handle.
            pipe: Some(unsafe { OwnedHandle::from_raw_handle(pipe as RawHandle) }),
            config,
        })
    }

    pub fn accept_authenticated(
        &mut self,
    ) -> Result<AcquisitionNamedPipeConnection, AcquisitionNamedPipeError> {
        let pipe_handle = self.pipe.take().ok_or(AcquisitionNamedPipeError::InvalidConfiguration)?;
        let pipe = pipe_handle.as_raw_handle() as HANDLE;
        let deadline = Instant::now() + self.config.io_timeout;
        connect_pipe(pipe, deadline)?;

        let mut actual_pid = 0u32;
        if unsafe { GetNamedPipeClientProcessId(pipe, &mut actual_pid) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        if actual_pid != self.config.process_identity.pid
            || !crate::process_host::verify_process_start_token(&self.config.process_identity)
                .unwrap_or(false)
        {
            return Err(AcquisitionNamedPipeError::PeerIdentityMismatch);
        }
        let actual_sid = process_user_sid(actual_pid)?;
        if !actual_sid.eq_ignore_ascii_case(&self.config.worker_sid) {
            return Err(AcquisitionNamedPipeError::PeerIdentityMismatch);
        }
        if !crate::process_host::verify_process_start_token(&self.config.process_identity)
            .unwrap_or(false)
        {
            return Err(AcquisitionNamedPipeError::ProcessIdentityChanged);
        }
        let mut confirmed_pid = 0u32;
        if unsafe { GetNamedPipeClientProcessId(pipe, &mut confirmed_pid) } == 0
            || confirmed_pid != actual_pid
        {
            return Err(AcquisitionNamedPipeError::PeerIdentityMismatch);
        }

        let binding = AuthenticatedAcquisitionBinding::after_peer_authentication(
            self.config.session_identity.clone(),
        )
        .map_err(|error| AcquisitionNamedPipeError::Channel(
            AcquisitionChannelError::Binding(error),
        ))?;
        Ok(AcquisitionNamedPipeConnection {
            // The connected endpoint handle is moved into the connection, so
            // the connection cannot outlive a closed server-side handle.
            pipe: pipe_handle,
            channel: AcquisitionChannelSession::new(binding.clone()),
            binding,
            io_timeout: self.config.io_timeout,
        })
    }
}

pub struct AcquisitionNamedPipeConnection {
    pipe: OwnedHandle,
    channel: AcquisitionChannelSession,
    binding: AuthenticatedAcquisitionBinding,
    io_timeout: Duration,
}

impl AcquisitionNamedPipeConnection {
    pub fn authenticated_binding(&self) -> &AuthenticatedAcquisitionBinding {
        &self.binding
    }

    fn send_runtime_dispatch(
        &mut self,
        dispatch: AcquisitionDispatchRequest,
    ) -> Result<(), AcquisitionNamedPipeError> {
        let identity = self.binding.identity();
        if dispatch.worker_id != identity.worker_id
            || dispatch.request.station_id != identity.station_id
            || dispatch.request.artifact_id != identity.artifact_id
            || dispatch.request.generation != identity.generation
            || dispatch.request.worker_id != identity.worker_id
            || dispatch.request.driver_instance_id != identity.driver_instance_id
            || dispatch.request.worker_epoch != identity.worker_epoch
            || dispatch.request.worker_session_id != identity.worker_session_id
            || dispatch.task_id != dispatch.request.task_id
            || dispatch.dispatch_sequence != dispatch.request.dispatch_sequence
            || dispatch.correlation_id != dispatch.request.correlation_id
        {
            return Err(AcquisitionNamedPipeError::PeerIdentityMismatch);
        }
        self.send_read_request(dispatch.request)
    }

    pub fn send_read_request(
        &mut self,
        request: AcquisitionReadRequest,
    ) -> Result<(), AcquisitionNamedPipeError> {
        let frame = self.channel.begin_request(request)
            .map_err(AcquisitionNamedPipeError::Channel)?;
        let deadline = Instant::now() + self.io_timeout;
        let mut stream = PipeDeadlineIo { pipe: self.pipe.as_raw_handle() as HANDLE, deadline };
        stream.write_all(&frame)?;
        Ok(())
    }

    fn serve_runtime_dispatch(
        &mut self,
        dispatch: AcquisitionDispatchRequest,
        ingress: &AcquisitionRuntimeIngress,
    ) -> Result<(), AcquisitionNamedPipeError> {
        self.send_runtime_dispatch(dispatch)?;
        loop {
            let Some(event) = self.receive_event()? else { continue };
            let terminal = matches!(
                &event,
                AcquisitionChannelEvent::ReadResult(_)
                    | AcquisitionChannelEvent::DispatchRejected(_)
            );
            ingress.try_publish(&self.binding, event)
                .map_err(AcquisitionNamedPipeError::RuntimeQueue)?;
            if terminal { return Ok(()); }
        }
    }

    pub fn receive_event(
        &mut self,
    ) -> Result<Option<AcquisitionChannelEvent>, AcquisitionNamedPipeError> {
        let deadline = Instant::now() + self.io_timeout;
        let mut stream = PipeDeadlineIo { pipe: self.pipe.as_raw_handle() as HANDLE, deadline };
        let mut header = [0u8; ACQUISITION_FRAME_HEADER_SIZE];
        stream.read_exact(&mut header)?;
        let payload_len =
            u32::from_be_bytes(header[20..24].try_into().expect("fixed AVAQ header")) as usize;
        if payload_len > ACQUISITION_FRAME_MAX_PAYLOAD {
            return Err(AcquisitionNamedPipeError::InvalidFrameLength);
        }
        let mut frame = Vec::with_capacity(ACQUISITION_FRAME_HEADER_SIZE + payload_len);
        frame.extend_from_slice(&header);
        frame.resize(ACQUISITION_FRAME_HEADER_SIZE + payload_len, 0);
        stream.read_exact(&mut frame[ACQUISITION_FRAME_HEADER_SIZE..])?;
        let (_, event) = self.channel.accept_worker_frame(&frame)
            .map_err(AcquisitionNamedPipeError::Channel)?;
        Ok(event)
    }
}

pub struct AcquisitionNamedPipeDispatchTask {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<Result<(), AcquisitionNamedPipeError>>>,
    ready: Receiver<Result<(), &'static str>>,
}

impl AcquisitionNamedPipeDispatchTask {
    pub fn spawn(
        endpoint: AcquisitionNamedPipeEndpoint,
        client: StationRuntimeControlClient,
        worker_id: impl Into<String>,
    ) -> Result<Self, AcquisitionNamedPipeError> {
        let worker_id = worker_id.into();
        if worker_id.trim().is_empty() || worker_id.len() > 128 {
            return Err(AcquisitionNamedPipeError::InvalidConfiguration);
        }
        let dispatches = client.register_acquisition_dispatch_worker(worker_id.clone())
            .map_err(map_runtime_error)?;
        let ingress = client.acquisition_ingress();
        let task_client = client.clone();
        let task_worker_id = worker_id.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let task_stop = Arc::clone(&stop);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let join = match thread::Builder::new()
            .name(format!("avic-avaq-{}", worker_id))
            .spawn(move || {
                let result = run_worker_transport(
                    endpoint, &task_client, &task_worker_id, dispatches, &ingress, &task_stop,
                    ready_tx.clone(),
                );
                if result.is_err() {
                    let _ = ready_tx.send(Err("avaq_worker_session_install_failed"));
                }
                let _ = task_client.unregister_acquisition_dispatch_worker(&task_worker_id);
                result
            }) {
            Ok(join) => join,
            Err(error) => {
                let _ = client.unregister_acquisition_dispatch_worker(&worker_id);
                return Err(AcquisitionNamedPipeError::Io(error.to_string()));
            }
        };
        Ok(Self { stop, join: Some(join), ready: ready_rx })
    }

    /// Wait until the authenticated Worker peer has been installed in Station Runtime.
    pub fn wait_until_ready(&self, timeout: Duration) -> Result<(), &'static str> {
        if timeout.is_zero() {
            return Err("avaq_ready_timeout_invalid");
        }
        match self.ready.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("avaq_worker_session_ready_timeout"),
        }
    }

    /// Whether the dedicated transport thread has already exited.
    pub fn is_finished(&self) -> bool {
        self.join.as_ref().map_or(true, |join| join.is_finished())
    }

    pub fn shutdown(mut self) -> Result<(), AcquisitionNamedPipeError> {
        self.stop.store(true, Ordering::Release);
        match self.join.take() {
            Some(join) => join.join().map_err(|_| AcquisitionNamedPipeError::Io(
                "AVAQ Named Pipe dispatch task panicked".to_owned()
            ))?,
            None => Ok(()),
        }
    }
}

impl Drop for AcquisitionNamedPipeDispatchTask {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn run_worker_transport(
    endpoint: AcquisitionNamedPipeEndpoint,
    client: &StationRuntimeControlClient,
    worker_id: &str,
    dispatches: Receiver<AcquisitionDispatchRequest>,
    ingress: &AcquisitionRuntimeIngress,
    stop: &AtomicBool,
    ready: SyncSender<Result<(), &'static str>>,
) -> Result<(), AcquisitionNamedPipeError> {
    let mut endpoint = endpoint;
    let mut connection = endpoint.accept_authenticated()?;
    let acquisition_binding = connection.authenticated_binding().clone();
    if acquisition_binding.identity().worker_id != worker_id {
        return Err(AcquisitionNamedPipeError::PeerIdentityMismatch);
    }
    let control_binding = client
        .active_ingress_binding(worker_id.to_owned(), RUNTIME_BINDING_TIMEOUT)
        .map_err(map_runtime_error)?
        .ok_or(AcquisitionNamedPipeError::PeerIdentityMismatch)?;
    client.install_acquisition_session(
        acquisition_binding, control_binding, RUNTIME_BINDING_TIMEOUT,
    ).map_err(map_runtime_error)?;
    let _ = ready.send(Ok(()));

    loop {
        if stop.load(Ordering::Acquire) { return Ok(()); }
        match dispatches.recv_timeout(DISPATCH_IDLE_POLL) {
            Ok(dispatch) => connection.serve_runtime_dispatch(dispatch, ingress)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

fn map_runtime_error(error: StationDataPlaneError) -> AcquisitionNamedPipeError {
    AcquisitionNamedPipeError::Io(format!("Station Runtime acquisition binding failed: {error:?}"))
}

fn validate_config(config: &AcquisitionNamedPipeConfig) -> Result<(), AcquisitionNamedPipeError> {
    let suffix = config.pipe_name.strip_prefix(PIPE_PREFIX)
        .ok_or(AcquisitionNamedPipeError::InvalidConfiguration)?;
    let valid_sid = |sid: &str| sid.starts_with("S-1-")
        && sid.len() <= 184
        && sid.is_ascii()
        && sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if suffix != config.session_identity.worker_id
        || suffix.is_empty()
        || suffix.len() > 96
        || !suffix.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
        || !valid_sid(&config.host_sid)
        || !valid_sid(&config.worker_sid)
        || config.process_identity.pid == 0
        || config.process_identity.start_token == 0
        || config.session_identity.generation == 0
        || config.session_identity.worker_epoch == 0
        || config.io_timeout.is_zero()
        || config.io_timeout > Duration::from_secs(60)
    {
        return Err(AcquisitionNamedPipeError::InvalidConfiguration);
    }
    config.process_identity.validate()
        .map_err(|_| AcquisitionNamedPipeError::InvalidConfiguration)?;
    Ok(())
}

fn process_user_sid(pid: u32) -> Result<String, AcquisitionNamedPipeError> {
    // Query the token of the exact PID reported by the kernel Named Pipe API.
    // The pinned process-start token is checked both before and after this
    // query, preventing PID reuse from authorizing a replacement process.
    let process = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: OpenProcess returned a new owned process handle.
    let process = unsafe { OwnedHandle::from_raw_handle(process as RawHandle) };
    let mut token = ptr::null_mut();
    if unsafe {
        OpenProcessToken(process.as_raw_handle() as HANDLE, TOKEN_QUERY, &mut token)
    } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: OpenProcessToken returned a new owned token handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    crate::worker_named_pipe::token_user_sid_string(token.as_raw_handle() as HANDLE)
        .map_err(|error| AcquisitionNamedPipeError::Io(error.to_string()))
}

fn create_event() -> io::Result<OwnedHandle> {
    let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if event.is_null() { return Err(io::Error::last_os_error()); }
    // SAFETY: CreateEventW returned an owned event handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(event as RawHandle) })
}

fn connect_pipe(pipe: HANDLE, deadline: Instant) -> io::Result<()> {
    let event = create_event()?;
    let event_handle = event.as_raw_handle() as HANDLE;
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event_handle;
    if unsafe { ConnectNamedPipe(pipe, &mut overlapped) } != 0 { return Ok(()); }
    let error = unsafe { GetLastError() };
    if error == ERROR_PIPE_CONNECTED {
        unsafe { SetEvent(event_handle) };
        return Ok(());
    }
    if error != ERROR_IO_PENDING { return Err(io::Error::from_raw_os_error(error as i32)); }
    wait_overlapped(pipe, &mut overlapped, event_handle, deadline).map(|_| ())
}

fn wait_overlapped(
    pipe: HANDLE,
    overlapped: &mut OVERLAPPED,
    event: HANDLE,
    deadline: Instant,
) -> io::Result<u32> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        unsafe { CancelIoEx(pipe, overlapped); WaitForSingleObject(event, u32::MAX); }
        return Err(io::Error::new(io::ErrorKind::TimedOut, "AVAQ Named Pipe deadline exceeded"));
    }
    let timeout = remaining.as_millis().saturating_add(1).min((u32::MAX - 1) as u128) as u32;
    match unsafe { WaitForSingleObject(event, timeout) } {
        WAIT_OBJECT_0 => {
            let mut transferred = 0u32;
            if unsafe { GetOverlappedResult(pipe, overlapped, &mut transferred, 0) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(transferred)
        }
        WAIT_TIMEOUT => {
            unsafe { CancelIoEx(pipe, overlapped); WaitForSingleObject(event, u32::MAX); }
            Err(io::Error::new(io::ErrorKind::TimedOut, "AVAQ Named Pipe deadline exceeded"))
        }
        _ => Err(io::Error::last_os_error()),
    }
}

fn read_pipe(pipe: HANDLE, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
    if buffer.is_empty() { return Ok(0); }
    let event = create_event()?;
    let event_handle = event.as_raw_handle() as HANDLE;
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event_handle;
    let mut transferred = 0u32;
    if unsafe { ReadFile(pipe, buffer.as_mut_ptr(), buffer.len().min(u32::MAX as usize) as u32,
        &mut transferred, &mut overlapped) } != 0 {
        return Ok(transferred as usize);
    }
    let error = unsafe { GetLastError() };
    if error == ERROR_BROKEN_PIPE { return Ok(0); }
    if error != ERROR_IO_PENDING { return Err(io::Error::from_raw_os_error(error as i32)); }
    wait_overlapped(pipe, &mut overlapped, event_handle, deadline).map(|n| n as usize)
}

fn write_pipe(pipe: HANDLE, buffer: &[u8], deadline: Instant) -> io::Result<usize> {
    if buffer.is_empty() { return Ok(0); }
    let event = create_event()?;
    let event_handle = event.as_raw_handle() as HANDLE;
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event_handle;
    let mut transferred = 0u32;
    if unsafe { WriteFile(pipe, buffer.as_ptr(), buffer.len().min(u32::MAX as usize) as u32,
        &mut transferred, &mut overlapped) } != 0 {
        return Ok(transferred as usize);
    }
    if unsafe { GetLastError() } != ERROR_IO_PENDING { return Err(io::Error::last_os_error()); }
    wait_overlapped(pipe, &mut overlapped, event_handle, deadline).map(|n| n as usize)
}

struct PipeDeadlineIo { pipe: HANDLE, deadline: Instant }
impl Read for PipeDeadlineIo {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        read_pipe(self.pipe, buffer, self.deadline)
    }
}
impl Write for PipeDeadlineIo {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        write_pipe(self.pipe, buffer, self.deadline)
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unpinned_or_unbounded_named_pipe_config() {
        let identity = ProcessIdentity { pid: 10, start_token: 20, executable_sha256: "a".repeat(64) };
        let session = AcquisitionSessionIdentity {
            station_id: "station-a".into(),
            artifact_id: "artifact-a".into(),
            generation: 1,
            worker_id: "worker-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_epoch: 1,
            worker_session_id: "session-a".into(),
        };
        let mut config = AcquisitionNamedPipeConfig {
            pipe_name: r"\\.\pipe\avic-avaq-worker-a".into(),
            host_sid: "S-1-5-18".into(),
            worker_sid: "S-1-5-18".into(),
            process_identity: identity,
            session_identity: session,
            io_timeout: Duration::from_secs(2),
        };
        assert!(validate_config(&config).is_ok());
        config.process_identity.pid = 0;
        assert!(validate_config(&config).is_err());
        config.process_identity.pid = 10;
        config.io_timeout = Duration::from_secs(61);
        assert!(validate_config(&config).is_err());
    }
}

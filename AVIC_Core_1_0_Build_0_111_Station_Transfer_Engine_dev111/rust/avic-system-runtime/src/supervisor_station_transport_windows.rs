//! Pinned Windows Supervisor -> Station Runtime Named Pipe client.
//! Verifies the kernel-reported server PID, process creation token and TokenUser
//! SID before exposing a stream. All handshake I/O shares one absolute deadline.
#![cfg(windows)]

use crate::control_sync::ProcessIdentity;
use crate::session_auth::SessionContext;
use crate::supervisor_session_authority::{StationControlIo, StationRuntimeTransportConnector};
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_IO_PENDING, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetProcessTimes, OpenProcess, OpenProcessToken, WaitForSingleObject,
    PROCESS_QUERY_INFORMATION,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const GENERIC_READ_WRITE: u32 = 0x8000_0000 | 0x4000_0000;

#[derive(Clone, Debug)]
pub struct WindowsStationRuntimeTransportConfig {
    pub pipe_name: String,
    pub expected_runtime_pid: u32,
    /// FILETIME creation timestamp captured from the trusted Runtime process handle.
    pub expected_runtime_start_token: u64,
    pub expected_runtime_sid: String,
    pub absolute_deadline: Duration,
}
impl WindowsStationRuntimeTransportConfig {
    fn validate(&self) -> io::Result<()> {
        const PREFIX: &str = r"\\.\pipe\avic-station-control-";
        let suffix = self.pipe_name.strip_prefix(PREFIX).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid AVIC Station Control pipe name",
            )
        })?;
        if suffix.is_empty()
            || suffix.len() > 96
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            || self.expected_runtime_pid == 0
            || self.expected_runtime_start_token == 0
            || !self.expected_runtime_sid.starts_with("S-1-")
            || self.expected_runtime_sid.len() > 184
            || !self.expected_runtime_sid.is_ascii()
            || self.absolute_deadline.is_zero()
            || self.absolute_deadline > Duration::from_secs(30)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid or unpinned Supervisor Station Named Pipe transport configuration",
            ));
        }
        Ok(())
    }
}
pub struct WindowsStationRuntimeTransportConnector {
    config: WindowsStationRuntimeTransportConfig,
}
impl WindowsStationRuntimeTransportConnector {
    pub fn new(config: WindowsStationRuntimeTransportConfig) -> io::Result<Self> {
        config.validate()?;
        Ok(Self { config })
    }
}
impl StationRuntimeTransportConnector for WindowsStationRuntimeTransportConnector {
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
        let name: Vec<u16> = self
            .config
            .pipe_name
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let raw = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ_WRITE,
                0,
                ptr::null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                ptr::null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateFileW returned a new owned handle.
        let pipe = unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) };
        let mut server_pid = 0u32;
        if unsafe { GetNamedPipeServerProcessId(raw, &mut server_pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if server_pid != self.config.expected_runtime_pid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime Named Pipe server PID mismatch",
            ));
        }
        let (start_token, sid) = process_identity(server_pid)?;
        if start_token != self.config.expected_runtime_start_token {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime Named Pipe server process-generation mismatch",
            ));
        }
        if !sid.eq_ignore_ascii_case(&self.config.expected_runtime_sid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime Named Pipe server SID mismatch",
            ));
        }
        let mut confirmed_pid = 0u32;
        if unsafe { GetNamedPipeServerProcessId(raw, &mut confirmed_pid) } == 0
            || confirmed_pid != server_pid
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime Named Pipe server identity changed during verification",
            ));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Station Runtime connect deadline exceeded",
            ));
        }
        Ok(Box::new(DeadlineNamedPipeIo { pipe, deadline }))
    }
}
fn process_identity(pid: u32) -> io::Result<(u64, String)> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: OpenProcess returned an owned handle.
    let process = unsafe { OwnedHandle::from_raw_handle(process as RawHandle) };
    let mut creation: windows_sys::Win32::Foundation::FILETIME = unsafe { std::mem::zeroed() };
    let mut exit: windows_sys::Win32::Foundation::FILETIME = unsafe { std::mem::zeroed() };
    let mut kernel: windows_sys::Win32::Foundation::FILETIME = unsafe { std::mem::zeroed() };
    let mut user: windows_sys::Win32::Foundation::FILETIME = unsafe { std::mem::zeroed() };
    if unsafe {
        GetProcessTimes(
            process.as_raw_handle() as HANDLE,
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let start_token = ((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64;
    if start_token == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Runtime process creation token is zero",
        ));
    }
    let mut token: HANDLE = ptr::null_mut();
    if unsafe { OpenProcessToken(process.as_raw_handle() as HANDLE, TOKEN_QUERY, &mut token) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: OpenProcessToken returned an owned handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    let mut required = 0u32;
    unsafe {
        GetTokenInformation(
            token.as_raw_handle() as HANDLE,
            TokenUser,
            ptr::null_mut(),
            0,
            &mut required,
        );
    }
    if required == 0 || required > 64 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Runtime TOKEN_USER size",
        ));
    }
    let mut storage = vec![0usize; (required as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle() as HANDLE,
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
    let mut len = 0usize;
    unsafe {
        while *sid_text.add(len) != 0 {
            len += 1;
        }
    }
    let sid = unsafe { String::from_utf16(std::slice::from_raw_parts(sid_text, len)) }
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Runtime SID is invalid UTF-16"));
    unsafe {
        LocalFree(sid_text as HLOCAL);
    }
    Ok((start_token, sid?))
}
struct DeadlineNamedPipeIo {
    pipe: OwnedHandle,
    deadline: Instant,
}
impl DeadlineNamedPipeIo {
    /// Cancel one pending request and wait until the kernel has finished using
    /// its OVERLAPPED structure. GetOverlappedResult(wait=TRUE) also handles the
    /// race where CancelIoEx reports that the request already completed.
    fn cancel_and_drain(&self, overlapped: &OVERLAPPED) {
        let pipe = self.pipe.as_raw_handle() as HANDLE;
        unsafe {
            CancelIoEx(pipe, overlapped);
            let mut ignored = 0u32;
            GetOverlappedResult(pipe, overlapped, &mut ignored, 1);
        }
    }

    fn transfer(&self, buffer: *mut u8, len: u32, write: bool) -> io::Result<usize> {
        if len == 0 {
            return Ok(0);
        }
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Station Runtime handshake deadline exceeded",
            ));
        }
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateEventW returned a new owned handle.
        let event = unsafe { OwnedHandle::from_raw_handle(event as RawHandle) };
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = event.as_raw_handle() as HANDLE;
        let pipe = self.pipe.as_raw_handle() as HANDLE;
        let mut transferred = 0u32;
        let immediate = unsafe {
            if write {
                WriteFile(
                    pipe,
                    buffer.cast_const(),
                    len,
                    &mut transferred,
                    &mut overlapped,
                )
            } else {
                ReadFile(pipe, buffer, len, &mut transferred, &mut overlapped)
            }
        };
        if immediate != 0 {
            return Ok(transferred as usize);
        }
        let error = unsafe { GetLastError() };
        if error != ERROR_IO_PENDING {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let millis = remaining
            .as_millis()
            .saturating_add(1)
            .min(u32::MAX as u128 - 1) as u32;
        let wait = unsafe { WaitForSingleObject(event.as_raw_handle() as HANDLE, millis) };
        if wait == WAIT_TIMEOUT {
            // Cancellation is asynchronous. Keep OVERLAPPED and its event alive
            // until the kernel confirms that the operation has completed.
            self.cancel_and_drain(&overlapped);
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Station Runtime handshake deadline exceeded",
            ));
        }
        if wait != WAIT_OBJECT_0 {
            let wait_error = io::Error::last_os_error();
            // A failed wait does not imply that the I/O was cancelled. Drain
            // the request before the stack-owned OVERLAPPED/event are dropped.
            self.cancel_and_drain(&overlapped);
            return Err(wait_error);
        }
        if unsafe { GetOverlappedResult(pipe, &overlapped, &mut transferred, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(transferred as usize)
    }
}
impl Read for DeadlineNamedPipeIo {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.transfer(
            buffer.as_mut_ptr(),
            buffer.len().min(u32::MAX as usize) as u32,
            false,
        )
    }
}
impl Write for DeadlineNamedPipeIo {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.transfer(
            buffer.as_ptr() as *mut u8,
            buffer.len().min(u32::MAX as usize) as u32,
            true,
        )
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unpinned_or_unbounded_runtime_transport_config() {
        let mut config = WindowsStationRuntimeTransportConfig {
            pipe_name: r"\\.\pipe\avic-station-control-test".into(),
            expected_runtime_pid: 42,
            expected_runtime_start_token: 123,
            expected_runtime_sid: "S-1-5-18".into(),
            absolute_deadline: Duration::from_secs(2),
        };
        assert!(WindowsStationRuntimeTransportConnector::new(config.clone()).is_ok());
        config.expected_runtime_pid = 0;
        assert!(WindowsStationRuntimeTransportConnector::new(config.clone()).is_err());
        config.expected_runtime_pid = 42;
        config.expected_runtime_start_token = 0;
        assert!(WindowsStationRuntimeTransportConnector::new(config.clone()).is_err());
        config.expected_runtime_start_token = 123;
        config.absolute_deadline = Duration::from_secs(31);
        assert!(WindowsStationRuntimeTransportConnector::new(config).is_err());
    }
}

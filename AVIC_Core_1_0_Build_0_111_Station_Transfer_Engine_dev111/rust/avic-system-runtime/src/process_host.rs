//! OS process containment and executable integrity checks for native workers.

use crate::control_sync::ProcessIdentity;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
#[cfg(unix)]
use std::process::Child;

const SAFE_ENVIRONMENT_KEYS: [&str; 8] = [
    "LANG",
    "LC_ALL",
    "PATH",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "TMPDIR",
    "WINDIR",
];

fn safe_environment() -> Vec<(OsString, OsString)> {
    SAFE_ENVIRONMENT_KEYS
        .iter()
        .filter_map(|key| std::env::var_os(*key).map(|value| (OsString::from(*key), value)))
        .collect()
}

#[cfg(windows)]
fn windows_environment_block() -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    let mut entries = safe_environment();
    entries.sort_by(|(left, _), (right, _)| {
        left.to_string_lossy()
            .to_ascii_uppercase()
            .cmp(&right.to_string_lossy().to_ascii_uppercase())
    });

    let mut block = Vec::new();
    for (key, value) in entries {
        block.extend(key.as_os_str().encode_wide());
        block.push(61);
        block.extend(value.as_os_str().encode_wide());
        block.push(0);
    }
    block.push(0);
    if block.len() == 1 {
        block.push(0);
    }
    block
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedExecutable {
    canonical_path: PathBuf,
}

impl VerifiedExecutable {
    pub fn verify(path: &Path, expected_sha256: &str) -> io::Result<Self> {
        if expected_sha256.len() != 64
            || !expected_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected executable SHA-256 must contain 64 hexadecimal characters",
            ));
        }

        let canonical_path = path.canonicalize()?;
        if !canonical_path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "worker executable is not a regular file",
            ));
        }

        if !sha256_file(&canonical_path)?.eq_ignore_ascii_case(expected_sha256) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "worker executable SHA-256 does not match the trusted launch descriptor",
            ));
        }

        Ok(Self { canonical_path })
    }

    pub fn path(&self) -> &Path {
        &self.canonical_path
    }
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];

    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }

    Ok(format!("{:x}", hasher.finalize()))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ProcessExit {
    code: Option<i32>,
}

impl ProcessExit {
    pub(crate) fn code(self) -> Option<i32> {
        self.code
    }
}

pub(crate) struct WorkerProcess {
    #[cfg(unix)]
    child: Child,
    #[cfg(windows)]
    process_handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    primary_thread_handle: windows_sys::Win32::Foundation::HANDLE,
    pid: u32,
    stdin: Option<Box<dyn Write + Send>>,
    stdout: Option<Box<dyn Read + Send>>,
    stderr: Option<Box<dyn Read + Send>>,
    #[cfg(test)]
    reap_unconfirmed_for_test: bool,
}

pub(crate) struct SpawnProcessError {
    pub(crate) error: io::Error,
    pub(crate) owner: Option<(WorkerProcess, ProcessContainment)>,
}

impl std::fmt::Debug for SpawnProcessError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SpawnProcessError")
            .field("error", &self.error)
            .field("has_process_owner", &self.owner.is_some())
            .finish()
    }
}

impl SpawnProcessError {
    fn before_process(error: io::Error) -> Self {
        Self { error, owner: None }
    }

    #[cfg(windows)]
    fn with_process_owner(
        error: io::Error,
        owner: (WorkerProcess, ProcessContainment),
    ) -> Self {
        Self {
            error,
            owner: Some(owner),
        }
    }
}

impl WorkerProcess {
    pub(crate) fn spawn(
        path: &Path,
        args: &[std::ffi::OsString],
    ) -> Result<(Self, ProcessContainment), SpawnProcessError> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            use std::process::{Command, Stdio};

            let mut command = Command::new(path);
            command.env_clear().envs(safe_environment());
            command
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            command.process_group(0);

            let mut child = command.spawn().map_err(SpawnProcessError::before_process)?;
            let pid = child.id();
            let containment = ProcessContainment {
                process_group_id: pid as i32,
                #[cfg(test)]
                fail_termination_for_test: AtomicBool::new(false),
                #[cfg(test)]
                tree_active_for_test: AtomicBool::new(false),
            };

            // Do not return an error after spawn merely because a pipe is
            // unexpectedly absent: that would drop Child and containment
            // before the Supervisor can attempt bounded cleanup. Preserve
            // the process owner and let spawn_child_io() detect the missing
            // pipe and take the explicit cleanup/quarantine path.
            let stdin = child.stdin.take();
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();

            Ok((
                Self {
                    child,
                    pid,
                    stdin: stdin.map(|pipe| Box::new(pipe) as Box<dyn Write + Send>),
                    stdout: stdout.map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
                    stderr: stderr.map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
                    #[cfg(windows)]
                    primary_thread_handle: std::ptr::null_mut(),
                    #[cfg(test)]
                    reap_unconfirmed_for_test: false,
                },
                containment,
            ))
        }

        #[cfg(windows)]
        {
            windows_spawn(path, args)
        }
    }

    #[cfg(windows)]
    pub(crate) fn spawn_with_windows_fault(
        path: &Path,
        args: &[std::ffi::OsString],
        fault: WindowsSpawnFault,
    ) -> Result<(Self, ProcessContainment), SpawnProcessError> {
        windows_spawn_with_fault(path, args, Some(fault))
    }

    /// Capture the identity of the process through the retained OS process
    /// handle (Windows) or live kernel process record (Linux). PID alone is
    /// never treated as a process identity.
    pub(crate) fn process_identity(&self) -> io::Result<ProcessIdentity> {
        #[cfg(target_os = "linux")]
        {
            let start_token = linux_process_start_token(self.pid)?;
            let image_path = PathBuf::from(format!("/proc/{}/exe", self.pid));
            let executable_sha256 = sha256_file(&image_path)?;
            Ok(ProcessIdentity {
                pid: self.pid,
                start_token,
                executable_sha256,
            })
        }

        #[cfg(windows)]
        unsafe {
            use std::mem::zeroed;
            use std::os::windows::ffi::OsStringExt;
            use windows_sys::Win32::Foundation::FILETIME;
            use windows_sys::Win32::System::Threading::{
                GetProcessTimes, QueryFullProcessImageNameW,
            };

            let mut creation: FILETIME = zeroed();
            let mut exit: FILETIME = zeroed();
            let mut kernel: FILETIME = zeroed();
            let mut user: FILETIME = zeroed();
            if GetProcessTimes(
                self.process_handle,
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let start_token =
                ((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64;
            if start_token == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Worker process creation timestamp is zero",
                ));
            }
            let mut image = vec![0u16; 32_768];
            let mut image_len = image.len() as u32;
            if QueryFullProcessImageNameW(
                self.process_handle,
                0,
                image.as_mut_ptr(),
                &mut image_len,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let image_path = PathBuf::from(std::ffi::OsString::from_wide(
                &image[..image_len as usize],
            ));
            let executable_sha256 = sha256_file(&image_path)?;
            Ok(ProcessIdentity {
                pid: self.pid,
                start_token,
                executable_sha256,
            })
        }

        #[cfg(all(unix, not(target_os = "linux")))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "verified Worker process identity is implemented for Linux and Windows",
            ))
        }
    }

    pub(crate) fn id(&self) -> u32 {
        self.pid
    }

    pub(crate) fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        self.stdin.take()
    }

    pub(crate) fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        self.stdout.take()
    }

    pub(crate) fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
        self.stderr.take()
    }

    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ProcessExit>> {
        #[cfg(test)]
        if self.reap_unconfirmed_for_test {
            return Ok(None);
        }
        #[cfg(unix)]
        {
            self.child
                .try_wait()
                .map(|status| status.map(|value| ProcessExit { code: value.code() }))
        }

        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
            use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

            match WaitForSingleObject(self.process_handle, 0) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    let mut code = 0u32;
                    if GetExitCodeProcess(self.process_handle, &mut code) == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(Some(ProcessExit {
                        code: Some(code as i32),
                    }))
                }
                _ => Err(io::Error::last_os_error()),
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn set_reap_unconfirmed_for_test(&mut self, enabled: bool) {
        self.reap_unconfirmed_for_test = enabled;
    }

    /// Observe leader exit without an unbounded wait. A missing result means
    /// the monotonic deadline elapsed; the caller must retain process ownership.
    pub(crate) fn wait_until(&mut self, deadline: Instant) -> io::Result<Option<ProcessExit>> {
        loop {
            if let Some(exit) = self.try_wait()? {
                return Ok(Some(exit));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }

    pub(crate) fn wait(&mut self) -> io::Result<ProcessExit> {
        #[cfg(unix)]
        {
            self.child
                .wait()
                .map(|value| ProcessExit { code: value.code() })
        }

        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Threading::{
                GetExitCodeProcess, WaitForSingleObject, INFINITE,
            };

            if WaitForSingleObject(self.process_handle, INFINITE) == u32::MAX {
                return Err(io::Error::last_os_error());
            }

            let mut code = 0u32;
            if GetExitCodeProcess(self.process_handle, &mut code) == 0 {
                return Err(io::Error::last_os_error());
            }

            Ok(ProcessExit {
                code: Some(code as i32),
            })
        }
    }

    /// Release the retained leader handle only after the caller has
    /// observed its signaled state. Windows Job accounting does not decrement
    /// ActiveProcesses until references to terminated process objects are gone.
    #[cfg(windows)]
    pub(crate) fn release_process_handle_after_exit(&mut self) {
        if !self.process_handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.process_handle);
            }
            self.process_handle = std::ptr::null_mut();
        }
    }

    #[cfg(unix)]
    pub(crate) fn release_process_handle_after_exit(&mut self) {}

    pub(crate) fn kill(&mut self) -> io::Result<()> {
        #[cfg(unix)]
        {
            self.child.kill()
        }

        #[cfg(windows)]
        unsafe {
            if windows_sys::Win32::System::Threading::TerminateProcess(self.process_handle, 1) == 0
            {
                let error = io::Error::last_os_error();
                if self.try_wait()?.is_some() {
                    Ok(())
                } else {
                    Err(error)
                }
            } else {
                Ok(())
            }
        }
    }
}

#[cfg(windows)]
impl Drop for WorkerProcess {
    fn drop(&mut self) {
        unsafe {
            if !self.process_handle.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(self.process_handle);
            }
            if !self.primary_thread_handle.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(self.primary_thread_handle);
            }
        }
    }
}

pub(crate) struct ProcessContainment {
    #[cfg(unix)]
    process_group_id: i32,
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    leader_may_be_outside_job: bool,
    #[cfg(test)]
    fail_termination_for_test: AtomicBool,
    #[cfg(test)]
    tree_active_for_test: AtomicBool,
}

// SAFETY: the process-group identifier is an immutable integer. A Windows Job
// handle supports concurrent TerminateJobObject calls; Arc ensures CloseHandle
// runs only after the final reader/supervisor reference has been dropped.
unsafe impl Send for ProcessContainment {}
unsafe impl Sync for ProcessContainment {}

impl ProcessContainment {
    /// Terminate every process in this worker's OS containment boundary.
    /// This is safe to call from the stdout reader when backpressure is fatal.
    pub(crate) fn terminate_tree(&self) -> io::Result<()> {
        #[cfg(test)]
        if self.fail_termination_for_test.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "injected containment termination failure",
            ));
        }
        #[cfg(unix)]
        {
            let result = unsafe { libc::kill(-self.process_group_id, libc::SIGKILL) };
            if result == 0 {
                Ok(())
            } else {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::ESRCH) {
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }

        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::JobObjects::TerminateJobObject;
            if TerminateJobObject(self.job, 1) == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
    }

    /// Wait until no process in this containment boundary can execute.
    /// This is a bounded quiescence check, not a claim that orphaned Unix
    /// grandchildren have been waitpid-reaped by this Supervisor.
    pub(crate) fn wait_for_tree_exit_until(&self, deadline: Instant) -> io::Result<bool> {
        loop {
            if self.active_process_count()? == 0 {
                return Ok(true);
            }
            // Linux process-group membership can change while SIGKILL is being
            // delivered. Re-issue it while members remain, closing the fork
            // race for descendants that were created during the first signal.
            #[cfg(target_os = "linux")]
            self.terminate_tree()?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }

    #[cfg(target_os = "linux")]
    fn active_process_count(&self) -> io::Result<u32> {
        #[cfg(test)]
        if self.tree_active_for_test.load(Ordering::SeqCst) {
            return Ok(1);
        }
        let mut active = 0u32;
        for entry in std::fs::read_dir("/proc")? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(pid_text) = name.to_str() else { continue };
            if !pid_text.bytes().all(|byte| byte.is_ascii_digit()) {
                continue;
            }
            let stat_path = entry.path().join("stat");
            let stat = match std::fs::read_to_string(&stat_path) {
                Ok(value) => value,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let close = stat.rfind(')').ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "malformed Linux process stat during containment reap")
            })?;
            let fields: Vec<&str> = stat[close + 1..].split_whitespace().collect();
            let state = fields.first().copied().unwrap_or("");
            let process_group = fields.get(2).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing Linux process group during containment reap")
            })?.parse::<i32>().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid Linux process group during containment reap")
            })?;
            if process_group == self.process_group_id && !matches!(state, "Z" | "X" | "x") {
                active = active.checked_add(1).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "Linux containment process count overflow")
                })?;
            }
        }
        Ok(active)
    }

    #[cfg(windows)]
    fn active_process_count(&self) -> io::Result<u32> {
        #[cfg(test)]
        if self.tree_active_for_test.load(Ordering::SeqCst) {
            return Ok(1);
        }
        use std::mem::zeroed;
        use windows_sys::Win32::System::JobObjects::{
            QueryInformationJobObject, JobObjectBasicAccountingInformation,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        };
        let mut accounting: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
        let queried = unsafe {
            QueryInformationJobObject(
                self.job,
                JobObjectBasicAccountingInformation,
                &mut accounting as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        };
        if queried == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(accounting.ActiveProcesses)
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    fn active_process_count(&self) -> io::Result<u32> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "bounded process-group quiescence is implemented only for Linux and Windows",
        ))
    }

    #[cfg(test)]
    pub(crate) fn set_termination_failure_for_test(&self, enabled: bool) {
        self.fail_termination_for_test.store(enabled, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn set_tree_active_for_test(&self, enabled: bool) {
        self.tree_active_for_test.store(enabled, Ordering::SeqCst);
    }

    pub(crate) fn terminate(&self, child: &mut WorkerProcess) -> io::Result<()> {
        #[cfg(unix)]
        {
            self.terminate_tree()?;
            let _ = child.try_wait()?;
            Ok(())
        }

        #[cfg(windows)]
        {
            // Job termination covers all verified members. Only the failed
            // membership-verification path needs a direct leader fallback.
            let tree_result = self.terminate_tree();
            let leader_result = if self.leader_may_be_outside_job {
                match child.try_wait() {
                    Ok(Some(_)) => Ok(()),
                    Ok(None) => child.kill(),
                    Err(error) => Err(error),
                }
            } else {
                Ok(())
            };
            match (tree_result, leader_result) {
                (Ok(()), Ok(())) => Ok(()),
                (Err(error), _) => Err(error),
                (Ok(()), Err(error)) => Err(error),
            }
        }
    }
}

impl Drop for ProcessContainment {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.job);
        }
    }
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowsSpawnFault {
    JobMembership,
    ResumeThread,
}

#[cfg(windows)]
fn windows_spawn(
    path: &Path,
    args: &[std::ffi::OsString],
) -> Result<(WorkerProcess, ProcessContainment), SpawnProcessError> {
    windows_spawn_with_fault(path, args, None)
}

#[cfg(windows)]
fn windows_spawn_with_fault(
    path: &Path,
    args: &[std::ffi::OsString],
    fault: Option<WindowsSpawnFault>,
) -> Result<(WorkerProcess, ProcessContainment), SpawnProcessError> {
    use std::mem::{size_of, zeroed};
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, IsProcessInJob, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
        ResumeThread, UpdateProcThreadAttribute,
        CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT,
        PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
        STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
    };

    struct Owned(HANDLE);

    impl Owned {
        fn new(handle: HANDLE) -> io::Result<Self> {
            if handle.is_null() {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self(handle))
            }
        }

        /// Adopt a handle returned by a successful CreateProcessW call.
        /// Windows guarantees both PROCESS_INFORMATION handles are valid on
        /// success, so this ownership transfer is deliberately infallible:
        /// a fallible conversion here could drop a live suspended process.
        fn from_created(handle: HANDLE) -> Self {
            debug_assert!(!handle.is_null());
            Self(handle)
        }

        /// Adopt a handle returned by a successful CreatePipe call.
        /// The Win32 API guarantees valid output handles on success.
        fn from_created(handle: HANDLE) -> Self {
            debug_assert!(!handle.is_null());
            Self(handle)
        }

        fn raw(&self) -> HANDLE {
            self.0
        }

        fn into_raw(self) -> HANDLE {
            let handle = self.0;
            std::mem::forget(self);
            handle
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    // The Job exists and is configured before CreateProcessW.
    let job = Owned::new(unsafe { CreateJobObjectW(null(), null()) })
        .map_err(SpawnProcessError::before_process)?;
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

    if unsafe {
        SetInformationJobObject(
            job.raw(),
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const core::ffi::c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(SpawnProcessError::before_process(io::Error::last_os_error()));
    }

    // Child pipe ends are inheritable; parent ends are immediately revoked
    // from inheritance and later exposed only to this process.
    let mut security: SECURITY_ATTRIBUTES = unsafe { zeroed() };
    security.nLength = size_of::<SECURITY_ATTRIBUTES>() as u32;
    security.bInheritHandle = 1;

    let (
        mut child_stdin,
        mut parent_stdin,
        mut parent_stdout,
        mut child_stdout,
        mut parent_stderr,
        mut child_stderr,
    ) = (
        null_mut(),
        null_mut(),
        null_mut(),
        null_mut(),
        null_mut(),
        null_mut(),
    );

    let create_pipe = |read: &mut HANDLE, write: &mut HANDLE| unsafe {
        CreatePipe(read, write, &security, 0) != 0
    };

    if !create_pipe(&mut child_stdin, &mut parent_stdin)
        || !create_pipe(&mut parent_stdout, &mut child_stdout)
        || !create_pipe(&mut parent_stderr, &mut child_stderr)
    {
        // Capture the CreatePipe error before CloseHandle can overwrite it.
        let error = io::Error::last_os_error();
        for handle in [
            child_stdin,
            parent_stdin,
            parent_stdout,
            child_stdout,
            parent_stderr,
            child_stderr,
        ] {
            if !handle.is_null() {
                unsafe {
                    CloseHandle(handle);
                }
            }
        }
        return Err(SpawnProcessError::before_process(error));
    }

    // CreatePipe success guarantees valid handles. Adopt all six without a
    // fallible conversion so no later setup error can strand an unowned HANDLE.
    let child_stdin = Owned::from_created(child_stdin);
    let parent_stdin = Owned::from_created(parent_stdin);
    let parent_stdout = Owned::from_created(parent_stdout);
    let child_stdout = Owned::from_created(child_stdout);
    let parent_stderr = Owned::from_created(parent_stderr);
    let child_stderr = Owned::from_created(child_stderr);

    for handle in [parent_stdin.raw(), parent_stdout.raw(), parent_stderr.raw()] {
        if unsafe {
            windows_sys::Win32::Foundation::SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0)
        } == 0
        {
            return Err(SpawnProcessError::before_process(io::Error::last_os_error()));
        }
    }

    // Two extended attributes: the Job list and the exact inherited stdio list.
    let mut attribute_size = 0usize;
    unsafe {
        InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut attribute_size);
    }
    if attribute_size == 0 {
        return Err(SpawnProcessError::before_process(io::Error::last_os_error()));
    }

    let mut attribute_storage = vec![0usize; attribute_size.div_ceil(size_of::<usize>())];
    let attribute_list = attribute_storage.as_mut_ptr() as *mut core::ffi::c_void;

    if unsafe { InitializeProcThreadAttributeList(attribute_list, 2, 0, &mut attribute_size) } == 0
    {
        return Err(SpawnProcessError::before_process(io::Error::last_os_error()));
    }

    struct AttributeGuard(*mut core::ffi::c_void);

    impl Drop for AttributeGuard {
        fn drop(&mut self) {
            unsafe {
                DeleteProcThreadAttributeList(self.0);
            }
        }
    }

    let _attribute_guard = AttributeGuard(attribute_list);
    let job_handle = job.raw();
    let inherited_handles = [child_stdin.raw(), child_stdout.raw(), child_stderr.raw()];

    if unsafe {
        UpdateProcThreadAttribute(
            attribute_list,
            0,
            PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
            &job_handle as *const _ as *const core::ffi::c_void,
            size_of::<HANDLE>(),
            null_mut(),
            null(),
        )
    } == 0
    {
        return Err(SpawnProcessError::before_process(io::Error::last_os_error()));
    }

    if unsafe {
        UpdateProcThreadAttribute(
            attribute_list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            inherited_handles.as_ptr() as *const core::ffi::c_void,
            size_of::<[HANDLE; 3]>(),
            null_mut(),
            null(),
        )
    } == 0
    {
        return Err(SpawnProcessError::before_process(io::Error::last_os_error()));
    }

    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = child_stdin.raw();
    startup.StartupInfo.hStdOutput = child_stdout.raw();
    startup.StartupInfo.hStdError = child_stderr.raw();
    startup.lpAttributeList = attribute_list;

    let (application, mut command_line) =
        build_windows_command_line(path, args).map_err(SpawnProcessError::before_process)?;

    let environment = windows_environment_block();
    let mut process_info: PROCESS_INFORMATION = unsafe { zeroed() };
    if unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            environment.as_ptr() as *const core::ffi::c_void,
            null(),
            &startup as *const STARTUPINFOEXW as *const STARTUPINFOW,
            &mut process_info,
        )
    } == 0
    {
        return Err(SpawnProcessError::before_process(io::Error::last_os_error()));
    }

    fn retain_partial_process(
        process: Owned,
        primary_thread: Owned,
        job: Owned,
        leader_may_be_outside_job: bool,
        parent_stdin: Owned,
        parent_stdout: Owned,
        parent_stderr: Owned,
        pid: u32,
    ) -> (WorkerProcess, ProcessContainment) {
        let process_handle = process.into_raw();
        let primary_thread_handle = primary_thread.into_raw();
        let containment = ProcessContainment {
            job: job.into_raw(),
            leader_may_be_outside_job,
            #[cfg(test)]
            fail_termination_for_test: AtomicBool::new(false),
            #[cfg(test)]
            tree_active_for_test: AtomicBool::new(false),
        };
        let stdin = unsafe { File::from_raw_handle(parent_stdin.into_raw() as RawHandle) };
        let stdout = unsafe { File::from_raw_handle(parent_stdout.into_raw() as RawHandle) };
        let stderr = unsafe { File::from_raw_handle(parent_stderr.into_raw() as RawHandle) };
        (
            WorkerProcess {
                process_handle,
                primary_thread_handle,
                pid,
                stdin: Some(Box::new(stdin)),
                stdout: Some(Box::new(stdout)),
                stderr: Some(Box::new(stderr)),
                #[cfg(test)]
                reap_unconfirmed_for_test: false,
            },
            containment,
        )
    }

    let process = Owned::from_created(process_info.hProcess);
    let primary_thread = Owned::from_created(process_info.hThread);
    drop(child_stdin);
    drop(child_stdout);
    drop(child_stderr);

    let mut in_job = 0;
    let membership_result = if fault == Some(WindowsSpawnFault::JobMembership) {
        0
    } else {
        unsafe { IsProcessInJob(process.raw(), job.raw(), &mut in_job) }
    };
    let membership_error = if fault == Some(WindowsSpawnFault::JobMembership) {
        Some(io::Error::other("injected IsProcessInJob failure"))
    } else if membership_result == 0 {
        Some(io::Error::last_os_error())
    } else if in_job == 0 {
        Some(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Worker was not verified in Job Object before ResumeThread",
        ))
    } else {
        None
    };
    if let Some(error) = membership_error {
        // Preserve the suspended process, thread, Job and parent pipe handles.
        // Supervisor quarantine performs bounded termination/reap/quiescence.
        let owner = retain_partial_process(
            process,
            primary_thread,
            job,
            true,
            parent_stdin,
            parent_stdout,
            parent_stderr,
            process_info.dwProcessId,
        );
        return Err(SpawnProcessError::with_process_owner(error, owner));
    }

    let previous_suspend_count = if fault == Some(WindowsSpawnFault::ResumeThread) {
        u32::MAX
    } else {
        unsafe { ResumeThread(primary_thread.raw()) }
    };
    if previous_suspend_count != 1 {
        let error = if previous_suspend_count == u32::MAX {
            io::Error::last_os_error()
        } else {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Worker primary thread was not suspended exactly once",
            )
        };
        let owner = retain_partial_process(
            process,
            primary_thread,
            job,
            false,
            parent_stdin,
            parent_stdout,
            parent_stderr,
            process_info.dwProcessId,
        );
        return Err(SpawnProcessError::with_process_owner(error, owner));
    }

    drop(primary_thread);

    let process_handle = process.into_raw();
    let containment = ProcessContainment {
        job: job.into_raw(),
        leader_may_be_outside_job: false,
        #[cfg(test)]
        fail_termination_for_test: AtomicBool::new(false),
        #[cfg(test)]
        tree_active_for_test: AtomicBool::new(false),
    };
    let stdin = unsafe { File::from_raw_handle(parent_stdin.into_raw() as RawHandle) };
    let stdout = unsafe { File::from_raw_handle(parent_stdout.into_raw() as RawHandle) };
    let stderr = unsafe { File::from_raw_handle(parent_stderr.into_raw() as RawHandle) };

    Ok((
        WorkerProcess {
            process_handle,
            primary_thread_handle: null_mut(),
            pid: process_info.dwProcessId,
            stdin: Some(Box::new(stdin)),
            stdout: Some(Box::new(stdout)),
            stderr: Some(Box::new(stderr)),
            #[cfg(test)]
            reap_unconfirmed_for_test: false,
        },
        containment,
    ))
}

/// Verify a supplied identity against the current kernel process record and
/// the executable image currently mapped by that process. A PID match alone is
/// deliberately insufficient because the PID may have been reused.
pub(crate) fn verify_process_identity(identity: &ProcessIdentity) -> io::Result<bool> {
    if identity.pid == 0 || identity.start_token == 0 || identity.executable_sha256.len() != 64 {
        return Ok(false);
    }
    #[cfg(target_os = "linux")]
    {
        // Pin the kernel process object before inspecting /proc. A PID-only
        // sequence of reads is vulnerable to exit/reuse between stat and exe.
        // If pidfd_open is unavailable or the process exits at any point,
        // admission fails closed rather than falling back to PID-only checks.
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

        let pidfd_raw = unsafe {
            libc::syscall(
                libc::SYS_pidfd_open,
                identity.pid as libc::pid_t,
                0u32,
            ) as libc::c_int
        };
        if pidfd_raw < 0 {
            return Ok(false);
        }
        let pidfd = unsafe { OwnedFd::from_raw_fd(pidfd_raw) };

        fn pidfd_is_live(fd: std::os::fd::RawFd) -> io::Result<bool> {
            let mut descriptor = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let result = unsafe { libc::poll(&mut descriptor, 1, 0) };
            if result < 0 {
                return Err(SpawnProcessError::before_process(io::Error::last_os_error()));
            }
            Ok(result == 0 && descriptor.revents == 0)
        }

        if !pidfd_is_live(pidfd.as_raw_fd())? {
            return Ok(false);
        }
        if linux_process_start_token(identity.pid)? != identity.start_token {
            return Ok(false);
        }

        // Opening /proc/<pid>/exe pins the executable file object; hash the
        // opened handle rather than reopening a pathname after inspection.
        let image_path = PathBuf::from(format!("/proc/{}/exe", identity.pid));
        let mut image = File::open(image_path)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let count = image.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        let executable_sha256 = format!("{:x}", hasher.finalize());

        // Re-check the pinned process and its start token after hashing. A
        // process exit/reap/PID reuse during inspection is rejected.
        if !pidfd_is_live(pidfd.as_raw_fd())?
            || linux_process_start_token(identity.pid)? != identity.start_token
        {
            return Ok(false);
        }
        Ok(executable_sha256.eq_ignore_ascii_case(&identity.executable_sha256))
    }

    #[cfg(windows)]
    unsafe {
        use std::mem::zeroed;
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
        use windows_sys::Win32::System::Threading::{
            GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };

        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, identity.pid);
        if handle.is_null() {
            return Ok(false);
        }
        struct ProcessHandle(HANDLE);
        impl Drop for ProcessHandle {
            fn drop(&mut self) {
                unsafe { CloseHandle(self.0) };
            }
        }
        let process = ProcessHandle(handle);
        let mut creation: FILETIME = zeroed();
        let mut exit: FILETIME = zeroed();
        let mut kernel: FILETIME = zeroed();
        let mut user: FILETIME = zeroed();
        if GetProcessTimes(
            process.0,
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        ) == 0
        {
            return Ok(false);
        }
        let start_token =
            ((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64;
        if start_token != identity.start_token {
            return Ok(false);
        }
        let mut image = vec![0u16; 32_768];
        let mut image_len = image.len() as u32;
        if QueryFullProcessImageNameW(
            process.0,
            0,
            image.as_mut_ptr(),
            &mut image_len,
        ) == 0
        {
            return Ok(false);
        }
        let image_path = PathBuf::from(std::ffi::OsString::from_wide(
            &image[..image_len as usize],
        ));
        let executable_sha256 = sha256_file(&image_path)?;
        Ok(executable_sha256.eq_ignore_ascii_case(&identity.executable_sha256))
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    {
        Ok(false)
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn verify_process_start_token(identity: &ProcessIdentity) -> io::Result<bool> {
    if identity.pid == 0 || identity.start_token == 0 {
        return Ok(false);
    }
    Ok(linux_process_start_token(identity.pid)? == identity.start_token)
}

#[cfg(windows)]
pub(crate) fn verify_process_start_token(identity: &ProcessIdentity) -> io::Result<bool> {
    use std::mem::zeroed;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, identity.pid) };
    if handle.is_null() {
        return Ok(false);
    }
    let mut creation: FILETIME = unsafe { zeroed() };
    let mut exit: FILETIME = unsafe { zeroed() };
    let mut kernel: FILETIME = unsafe { zeroed() };
    let mut user: FILETIME = unsafe { zeroed() };
    let queried = unsafe {
        GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)
    };
    unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
    if queried == 0 {
        return Ok(false);
    }
    let start_token =
        ((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64;
    Ok(start_token == identity.start_token)
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn verify_process_start_token(_: &ProcessIdentity) -> io::Result<bool> {
    Ok(false)
}

#[cfg(target_os = "linux")]
fn linux_process_start_token(pid: u32) -> io::Result<u64> {
    let path = format!("/proc/{pid}/stat");
    let stat = std::fs::read_to_string(path)?;
    let close = stat.rfind(')').ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "malformed Linux process stat record")
    })?;
    let recorded_pid = stat[..stat.find(' ').unwrap_or(0)]
        .parse::<u32>()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid PID in process stat"))?;
    if recorded_pid != pid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Linux process stat PID changed during identity capture",
        ));
    }
    // Fields after comm start at field 3 (state); starttime is field 22,
    // therefore the zero-based index in this suffix is 19.
    let fields: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    let start_token = fields
        .get(19)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing process start time"))?
        .parse::<u64>()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid process start time"))?;
    if start_token == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Linux process start time is zero",
        ));
    }
    Ok(start_token)
}

#[cfg(windows)]
fn build_windows_command_line(path: &Path, args: &[OsString]) -> io::Result<(Vec<u16>, Vec<u16>)> {
    use std::os::windows::ffi::OsStrExt;

    const MAX_COMMAND_LINE_UNITS: usize = 32_767;

    let mut application: Vec<u16> = path.as_os_str().encode_wide().collect();
    if application.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "worker application path contains an embedded NUL",
        ));
    }

    let mut command_line = Vec::new();
    append_windows_arg(&mut command_line, path.as_os_str());
    for arg in args {
        if arg.encode_wide().any(|unit| unit == 0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "worker argument contains an embedded NUL",
            ));
        }
        command_line.push(32);
        append_windows_arg(&mut command_line, arg);
    }

    // CreateProcessW's command line limit includes its terminating NUL.
    if command_line.len() >= MAX_COMMAND_LINE_UNITS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "worker command line exceeds the Windows 32767 UTF-16 unit limit",
        ));
    }

    application.push(0);
    command_line.push(0);
    Ok((application, command_line))
}

#[cfg(windows)]
fn append_windows_arg(out: &mut Vec<u16>, arg: &std::ffi::OsStr) {
    use std::os::windows::ffi::OsStrExt;

    let wide: Vec<u16> = arg.encode_wide().collect();
    if !wide.is_empty() && !wide.contains(&32) && !wide.contains(&9) && !wide.contains(&34) {
        out.extend(wide);
        return;
    }

    out.push(34);
    let mut backslashes = 0usize;

    for character in wide {
        if character == 92 {
            backslashes += 1;
        } else if character == 34 {
            out.extend(std::iter::repeat_n(92u16, backslashes * 2 + 1));
            out.push(34);
            backslashes = 0;
        } else {
            out.extend(std::iter::repeat_n(92u16, backslashes));
            backslashes = 0;
            out.push(character);
        }
    }

    out.extend(std::iter::repeat_n(92u16, backslashes * 2));
    out.push(34);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_environment_uses_only_the_explicit_allowlist() {
        let secret_key = OsString::from(format!(
            "AVIC_SUPERVISOR_TEST_SECRET_{}",
            std::process::id()
        ));
        std::env::set_var(&secret_key, "must-not-reach-worker");

        let environment = safe_environment();
        assert!(
            !environment.iter().any(|(key, _)| key == &secret_key),
            "unapproved parent environment variable leaked into Worker environment"
        );

        std::env::remove_var(secret_key);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pidfd_identity_verification_accepts_current_process_and_rejects_mismatch() {
        let pid = std::process::id();
        let start_token = linux_process_start_token(pid).expect("current process stat");
        let executable_sha256 = sha256_file(Path::new("/proc/self/exe"))
            .expect("current executable hash");
        let identity = ProcessIdentity {
            pid,
            start_token,
            executable_sha256: executable_sha256.clone(),
        };
        assert!(verify_process_identity(&identity).expect("pidfd verification"));

        let mut wrong_hash = identity.clone();
        wrong_hash.executable_sha256 = "0".repeat(64);
        assert!(!verify_process_identity(&wrong_hash).expect("wrong hash check"));

        let mut wrong_start = identity;
        wrong_start.start_token = wrong_start.start_token.saturating_add(1);
        assert!(!verify_process_identity(&wrong_start).expect("wrong start token check"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wait_until_returns_at_deadline_and_can_later_confirm_reap() {
        use std::ffi::OsString;
        use std::time::{Duration, Instant};

        let (mut child, containment) = WorkerProcess::spawn(
            Path::new("/bin/sh"),
            &[OsString::from("-c"), OsString::from("sleep 60")],
        )
        .expect("spawn bounded-wait fixture");

        let first_deadline = Instant::now() + Duration::from_millis(30);
        assert!(
            child.wait_until(first_deadline).expect("bounded wait").is_none(),
            "live process must not be reported reaped"
        );

        containment.terminate_tree().expect("terminate fixture");
        let reap_deadline = Instant::now() + Duration::from_secs(2);
        assert!(
            child.wait_until(reap_deadline).expect("reap after termination").is_some(),
            "terminated leader must be observed before the reap deadline"
        );
        child.release_process_handle_after_exit();
        assert!(
            containment
                .wait_for_tree_exit_until(Instant::now() + Duration::from_secs(2))
                .expect("containment quiescence"),
            "containment must be quiescent before release"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn process_group_termination_kills_worker_descendants() {
        use std::ffi::OsString;
        use std::thread;
        use std::time::{Duration, Instant};

        let pid_file = std::env::temp_dir().join(format!(
            "avic-supervisor-grandchild-{}-{}.pid",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        // The leader exits immediately, leaving a descendant in the same
        // process group. STOP must still terminate that descendant before
        // the Supervisor releases its retained containment handle.
        let script = format!("sleep 60 & echo $! > '{}' ; exit 0", pid_file.display());
        let (mut child, containment) = WorkerProcess::spawn(
            Path::new("/bin/sh"),
            &[OsString::from("-c"), OsString::from(script)],
        )
        .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let grandchild_pid = loop {
            if let Ok(contents) = std::fs::read_to_string(&pid_file) {
                if let Ok(pid) = contents.trim().parse::<i32>() {
                    break pid;
                }
            }
            assert!(
                Instant::now() < deadline,
                "complete grandchild PID was not written"
            );
            thread::sleep(Duration::from_millis(10));
        };

        let leader_exit = child.wait().unwrap();
        assert_eq!(leader_exit.code, Some(0), "fixture leader must exit before containment cleanup");
        containment.terminate_tree().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        assert!(
            containment.wait_for_tree_exit_until(deadline).unwrap(),
            "process group still had an executing member after SIGKILL"
        );

        let proc_stat = std::fs::read_to_string(format!("/proc/{grandchild_pid}/stat"));
        let terminated = match proc_stat {
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Ok(stat) => stat.rfind(')').and_then(|close| stat[close + 1..].split_whitespace().next()) == Some("Z"),
            Err(_) => false,
        };
        assert!(terminated, "grandchild process {grandchild_pid} is still executing");
        drop(containment);

        let _ = std::fs::remove_file(pid_file);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn process_group_quiescence_timeout_is_bounded_and_recoverable() {
        use std::ffi::OsString;
        use std::time::{Duration, Instant};

        let (mut child, containment) = WorkerProcess::spawn(
            Path::new("/bin/sleep"),
            &[OsString::from("60")],
        )
        .unwrap();

        assert!(
            !containment
                .wait_for_tree_exit_until(Instant::now() + Duration::from_millis(40))
                .unwrap(),
            "live process group must not be reported quiescent"
        );
        containment.terminate_tree().unwrap();
        assert!(
            containment
                .wait_for_tree_exit_until(Instant::now() + Duration::from_secs(3))
                .unwrap(),
            "terminated process group did not become quiescent"
        );
        let _ = child.wait().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_worker_is_job_assigned_before_execution_and_killed_on_close() {
        use std::ffi::OsString;

        let executable = Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
        let (mut child, containment) = WorkerProcess::spawn(
            executable,
            &[
                OsString::from("-NoProfile"),
                OsString::from("-Command"),
                OsString::from("while ($true) { [System.Threading.Thread]::Sleep(1000) }"),
            ],
        )
        .unwrap();

        assert!(child.try_wait().unwrap().is_none());
        drop(containment);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Worker survived Job close"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn executable_verification_accepts_matching_digest_and_canonicalizes_path() {
        let executable = std::env::current_exe().unwrap();
        let digest = sha256_file(&executable).unwrap();
        let verified = VerifiedExecutable::verify(&executable, &digest).unwrap();
        assert!(verified.path().is_absolute());
        assert!(verified.path().is_file());
    }

    #[test]
    fn executable_verification_rejects_mismatch_and_malformed_digest() {
        let executable = std::env::current_exe().unwrap();
        assert_eq!(
            VerifiedExecutable::verify(&executable, &"0".repeat(64))
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            VerifiedExecutable::verify(&executable, "not-a-sha256")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_terminate_job_kills_worker_descendants() {
        use std::ffi::OsString;
        use std::thread;
        use std::time::{Duration, Instant};
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };

        let executable = Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
        let pid_file = std::env::temp_dir().join(format!(
            "avic-supervisor-grandchild-{}-{}.pid",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let pid_file_text = pid_file.to_string_lossy().replace(char::from(39), "''");
        let executable_text = executable.to_string_lossy().replace(char::from(39), "''");
        let script = format!(
            r#"$ErrorActionPreference = 'Stop'; [System.IO.File]::WriteAllText('{pid_file_text}', 'starting'); $psi = [System.Diagnostics.ProcessStartInfo]::new(); $psi.FileName = '{executable_text}'; $psi.Arguments = '-NoProfile -Command Start-Sleep -Seconds 60'; $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true; $child = [System.Diagnostics.Process]::Start($psi); [System.IO.File]::WriteAllText('{pid_file_text}', $child.Id.ToString()); while ($true) {{ Start-Sleep -Seconds 1 }}"#
        );

        let (mut worker, containment) = WorkerProcess::spawn(
            executable,
            &[
                OsString::from("-NoProfile"),
                OsString::from("-Command"),
                OsString::from(script),
            ],
        )
        .unwrap();

        // PowerShell startup plus nested process creation is slow on loaded Windows CI.
        // Keep the test bounded, but do not mistake runner scheduling delay for a
        // Job Object containment regression.
        let start_deadline = Instant::now() + Duration::from_secs(15);
        let grandchild_pid = loop {
            if let Ok(contents) = std::fs::read_to_string(&pid_file) {
                if let Ok(pid) = contents.trim().parse::<u32>() {
                    break pid;
                }
            }
            if let Some(exit) = worker.try_wait().unwrap() {
                let mut stderr = String::new();
                if let Some(mut pipe) = worker.take_stderr() {
                    let _ = pipe.read_to_string(&mut stderr);
                }
                let marker =
                    std::fs::read_to_string(&pid_file).unwrap_or_else(|_| "<missing>".to_owned());
                panic!(
                    "Worker exited before creating grandchild PID ({exit:?}); marker: {marker}; stderr: {stderr}"
                );
            }
            if Instant::now() >= start_deadline {
                drop(containment);
                let _ = worker.wait();
                let mut stderr = String::new();
                if let Some(mut pipe) = worker.take_stderr() {
                    let _ = pipe.read_to_string(&mut stderr);
                }
                let marker =
                    std::fs::read_to_string(&pid_file).unwrap_or_else(|_| "<missing>".to_owned());
                panic!(
                    "Worker did not create grandchild PID before deadline; marker: {marker}; stderr: {stderr}"
                );
            }
            thread::sleep(Duration::from_millis(10));
        };

        let grandchild = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, grandchild_pid) };
        assert!(
            !grandchild.is_null(),
            "could not open Worker descendant process: {}",
            io::Error::last_os_error()
        );
        assert_eq!(
            unsafe { WaitForSingleObject(grandchild, 0) },
            WAIT_TIMEOUT,
            "grandchild exited before Job Object close"
        );
        assert!(worker.try_wait().unwrap().is_none());
        assert!(
            !containment
                .wait_for_tree_exit_until(Instant::now() + Duration::from_millis(40))
                .unwrap(),
            "live Windows Job must not be reported quiescent"
        );

        containment.terminate_tree().unwrap();

        let worker_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if worker.try_wait().unwrap().is_some() {
                break;
            }
            assert!(
                Instant::now() < worker_deadline,
                "Worker survived TerminateJobObject"
            );
            thread::sleep(Duration::from_millis(20));
        }
        worker.release_process_handle_after_exit();

        let descendant_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match unsafe { WaitForSingleObject(grandchild, 0) } {
                WAIT_OBJECT_0 => break,
                WAIT_TIMEOUT => assert!(
                    Instant::now() < descendant_deadline,
                    "Worker descendant survived TerminateJobObject"
                ),
                _ => panic!(
                    "WaitForSingleObject on Worker descendant failed: {}",
                    io::Error::last_os_error()
                ),
            }
            thread::sleep(Duration::from_millis(20));
        }

        // ActiveProcesses is decremented after references to terminated
        // process objects are released; close the test's descendant handle
        // before checking Job accounting.
        unsafe {
            CloseHandle(grandchild);
        }
        assert!(
            containment.wait_for_tree_exit_until(Instant::now() + Duration::from_secs(5)).unwrap(),
            "Windows Job Object still has active processes after all process handles closed"
        );
        drop(containment);
        let _ = std::fs::remove_file(pid_file);
    }

    #[cfg(windows)]
    #[test]
    fn windows_command_line_rejects_nul_and_overflow() {
        use std::os::windows::ffi::OsStringExt;

        let executable = Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
        let embedded_nul = OsString::from_wide(&[65, 0, 66]);
        assert_eq!(
            build_windows_command_line(executable, &[embedded_nul])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );

        let oversized = OsString::from("x".repeat(32_767));
        assert_eq!(
            build_windows_command_line(executable, &[oversized])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_command_line_arguments_follow_windows_quoting_rules() {
        use std::ffi::OsStr;

        fn encode(value: &str) -> String {
            let mut wide = Vec::new();
            append_windows_arg(&mut wide, OsStr::new(value));
            String::from_utf16(&wide).unwrap()
        }

        assert_eq!(encode("plain"), "plain");
        assert_eq!(
            encode("C:\\Program Files\\AVIC\\worker.exe"),
            "\"C:\\Program Files\\AVIC\\worker.exe\""
        );
        assert_eq!(encode(""), "\"\"");
        assert_eq!(encode("a\"b"), "\"a\\\"b\"");
        assert_eq!(
            encode("C:\\path with spaces\\"),
            "\"C:\\path with spaces\\\\\""
        );
    }
}

//! OS process containment and executable integrity checks for native workers.
//!
//! This module deliberately contains no protocol-specific behavior.

use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedExecutable {
    canonical_path: PathBuf,
}

impl VerifiedExecutable {
    /// Canonicalize and hash an executable before it is allowed to spawn.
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
        let actual = sha256_file(&canonical_path)?;
        if !actual.eq_ignore_ascii_case(expected_sha256) {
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

/// Owns the OS containment boundary for one Worker process tree.
pub(crate) struct ProcessContainment {
    #[cfg(unix)]
    process_group_id: i32,
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
}

impl ProcessContainment {
    /// Configure containment properties that must be present before exec.
    pub(crate) fn configure_command(command: &mut Command) {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            let _ = command;
        }
    }

    /// Attach a newly spawned child to its containment boundary.
    pub(crate) fn attach(child: &mut Child) -> io::Result<Self> {
        #[cfg(unix)]
        {
            // process_group(0) makes the child PID its process-group ID before
            // the executable starts, so descendants inherit the group unless
            // they deliberately escape it. Linux cgroup v2 is a later hardening
            // layer; process groups alone are not a security sandbox.
            Ok(Self {
                process_group_id: child.id() as i32,
            })
        }
        #[cfg(windows)]
        {
            use std::mem::{size_of, zeroed};
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
            use windows_sys::Win32::System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            };

            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let configured = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &mut limits as *mut _ as *mut core::ffi::c_void,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if configured == 0 {
                    let error = io::Error::last_os_error();
                    CloseHandle(job);
                    return Err(error);
                }
                let process = child.as_raw_handle() as HANDLE;
                if AssignProcessToJobObject(job, process) == 0 {
                    let error = io::Error::last_os_error();
                    CloseHandle(job);
                    return Err(error);
                }
                Ok(Self { job })
            }
        }
    }

    /// Terminate the entire assigned process tree, not only the direct child.
    pub(crate) fn terminate(&self, child: &mut Child) -> io::Result<()> {
        #[cfg(unix)]
        {
            let result = unsafe { libc::kill(-self.process_group_id, libc::SIGKILL) };
            if result == 0 {
                Ok(())
            } else {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::ESRCH) {
                    // The process group has already exited; reap the leader.
                    let _ = child.try_wait()?;
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
        #[cfg(windows)]
        {
            let _ = child;
            // The caller immediately drops this containment object. Closing
            // the last Job Object handle applies KILL_ON_JOB_CLOSE to every
            // remaining member, including descendants after the leader exits.
            Ok(())
        }
    }
}

impl Drop for ProcessContainment {
    fn drop(&mut self) {
        // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE guarantees any remaining members
        // are terminated when the last owning handle is closed.
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.job);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn process_group_termination_kills_worker_descendants() {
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
        let mut command = std::process::Command::new("sh");
        command.arg("-c").arg(format!(
            "sleep 60 & echo $! > '{}' ; wait",
            pid_file.display()
        ));
        ProcessContainment::configure_command(&mut command);
        let mut child = command.spawn().unwrap();
        let containment = ProcessContainment::attach(&mut child).unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while !pid_file.exists() {
            assert!(Instant::now() < deadline, "grandchild PID was not written");
            thread::sleep(Duration::from_millis(10));
        }
        let grandchild_pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();

        containment.terminate(&mut child).unwrap();
        drop(containment);
        let _ = child.wait();

        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let proc_stat = std::fs::read_to_string(format!("/proc/{grandchild_pid}/stat"));
            let terminated = match proc_stat {
                Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                Ok(stat) => stat.split_whitespace().nth(2) == Some("Z"),
                Err(_) => false,
            };
            if terminated {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "grandchild process {grandchild_pid} survived process-group termination"
            );
            thread::sleep(Duration::from_millis(20));
        }
        let _ = std::fs::remove_file(pid_file);
    }

    #[cfg(windows)]
    #[test]
    fn windows_worker_is_assigned_to_kill_on_close_job_object() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{BOOL, HANDLE};
        use windows_sys::Win32::System::JobObjects::IsProcessInJob;

        let mut command = std::process::Command::new("powershell.exe");
        command
            .args([
                "-NoProfile",
                "-Command",
                "while ($true) { [System.Threading.Thread]::Sleep(1000) }",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        ProcessContainment::configure_command(&mut command);
        let mut child = command.spawn().unwrap();
        let containment = ProcessContainment::attach(&mut child).unwrap();

        let mut in_job: BOOL = 0;
        let result = unsafe {
            IsProcessInJob(
                child.as_raw_handle() as HANDLE,
                containment.job,
                &mut in_job,
            )
        };
        assert_ne!(result, 0, "IsProcessInJob failed");
        assert_ne!(
            in_job, 0,
            "Worker process was not assigned to its Job Object"
        );

        // Closing the last job handle must terminate the process. Windows does
        // not promise a particular exit code for KILL_ON_JOB_CLOSE, so assert
        // bounded process exit rather than assuming a non-zero status.
        assert!(
            child.try_wait().unwrap().is_none(),
            "Worker exited before the Job Object was closed"
        );
        drop(containment);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Worker survived closing the last KILL_ON_JOB_CLOSE Job Object handle"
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
}

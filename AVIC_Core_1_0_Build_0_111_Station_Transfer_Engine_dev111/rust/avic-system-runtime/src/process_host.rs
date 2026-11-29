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
    sha256: String,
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
        Ok(Self {
            canonical_path,
            sha256: actual,
        })
    }

    pub fn path(&self) -> &Path {
        &self.canonical_path
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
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
                CreateJobObjectW, SetInformationJobObject,
                JobObjectExtendedLimitInformation,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            };
            use windows_sys::Win32::System::Threading::AssignProcessToJobObject;

            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
                limits.BasicLimitInformation.LimitFlags =
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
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
            let result = unsafe {
                windows_sys::Win32::System::JobObjects::TerminateJobObject(self.job, 1)
            };
            if result == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessContainment {
    fn drop(&mut self) {
        // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE guarantees any remaining members
        // are terminated when the last owning handle is closed.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.job);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_verification_accepts_matching_digest_and_canonicalizes_path() {
        let executable = std::env::current_exe().unwrap();
        let digest = sha256_file(&executable).unwrap();
        let verified = VerifiedExecutable::verify(&executable, &digest).unwrap();
        assert!(verified.path().is_absolute());
        assert_eq!(verified.sha256(), digest);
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

//! Linux OS peer attestation primitives for the protected credential bootstrap.
//!
//! This module does not read protocol payloads or provision credentials. Call
//! `attest_unix_peer` immediately after accept and before any read. The caller
//! must still enforce the bootstrap framing/deadline and atomic provision path.

#![cfg(target_os = "linux")]

use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinuxPeerIdentity {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
    /// Linux /proc/<pid>/stat field 22 (clock ticks since boot).
    pub process_start_ticks: u64,
    pub executable_sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinuxPeerAllowlist {
    pub uid: u32,
    pub gid: u32,
    pub executable_sha256: [u8; 32],
}

impl LinuxPeerAllowlist {
    pub fn validate(&self) -> io::Result<()> {
        if self.executable_sha256.iter().all(|byte| *byte == 0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bootstrap executable digest must not be zero",
            ));
        }
        Ok(())
    }
}

/// Read SO_PEERCRED from the accepted socket. This must happen before the
/// caller reads even the bootstrap protocol header.
fn socket_peer_credentials(fd: RawFd) -> io::Result<(u32, u32, u32)> {
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut credentials as *mut _ as *mut libc::c_void,
            &mut length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if length as usize != std::mem::size_of::<libc::ucred>() || credentials.pid <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bootstrap peer credentials are incomplete",
        ));
    }
    Ok((credentials.pid as u32, credentials.uid, credentials.gid))
}

/// Parse field 22 robustly when the parenthesized comm contains spaces or ')'.
fn parse_process_start_ticks(stat_line: &str) -> io::Result<u64> {
    let close = stat_line.rfind(')').ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "malformed proc stat comm field")
    })?;
    let fields: Vec<&str> = stat_line[close + 1..].split_whitespace().collect();
    // The suffix starts with field 3 (state); starttime is field 22.
    let value = fields.get(19).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "proc stat lacks starttime field")
    })?;
    value.parse::<u64>().map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, "proc stat starttime is invalid")
    })
}

fn process_start_ticks(pid: u32) -> io::Result<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    parse_process_start_ticks(&stat)
}

fn executable_sha256(pid: u32) -> io::Result<[u8; 32]> {
    // Open the kernel-provided procfs executable link once, then hash that
    // opened object. Do not resolve a caller-supplied executable pathname.
    let mut executable = File::open(format!("/proc/{pid}/exe"))?;
    if !executable.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bootstrap peer executable is not a regular file",
        ));
    }
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        let count = executable.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(digest.finalize().into())
}

fn ensure_pidfd_alive(pidfd: RawFd) -> io::Result<()> {
    let mut descriptor = libc::pollfd {
        fd: pidfd,
        events: libc::POLLIN,
        revents: 0,
    };
    let result = unsafe { libc::poll(&mut descriptor, 1, 0) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    if result != 0
        && descriptor.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bootstrap peer exited during identity attestation",
        ));
    }
    Ok(())
}

struct PidFd(RawFd);

impl Drop for PidFd {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.0);
        }
    }
}

/// Attest the connected Linux peer before reading any bootstrap bytes.
///
/// A pidfd pins the kernel process identity while /proc starttime and the
/// executable object are inspected. The starttime is sampled on both sides of
/// executable hashing to reject PID reuse/races. The executable digest is
/// compared against a deployment-pinned allowlist; UID/GID alone is not enough.
pub fn attest_unix_peer(
    stream: &UnixStream,
    allowlist: &LinuxPeerAllowlist,
) -> io::Result<LinuxPeerIdentity> {
    allowlist.validate()?;
    let (pid, uid, gid) = socket_peer_credentials(stream.as_raw_fd())?;
    if uid != allowlist.uid || gid != allowlist.gid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bootstrap peer UID/GID is not allowlisted",
        ));
    }

    // SO_PEERPIDFD (Linux 6.5+) returns a pidfd for the exact process that
    // established this socket. pidfd_open(SO_PEERCRED.pid) is insufficient:
    // that PID could have been reused between getsockopt and pidfd_open.
    const SO_PEERPIDFD: libc::c_int = 77;
    let mut pidfd_raw: libc::c_int = -1;
    let mut pidfd_length = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    let pidfd_result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            SO_PEERPIDFD,
            &mut pidfd_raw as *mut _ as *mut libc::c_void,
            &mut pidfd_length,
        )
    };
    if pidfd_result != 0
        || pidfd_length as usize != std::mem::size_of::<libc::c_int>()
        || pidfd_raw < 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "kernel cannot provide an exact SO_PEERPIDFD identity; bootstrap is unavailable",
        ));
    }
    let pidfd = PidFd(pidfd_raw);
    let fdinfo = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", pidfd.0))?;
    let pinned_pid = fdinfo
        .lines()
        .find_map(|line| line.strip_prefix("Pid:\\t"))
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or_else(|| io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cannot verify SO_PEERPIDFD process identity",
        ))?;
    if pinned_pid != pid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "SO_PEERPIDFD does not match SO_PEERCRED PID",
        ));
    }
    let start_before = process_start_ticks(pid)?;
    let digest = executable_sha256(pid)?;
    let start_after = process_start_ticks(pid)?;
    ensure_pidfd_alive(pidfd.0)?;

    if start_before != start_after {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bootstrap peer process identity changed during attestation",
        ));
    }
    if digest != allowlist.executable_sha256 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bootstrap peer executable digest is not allowlisted",
        ));
    }

    Ok(LinuxPeerIdentity {
        pid,
        uid,
        gid,
        process_start_ticks: start_after,
        executable_sha256: digest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn parses_starttime_when_comm_contains_spaces_and_parentheses() {
        let mut suffix = vec!["S"; 20];
        suffix[19] = "987654";
        let line = format!("42 (worker name ) with spaces) {}", suffix.join(" "));
        assert_eq!(parse_process_start_ticks(&line).unwrap(), 987654);
    }

    #[test]
    fn rejects_missing_or_invalid_starttime() {
        assert!(parse_process_start_ticks("42 (worker) S 1 2").is_err());
        let mut suffix = vec!["S"; 20];
        suffix[19] = "not-a-number";
        let line = format!("42 (worker) {}", suffix.join(" "));
        assert!(parse_process_start_ticks(&line).is_err());
    }

    #[test]
    fn attests_current_process_peer_before_payload() {
        let (server, _client) = UnixStream::pair().unwrap();
        let executable = executable_sha256(std::process::id()).unwrap();
        let allowlist = LinuxPeerAllowlist {
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
            executable_sha256: executable,
        };
        let identity = attest_unix_peer(&server, &allowlist).unwrap();
        assert_eq!(identity.pid, std::process::id());
        assert_eq!(identity.process_start_ticks, process_start_ticks(identity.pid).unwrap());
        assert_eq!(identity.executable_sha256, executable);
    }

    #[test]
    fn rejects_wrong_executable_digest() {
        let (server, _client) = UnixStream::pair().unwrap();
        let allowlist = LinuxPeerAllowlist {
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
            executable_sha256: [0xA5; 32],
        };
        assert_eq!(
            attest_unix_peer(&server, &allowlist).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn rejects_zero_digest_allowlist() {
        let allowlist = LinuxPeerAllowlist {
            uid: 0,
            gid: 0,
            executable_sha256: [0; 32],
        };
        assert_eq!(allowlist.validate().unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
}

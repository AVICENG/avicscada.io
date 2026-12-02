//! Linux OS peer attestation primitives for the protected credential bootstrap.
//!
//! This module authenticates the exact Linux UDS peer before payload reads,
//! then executes the bounded challenge/decode/atomic-admission bootstrap flow
//! under one absolute deadline. It does not decrypt SecretStore material.

#![cfg(target_os = "linux")]

use crate::credential_bootstrap_protocol::{
    decode_credential_bootstrap_batch, BootstrapChallenge, BootstrapExpectedScope,
    MAX_BOOTSTRAP_FRAME_BYTES,
};
use crate::station_control_handshake::StationControlAdmission;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{Shutdown, UnixListener, UnixStream};
use std::path::{Component, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const MAX_BOOTSTRAP_CONNECTIONS: usize = 4;
const MAX_REJECTED_BOOTSTRAP_PEERS: usize = 64;
const MAX_PEER_EXECUTABLE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinuxPeerIdentity {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
    /// Linux /proc/<pid>/stat field 22 (clock ticks since boot).
    pub process_start_ticks: u64,
    pub executable_sha256: [u8; 32],
    pub executable_device: u64,
    pub executable_inode: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootstrapApplyReceipt {
    pub peer: LinuxPeerIdentity,
    pub transaction_id: [u8; 16],
    pub station_id: String,
    pub artifact_id: String,
    pub supervisor_epoch: u64,
    pub artifact_generation: u64,
    pub credential_count: usize,
}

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

fn open_peer_executable(pid: u32) -> io::Result<File> {
    // Open the kernel-provided procfs executable link; never resolve a
    // caller-supplied executable pathname.
    let executable = File::open(format!("/proc/{pid}/exe"))?;
    let metadata = executable.metadata()?;
    if !metadata.is_file()
        || metadata.len() == 0
        || metadata.len() > MAX_PEER_EXECUTABLE_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bootstrap peer executable type or size is outside bounds",
        ));
    }
    Ok(executable)
}

fn executable_file_identity(pid: u32) -> io::Result<(u64, u64)> {
    let executable = open_peer_executable(pid)?;
    let metadata = executable.metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

fn executable_sha256(pid: u32) -> io::Result<[u8; 32]> {
    let mut executable = open_peer_executable(pid)?;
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

/// The accepted stream and pidfd remain paired for the entire bootstrap
/// exchange. Holding the pidfd prevents PID reuse from invalidating the
/// attested identity while payload bytes are being received and applied.
pub(crate) struct AttestedBootstrapPeer {
    stream: UnixStream,
    identity: LinuxPeerIdentity,
    pidfd: PidFd,
}

impl AttestedBootstrapPeer {
    pub fn identity(&self) -> &LinuxPeerIdentity {
        &self.identity
    }

    fn ensure_alive(&self) -> io::Result<()> {
        ensure_pidfd_alive(self.pidfd.0)?;
        let pid = self.identity.pid;
        if process_start_ticks(pid)? != self.identity.process_start_ticks
            || executable_file_identity(pid)?
                != (
                    self.identity.executable_device,
                    self.identity.executable_inode,
                )
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bootstrap peer process image changed during the exchange",
            ));
        }
        ensure_pidfd_alive(self.pidfd.0)
    }
}

/// Attest the connected Linux peer before reading any bootstrap bytes.
///
/// SO_PEERPIDFD pins the exact socket peer while /proc starttime and the
/// executable object are inspected. The starttime is sampled on both sides of
/// executable hashing to reject PID reuse/races. The executable digest is
/// compared against a deployment-pinned allowlist; UID/GID alone is not enough.
fn attest_unix_peer(
    stream: UnixStream,
    allowlist: &LinuxPeerAllowlist,
) -> io::Result<AttestedBootstrapPeer> {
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
    if pidfd_result != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "kernel cannot provide an exact SO_PEERPIDFD identity; bootstrap is unavailable",
        ));
    }
    if pidfd_length as usize != std::mem::size_of::<libc::c_int>() || pidfd_raw < 0 {
        if pidfd_raw >= 0 {
            unsafe { libc::close(pidfd_raw) };
        }
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "kernel returned an invalid SO_PEERPIDFD descriptor; bootstrap is unavailable",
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
    let executable_before = executable_file_identity(pid)?;
    let digest = executable_sha256(pid)?;
    let executable_after = executable_file_identity(pid)?;
    let start_after = process_start_ticks(pid)?;
    ensure_pidfd_alive(pidfd.0)?;

    if start_before != start_after || executable_before != executable_after {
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

    Ok(AttestedBootstrapPeer {
        stream,
        identity: LinuxPeerIdentity {
            pid,
            uid,
            gid,
            process_start_ticks: start_after,
            executable_sha256: digest,
            executable_device: executable_after.0,
            executable_inode: executable_after.1,
        },
        pidfd,
    })
}



fn wait_fd_until(fd: RawFd, events: libc::c_short, deadline: Instant) -> io::Result<()> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "credential bootstrap I/O deadline exceeded",
            ));
        }
        let timeout_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        let mut descriptor = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let result = unsafe { libc::poll(&mut descriptor, 1, timeout_ms) };
        if result == 0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "credential bootstrap I/O deadline exceeded",
            ));
        }
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if descriptor.revents & events != 0 {
            return Ok(());
        }
        if descriptor.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "credential bootstrap peer disconnected",
            ));
        }
    }
}

fn read_exact_until(
    stream: &mut UnixStream,
    output: &mut [u8],
    deadline: Instant,
) -> io::Result<()> {
    let mut offset = 0;
    while offset < output.len() {
        wait_fd_until(stream.as_raw_fd(), libc::POLLIN, deadline)?;
        match stream.read(&mut output[offset..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "credential bootstrap peer closed the stream",
                ));
            }
            Ok(count) => offset += count,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::Interrupted =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn write_all_until(
    stream: &mut UnixStream,
    input: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    let mut offset = 0;
    while offset < input.len() {
        wait_fd_until(stream.as_raw_fd(), libc::POLLOUT, deadline)?;
        match stream.write(&input[offset..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "credential bootstrap peer stopped accepting data",
                ));
            }
            Ok(count) => offset += count,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::Interrupted =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn write_length_prefixed_until(
    stream: &mut UnixStream,
    frame: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    let length = u32::try_from(frame.len()).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidInput, "bootstrap frame is too large")
    })?;
    write_all_until(stream, &length.to_be_bytes(), deadline)?;
    write_all_until(stream, frame, deadline)
}

struct ActiveBootstrapConnection<'a>(&'a AtomicUsize);

impl Drop for ActiveBootstrapConnection<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct BootstrapSocketIdentity {
    device: u64,
    inode: u64,
    uid: u32,
    gid: u32,
}

struct BootstrapSocketGuard {
    path: PathBuf,
    identity: BootstrapSocketIdentity,
}

impl Drop for BootstrapSocketGuard {
    fn drop(&mut self) {
        if let Ok(metadata) = std::fs::symlink_metadata(&self.path) {
            if metadata.file_type().is_socket()
                && metadata.dev() == self.identity.device
                && metadata.ino() == self.identity.inode
                && metadata.uid() == self.identity.uid
                && metadata.gid() == self.identity.gid
            {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

/// A dedicated Linux bootstrap listener. It never reads from an accepted
/// stream; callers receive a stream only after full OS peer attestation.
pub struct LinuxCredentialBootstrapListener {
    listener: UnixListener,
    _socket_guard: BootstrapSocketGuard,
    allowlist: LinuxPeerAllowlist,
    active_connections: AtomicUsize,
}

impl LinuxCredentialBootstrapListener {
    /// Bind under a dedicated Host-owned directory. A 0700 directory is
    /// provisioned to 0710 for the authorized peer GID; an existing socket
    /// path is never removed or adopted.
    pub fn bind(
        socket_path: PathBuf,
        host_uid: u32,
        allowlist: LinuxPeerAllowlist,
    ) -> io::Result<Self> {
        allowlist.validate()?;
        if unsafe { libc::geteuid() } != host_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bootstrap socket owner UID must match the current Host process",
            ));
        }
        if !socket_path.is_absolute()
            || socket_path.components().any(|part| matches!(part, Component::ParentDir))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bootstrap UDS path must be absolute without parent traversal",
            ));
        }
        let parent = socket_path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "bootstrap UDS parent is missing")
        })?;
        if std::fs::canonicalize(parent)?.as_path() != parent {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bootstrap UDS parent must be canonical and must not traverse symlinks",
            ));
        }
        let directory = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(parent)?;
        let metadata = directory.metadata()?;
        let path_metadata = std::fs::symlink_metadata(parent)?;
        if !metadata.is_dir()
            || metadata.uid() != host_uid
            || metadata.dev() != path_metadata.dev()
            || metadata.ino() != path_metadata.ino()
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bootstrap UDS parent must be a real Host-owned directory",
            ));
        }
        if metadata.mode() & 0o777 == 0o700 {
            if unsafe { libc::fchown(directory.as_raw_fd(), host_uid, allowlist.gid) } != 0
                || unsafe { libc::fchmod(directory.as_raw_fd(), 0o710) } != 0
            {
                return Err(io::Error::last_os_error());
            }
        } else if metadata.mode() & 0o777 != 0o710 || metadata.gid() != allowlist.gid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bootstrap UDS parent must be mode 0710 and grouped to the peer GID",
            ));
        }
        let secured = directory.metadata()?;
        if secured.uid() != host_uid
            || secured.gid() != allowlist.gid
            || secured.mode() & 0o777 != 0o710
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bootstrap UDS parent failed owner/group/mode verification",
            ));
        }
        match std::fs::symlink_metadata(&socket_path) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "bootstrap UDS path already exists; stale cleanup is forbidden",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        let listener = UnixListener::bind(&socket_path)?;
        let created = std::fs::symlink_metadata(&socket_path)?;
        let mut guard = BootstrapSocketGuard {
            path: socket_path.clone(),
            identity: BootstrapSocketIdentity {
                device: created.dev(),
                inode: created.ino(),
                uid: created.uid(),
                gid: created.gid(),
            },
        };
        if unsafe { libc::fchown(listener.as_raw_fd(), host_uid, allowlist.gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // Keep cleanup identity synchronized immediately after ownership
        // changes, including when a later setup operation fails.
        guard.identity.uid = host_uid;
        guard.identity.gid = allowlist.gid;
        if unsafe { libc::fchmod(listener.as_raw_fd(), 0o660) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let verified = std::fs::symlink_metadata(&socket_path)?;
        if !verified.file_type().is_socket()
            || verified.dev() != created.dev()
            || verified.ino() != created.ino()
            || verified.uid() != host_uid
            || verified.gid() != allowlist.gid
            || verified.mode() & 0o777 != 0o660
        {
            drop(guard);
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bootstrap UDS socket identity or permissions failed verification",
            ));
        }
        guard.identity = BootstrapSocketIdentity {
            device: verified.dev(),
            inode: verified.ino(),
            uid: verified.uid(),
            gid: verified.gid(),
        };
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            _socket_guard: guard,
            allowlist,
            active_connections: AtomicUsize::new(0),
        })
    }


    /// Execute one complete protected bootstrap exchange on the already
    /// attested local peer: challenge -> bounded frame -> decode/zeroize ->
    /// one-shot admission -> ACK. Every I/O operation shares one absolute
    /// deadline; the endpoint never reads payload before OS attestation.
    pub fn serve_one_until(
        &self,
        deadline: Instant,
        expected: &BootstrapExpectedScope,
        admission: &StationControlAdmission,
    ) -> io::Result<BootstrapApplyReceipt> {
        let _active = self.reserve_connection()?;
        let mut peer = self.accept_attested_until(deadline)?;
        peer.ensure_alive()?;
        peer.stream.set_nonblocking(true)?;

        let remaining = deadline.saturating_duration_since(Instant::now());
        let ttl = remaining.min(Duration::from_secs(30));
        let challenge = BootstrapChallenge::new(expected, ttl)?;
        let challenge_frame = Zeroizing::new(challenge.encode()?);
        write_length_prefixed_until(&mut peer.stream, &challenge_frame, deadline)?;
        peer.ensure_alive()?;

        let mut length_bytes = [0u8; 4];
        read_exact_until(&mut peer.stream, &mut length_bytes, deadline)?;
        peer.ensure_alive()?;
        let frame_length = u32::from_be_bytes(length_bytes) as usize;
        if !(1..=MAX_BOOTSTRAP_FRAME_BYTES).contains(&frame_length) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "credential bootstrap frame length is outside bounds",
            ));
        }
        let mut frame = Zeroizing::new(vec![0u8; frame_length]);
        read_exact_until(&mut peer.stream, &mut frame[..], deadline)?;
        peer.ensure_alive()?;
        let batch = decode_credential_bootstrap_batch(&mut frame[..], expected)?;
        peer.ensure_alive()?;
        let receipt = BootstrapApplyReceipt {
            peer: *peer.identity(),
            transaction_id: batch.transaction_id,
            station_id: batch.station_id.clone(),
            artifact_id: batch.artifact_id.clone(),
            supervisor_epoch: batch.supervisor_epoch,
            artifact_generation: batch.artifact_generation,
            credential_count: batch.credentials.len(),
        };
        challenge.apply_to_admission(batch, admission)?;
        peer.ensure_alive()?;

        // ACK is sent only after the provider's atomic Generation/Epoch-fenced
        // replacement completed. A missing ACK is an ambiguous transport
        // outcome; callers must query the active Generation before retrying.
        let acknowledgement = b"AVICBOK1";
        write_length_prefixed_until(&mut peer.stream, acknowledgement, deadline)?;
        peer.ensure_alive()?;
        peer.stream.shutdown(Shutdown::Both)?;
        Ok(receipt)
    }

    fn reserve_connection(&self) -> io::Result<ActiveBootstrapConnection<'_>> {
        self.active_connections
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < MAX_BOOTSTRAP_CONNECTIONS).then_some(active + 1)
            })
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "credential bootstrap connection capacity reached",
                )
            })?;
        Ok(ActiveBootstrapConnection(&self.active_connections))
    }

    /// Accept one connection and attest its OS identity before returning it.
    /// No bytes are read before this method succeeds.
    pub(crate) fn accept_attested_until(
        &self,
        deadline: Instant,
    ) -> io::Result<AttestedBootstrapPeer> {
        let mut rejected_peers = 0usize;
        loop {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "credential bootstrap accept deadline exceeded",
                ));
            }
            match self.listener.accept() {
                Ok((stream, _address)) => {
                    match attest_unix_peer(stream, &self.allowlist) {
                        Ok(identity) => {
                            if Instant::now() >= deadline {
                                return Err(io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "credential bootstrap peer attestation deadline exceeded",
                                ));
                            }
                            return Ok(identity);
                        }
                        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                            // Reject this peer without reading any bytes and
                            // continue until the absolute accept deadline.
                            rejected_peers += 1;
                            if rejected_peers >= MAX_REJECTED_BOOTSTRAP_PEERS {
                                return Err(io::Error::new(
                                    io::ErrorKind::PermissionDenied,
                                    "credential bootstrap rejected-peer budget exhausted",
                                ));
                            }
                            continue;
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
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
        let peer = attest_unix_peer(server, &allowlist).unwrap();
        let identity = peer.identity();
        assert_eq!(identity.pid, std::process::id());
        assert_eq!(
            identity.process_start_ticks,
            process_start_ticks(identity.pid).unwrap()
        );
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
            attest_unix_peer(server, &allowlist).err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn bootstrap_listener_attests_peer_before_returning_stream() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "avic-bootstrap-peer-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
        .unwrap();
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let allowlist = LinuxPeerAllowlist {
            uid,
            gid,
            executable_sha256: executable_sha256(std::process::id()).unwrap(),
        };
        let listener = LinuxCredentialBootstrapListener::bind(
            directory.join("credential-bootstrap.sock"),
            uid,
            allowlist,
        )
        .unwrap();
        let path = directory.join("credential-bootstrap.sock");
        let connector = std::thread::spawn(move || UnixStream::connect(path).unwrap());
        let peer = listener
            .accept_attested_until(Instant::now() + Duration::from_secs(3))
            .unwrap();
        assert_eq!(peer.identity().pid, std::process::id());
        drop(listener);
        connector.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }


    fn append_text(frame: &mut Vec<u8>, value: &str) {
        frame.extend_from_slice(&(value.len() as u16).to_be_bytes());
        frame.extend_from_slice(value.as_bytes());
    }

    fn bootstrap_payload(transaction_id: &[u8], challenge: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.extend_from_slice(b"AVICBTP1");
        frame.extend_from_slice(&1u16.to_be_bytes());
        frame.extend_from_slice(transaction_id);
        frame.extend_from_slice(challenge);
        frame.extend_from_slice(&7u64.to_be_bytes());
        frame.extend_from_slice(&19u64.to_be_bytes());
        frame.extend_from_slice(&1u16.to_be_bytes());
        append_text(&mut frame, "new-key");
        append_text(&mut frame, "station-a");
        append_text(&mut frame, "worker-a");
        append_text(&mut frame, "driver-a");
        append_text(&mut frame, "artifact-a");
        frame.extend_from_slice(&19u64.to_be_bytes());
        append_text(&mut frame, "session-a");
        frame.extend_from_slice(&1u64.to_be_bytes());
        frame.extend_from_slice(&1u16.to_be_bytes());
        frame.extend_from_slice(&[0x33; 32]);
        frame.extend_from_slice(&32u16.to_be_bytes());
        frame.extend_from_slice(&[0x44; 32]);
        frame
    }

    #[test]
    fn linux_uds_bootstrap_completes_challenge_decode_atomic_apply_and_ack() {
        use crate::credential_bootstrap_protocol::{
            BootstrapExpectedScope, BOOTSTRAP_CHALLENGE_MAGIC,
        };
        use crate::session_auth::SessionContext;
        use crate::station_control_handshake::{
            ProvisionedStationControlCredential, StationControlAdmission, SupervisorEpochSource,
        };
        use std::io::{Read, Write};
        use std::sync::Arc;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "avic-bootstrap-e2e-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();

        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let allowlist = LinuxPeerAllowlist {
            uid,
            gid,
            executable_sha256: executable_sha256(std::process::id()).unwrap(),
        };
        let listener = LinuxCredentialBootstrapListener::bind(
            directory.join("credential-bootstrap.sock"),
            uid,
            allowlist,
        )
        .unwrap();

        let initial_context = SessionContext {
            station_id: "station-a".into(),
            worker_id: "worker-old".into(),
            driver_instance_id: "driver-old".into(),
            artifact_id: "artifact-a".into(),
            generation: 18,
            epoch: 0,
            session_id: "session-old".into(),
            control_revision: 1,
            protocol_version: 1,
        };
        let initial = ProvisionedStationControlCredential::new(
            "old-key".into(),
            initial_context,
            [0x33; 32],
            vec![0x55; 32],
        )
        .unwrap();
        let epoch_source: Arc<dyn SupervisorEpochSource> = Arc::new(|| Ok(7));
        let admission =
            StationControlAdmission::from_provisioned(vec![initial], epoch_source, 32).unwrap();
        let expected = BootstrapExpectedScope {
            station_id: "station-a".into(),
            artifact_id: "artifact-a".into(),
            generation: 19,
            supervisor_epoch: 7,
        };

        let path = directory.join("credential-bootstrap.sock");
        let client = std::thread::spawn(move || {
            let mut stream = UnixStream::connect(path).unwrap();
            let mut length = [0u8; 4];
            stream.read_exact(&mut length).unwrap();
            let challenge_length = u32::from_be_bytes(length) as usize;
            assert!(challenge_length <= 512);
            let mut challenge_frame = vec![0u8; challenge_length];
            stream.read_exact(&mut challenge_frame).unwrap();
            assert_eq!(&challenge_frame[..8], BOOTSTRAP_CHALLENGE_MAGIC);
            let transaction_id = &challenge_frame[10..26];
            let challenge_nonce = &challenge_frame[26..58];
            let payload = bootstrap_payload(transaction_id, challenge_nonce);
            stream
                .write_all(&(payload.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(&payload).unwrap();

            let mut ack_length = [0u8; 4];
            stream.read_exact(&mut ack_length).unwrap();
            let ack_length = u32::from_be_bytes(ack_length) as usize;
            let mut ack = vec![0u8; ack_length];
            stream.read_exact(&mut ack).unwrap();
            assert_eq!(&ack, b"AVICBOK1");
        });

        listener
            .serve_one_until(
                Instant::now() + Duration::from_secs(5),
                &expected,
                &admission,
            )
            .unwrap();
        client.join().unwrap();
        drop(listener);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rejects_zero_digest_allowlist() {
        let allowlist = LinuxPeerAllowlist {
            uid: 0,
            gid: 0,
            executable_sha256: [0; 32],
        };
        assert_eq!(
            allowlist.validate().unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

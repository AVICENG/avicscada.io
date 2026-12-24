//! Supervisor-owned exclusive serial endpoint lease foundation.
//!
//! A lease is an OS handle, not a lock-file or a string in a registry. The
//! caller must retain the returned object for the complete Worker lifecycle,
//! including STOPPING and QUARANTINED, and drop it only after confirmed reap.
//! The lease is acquired by Rust Supervisor before staged Worker startup and
//! handed to the child through an explicit FD/HANDLE allowlist. Host Control
//! keeps the lease fenced through restart, stop, reap, and quarantine.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io;
use std::sync::{Mutex, OnceLock};
#[cfg(unix)]
use std::path::Path;

static ACTIVE_SERIAL_ENDPOINTS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn reserve_endpoint(endpoint_key: &str) -> io::Result<()> {
    let registry = ACTIVE_SERIAL_ENDPOINTS.get_or_init(|| Mutex::new(HashSet::new()));
    let mut active = registry.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if !active.insert(endpoint_key.to_owned()) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "serial endpoint is already leased by another Worker",
        ));
    }
    Ok(())
}

fn release_endpoint(endpoint_key: &str) {
    if let Some(registry) = ACTIVE_SERIAL_ENDPOINTS.get() {
        let mut active = registry.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        active.remove(endpoint_key);
    }
}

#[derive(Debug)]
pub struct SerialLease {
    owner_id: String,
    endpoint_key: String,
    _handle: File,
}

impl SerialLease {
    /// Acquire an exclusive OS handle for a serial endpoint.
    /// owner_id is assigned by Supervisor, never by a Worker process.
    pub fn acquire(owner_id: &str, endpoint: &str) -> io::Result<Self> {
        if owner_id.is_empty()
            || owner_id.len() > 128
            || !owner_id.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid serial lease owner",
            ));
        }
        let (endpoint_key, handle) = open_exclusive(endpoint)?;
        // OS exclusivity is the cross-process boundary. This registry also
        // rejects duplicate claims inside one Supervisor process, including
        // privileged Linux processes whose CAP_SYS_ADMIN can bypass TIOCEXCL.
        if let Err(error) = reserve_endpoint(&endpoint_key) {
            drop(handle);
            return Err(error);
        }
        Ok(Self {
            owner_id: owner_id.to_owned(),
            endpoint_key,
            _handle: handle,
        })
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }
    pub fn endpoint_key(&self) -> &str {
        &self.endpoint_key
    }

    /// Borrow the already-open Supervisor lease handle for an explicit
    /// child-process handoff. The lease object must outlive the Worker reap.
    pub(crate) fn worker_handle(&self) -> &File {
        &self._handle
    }
}

impl Drop for SerialLease {
    fn drop(&mut self) {
        // Release the process-wide claim only with the owning lease. The
        // retained descriptor continues to fence the endpoint until this
        // destructor runs after Worker reap.
        release_endpoint(&self.endpoint_key);

        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // TIOCEXCL is not reliably cleared by closing the final descriptor
            // on all supported tty drivers. Release kernel exclusivity explicitly.
            unsafe {
                libc::ioctl(self._handle.as_raw_fd(), libc::TIOCNXCL);
            }
        }
    }
}

#[cfg(unix)]
fn open_exclusive(endpoint: &str) -> io::Result<(String, File)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};

    if endpoint.is_empty()
        || endpoint.len() > 4096
        || endpoint.bytes().any(|b| b.is_ascii_control())
        || !Path::new(endpoint).is_absolute()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid serial endpoint",
        ));
    }

    // Resolve supported aliases once, then open the resolved leaf with
    // O_NOFOLLOW. The retained handle, not the path string, is the lease.
    let canonical = std::fs::canonicalize(Path::new(endpoint))?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOFOLLOW);
    let handle = options.open(&canonical)?;
    let metadata = handle.metadata()?;
    if !metadata.file_type().is_char_device() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "serial endpoint is not a character device",
        ));
    }

    // TIOCEXCL makes subsequent opens of this tty fail while this descriptor
    // remains open. It complements (does not replace) Host's instance table.
    let result = unsafe { libc::ioctl(handle.as_raw_fd(), libc::TIOCEXCL) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((canonical.to_string_lossy().into_owned(), handle))
}

#[cfg(windows)]
fn open_exclusive(endpoint: &str) -> io::Result<(String, File)> {
    use std::os::windows::fs::OpenOptionsExt;

    let key = normalize_windows_com(endpoint)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).share_mode(0);
    // share_mode(0) requests exclusive CreateFile access. Retain the handle
    // until Supervisor has confirmed process reap and cleanup.
    let handle = options.open(std::path::PathBuf::from(&key))?;
    Ok((key, handle))
}

#[cfg(windows)]
fn normalize_windows_com(endpoint: &str) -> io::Result<String> {
    let raw = endpoint
        .trim()
        .strip_prefix("\\\\.\\")
        .unwrap_or(endpoint.trim());
    let digits = raw
        .strip_prefix("COM")
        .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "serial endpoint must be COM<number>",
            )
        })?;
    let number: u32 = digits
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid COM port number"))?;
    if number == 0 || number > 4096 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "COM port number outside supported bounds",
        ));
    }
    Ok(format!("\\\\.\\COM{number}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_or_untrusted_owner_identity() {
        assert!(SerialLease::acquire("", "/dev/ttyS0").is_err());
        assert!(SerialLease::acquire("worker with spaces", "/dev/ttyS0").is_err());
    }

    #[test]
    fn rejects_empty_and_control_character_endpoints() {
        assert!(SerialLease::acquire("worker-1", "").is_err());
        assert!(SerialLease::acquire("worker-1", "/dev/ttyS0\n").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn normalizes_com_aliases_to_one_device_key() {
        assert_eq!(normalize_windows_com("COM12").unwrap(), "\\\\.\\COM12");
        assert_eq!(
            normalize_windows_com("\\\\.\\COM12").unwrap(),
            "\\\\.\\COM12"
        );
        assert!(normalize_windows_com("COM0").is_err());
        assert!(normalize_windows_com("COM12/../../evil").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn retained_lease_excludes_a_second_tty_open() {
        use std::ffi::CStr;
        use std::os::fd::FromRawFd;

        let master_fd =
            unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
        assert!(
            master_fd >= 0,
            "posix_openpt failed: {}",
            io::Error::last_os_error()
        );
        let _master = unsafe { File::from_raw_fd(master_fd) };
        assert_eq!(unsafe { libc::grantpt(master_fd) }, 0);
        assert_eq!(unsafe { libc::unlockpt(master_fd) }, 0);

        let slave_name = unsafe { libc::ptsname(master_fd) };
        assert!(!slave_name.is_null());
        let endpoint = unsafe { CStr::from_ptr(slave_name) }
            .to_str()
            .expect("PTY name must be UTF-8");

        let lease = SerialLease::acquire("supervisor-test-worker", endpoint)
            .expect("Supervisor must acquire PTY lease");
        assert!(!lease.endpoint_key().is_empty());
        assert_eq!(
            SerialLease::acquire("second-protocol-worker", endpoint)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists,
            "one physical RS-485 endpoint must never be leased to two Workers"
        );

        let second_open = OpenOptions::new().read(true).write(true).open(endpoint);
        if unsafe { libc::geteuid() } == 0 {
            // Linux permits CAP_SYS_ADMIN to bypass TIOCEXCL. The CI job runs
            // as uid=0, so a same-privilege second open cannot test exclusion.
            drop(second_open);
        } else {
            assert!(
                second_open.is_err(),
                "TIOCEXCL lease must reject a second process opening the same TTY"
            );
        }

        drop(lease);
        let reopened = OpenOptions::new().read(true).write(true).open(endpoint);
        assert!(
            reopened.is_ok(),
            "dropping the final Supervisor lease handle must release TTY exclusivity"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_relative_serial_endpoint_paths() {
        assert_eq!(
            open_exclusive("dev/ttyS0").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_regular_files_as_serial_endpoints() {
        let path = std::env::temp_dir().join(format!("avic-serial-lease-{}", std::process::id()));
        std::fs::write(&path, b"not a tty").unwrap();
        let result = open_exclusive(path.to_str().unwrap());
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
    }
}

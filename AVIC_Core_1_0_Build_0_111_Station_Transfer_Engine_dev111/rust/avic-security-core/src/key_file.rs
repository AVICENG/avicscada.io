//! Explicit protected key-file provisioning and loading.
//!
//! Provisioning is never called implicitly by SecretStore::new or load.
//! Linux operations are descriptor-relative and reject symlink traversal.
//! Unsupported platforms fail closed until their ACL verifier is implemented.

use crate::secret_store::SecretStoreKey;
use std::ffi::OsStr;
use std::fmt;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyProviderError {
    InvalidPath,
    MissingKey,
    AlreadyExists,
    InsecureDirectory,
    InsecureKeyFile,
    EntropyUnavailable,
    IoFailure,
    PlatformAclUnavailable,
}

impl fmt::Display for KeyProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => f.write_str("invalid SecretStore key path"),
            Self::MissingKey => f.write_str("SecretStore key is unavailable"),
            Self::AlreadyExists => f.write_str("SecretStore key already exists"),
            Self::InsecureDirectory => f.write_str("SecretStore directory permissions are unsafe"),
            Self::InsecureKeyFile => f.write_str("SecretStore key file permissions are unsafe"),
            Self::EntropyUnavailable => f.write_str("SecretStore key provisioning unavailable"),
            Self::IoFailure => f.write_str("SecretStore key operation failed"),
            Self::PlatformAclUnavailable => {
                f.write_str("SecretStore platform ACL verification unavailable")
            }
        }
    }
}

impl std::error::Error for KeyProviderError {}

/// Explicit, non-automatic protected key-file operations.
pub struct ProtectedKeyFile;

impl ProtectedKeyFile {
    /// Create a new key exactly once. The parent directory must already have
    /// been provisioned by the installer with restrictive permissions.
    /// Existing files, symlinks, and path substitutions are never overwritten.
    pub fn provision(
        directory: &Path,
        file_name: &OsStr,
        service_uid: u32,
    ) -> Result<(), KeyProviderError> {
        platform::provision(directory, file_name, service_uid)
    }

    /// Load an existing key only after the platform security policy is checked.
    /// Missing or insecure key material is an error; it is never regenerated.
    pub fn load(
        directory: &Path,
        file_name: &OsStr,
        service_uid: u32,
    ) -> Result<SecretStoreKey, KeyProviderError> {
        platform::load(directory, file_name, service_uid)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::KeyProviderError;
    use crate::secret_store::SecretStoreKey;
    use std::ffi::{CString, OsStr};
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Component, Path};
    use zeroize::{Zeroize, Zeroizing};

    const DIRECTORY_MODE: u32 = 0o700;
    const KEY_MODE: u32 = 0o600;
    const KEY_BYTES: usize = 32;

    fn file_name_cstring(file_name: &OsStr) -> Result<CString, KeyProviderError> {
        let path = Path::new(file_name);
        let mut components = path.components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => return Err(KeyProviderError::InvalidPath),
        }
        CString::new(file_name.as_bytes()).map_err(|_| KeyProviderError::InvalidPath)
    }

    // Walk every directory component from root with openat(O_NOFOLLOW).
    // Ancestors must be owned by root or the service uid and not writable by
    // group/other. The final directory must be service-owned and exactly 0700.
    fn open_protected_directory(path: &Path, service_uid: u32) -> Result<File, KeyProviderError> {
        if !path.is_absolute() {
            return Err(KeyProviderError::InvalidPath);
        }
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open("/")
            .map_err(|_| KeyProviderError::InsecureDirectory)?;
        let caller_uid = unsafe { libc::geteuid() };
        if caller_uid != 0 && caller_uid != service_uid {
            return Err(KeyProviderError::InsecureDirectory);
        }
        let mut current = root;
        let mut saw_component = false;

        for component in path.components() {
            let name = match component {
                Component::RootDir => continue,
                Component::Normal(value) => value,
                _ => return Err(KeyProviderError::InvalidPath),
            };
            saw_component = true;
            let name = CString::new(name.as_bytes()).map_err(|_| KeyProviderError::InvalidPath)?;
            let fd = unsafe {
                libc::openat(
                    current.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(KeyProviderError::InsecureDirectory);
            }
            // SAFETY: openat returned a new owned descriptor.
            let next = unsafe { File::from_raw_fd(fd) };
            let metadata = next
                .metadata()
                .map_err(|_| KeyProviderError::InsecureDirectory)?;
            if metadata.uid() != 0 && metadata.uid() != service_uid {
                return Err(KeyProviderError::InsecureDirectory);
            }
            let sticky_root_directory = metadata.uid() == 0 && metadata.mode() & 0o1000 != 0;
            if metadata.mode() & 0o022 != 0 && !sticky_root_directory {
                return Err(KeyProviderError::InsecureDirectory);
            }
            current = next;
        }

        if !saw_component {
            return Err(KeyProviderError::InsecureDirectory);
        }
        let metadata = current
            .metadata()
            .map_err(|_| KeyProviderError::InsecureDirectory)?;
        if metadata.uid() != service_uid
            || metadata.mode() & 0o7777 != DIRECTORY_MODE
            || !metadata.is_dir()
        {
            return Err(KeyProviderError::InsecureDirectory);
        }
        Ok(current)
    }

    fn validate_key_file(file: &File, service_uid: u32) -> Result<(), KeyProviderError> {
        let metadata = file
            .metadata()
            .map_err(|_| KeyProviderError::InsecureKeyFile)?;
        if !metadata.is_file()
            || metadata.uid() != service_uid
            || metadata.mode() & 0o7777 != KEY_MODE
            || metadata.nlink() != 1
            || metadata.len() != KEY_BYTES as u64
        {
            return Err(KeyProviderError::InsecureKeyFile);
        }
        Ok(())
    }

    fn open_existing(
        directory: &File,
        name: &CString,
        service_uid: u32,
    ) -> Result<File, KeyProviderError> {
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ENOENT) => Err(KeyProviderError::MissingKey),
                _ => Err(KeyProviderError::InsecureKeyFile),
            };
        }
        // SAFETY: openat returned a new owned descriptor.
        let file = unsafe { File::from_raw_fd(fd) };
        validate_key_file(&file, service_uid)?;
        Ok(file)
    }

    struct TemporaryEntry<'a> {
        directory_fd: i32,
        name: &'a CString,
        linked: bool,
    }

    impl Drop for TemporaryEntry<'_> {
        fn drop(&mut self) {
            if !self.linked {
                unsafe {
                    libc::unlinkat(self.directory_fd, self.name.as_ptr(), 0);
                }
            }
        }
    }

    pub fn provision(
        directory: &Path,
        file_name: &OsStr,
        service_uid: u32,
    ) -> Result<(), KeyProviderError> {
        let final_name = file_name_cstring(file_name)?;
        let directory = open_protected_directory(directory, service_uid)?;

        let mut key = Zeroizing::new([0u8; KEY_BYTES]);
        getrandom::getrandom(&mut *key).map_err(|_| KeyProviderError::EntropyUnavailable)?;

        // Random temporary basename plus O_EXCL. linkat publishes the final
        // name atomically without replacing an existing file.
        let mut suffix = [0u8; 16];
        getrandom::getrandom(&mut suffix).map_err(|_| KeyProviderError::EntropyUnavailable)?;
        let mut temporary_name = b".avic-secret-key-".to_vec();
        for byte in suffix {
            temporary_name.extend_from_slice(format!("{byte:02x}").as_bytes());
        }
        suffix.zeroize();
        let temporary_name =
            CString::new(temporary_name).map_err(|_| KeyProviderError::IoFailure)?;

        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                temporary_name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                KEY_MODE,
            )
        };
        if fd < 0 {
            return match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EEXIST) => Err(KeyProviderError::AlreadyExists),
                _ => Err(KeyProviderError::IoFailure),
            };
        }
        // SAFETY: openat returned a new owned descriptor.
        let mut temporary = unsafe { File::from_raw_fd(fd) };
        let mut cleanup = TemporaryEntry {
            directory_fd: directory.as_raw_fd(),
            name: &temporary_name,
            linked: false,
        };

        let caller_uid = unsafe { libc::geteuid() };
        if caller_uid == 0
            && unsafe {
                libc::fchown(
                    temporary.as_raw_fd(),
                    service_uid,
                    !0,
                )
            } != 0
        {
            return Err(KeyProviderError::IoFailure);
        }
        if unsafe { libc::fchmod(temporary.as_raw_fd(), KEY_MODE as libc::mode_t) } != 0 {
            return Err(KeyProviderError::IoFailure);
        }
        temporary
            .write_all(&*key)
            .map_err(|_| KeyProviderError::IoFailure)?;
        temporary
            .sync_all()
            .map_err(|_| KeyProviderError::IoFailure)?;
        validate_key_file(&temporary, service_uid)?;

        if unsafe {
            libc::linkat(
                directory.as_raw_fd(),
                temporary_name.as_ptr(),
                directory.as_raw_fd(),
                final_name.as_ptr(),
                0,
            )
        } != 0
        {
            return match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EEXIST) => Err(KeyProviderError::AlreadyExists),
                _ => Err(KeyProviderError::IoFailure),
            };
        }

        if unsafe { libc::unlinkat(directory.as_raw_fd(), temporary_name.as_ptr(), 0) } != 0 {
            unsafe {
                libc::unlinkat(directory.as_raw_fd(), final_name.as_ptr(), 0);
            }
            return Err(KeyProviderError::IoFailure);
        }
        cleanup.linked = true;
        directory
            .sync_all()
            .map_err(|_| KeyProviderError::IoFailure)?;
        temporary
            .sync_all()
            .map_err(|_| KeyProviderError::IoFailure)?;
        key.zeroize();
        Ok(())
    }

    pub fn load(
        directory: &Path,
        file_name: &OsStr,
        service_uid: u32,
    ) -> Result<SecretStoreKey, KeyProviderError> {
        let name = file_name_cstring(file_name)?;
        let directory = open_protected_directory(directory, service_uid)?;
        let mut file = open_existing(&directory, &name, service_uid)?;
        let mut bytes = Zeroizing::new([0u8; KEY_BYTES]);
        file.read_exact(&mut *bytes)
            .map_err(|_| KeyProviderError::InsecureKeyFile)?;
        let mut trailing = [0u8; 1];
        if file
            .read(&mut trailing)
            .map_err(|_| KeyProviderError::IoFailure)?
            != 0
        {
            return Err(KeyProviderError::InsecureKeyFile);
        }
        trailing.zeroize();
        Ok(SecretStoreKey::from_bytes(*bytes))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::key_file::ProtectedKeyFile;
        use crate::secret_store::SecretStore;

        fn service_uid() -> u32 {
            unsafe { libc::geteuid() }
        }
        use std::os::unix::fs::{symlink, PermissionsExt};
        use tempfile::tempdir;

        fn protected_directory() -> tempfile::TempDir {
            let directory = tempdir().unwrap();
            std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
                .unwrap();
            directory
        }

        #[test]
        fn provisions_once_and_loads_key_for_encryption() {
            let directory = protected_directory();
            let name = OsStr::new("secret.key");
            ProtectedKeyFile::provision(directory.path(), name, service_uid()).unwrap();
            assert_eq!(
                ProtectedKeyFile::provision(directory.path(), name, service_uid()),
                Err(KeyProviderError::AlreadyExists)
            );

            let key = ProtectedKeyFile::load(directory.path(), name, service_uid()).unwrap();
            let store = SecretStore::new(key);
            let envelope = store.encrypt("totp:user-1", b"seed").unwrap();
            assert_eq!(
                &store.decrypt("totp:user-1", &envelope).unwrap()[..],
                b"seed"
            );
        }

        #[test]
        fn rejects_missing_key_without_generating_a_replacement() {
            let directory = protected_directory();
            assert!(matches!(
                ProtectedKeyFile::load(
                    directory.path(),
                    OsStr::new("missing.key"),
                    service_uid()
                ),
                Err(KeyProviderError::MissingKey)
            ));
            assert!(!directory.path().join("missing.key").exists());
        }

        #[test]
        fn rejects_hard_linked_key_file() {
            let directory = protected_directory();
            ProtectedKeyFile::provision(
                directory.path(),
                OsStr::new("secret.key"),
                service_uid()
            )
            .unwrap();
            std::fs::hard_link(
                directory.path().join("secret.key"),
                directory.path().join("second-link")
            )
            .unwrap();
            assert!(matches!(
                ProtectedKeyFile::load(
                    directory.path(),
                    OsStr::new("secret.key"),
                    service_uid()
                ),
                Err(KeyProviderError::InsecureKeyFile)
            ));
        }

        #[test]
        fn rejects_unsafe_directory_permissions() {
            let directory = protected_directory();
            std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o755))
                .unwrap();
            assert!(matches!(
                ProtectedKeyFile::load(directory.path(), OsStr::new("secret.key"), service_uid()),
                Err(KeyProviderError::InsecureDirectory)
            ));
        }

        #[test]
        fn rejects_symlink_key_file_and_never_follows_it() {
            let directory = protected_directory();
            let target = directory.path().join("target");
            std::fs::write(&target, [7u8; KEY_BYTES]).unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(KEY_MODE)).unwrap();
            symlink(&target, directory.path().join("secret.key")).unwrap();
            assert!(matches!(
                ProtectedKeyFile::load(directory.path(), OsStr::new("secret.key"), service_uid()),
                Err(KeyProviderError::InsecureKeyFile)
            ));
        }

        #[test]
        fn rejects_wrong_owner_mode_or_link_count() {
            let directory = protected_directory();
            ProtectedKeyFile::provision(directory.path(), OsStr::new("secret.key"), service_uid())
                .unwrap();
            let path = directory.path().join("secret.key");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(matches!(
                ProtectedKeyFile::load(directory.path(), OsStr::new("secret.key"), service_uid()),
                Err(KeyProviderError::InsecureKeyFile)
            ));
        }

        #[test]
        fn rejects_relative_and_multicomponent_key_names() {
            let directory = protected_directory();
            assert!(matches!(
                ProtectedKeyFile::load(
                    directory.path(),
                    OsStr::new("../secret.key"),
                    service_uid()
                ),
                Err(KeyProviderError::InvalidPath)
            ));
            assert!(matches!(
                ProtectedKeyFile::load(
                    directory.path(),
                    OsStr::new("nested/secret.key"),
                    service_uid()
                ),
                Err(KeyProviderError::InvalidPath)
            ));
        }

        #[test]
        fn rejects_directory_symlink_substitution() {
            let parent = protected_directory();
            let actual = parent.path().join("actual");
            std::fs::create_dir(&actual).unwrap();
            std::fs::set_permissions(&actual, std::fs::Permissions::from_mode(0o700)).unwrap();
            let alias = parent.path().join("alias");
            symlink(&actual, &alias).unwrap();
            assert!(matches!(
                ProtectedKeyFile::load(&alias, OsStr::new("secret.key"), service_uid()),
                Err(KeyProviderError::InsecureDirectory)
            ));
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::KeyProviderError;
    use crate::secret_store::SecretStoreKey;
    use std::ffi::OsStr;
    use std::path::Path;

    // Windows deliberately fails closed until restrictive service/Admin/SYSTEM
    // DACL verification is implemented and tested on the Windows runner.
    pub fn provision(
        _directory: &Path,
        _file_name: &OsStr,
        _service_uid: u32,
    ) -> Result<(), KeyProviderError> {
        Err(KeyProviderError::PlatformAclUnavailable)
    }

    pub fn load(
        _directory: &Path,
        _file_name: &OsStr,
        _service_uid: u32,
    ) -> Result<SecretStoreKey, KeyProviderError> {
        Err(KeyProviderError::PlatformAclUnavailable)
    }
}

#[cfg(test)]
mod platform_tests {
    use crate::key_file::{KeyProviderError, ProtectedKeyFile};
    use std::ffi::OsStr;
    use std::path::Path;

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn unsupported_platform_fails_closed_without_creating_files() {
        assert_eq!(
            ProtectedKeyFile::provision(
                Path::new("C:\\AVIC\\secrets"),
                OsStr::new("secret.key"),
                0
            ),
            Err(KeyProviderError::PlatformAclUnavailable)
        );
    }
}

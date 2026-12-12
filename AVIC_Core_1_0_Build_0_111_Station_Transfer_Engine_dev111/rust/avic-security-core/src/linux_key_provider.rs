//! Linux kernel user-keyring provider for AVIC SecretStore.
//!
//! Keys are held by the kernel key retention service, not beside the encrypted
//! IdentityStore database. Provisioning is explicit: a missing key is an error,
//! never a signal to generate a replacement key for an existing database.
//!
//! The service account must have an accessible user keyring. Deployments should
//! provision keys under the same dedicated service UID that runs AVIC.

use crate::secret_store::{SecretKey, SecretKeyProvider, SecretStoreError};
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        raw::c_char,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};
use zeroize::Zeroizing;

const KEY_SPEC_USER_KEYRING: libc::c_long = -4;
const KEYCTL_REVOKE: libc::c_long = 3;
const KEYCTL_SETPERM: libc::c_long = 5;
const KEYCTL_SEARCH: libc::c_long = 10;
const KEYCTL_READ: libc::c_long = 11;
// Possessor-only permissions: inspect, read and search. No payload update,
// relink, or access for non-possessors is granted to the key itself.
const KEY_POS_VIEW_READ_SEARCH: libc::c_ulong = 0x0100_0000 | 0x0200_0000 | 0x0800_0000;
const KEY_TYPE: &str = "user";
const DESCRIPTION_PREFIX: &str = "avic-secretstore-v1:";

pub struct LinuxKernelKeyProvider {
    active_key_id: String,
}

impl LinuxKernelKeyProvider {
    /// Selects an already-provisioned key. This constructor never creates keys.
    pub fn open(active_key_id: impl Into<String>) -> Result<Self, SecretStoreError> {
        let active_key_id = active_key_id.into();
        validate_key_id(&active_key_id)?;
        let provider = Self { active_key_id };
        // Fail during startup rather than allowing a later write to silently
        // create a different key and make existing encrypted data inaccessible.
        let _ = provider.load_key(&provider.active_key_id)?;
        Ok(provider)
    }

    /// Loads a TPM2/systemd-unsealed credential into the current service
    /// user's kernel keyring. The credential file must be named by key_id,
    /// contain exactly 32 raw key bytes, be owned by the effective service UID,
    /// have no group/other permissions, and have exactly one hard link.
    ///
    /// If the key already exists in the keyring, its bytes are compared in
    /// constant time with the supplied credential. A mismatch is an error;
    /// this function never replaces an existing key silently.
    pub fn provision_from_systemd_credential(
        credential_directory: &Path,
        key_id: &str,
    ) -> Result<(), SecretStoreError> {
        validate_key_id(key_id)?;
        let key = read_systemd_credential(credential_directory, key_id)?;
        match Self::open(key_id) {
            Ok(existing) => {
                if existing.load_key(key_id)?.matches_bytes(&key) {
                    return Ok(());
                }
                return Err(SecretStoreError::KeyUnavailable);
            }
            Err(SecretStoreError::KeyUnavailable) => {}
            Err(error) => return Err(error),
        }
        Self::provision_key(key_id, &key)?;
        let provisioned = Self::open(key_id)?;
        if !provisioned.load_key(key_id)?.matches_bytes(&key) {
            return Err(SecretStoreError::KeyUnavailable);
        }
        Ok(())
    }

    /// Explicit one-time provisioning operation. Call only during installation
    /// or an authorized rotation procedure, not as a recovery fallback.
    pub fn provision_key(key_id: &str, key: &[u8; 32]) -> Result<(), SecretStoreError> {
        validate_key_id(key_id)?;
        let key_type = CString::new(KEY_TYPE).map_err(|_| SecretStoreError::KeyUnavailable)?;
        let description = key_description(key_id)?;
        // SAFETY: pointers refer to live NUL-terminated strings and a 32-byte
        // key buffer for the duration of the syscall.
        let result = unsafe {
            libc::syscall(
                libc::SYS_add_key,
                key_type.as_ptr() as *const c_char,
                description.as_ptr(),
                key.as_ptr(),
                key.len(),
                KEY_SPEC_USER_KEYRING,
            )
        };
        if result < 0 {
            return Err(SecretStoreError::KeyUnavailable);
        }
        // The kernel's default user-key permissions are broader than the
        // SecretStore needs. Restrict the payload to processes possessing the
        // key through an authorized keyring. If restriction fails, revoke the
        // key rather than leave a provisioned key with unexpected permissions.
        let permission_result = unsafe {
            libc::syscall(
                libc::SYS_keyctl,
                KEYCTL_SETPERM,
                result,
                KEY_POS_VIEW_READ_SEARCH,
            )
        };
        if permission_result < 0 {
            // Best effort cleanup; provisioning still fails closed.
            let _ = unsafe { libc::syscall(libc::SYS_keyctl, KEYCTL_REVOKE, result) };
            return Err(SecretStoreError::KeyUnavailable);
        }
        Ok(())
    }

    fn load_key(&self, key_id: &str) -> Result<SecretKey, SecretStoreError> {
        let key_type = CString::new(KEY_TYPE).map_err(|_| SecretStoreError::KeyUnavailable)?;
        let description = key_description(key_id)?;
        // SAFETY: strings are NUL-terminated and the keyring selector is a
        // documented negative special keyring ID.
        let serial = unsafe {
            libc::syscall(
                libc::SYS_keyctl,
                KEYCTL_SEARCH,
                KEY_SPEC_USER_KEYRING,
                key_type.as_ptr(),
                description.as_ptr(),
                0,
            )
        };
        if serial < 0 {
            return Err(SecretStoreError::KeyUnavailable);
        }

        let mut bytes = Zeroizing::new([0u8; 32]);
        // SAFETY: output points to a writable 32-byte buffer; serial is returned
        // by KEYCTL_SEARCH and therefore identifies a key accessible to caller.
        let read = unsafe {
            libc::syscall(
                libc::SYS_keyctl,
                KEYCTL_READ,
                serial,
                bytes.as_mut_ptr(),
                bytes.len(),
            )
        };
        if read != 32 {
            return Err(SecretStoreError::KeyUnavailable);
        }
        SecretKey::new(key_id, *bytes)
    }
}

impl SecretKeyProvider for LinuxKernelKeyProvider {
    fn active_key(&self) -> Result<SecretKey, SecretStoreError> {
        self.load_key(&self.active_key_id)
    }

    fn key_by_id(&self, key_id: &str) -> Result<SecretKey, SecretStoreError> {
        validate_key_id(key_id)?;
        self.load_key(key_id)
    }
}

fn read_systemd_credential(
    credential_directory: &Path,
    key_id: &str,
) -> Result<Zeroizing<[u8; 32]>, SecretStoreError> {
    validate_key_id(key_id)?;
    // Open the credential directory without following a symlink. All later
    // file access is relative to this already-open directory descriptor.
    let mut directory_options = OpenOptions::new();
    directory_options.read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let directory = directory_options.open(credential_directory)
        .map_err(|_| SecretStoreError::KeyUnavailable)?;
    let directory_metadata = directory.metadata().map_err(|_| SecretStoreError::KeyUnavailable)?;
    if !directory_metadata.is_dir()
        || (directory_metadata.uid() != unsafe { libc::geteuid() } && directory_metadata.uid() != 0)
        || directory_metadata.mode() & 0o077 != 0
    {
        return Err(SecretStoreError::KeyUnavailable);
    }

    let name = CString::new(key_id).map_err(|_| SecretStoreError::InvalidKeyId)?;
    // SAFETY: directory fd is live, name is NUL-terminated, and flags prevent
    // following symlinks or inheriting the descriptor across exec.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(SecretStoreError::KeyUnavailable);
    }
    // SAFETY: openat returned a newly owned descriptor.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata().map_err(|_| SecretStoreError::KeyUnavailable)?;
    if !metadata.is_file()
        || (metadata.uid() != unsafe { libc::geteuid() } && metadata.uid() != 0)
        || metadata.mode() & 0o077 != 0
        || metadata.mode() & 0o400 == 0
        || metadata.nlink() != 1
        || metadata.len() != 32
    {
        return Err(SecretStoreError::KeyUnavailable);
    }

    let mut raw = Zeroizing::new(Vec::with_capacity(33));
    Read::by_ref(&mut file).take(33).read_to_end(&mut raw)
        .map_err(|_| SecretStoreError::KeyUnavailable)?;
    if raw.len() != 32 {
        return Err(SecretStoreError::KeyUnavailable);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&raw);
    Ok(key)
}

fn validate_key_id(key_id: &str) -> Result<(), SecretStoreError> {
    if key_id.is_empty()
        || key_id.len() > 96
        || !key_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(SecretStoreError::InvalidKeyId);
    }
    Ok(())
}

fn key_description(key_id: &str) -> Result<CString, SecretStoreError> {
    CString::new(format!("{DESCRIPTION_PREFIX}{key_id}"))
        .map_err(|_| SecretStoreError::InvalidKeyId)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_key_identifiers() {
        assert_eq!(validate_key_id("../escape"), Err(SecretStoreError::InvalidKeyId));
        assert_eq!(validate_key_id(""), Err(SecretStoreError::InvalidKeyId));
    }

    #[test]
    fn systemd_credential_loader_accepts_only_private_exact_32_byte_file() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.path().join("test-key");
        fs::write(&path, [0x5Au8; 32]).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        let key = read_systemd_credential(directory.path(), "test-key").unwrap();
        assert!(key.iter().all(|byte| *byte == 0x5A));
    }

    #[test]
    fn systemd_credential_loader_rejects_group_readable_file() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.path().join("test-key");
        fs::write(&path, [0x5Au8; 32]).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();

        assert!(matches!(
            read_systemd_credential(directory.path(), "test-key"),
            Err(SecretStoreError::KeyUnavailable)
        ));
    }

    #[test]
    fn systemd_credential_loader_rejects_wrong_length() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.path().join("test-key");
        fs::write(&path, [0x5Au8; 31]).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        assert!(matches!(
            read_systemd_credential(directory.path(), "test-key"),
            Err(SecretStoreError::KeyUnavailable)
        ));
    }

    #[test]
    fn systemd_credential_loader_rejects_symlink() {
        use std::{fs, os::unix::fs::{PermissionsExt, symlink}};
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let target = directory.path().join("target");
        fs::write(&target, [0x5Au8; 32]).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&target, directory.path().join("test-key")).unwrap();

        assert!(matches!(
            read_systemd_credential(directory.path(), "test-key"),
            Err(SecretStoreError::KeyUnavailable)
        ));
    }

    #[test]
    fn missing_kernel_key_fails_closed() {
        let result = LinuxKernelKeyProvider::open("avic-test-key-that-is-not-provisioned");
        assert!(matches!(result, Err(SecretStoreError::KeyUnavailable)));
    }
}

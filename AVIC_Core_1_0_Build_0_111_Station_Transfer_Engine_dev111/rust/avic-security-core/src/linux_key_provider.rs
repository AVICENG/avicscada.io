//! Linux kernel user-keyring provider for AVIC SecretStore.
//!
//! Keys are held by the kernel key retention service, not beside the encrypted
//! IdentityStore database. Provisioning is explicit: a missing key is an error,
//! never a signal to generate a replacement key for an existing database.
//!
//! The service account must have an accessible user keyring. Deployments should
//! provision keys under the same dedicated service UID that runs AVIC.

use crate::secret_store::{SecretKey, SecretKeyProvider, SecretStoreError};
use std::{ffi::CString, os::raw::c_char};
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
    fn missing_kernel_key_fails_closed() {
        let result = LinuxKernelKeyProvider::open("avic-test-key-that-is-not-provisioned");
        assert!(matches!(result, Err(SecretStoreError::KeyUnavailable)));
    }
}

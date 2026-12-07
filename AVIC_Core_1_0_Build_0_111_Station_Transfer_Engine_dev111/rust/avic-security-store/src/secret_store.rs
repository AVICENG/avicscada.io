//! AVIC SecretStore v1 — byte-compatible with avic_core.security.secret_store.
//! Envelope: Base64URL(AVICSEC || 0x01 || 12-byte nonce || AES-256-GCM ciphertext+tag).
//! AAD: UTF-8("AVIC-SecretStore-v1:" + context).

use aes_gcm::{aead::{Aead, KeyInit, Payload}, Aes256Gcm, Nonce};
use base64::{engine::general_purpose::URL_SAFE, Engine as _};
#[cfg(unix)]
use std::fs;
use std::path::Path;
use thiserror::Error;

const MAGIC: &[u8; 7] = b"AVICSEC";
const VERSION: u8 = 1;
const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;

#[derive(Debug, Error)]
pub enum SecretStoreError {
    #[error("secret key must contain exactly 32 bytes")]
    InvalidKey,
    #[error("secret key file is missing, linked, or not a regular file")]
    InvalidKeyFile,
    #[error("secret key file permissions are not sufficiently restrictive")]
    InsecureKeyPermissions,
    #[error("secure key-file handling is not implemented for this operating system")]
    KeyProtectionUnsupported,
    #[error("secret key file already exists; overwrite is forbidden")]
    KeyAlreadyExists,
    #[error("secure random generator failed")]
    Random,
    #[error("invalid secret context")]
    InvalidContext,
    #[error("secret envelope is malformed or uses an unsupported version")]
    InvalidEnvelope,
    #[error("secret authentication failed (wrong key/context or modified ciphertext)")]
    AuthenticationFailed,
    #[error("filesystem operation failed")]
    Io(#[from] std::io::Error),
}

#[derive(Clone)]
pub struct SecretStore {
    key: [u8; KEY_BYTES],
}

impl SecretStore {
    /// Construct from a key obtained from an OS-protected key provider.
    /// The caller is responsible for secure provisioning and memory lifetime.
    pub fn from_key(key: &[u8]) -> Result<Self, SecretStoreError> {
        let key: [u8; KEY_BYTES] = key.try_into().map_err(|_| SecretStoreError::InvalidKey)?;
        Ok(Self { key })
    }

    /// Read a dedicated key file. POSIX requires owner-only permissions (0600).
    /// Windows file-ACL provisioning is intentionally fail-closed until its
    /// dedicated ACL/DPAPI provider is implemented; use from_key with that provider.
    pub fn from_key_file(path: impl AsRef<Path>) -> Result<Self, SecretStoreError> {
        let path = path.as_ref();
        #[cfg(windows)]
        let _ = path;
        #[cfg(not(any(unix, windows)))]
        let _ = path;
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)
                .map_err(|_| SecretStoreError::InvalidKeyFile)?
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = file.metadata()?;
            if !metadata.is_file() { return Err(SecretStoreError::InvalidKeyFile); }
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(SecretStoreError::InsecureKeyPermissions);
            }
        }
        #[cfg(windows)]
        {
            return Err(SecretStoreError::KeyProtectionUnsupported);
        }
        #[cfg(not(any(unix, windows)))]
        {
            return Err(SecretStoreError::KeyProtectionUnsupported);
        }
        #[cfg(unix)]
        {
            use std::io::Read;
            let mut key = Vec::new();
            file.read_to_end(&mut key)?;
            Self::from_key(&key)
        }
    }

    /// Provision a new POSIX key file exactly once with mode 0600.
    /// Existing paths are never overwritten. Windows provisioning is fail-closed.
    pub fn generate_key_file(path: impl AsRef<Path>) -> Result<(), SecretStoreError> {
        #[cfg(windows)]
        {
            let _ = path;
            return Err(SecretStoreError::KeyProtectionUnsupported);
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = path;
            return Err(SecretStoreError::KeyProtectionUnsupported);
        }
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut key = [0u8; KEY_BYTES];
            getrandom::getrandom(&mut key).map_err(|_| SecretStoreError::Random)?;
            let mut file = fs::OpenOptions::new()
                .write(true).create_new(true).mode(0o600).open(path)
                .map_err(|error| if error.kind() == std::io::ErrorKind::AlreadyExists {
                    SecretStoreError::KeyAlreadyExists
                } else { SecretStoreError::Io(error) })?;
            file.write_all(&key)?;
            file.sync_all()?;
            key.fill(0);
            Ok(())
        }
    }

    fn aad(context: &str) -> Result<Vec<u8>, SecretStoreError> {
        if context.is_empty() || context.chars().count() > 512 {
            return Err(SecretStoreError::InvalidContext);
        }
        Ok(format!("AVIC-SecretStore-v1:{context}").into_bytes())
    }

    /// Returns the exact padded Base64URL envelope used by the Python v1 store.
    pub fn encrypt(&self, plaintext: &[u8], context: &str) -> Result<String, SecretStoreError> {
        let aad = Self::aad(context)?;
        let mut nonce_bytes = [0u8; NONCE_BYTES];
        getrandom::getrandom(&mut nonce_bytes).map_err(|_| SecretStoreError::Random)?;
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| SecretStoreError::InvalidKey)?;
        let encrypted = cipher.encrypt(Nonce::from_slice(&nonce_bytes), Payload { msg: plaintext, aad: &aad })
            .map_err(|_| SecretStoreError::AuthenticationFailed)?;
        let mut packed = Vec::with_capacity(MAGIC.len() + 1 + NONCE_BYTES + encrypted.len());
        packed.extend_from_slice(MAGIC);
        packed.push(VERSION);
        packed.extend_from_slice(&nonce_bytes);
        packed.extend_from_slice(&encrypted);
        Ok(URL_SAFE.encode(packed))
    }

    pub fn decrypt(&self, envelope: &str, context: &str) -> Result<Vec<u8>, SecretStoreError> {
        let aad = Self::aad(context)?;
        let packed = URL_SAFE.decode(envelope.as_bytes()).map_err(|_| SecretStoreError::InvalidEnvelope)?;
        let header_len = MAGIC.len() + 1 + NONCE_BYTES;
        if packed.len() < header_len + TAG_BYTES || !packed.starts_with(MAGIC)
            || packed[MAGIC.len()] != VERSION {
            return Err(SecretStoreError::InvalidEnvelope);
        }
        let nonce = &packed[MAGIC.len() + 1..header_len];
        let ciphertext = &packed[header_len..];
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| SecretStoreError::InvalidKey)?;
        cipher.decrypt(Nonce::from_slice(nonce), Payload { msg: ciphertext, aad: &aad })
            .map_err(|_| SecretStoreError::AuthenticationFailed)
    }

    pub fn rotate_envelope(
        envelope: &str,
        context: &str,
        old_store: &Self,
        new_store: &Self,
    ) -> Result<String, SecretStoreError> {
        let plaintext = old_store.decrypt(envelope, context)?;
        new_store.encrypt(&plaintext, context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(seed: u8) -> [u8; KEY_BYTES] { [seed; KEY_BYTES] }

    #[test]
    fn v1_envelope_matches_legacy_magic_version_and_padded_base64url() {
        let store = SecretStore::from_key(&key(7)).unwrap();
        let envelope = store.encrypt(b"totp-secret", "totp:user-123").unwrap();
        let packed = URL_SAFE.decode(envelope.as_bytes()).unwrap();
        assert_eq!(&packed[..7], b"AVICSEC");
        assert_eq!(packed[7], 1);
        assert_eq!(packed.len(), 7 + 1 + 12 + b"totp-secret".len() + 16);
        assert!(envelope.ends_with('=') || envelope.len() % 4 == 0);
        assert_eq!(store.decrypt(&envelope, "totp:user-123").unwrap(), b"totp-secret");
    }

    #[test]
    fn decrypts_exact_python_secretstore_v1_fixture() {
        let store = SecretStore::from_key(&key(7)).unwrap();
        let fixture = "QVZJQ1NFQwEAAQIDBAUGBwgJCgtSw7onRDqdGTL6tdfRCDSq0dE0S4HzXa8OYN0iUc5aSg==";
        assert_eq!(store.decrypt(fixture, "totp:fixture-user").unwrap(), b"JBSWY3DPEHPK3PXP");
    }

    #[test]
    fn wrong_context_key_and_tampered_ciphertext_fail_closed() {
        let store = SecretStore::from_key(&key(1)).unwrap();
        let other = SecretStore::from_key(&key(2)).unwrap();
        let envelope = store.encrypt(b"private", "totp:user-1").unwrap();
        assert!(matches!(store.decrypt(&envelope, "totp:user-2"), Err(SecretStoreError::AuthenticationFailed)));
        assert!(matches!(other.decrypt(&envelope, "totp:user-1"), Err(SecretStoreError::AuthenticationFailed)));
        let mut bytes = URL_SAFE.decode(envelope.as_bytes()).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        let tampered = URL_SAFE.encode(bytes);
        assert!(matches!(store.decrypt(&tampered, "totp:user-1"), Err(SecretStoreError::AuthenticationFailed)));
    }

    #[test]
    fn key_and_envelope_validation_is_strict() {
        assert!(matches!(SecretStore::from_key(&[0; 31]), Err(SecretStoreError::InvalidKey)));
        let store = SecretStore::from_key(&key(3)).unwrap();
        assert!(matches!(store.decrypt("not-base64", "ctx"), Err(SecretStoreError::InvalidEnvelope)));
        assert!(matches!(store.encrypt(b"x", ""), Err(SecretStoreError::InvalidContext)));
        assert!(matches!(store.encrypt(b"x", &"x".repeat(513)), Err(SecretStoreError::InvalidContext)));
    }

    #[test]
    fn key_rotation_preserves_plaintext_and_changes_ciphertext() {
        let old = SecretStore::from_key(&key(4)).unwrap();
        let new = SecretStore::from_key(&key(5)).unwrap();
        let envelope = old.encrypt(b"recovery-material", "totp:user-9").unwrap();
        let rotated = SecretStore::rotate_envelope(&envelope, "totp:user-9", &old, &new).unwrap();
        assert_ne!(rotated, envelope);
        assert_eq!(new.decrypt(&rotated, "totp:user-9").unwrap(), b"recovery-material");
        assert!(old.decrypt(&rotated, "totp:user-9").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn key_file_is_owner_only_and_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.key");
        SecretStore::generate_key_file(&path).unwrap();
        let store = SecretStore::from_key_file(&path).unwrap();
        assert!(SecretStore::generate_key_file(&path).is_err());
        assert_eq!(store.key.len(), KEY_BYTES);
    }
}

//! Versioned AES-256-GCM envelope encryption for AVIC secrets.
//!
//! This module is a cryptographic primitive, not an operating-system key store.
//! A production KeyProvider must obtain keys from protected OS/service storage;
//! it must never persist key material beside the encrypted envelope.

use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::{error::Error, fmt};
use zeroize::Zeroizing;
#[cfg(target_os = "linux")]
use subtle::ConstantTimeEq;

const ENVELOPE_VERSION: u8 = 1;
const NONCE_BYTES: usize = 12;
const MAX_CONTEXT_BYTES: usize = 1024;
const MAX_CIPHERTEXT_BYTES: usize = 16 * 1024 * 1024 + 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretStoreError {
    InvalidKeyId,
    InvalidContext,
    InvalidPlaintextSize,
    UnsupportedVersion,
    MalformedEnvelope,
    KeyUnavailable,
    AuthenticationFailed,
    RandomnessUnavailable,
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKeyId => f.write_str("invalid secret encryption key identifier"),
            Self::InvalidContext => f.write_str("invalid secret encryption context"),
            Self::InvalidPlaintextSize => f.write_str("secret exceeds the configured size limit"),
            Self::UnsupportedVersion => f.write_str("unsupported encrypted secret version"),
            Self::MalformedEnvelope => f.write_str("malformed encrypted secret envelope"),
            Self::KeyUnavailable => f.write_str("secret encryption key is unavailable"),
            Self::AuthenticationFailed => f.write_str("encrypted secret authentication failed"),
            Self::RandomnessUnavailable => f.write_str("operating-system randomness source is unavailable"),
        }
    }
}

impl Error for SecretStoreError {}

/// Key bytes are held in zeroizing memory and must originate from a protected
/// key provider. The key identifier is public metadata, not key material.
pub struct SecretKey {
    key_id: String,
    bytes: Zeroizing<[u8; 32]>,
}

impl SecretKey {
    pub fn new(key_id: impl Into<String>, bytes: [u8; 32]) -> Result<Self, SecretStoreError> {
        let key_id = key_id.into();
        if key_id.is_empty()
            || key_id.len() > 128
            || !key_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(SecretStoreError::InvalidKeyId);
        }
        Ok(Self { key_id, bytes: Zeroizing::new(bytes) })
    }

    fn expose(&self) -> &[u8; 32] {
        &self.bytes
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn matches_bytes(&self, candidate: &[u8; 32]) -> bool {
        bool::from(self.bytes.ct_eq(candidate))
    }
}

/// Implementations must protect key material outside the encrypted database.
/// key_by_id must retain old keys for as long as envelopes encrypted with them
/// remain in use, enabling controlled key rotation.
pub trait SecretKeyProvider: Send + Sync {
    fn active_key(&self) -> Result<SecretKey, SecretStoreError>;
    fn key_by_id(&self, key_id: &str) -> Result<SecretKey, SecretStoreError>;
}

/// Serializable ciphertext envelope. Never place plaintext or key bytes here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncryptedSecret {
    pub version: u8,
    pub key_id: String,
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

pub struct SecretStore<P> {
    keys: P,
}

impl<P: SecretKeyProvider> SecretStore<P> {
    pub fn new(keys: P) -> Self {
        Self { keys }
    }

    /// Encrypts a secret and binds it to a caller-supplied resource context.
    /// Reusing the same nonce with the same key is cryptographically forbidden;
    /// every call obtains a fresh nonce from the operating-system RNG.
    pub fn seal(&self, context: &str, plaintext: &[u8]) -> Result<EncryptedSecret, SecretStoreError> {
        validate_context(context)?;
        if plaintext.len() > MAX_CIPHERTEXT_BYTES - 16 {
            return Err(SecretStoreError::InvalidPlaintextSize);
        }

        let key = self.keys.active_key()?;
        let cipher = Aes256Gcm::new_from_slice(key.expose())
            .map_err(|_| SecretStoreError::KeyUnavailable)?;
        let mut nonce = [0u8; NONCE_BYTES];
        OsRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| SecretStoreError::RandomnessUnavailable)?;
        let aad = associated_data(context);
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: plaintext, aad: &aad })
            .map_err(|_| SecretStoreError::AuthenticationFailed)?;

        Ok(EncryptedSecret {
            version: ENVELOPE_VERSION,
            key_id: key.key_id.clone(),
            nonce: nonce.to_vec(),
            ciphertext,
        })
    }

    /// Decrypts only when both the key and resource context match the envelope.
    pub fn open(&self, context: &str, envelope: &EncryptedSecret) -> Result<Zeroizing<Vec<u8>>, SecretStoreError> {
        validate_context(context)?;
        if envelope.version != ENVELOPE_VERSION {
            return Err(SecretStoreError::UnsupportedVersion);
        }
        if envelope.nonce.len() != NONCE_BYTES
            || envelope.ciphertext.len() < 16
            || envelope.ciphertext.len() > MAX_CIPHERTEXT_BYTES
            || envelope.key_id.is_empty()
        {
            return Err(SecretStoreError::MalformedEnvelope);
        }

        let key = self.keys.key_by_id(&envelope.key_id)?;
        if key.key_id != envelope.key_id {
            return Err(SecretStoreError::KeyUnavailable);
        }
        let cipher = Aes256Gcm::new_from_slice(key.expose())
            .map_err(|_| SecretStoreError::KeyUnavailable)?;
        let aad = associated_data(context);
        cipher
            .decrypt(
                Nonce::from_slice(&envelope.nonce),
                Payload { msg: &envelope.ciphertext, aad: &aad },
            )
            .map(Zeroizing::new)
            .map_err(|_| SecretStoreError::AuthenticationFailed)
    }
}

fn validate_context(context: &str) -> Result<(), SecretStoreError> {
    if context.is_empty() || context.len() > MAX_CONTEXT_BYTES || context.as_bytes().contains(&0) {
        return Err(SecretStoreError::InvalidContext);
    }
    Ok(())
}

fn associated_data(context: &str) -> Vec<u8> {
    let mut aad = b"AVIC-SECRET-V1\0".to_vec();
    aad.extend_from_slice(context.as_bytes());
    aad
}


impl<T: SecretKeyProvider + ?Sized> SecretKeyProvider for std::sync::Arc<T> {
    fn active_key(&self) -> Result<SecretKey, SecretStoreError> {
        (**self).active_key()
    }

    fn key_by_id(&self, key_id: &str) -> Result<SecretKey, SecretStoreError> {
        (**self).key_by_id(key_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct TestKeys {
        active_id: String,
        active: [u8; 32],
        old_id: String,
        old: [u8; 32],
    }

    impl SecretKeyProvider for TestKeys {
        fn active_key(&self) -> Result<SecretKey, SecretStoreError> {
            SecretKey::new(self.active_id.clone(), self.active)
        }

        fn key_by_id(&self, key_id: &str) -> Result<SecretKey, SecretStoreError> {
            if key_id == self.active_id {
                SecretKey::new(self.active_id.clone(), self.active)
            } else if key_id == self.old_id {
                SecretKey::new(self.old_id.clone(), self.old)
            } else {
                Err(SecretStoreError::KeyUnavailable)
            }
        }
    }

    fn store() -> SecretStore<TestKeys> {
        SecretStore::new(TestKeys {
            active_id: "key-current".into(),
            active: [7u8; 32],
            old_id: "key-previous".into(),
            old: [3u8; 32],
        })
    }

    #[test]
    fn round_trip_uses_versioned_authenticated_envelope() {
        let store = store();
        let sealed = store.seal("station/one/device/password", b"correct horse battery staple").unwrap();
        assert_eq!(sealed.version, ENVELOPE_VERSION);
        assert_eq!(sealed.nonce.len(), NONCE_BYTES);
        assert_ne!(sealed.ciphertext, b"correct horse battery staple");
        assert_eq!(
            store.open("station/one/device/password", &sealed).unwrap().as_slice(),
            b"correct horse battery staple"
        );
    }

    #[test]
    fn context_is_authenticated_and_cannot_be_replayed_for_another_resource() {
        let store = store();
        let sealed = store.seal("station/one/device-a", b"secret").unwrap();
        assert_eq!(
            store.open("station/one/device-b", &sealed),
            Err(SecretStoreError::AuthenticationFailed)
        );
    }

    #[test]
    fn ciphertext_tampering_fails_closed() {
        let store = store();
        let mut sealed = store.seal("project/p1/credential", b"secret").unwrap();
        sealed.ciphertext[0] ^= 0x80;
        assert_eq!(
            store.open("project/p1/credential", &sealed),
            Err(SecretStoreError::AuthenticationFailed)
        );
    }

    #[test]
    fn unknown_key_and_malformed_envelopes_fail_closed() {
        let store = store();
        let mut sealed = store.seal("station/s1/secret", b"secret").unwrap();
        sealed.key_id = "missing-key".into();
        assert_eq!(store.open("station/s1/secret", &sealed), Err(SecretStoreError::KeyUnavailable));
        sealed.key_id = "key-current".into();
        sealed.nonce.clear();
        assert_eq!(store.open("station/s1/secret", &sealed), Err(SecretStoreError::MalformedEnvelope));
    }

    #[test]
    fn old_keys_remain_readable_during_rotation() {
        let store = store();
        let old = EncryptedSecret {
            version: ENVELOPE_VERSION,
            key_id: "key-previous".into(),
            nonce: vec![0u8; NONCE_BYTES],
            ciphertext: {
                let old_cipher = Aes256Gcm::new_from_slice(&[3u8; 32]).unwrap();
                old_cipher.encrypt(
                    Nonce::from_slice(&[0u8; NONCE_BYTES]),
                    Payload { msg: b"legacy secret", aad: &associated_data("station/s1/secret") },
                ).unwrap()
            },
        };
        assert_eq!(store.open("station/s1/secret", &old).unwrap().as_slice(), b"legacy secret");
    }
}


impl<T: SecretKeyProvider + ?Sized> SecretKeyProvider for std::sync::Arc<T> {
    fn active_key(&self) -> Result<SecretKey, SecretStoreError> {
        (**self).active_key()
    }

    fn key_by_id(&self, key_id: &str) -> Result<SecretKey, SecretStoreError> {
        (**self).key_by_id(key_id)
    }
}

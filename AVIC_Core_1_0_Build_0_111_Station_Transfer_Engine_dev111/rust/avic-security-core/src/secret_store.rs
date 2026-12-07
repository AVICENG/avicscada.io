//! Context-bound AES-256-GCM envelope encryption for small AVIC secrets.
//!
//! Key provisioning and platform ACL enforcement are intentionally separate.
//! Callers must obtain the key from a trusted provider; this module never
//! creates, rotates, persists, or recovers key material.

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use std::fmt;
use zeroize::{Zeroize, Zeroizing};

const ENVELOPE_MAGIC: &[u8; 4] = b"AVSS";
const ENVELOPE_VERSION: u8 = 1;
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const HEADER_BYTES: usize = ENVELOPE_MAGIC.len() + 1 + NONCE_BYTES;
const MAX_CONTEXT_BYTES: usize = 256;
pub const MAX_SECRET_PLAINTEXT_BYTES: usize = 64 * 1024;
const SECRET_STORE_DOMAIN: &[u8] = b"AVIC/SECRET-STORE/AES-256-GCM";

/// A non-copyable 256-bit key. Its backing bytes are zeroized on drop.
pub struct SecretStoreKey(Zeroizing<[u8; 32]>);

impl SecretStoreKey {
    /// Construct from key material supplied by a trusted external provider.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for SecretStoreKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretStoreKey([REDACTED])")
    }
}

/// Versioned ciphertext envelope. Debug output never includes ciphertext bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretEnvelope(Vec<u8>);

impl SecretEnvelope {
    /// Parse an envelope from its persisted binary representation.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SecretStoreError> {
        validate_envelope(bytes)?;
        Ok(Self(bytes.to_vec()))
    }

    /// Borrow the exact bytes to persist. These bytes contain no plaintext key.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for SecretEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretEnvelope")
            .field("version", &self.0.get(4))
            .field("encoded_len", &self.0.len())
            .field("payload", &"[CIPHERTEXT]")
            .finish()
    }
}

/// Deliberately generic decryption failure: callers cannot distinguish a wrong
/// key, wrong context, malformed envelope, unsupported version, or bad tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretStoreError {
    InvalidContext,
    PlaintextTooLarge,
    EncryptionUnavailable,
    DecryptionFailed,
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidContext => f.write_str("invalid SecretStore context"),
            Self::PlaintextTooLarge => f.write_str("SecretStore plaintext exceeds the size limit"),
            Self::EncryptionUnavailable => f.write_str("SecretStore encryption unavailable"),
            Self::DecryptionFailed => f.write_str("SecretStore decryption failed"),
        }
    }
}

impl std::error::Error for SecretStoreError {}

/// AES-256-GCM with a versioned envelope and caller-bound associated data.
pub struct SecretStore {
    key: SecretStoreKey,
}

impl SecretStore {
    /// Open a SecretStore using key material from an already trusted provider.
    /// This method performs no key generation or filesystem provisioning.
    pub fn new(key: SecretStoreKey) -> Self {
        Self { key }
    }

    /// Encrypt binary or UTF-8 data for one stable purpose/context.
    pub fn encrypt(
        &self,
        context: &str,
        plaintext: &[u8],
    ) -> Result<SecretEnvelope, SecretStoreError> {
        validate_context(context)?;
        if plaintext.len() > MAX_SECRET_PLAINTEXT_BYTES {
            return Err(SecretStoreError::PlaintextTooLarge);
        }

        let cipher = Aes256Gcm::new_from_slice(self.key.as_bytes())
            .map_err(|_| SecretStoreError::EncryptionUnavailable)?;
        let mut nonce_bytes = [0u8; NONCE_BYTES];
        getrandom::getrandom(&mut nonce_bytes)
            .map_err(|_| SecretStoreError::EncryptionUnavailable)?;
        let aad = associated_data(context);
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| SecretStoreError::EncryptionUnavailable)?;

        let mut envelope = Vec::with_capacity(HEADER_BYTES + ciphertext.len());
        envelope.extend_from_slice(ENVELOPE_MAGIC);
        envelope.push(ENVELOPE_VERSION);
        envelope.extend_from_slice(&nonce_bytes);
        envelope.extend_from_slice(&ciphertext);
        nonce_bytes.zeroize();
        Ok(SecretEnvelope(envelope))
    }

    /// Re-encrypt one envelope under a destination store key. The caller
    /// remains responsible for atomically persisting the returned envelope
    /// and retaining the old key until the complete migration is verified.
    pub fn reencrypt_to(
        &self,
        context: &str,
        envelope: &SecretEnvelope,
        destination: &SecretStore,
    ) -> Result<SecretEnvelope, SecretStoreError> {
        let plaintext = self.decrypt(context, envelope)?;
        destination.encrypt(context, &plaintext)
    }

    /// Decrypt only when the exact original purpose/context is supplied.
    pub fn decrypt(
        &self,
        context: &str,
        envelope: &SecretEnvelope,
    ) -> Result<Zeroizing<Vec<u8>>, SecretStoreError> {
        validate_context(context).map_err(|_| SecretStoreError::DecryptionFailed)?;
        validate_envelope(&envelope.0)?;
        let cipher = Aes256Gcm::new_from_slice(self.key.as_bytes())
            .map_err(|_| SecretStoreError::DecryptionFailed)?;
        let nonce = Nonce::from_slice(&envelope.0[ENVELOPE_MAGIC.len() + 1..HEADER_BYTES]);
        let aad = associated_data(context);
        let plaintext = cipher
            .decrypt(
                nonce,
                Payload {
                    msg: &envelope.0[HEADER_BYTES..],
                    aad: &aad,
                },
            )
            .map_err(|_| SecretStoreError::DecryptionFailed)?;
        if plaintext.len() > MAX_SECRET_PLAINTEXT_BYTES {
            return Err(SecretStoreError::DecryptionFailed);
        }
        Ok(Zeroizing::new(plaintext))
    }
}

fn validate_context(context: &str) -> Result<(), SecretStoreError> {
    if context.is_empty()
        || context.len() > MAX_CONTEXT_BYTES
        || context.chars().any(char::is_control)
    {
        return Err(SecretStoreError::InvalidContext);
    }
    Ok(())
}

fn associated_data(context: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(SECRET_STORE_DOMAIN.len() + 1 + 2 + context.len());
    aad.extend_from_slice(SECRET_STORE_DOMAIN);
    aad.push(ENVELOPE_VERSION);
    aad.extend_from_slice(&(context.len() as u16).to_be_bytes());
    aad.extend_from_slice(context.as_bytes());
    aad
}

fn validate_envelope(bytes: &[u8]) -> Result<(), SecretStoreError> {
    let minimum = HEADER_BYTES + TAG_BYTES;
    let maximum = HEADER_BYTES + MAX_SECRET_PLAINTEXT_BYTES + TAG_BYTES;
    if bytes.len() < minimum
        || bytes.len() > maximum
        || &bytes[..ENVELOPE_MAGIC.len()] != ENVELOPE_MAGIC
        || bytes[ENVELOPE_MAGIC.len()] != ENVELOPE_VERSION
    {
        return Err(SecretStoreError::DecryptionFailed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with_key(value: u8) -> SecretStore {
        SecretStore::new(SecretStoreKey::from_bytes([value; 32]))
    }

    #[test]
    fn encrypts_and_decrypts_utf8_and_binary_payloads() {
        let store = store_with_key(7);
        let text = store
            .encrypt("totp:user-123", "секретное значение".as_bytes())
            .unwrap();
        let opened = store.decrypt("totp:user-123", &text).unwrap();
        assert_eq!(&opened[..], "секретное значение".as_bytes());

        let binary = [0, 1, 2, 0xff, 0x80, 42];
        let envelope = store.encrypt("driver:credential-7", &binary).unwrap();
        let opened = store.decrypt("driver:credential-7", &envelope).unwrap();
        assert_eq!(&opened[..], &binary);
    }

    #[test]
    fn identical_plaintext_uses_distinct_random_nonces() {
        let store = store_with_key(8);
        let first = store.encrypt("totp:user-123", b"same").unwrap();
        let second = store.encrypt("totp:user-123", b"same").unwrap();
        assert_ne!(
            &first.as_bytes()[ENVELOPE_MAGIC.len() + 1..HEADER_BYTES],
            &second.as_bytes()[ENVELOPE_MAGIC.len() + 1..HEADER_BYTES]
        );
        assert_ne!(first.as_bytes(), second.as_bytes());
    }

    #[test]
    fn wrong_key_and_wrong_context_fail_with_same_error() {
        let source = store_with_key(9);
        let envelope = source.encrypt("totp:user-123", b"seed").unwrap();
        assert_eq!(
            source.decrypt("totp:other-user", &envelope).unwrap_err(),
            SecretStoreError::DecryptionFailed
        );
        assert_eq!(
            store_with_key(10)
                .decrypt("totp:user-123", &envelope)
                .unwrap_err(),
            SecretStoreError::DecryptionFailed
        );
    }

    #[test]
    fn tampered_nonce_ciphertext_and_tag_are_rejected() {
        let store = store_with_key(11);
        let envelope = store.encrypt("totp:user-123", b"seed material").unwrap();
        for index in [
            ENVELOPE_MAGIC.len() + 1,
            HEADER_BYTES,
            envelope.as_bytes().len() - 1,
        ] {
            let mut tampered = envelope.as_bytes().to_vec();
            tampered[index] ^= 0x40;
            let parsed = SecretEnvelope::from_bytes(&tampered).unwrap();
            assert_eq!(
                store.decrypt("totp:user-123", &parsed).unwrap_err(),
                SecretStoreError::DecryptionFailed
            );
        }
    }

    #[test]
    fn malformed_truncated_and_unknown_version_envelopes_fail_closed() {
        assert_eq!(
            SecretEnvelope::from_bytes(b"AVSS\x01").unwrap_err(),
            SecretStoreError::DecryptionFailed
        );
        let store = store_with_key(12);
        let valid = store.encrypt("totp:user-123", b"seed").unwrap();
        let mut truncated = valid.as_bytes().to_vec();
        truncated.truncate(HEADER_BYTES + TAG_BYTES - 1);
        assert_eq!(
            SecretEnvelope::from_bytes(&truncated).unwrap_err(),
            SecretStoreError::DecryptionFailed
        );
        let mut unknown = valid.as_bytes().to_vec();
        unknown[4] = 2;
        assert_eq!(
            SecretEnvelope::from_bytes(&unknown).unwrap_err(),
            SecretStoreError::DecryptionFailed
        );
    }

    #[test]
    fn oversized_plaintext_and_invalid_context_are_rejected_before_encryption() {
        let store = store_with_key(13);
        let oversized = vec![0u8; MAX_SECRET_PLAINTEXT_BYTES + 1];
        assert_eq!(
            store.encrypt("totp:user-123", &oversized).unwrap_err(),
            SecretStoreError::PlaintextTooLarge
        );
        assert_eq!(
            store.encrypt("", b"seed").unwrap_err(),
            SecretStoreError::InvalidContext
        );
        assert_eq!(
            store.encrypt("totp:\nuser", b"seed").unwrap_err(),
            SecretStoreError::InvalidContext
        );
        assert_eq!(
            store
                .encrypt(&"x".repeat(MAX_CONTEXT_BYTES + 1), b"seed")
                .unwrap_err(),
            SecretStoreError::InvalidContext
        );
    }

    #[test]
    fn explicit_rotation_reencrypts_under_new_key_and_old_key_cannot_open_it() {
        let old_store = store_with_key(21);
        let new_store = store_with_key(22);
        let original = old_store
            .encrypt("totp:user-rotation", b"totp seed bytes")
            .unwrap();

        let rotated = old_store
            .reencrypt_to("totp:user-rotation", &original, &new_store)
            .unwrap();

        assert_ne!(original.as_bytes(), rotated.as_bytes());
        assert_eq!(
            &new_store
                .decrypt("totp:user-rotation", &rotated)
                .unwrap()[..],
            b"totp seed bytes"
        );
        assert_eq!(
            old_store.decrypt("totp:user-rotation", &rotated),
            Err(SecretStoreError::DecryptionFailed)
        );
        assert_eq!(
            old_store.reencrypt_to("totp:wrong-user", &original, &new_store),
            Err(SecretStoreError::DecryptionFailed)
        );
    }

    #[test]
    fn debug_output_redacts_key_material() {
        let key = SecretStoreKey::from_bytes([0xa5; 32]);
        let rendered = format!("{key:?}");
        assert!(rendered.contains("REDACTED"));
        assert!(!rendered.contains("a5a5"));
    }
}

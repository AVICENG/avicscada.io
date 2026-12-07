//! Security primitives for AVIC Workbench user authentication.
//!
//! This crate is deliberately separate from avic-system-runtime::session_auth:
//! Workbench user sessions must never be confused with Supervisor ↔ Station
//! Runtime IPC sessions. This first slice provides password hashing, opaque
//! token issuance, token hashing and session-lifetime validation only.
//!
//! Durable user/session repositories, login throttling/lockout, scoped RBAC
//! persistence, atomic hash-chained RBAC audit and one-time first-admin
//! bootstrap are implemented as Rust services. MFA, SecretStore encryption,
//! the OS-privileged setup CLI, trusted HTTP middleware and API hosting remain
//! separate slices. Do not expose an API router until those services are
//! composed fail-closed.

use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use zeroize::Zeroize;

const SESSION_TOKEN_DOMAIN: &[u8] = b"AVIC/WORKBENCH/SESSION-TOKEN/V1";
const CSRF_TOKEN_DOMAIN: &[u8] = b"AVIC/WORKBENCH/CSRF-TOKEN/V1";
#[allow(dead_code)] // Consumed by the pending trusted local bootstrap adapter.
const BOOTSTRAP_TOKEN_DOMAIN: &[u8] = b"AVIC/WORKBENCH/FIRST-ADMIN-BOOTSTRAP/V1";
const TOKEN_BYTES: usize = 32;
const MAX_PASSWORD_BYTES: usize = 4096;
pub const MIN_PASSWORD_CHARACTERS: usize = 12;
pub const MAX_PASSWORD_CHARACTERS: usize = 1024;

pub mod key_file;
pub mod login;
pub mod rbac;
pub mod secret_store;
pub mod store;

/// Argon2id PHC string. The value contains the salt and algorithm parameters,
/// but never the plaintext password.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordVerifierString(String);

impl fmt::Debug for PasswordVerifierString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PasswordVerifierString([REDACTED])")
    }
}

impl PasswordVerifierString {
    pub fn as_phc(&self) -> &str {
        &self.0
    }

    /// Import a PHC verifier from a trusted persistence layer.
    /// Verification still fails closed for malformed or unsupported strings.
    pub fn from_phc(value: String) -> Result<Self, SecurityError> {
        if !value.starts_with("$argon2id$") || value.len() > 1024 {
            return Err(SecurityError::InvalidPasswordVerifier);
        }
        let parsed =
            PasswordHash::new(&value).map_err(|_| SecurityError::InvalidPasswordVerifier)?;

        // Never trust KDF cost parameters loaded from a writable/corrupt
        // persistence file. Argon2 verifies using the PHC parameters, so an
        // attacker-controlled m/t/p tuple could otherwise exhaust CPU/RAM.
        // This crate currently creates only the following Argon2id profile.
        if parsed.algorithm.as_str() != "argon2id"
            || parsed.version != Some(19)
            || parsed.params.to_string() != "m=19456,t=2,p=1"
            || parsed.hash.as_ref().map(|output| output.len()) != Some(32)
            || parsed.salt.as_ref().map(|salt| salt.len()).unwrap_or(0) < 8
        {
            return Err(SecurityError::InvalidPasswordVerifier);
        }
        Ok(Self(value))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecurityError {
    InvalidPasswordLength,
    InvalidPasswordVerifier,
    PasswordHashingFailed,
    EntropyUnavailable,
    InvalidToken,
    InvalidSessionRecord,
}

pub fn validate_password(password: &str) -> Result<(), SecurityError> {
    let characters = password.chars().count();
    if !(MIN_PASSWORD_CHARACTERS..=MAX_PASSWORD_CHARACTERS).contains(&characters)
        || password.len() > MAX_PASSWORD_BYTES
    {
        return Err(SecurityError::InvalidPasswordLength);
    }
    Ok(())
}

/// Hash a new password with the Argon2 crate's Argon2id default parameters.
/// The resulting PHC verifier is intended for durable storage; never store the
/// plaintext password or return it from an API.
pub fn hash_password(password: &str) -> Result<PasswordVerifierString, SecurityError> {
    validate_password(password)?;
    let salt = SaltString::generate(&mut OsRng);
    let encoded = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| SecurityError::PasswordHashingFailed)?
        .to_string();
    PasswordVerifierString::from_phc(encoded)
}

/// Verify a candidate password. A malformed stored verifier is an error;
/// a valid verifier with a wrong password returns Ok(false).
pub fn verify_password(
    password: &str,
    verifier: &PasswordVerifierString,
) -> Result<bool, SecurityError> {
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(SecurityError::InvalidPasswordLength);
    }
    let parsed =
        PasswordHash::new(verifier.as_phc()).map_err(|_| SecurityError::InvalidPasswordVerifier)?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

/// Secret token wrapper. Debug output is always redacted and the in-memory
/// string is zeroized when dropped. Callers should expose it only as an
/// HttpOnly cookie (session) or a CSRF response value.
pub struct SecretToken(String);

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretToken([REDACTED])")
    }
}

impl SecretToken {
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn session_lookup_hash(&self) -> Result<TokenHash, SecurityError> {
        hash_session_token(&self.0)
    }

    pub fn csrf_storage_hash(&self) -> Result<TokenHash, SecurityError> {
        hash_csrf_token(&self.0)
    }
}

impl Drop for SecretToken {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Fixed-size, domain-separated SHA-256 digest suitable for token lookup.
/// It is not a password hash and must never be used for password storage.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenHash([u8; 32]);

impl fmt::Debug for TokenHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenHash([REDACTED])")
    }
}

impl TokenHash {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut encoded = String::with_capacity(64);
        for byte in self.0 {
            encoded.push(HEX[(byte >> 4) as usize] as char);
            encoded.push(HEX[(byte & 0x0f) as usize] as char);
        }
        encoded
    }

    pub fn matches_session_token(&self, token: &str) -> bool {
        hash_session_token(token)
            .map(|candidate| constant_time_eq(&self.0, &candidate.0))
            .unwrap_or(false)
    }

    pub fn matches_csrf_token(&self, token: &str) -> bool {
        hash_csrf_token(token)
            .map(|candidate| constant_time_eq(&self.0, &candidate.0))
            .unwrap_or(false)
    }

    #[allow(dead_code)] // Consumed by the pending trusted local bootstrap adapter.
    pub(crate) fn matches_bootstrap_challenge(&self, token: &str) -> bool {
        hash_bootstrap_challenge_token(token)
            .map(|candidate| constant_time_eq(&self.0, &candidate.0))
            .unwrap_or(false)
    }
}

pub fn hash_session_token(token: &str) -> Result<TokenHash, SecurityError> {
    token_hash(SESSION_TOKEN_DOMAIN, token)
}

pub fn hash_csrf_token(token: &str) -> Result<TokenHash, SecurityError> {
    token_hash(CSRF_TOKEN_DOMAIN, token)
}

/// Domain-separated digest used only for the one-time first-admin bootstrap.
#[allow(dead_code)] // Consumed by the pending trusted local bootstrap adapter.
pub(crate) fn hash_bootstrap_challenge_token(token: &str) -> Result<TokenHash, SecurityError> {
    token_hash(BOOTSTRAP_TOKEN_DOMAIN, token)
}

/// Generate a 256-bit one-time challenge for the trusted local installer.
/// The caller must display the secret once over a protected local channel.
#[allow(dead_code)] // Used by the trusted local bootstrap setup CLI once wired.
pub(crate) fn issue_bootstrap_challenge_token() -> Result<SecretToken, SecurityError> {
    issue_token()
}

fn token_hash(domain: &[u8], token: &str) -> Result<TokenHash, SecurityError> {
    let mut decoded = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| SecurityError::InvalidToken)?;
    if decoded.len() != TOKEN_BYTES {
        let mut decoded = decoded;
        decoded.zeroize();
        return Err(SecurityError::InvalidToken);
    }
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update((decoded.len() as u32).to_be_bytes());
    hasher.update(&decoded);
    decoded.zeroize();
    Ok(TokenHash(hasher.finalize().into()))
}

fn issue_token() -> Result<SecretToken, SecurityError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom_fill(&mut bytes)?;
    let encoded = URL_SAFE_NO_PAD.encode(bytes);
    bytes.zeroize();
    Ok(SecretToken(encoded))
}

fn getrandom_fill(bytes: &mut [u8]) -> Result<(), SecurityError> {
    getrandom::getrandom(bytes).map_err(|_| SecurityError::EntropyUnavailable)
}

pub struct IssuedSessionTokens {
    pub session: SecretToken,
    pub csrf: SecretToken,
}

impl fmt::Debug for IssuedSessionTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedSessionTokens")
            .field("session", &"[REDACTED]")
            .field("csrf", &"[REDACTED]")
            .finish()
    }
}

pub fn issue_session_tokens() -> Result<IssuedSessionTokens, SecurityError> {
    Ok(IssuedSessionTokens {
        session: issue_token()?,
        csrf: issue_token()?,
    })
}

/// Verify a CSRF token against the hash stored with a session. The caller must
/// additionally enforce same-origin policy and require CSRF on state-changing
/// requests; this primitive does not replace those HTTP controls.
pub fn verify_csrf_token(stored_hash: &TokenHash, candidate: &str) -> bool {
    stored_hash.matches_csrf_token(candidate)
}

fn constant_time_eq(left: &[u8; 32], right: &[u8; 32]) -> bool {
    left.iter()
        .zip(right.iter())
        .fold(0u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRecord {
    pub session_id: String,
    pub user_id: String,
    pub user_auth_epoch: u64,
    pub session_token_hash: TokenHash,
    pub csrf_token_hash: TokenHash,
    pub created_at_unix: u64,
    pub last_seen_at_unix: u64,
    pub absolute_expires_at_unix: u64,
    pub idle_timeout_seconds: u64,
    pub revoked_at_unix: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionValidity {
    Active,
    Revoked,
    AbsoluteExpired,
    IdleExpired,
    ClockRegression,
}

impl SessionRecord {
    pub fn validity_at(&self, now_unix: u64) -> Result<SessionValidity, SecurityError> {
        if self.session_id.trim().is_empty()
            || self.user_id.trim().is_empty()
            || self.idle_timeout_seconds == 0
            || self.absolute_expires_at_unix <= self.created_at_unix
            || self.last_seen_at_unix < self.created_at_unix
        {
            return Err(SecurityError::InvalidSessionRecord);
        }
        if self.revoked_at_unix.is_some() {
            return Ok(SessionValidity::Revoked);
        }
        if now_unix < self.last_seen_at_unix {
            return Ok(SessionValidity::ClockRegression);
        }
        if now_unix >= self.absolute_expires_at_unix {
            return Ok(SessionValidity::AbsoluteExpired);
        }
        if now_unix.saturating_sub(self.last_seen_at_unix) >= self.idle_timeout_seconds {
            return Ok(SessionValidity::IdleExpired);
        }
        Ok(SessionValidity::Active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argon2id_password_hash_verifies_and_uses_independent_salts() {
        let first = hash_password("correct horse battery staple").unwrap();
        let second = hash_password("correct horse battery staple").unwrap();
        assert_ne!(first.as_phc(), second.as_phc());
        assert!(first.as_phc().starts_with("$argon2id$"));
        assert!(verify_password("correct horse battery staple", &first).unwrap());
        assert!(!verify_password("incorrect horse battery staple", &first).unwrap());
        assert!(!format!("{first:?}").contains(first.as_phc()));
    }

    #[test]
    fn verification_checks_legacy_short_candidate_without_creation_policy_short_circuit() {
        let verifier = hash_password("correct horse battery staple").unwrap();
        assert_eq!(verify_password("short", &verifier), Ok(false));
    }

    #[test]
    fn password_policy_rejects_short_or_excessive_values() {
        assert_eq!(
            hash_password("too-short"),
            Err(SecurityError::InvalidPasswordLength)
        );
        assert_eq!(
            validate_password(&"x".repeat(MAX_PASSWORD_CHARACTERS + 1)),
            Err(SecurityError::InvalidPasswordLength)
        );
    }

    #[test]
    fn malformed_phc_verifier_fails_closed() {
        assert_eq!(
            PasswordVerifierString::from_phc("not-a-phc-hash".to_owned()),
            Err(SecurityError::InvalidPasswordVerifier)
        );
    }

    #[test]
    fn imported_phc_cost_parameters_are_bounded_to_the_supported_profile() {
        let verifier = hash_password("correct horse battery staple").unwrap();
        let excessive_cost = verifier.as_phc().replace("m=19456", "m=999999999");
        assert_eq!(
            PasswordVerifierString::from_phc(excessive_cost),
            Err(SecurityError::InvalidPasswordVerifier)
        );

        let unsupported_profile = verifier.as_phc().replace("t=2", "t=99");
        assert_eq!(
            PasswordVerifierString::from_phc(unsupported_profile),
            Err(SecurityError::InvalidPasswordVerifier)
        );
    }

    #[test]
    fn issued_session_and_csrf_tokens_are_distinct_and_unpersisted_as_plaintext() {
        let issued = issue_session_tokens().unwrap();
        assert_ne!(issued.session.expose(), issued.csrf.expose());
        assert_eq!(issued.session.expose().len(), 43);
        assert_eq!(issued.csrf.expose().len(), 43);
        assert_ne!(
            issued.session.session_lookup_hash().unwrap(),
            issued.csrf.csrf_storage_hash().unwrap()
        );
        assert!(!format!("{issued:?}").contains(issued.session.expose()));
        assert!(!format!("{issued:?}").contains(issued.csrf.expose()));
    }

    #[test]
    fn malformed_and_wrong_length_tokens_are_rejected() {
        assert_eq!(
            hash_session_token("short"),
            Err(SecurityError::InvalidToken)
        );
        let wrong_length = URL_SAFE_NO_PAD.encode([0x42u8; TOKEN_BYTES - 1]);
        assert_eq!(
            hash_session_token(&wrong_length),
            Err(SecurityError::InvalidToken)
        );
    }

    #[test]
    fn session_lookup_hash_matches_only_the_issued_session_token() {
        let issued = issue_session_tokens().unwrap();
        let stored_hash = issued.session.session_lookup_hash().unwrap();
        assert!(stored_hash.matches_session_token(issued.session.expose()));
        assert!(!stored_hash.matches_session_token(issued.csrf.expose()));
        assert!(!stored_hash.matches_session_token("invalid"));
    }

    #[test]
    fn csrf_verification_is_bound_to_token_purpose() {
        let issued = issue_session_tokens().unwrap();
        let csrf_hash = issued.csrf.csrf_storage_hash().unwrap();
        assert!(verify_csrf_token(&csrf_hash, issued.csrf.expose()));
        assert!(!verify_csrf_token(&csrf_hash, issued.session.expose()));
        assert!(!verify_csrf_token(&csrf_hash, "not-a-token"));
    }

    fn record() -> SessionRecord {
        let issued = issue_session_tokens().unwrap();
        SessionRecord {
            session_id: "session-01".to_owned(),
            user_id: "user-01".to_owned(),
            user_auth_epoch: 1,
            session_token_hash: issued.session.session_lookup_hash().unwrap(),
            csrf_token_hash: issued.csrf.csrf_storage_hash().unwrap(),
            created_at_unix: 100,
            last_seen_at_unix: 200,
            absolute_expires_at_unix: 900,
            idle_timeout_seconds: 300,
            revoked_at_unix: None,
        }
    }

    #[test]
    fn session_is_active_before_idle_and_absolute_deadlines() {
        assert_eq!(record().validity_at(499), Ok(SessionValidity::Active));
    }

    #[test]
    fn session_expires_at_idle_deadline() {
        assert_eq!(record().validity_at(500), Ok(SessionValidity::IdleExpired));
    }

    #[test]
    fn session_expires_at_absolute_deadline() {
        assert_eq!(
            record().validity_at(900),
            Ok(SessionValidity::AbsoluteExpired)
        );
    }

    #[test]
    fn revoked_session_and_clock_regression_fail_closed() {
        let mut revoked = record();
        revoked.revoked_at_unix = Some(300);
        assert_eq!(revoked.validity_at(301), Ok(SessionValidity::Revoked));
        assert_eq!(
            record().validity_at(199),
            Ok(SessionValidity::ClockRegression)
        );
    }
}

//! Certificate inventory metadata and fail-closed lifecycle state.
//!
//! This module deliberately stores only public certificate metadata and an
//! opaque protected-key handle. It never stores PEM private-key bytes,
//! passwords, or filesystem paths. Cryptographic parsing and platform key
//! storage are separate adapters and must produce validation evidence before
//! a certificate can become active.

use serde::{Deserialize, Serialize};
use std::{error::Error, fmt};

const MAX_ID_BYTES: usize = 256;
const MAX_SAN_COUNT: usize = 128;
const MAX_SAN_BYTES: usize = 253;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CertificateOwner {
    pub installation_id: String,
    pub host_id: String,
    pub station_id: Option<String>,
}

impl CertificateOwner {
    fn validate(&self) -> Result<(), CertificateError> {
        validate_identifier(&self.installation_id)?;
        validate_identifier(&self.host_id)?;
        if let Some(station_id) = &self.station_id {
            validate_identifier(station_id)?;
        }
        Ok(())
    }
}

/// Opaque reference to a key held by an OS/platform protected key store.
/// This is not a path and must not contain key material.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProtectedKeyHandle(String);

impl ProtectedKeyHandle {
    pub fn new(value: impl Into<String>) -> Result<Self, CertificateError> {
        let value = value.into();
        if value.trim().is_empty()
            || value.len() > MAX_ID_BYTES
            || value.chars().any(char::is_control)
        {
            return Err(CertificateError::InvalidKeyHandle);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CertificateLifecycleState {
    Pending,
    Active,
    Expiring,
    Expired,
    Revoked,
    Rejected,
    Replaced,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CertificateMetadata {
    pub certificate_id: String,
    pub owner: CertificateOwner,
    pub subject: String,
    pub issuer: String,
    pub serial_number: String,
    /// Lowercase SHA-256 fingerprint, exactly 64 hexadecimal characters.
    pub sha256_fingerprint: String,
    pub subject_alt_names: Vec<String>,
    pub not_before_unix: u64,
    pub not_after_unix: u64,
    pub key_algorithm: String,
    pub key_strength_bits: u16,
    pub trust_anchor_id: String,
    pub private_key_handle: ProtectedKeyHandle,
    pub state: CertificateLifecycleState,
}

impl CertificateMetadata {
    pub fn validate_public_metadata(&self) -> Result<(), CertificateError> {
        validate_identifier(&self.certificate_id)?;
        self.owner.validate()?;
        validate_text(&self.subject)?;
        validate_text(&self.issuer)?;
        validate_text(&self.serial_number)?;
        validate_identifier(&self.trust_anchor_id)?;
        if self.sha256_fingerprint.len() != 64
            || !self.sha256_fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(CertificateError::InvalidFingerprint);
        }
        if self.subject_alt_names.is_empty() || self.subject_alt_names.len() > MAX_SAN_COUNT {
            return Err(CertificateError::InvalidSubjectAltNames);
        }
        for san in &self.subject_alt_names {
            if san.trim().is_empty()
                || san.len() > MAX_SAN_BYTES
                || san.chars().any(char::is_control)
            {
                return Err(CertificateError::InvalidSubjectAltNames);
            }
        }
        if self.not_after_unix <= self.not_before_unix {
            return Err(CertificateError::InvalidValidityWindow);
        }
        validate_identifier(&self.key_algorithm)?;
        ProtectedKeyHandle::new(self.private_key_handle.0.clone())?;
        if self.key_strength_bits == 0 {
            return Err(CertificateError::InvalidKeyStrength);
        }
        Ok(())
    }

    /// Apply time-derived lifecycle state without allowing a revoked or
    /// rejected certificate to become active again.
    pub fn refresh_time_state(
        &mut self,
        now_unix: u64,
        warning_window_secs: u64,
    ) -> Result<(), CertificateError> {
        self.validate_public_metadata()?;
        match self.state {
            CertificateLifecycleState::Revoked
            | CertificateLifecycleState::Rejected
            | CertificateLifecycleState::Replaced => Ok(()),
            CertificateLifecycleState::Pending => Ok(()),
            CertificateLifecycleState::Active | CertificateLifecycleState::Expiring => {
                if now_unix >= self.not_after_unix {
                    self.state = CertificateLifecycleState::Expired;
                } else if self.not_after_unix.saturating_sub(now_unix)
                    <= warning_window_secs
                {
                    self.state = CertificateLifecycleState::Expiring;
                } else {
                    self.state = CertificateLifecycleState::Active;
                }
                Ok(())
            }
            CertificateLifecycleState::Expired => Ok(()),
        }
    }

    /// Revocation is terminal for this certificate record.
    pub fn revoke(&mut self) -> Result<(), CertificateError> {
        self.validate_public_metadata()?;
        if matches!(
            self.state,
            CertificateLifecycleState::Revoked | CertificateLifecycleState::Replaced
        ) {
            return Err(CertificateError::InvalidStateTransition);
        }
        self.state = CertificateLifecycleState::Revoked;
        Ok(())
    }

    /// Mark the old record after a separately validated replacement is active.
    pub fn mark_replaced(&mut self) -> Result<(), CertificateError> {
        self.validate_public_metadata()?;
        if !matches!(
            self.state,
            CertificateLifecycleState::Active | CertificateLifecycleState::Expiring
        ) {
            return Err(CertificateError::InvalidStateTransition);
        }
        self.state = CertificateLifecycleState::Replaced;
        Ok(())
    }
}

fn validate_identifier(value: &str) -> Result<(), CertificateError> {
    if value.trim().is_empty()
        || value.len() > MAX_ID_BYTES
        || value.chars().any(char::is_control)
    {
        return Err(CertificateError::InvalidIdentifier);
    }
    Ok(())
}

fn validate_text(value: &str) -> Result<(), CertificateError> {
    if value.trim().is_empty() || value.len() > 2048 || value.chars().any(char::is_control) {
        return Err(CertificateError::InvalidMetadataText);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CertificateError {
    InvalidIdentifier,
    InvalidKeyHandle,
    InvalidMetadataText,
    InvalidFingerprint,
    InvalidSubjectAltNames,
    InvalidValidityWindow,
    InvalidKeyStrength,
    InvalidStateTransition,
}

impl fmt::Display for CertificateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "certificate metadata error: {self:?}")
    }
}

impl Error for CertificateError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> CertificateMetadata {
        CertificateMetadata {
            certificate_id: "cert-host-a".into(),
            owner: CertificateOwner {
                installation_id: "install-a".into(),
                host_id: "host-a".into(),
                station_id: Some("station-a".into()),
            },
            subject: "CN=host-a".into(),
            issuer: "CN=AVIC Test CA".into(),
            serial_number: "01".into(),
            sha256_fingerprint: "a".repeat(64),
            subject_alt_names: vec!["DNS:host-a.local".into()],
            not_before_unix: 100,
            not_after_unix: 10_000,
            key_algorithm: "RSA".into(),
            key_strength_bits: 3072,
            trust_anchor_id: "ca-main".into(),
            private_key_handle: ProtectedKeyHandle::new("os-key:host-a").unwrap(),
            state: CertificateLifecycleState::Active,
        }
    }

    #[test]
    fn metadata_accepts_public_fields_and_opaque_key_reference() {
        assert!(record().validate_public_metadata().is_ok());
    }

    #[test]
    fn rejects_invalid_fingerprint_and_empty_san() {
        let mut value = record();
        value.sha256_fingerprint = "not-a-fingerprint".into();
        assert_eq!(
            value.validate_public_metadata(),
            Err(CertificateError::InvalidFingerprint)
        );

        let mut value = record();
        value.subject_alt_names.clear();
        assert_eq!(
            value.validate_public_metadata(),
            Err(CertificateError::InvalidSubjectAltNames)
        );
    }

    #[test]
    fn expiry_warning_and_expiry_are_deterministic() {
        let mut value = record();
        value.refresh_time_state(9_500, 600).unwrap();
        assert_eq!(value.state, CertificateLifecycleState::Expiring);
        value.refresh_time_state(10_000, 600).unwrap();
        assert_eq!(value.state, CertificateLifecycleState::Expired);
    }

    #[test]
    fn revoked_certificate_cannot_be_reactivated_by_time_refresh() {
        let mut value = record();
        value.revoke().unwrap();
        value.refresh_time_state(200, 9_000).unwrap();
        assert_eq!(value.state, CertificateLifecycleState::Revoked);
        assert_eq!(value.mark_replaced(), Err(CertificateError::InvalidStateTransition));
    }

    #[test]
    fn only_active_certificate_can_be_marked_replaced() {
        let mut value = record();
        value.mark_replaced().unwrap();
        assert_eq!(value.state, CertificateLifecycleState::Replaced);
        assert_eq!(value.revoke(), Err(CertificateError::InvalidStateTransition));
    }

    #[test]
    fn key_handle_rejects_paths_with_control_characters_and_empty_values() {
        assert!(ProtectedKeyHandle::new("").is_err());
        assert!(ProtectedKeyHandle::new("key\npath").is_err());
        assert!(ProtectedKeyHandle::new("os-key:host-a").is_ok());
    }
}

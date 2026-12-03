//! Scoped, short-lived OPC UA certificate material for native C Workers.
//!
//! This module defines the Rust Host boundary only. It deliberately does not
//! implement SecretStore access or OS handle transfer. Production admission
//! must remain disabled until a platform provider and inherited-handle channel
//! are integrated into WorkerProcess on both Windows and Linux.

use crate::control_sync::ProcessIdentity;
use crate::ipc::WorkerScope;
use sha2::{Digest, Sha256};
use std::fmt;
use zeroize::{Zeroize, Zeroizing};

pub const OPCUA_CREDENTIAL_LEASE_MAX_TTL_MS: u64 = 5 * 60 * 1000;
pub const OPCUA_MAX_TRUSTED_CERTIFICATES: usize = 64;
pub const OPCUA_MAX_REVOCATION_LISTS: usize = 64;
pub const OPCUA_MAX_TRUST_BUNDLE_BYTES: usize = 1024 * 1024;
pub const OPCUA_MAX_CERTIFICATE_BYTES: usize = 64 * 1024;
pub const OPCUA_MAX_PRIVATE_KEY_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpcUaCredentialPurpose {
    ClientSession,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpcUaCredentialLeaseRequest {
    pub scope: WorkerScope,
    pub artifact_id: String,
    pub artifact_generation: u64,
    pub runtime_generation: u64,
    pub epoch: u64,
    pub session_id: String,
    pub process_identity: ProcessIdentity,
    pub server_trust_ref: String,
    pub client_identity_ref: String,
    pub purpose: OpcUaCredentialPurpose,
}

impl OpcUaCredentialLeaseRequest {
    pub fn validate(&self) -> Result<(), OpcUaCredentialError> {
        self.scope.validate().map_err(|_| OpcUaCredentialError::InvalidScope)?;
        for value in [
            self.artifact_id.as_str(),
            self.session_id.as_str(),
            self.server_trust_ref.as_str(),
            self.client_identity_ref.as_str(),
        ] {
            if value.trim().is_empty()
                || value.len() > 256
                || value.bytes().any(|b| b.is_ascii_control())
            {
                return Err(OpcUaCredentialError::InvalidRequest);
            }
        }
        if self.artifact_generation == 0 || self.runtime_generation == 0 || self.epoch == 0 {
            return Err(OpcUaCredentialError::InvalidRequest);
        }
        self.process_identity
            .validate()
            .map_err(|_| OpcUaCredentialError::InvalidProcessIdentity)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpcUaCredentialError {
    InvalidScope,
    InvalidRequest,
    InvalidProcessIdentity,
    InvalidLease,
    LeaseExpired,
    LeaseTooLong,
    TrustBundleInvalid,
    ClientCertificateInvalid,
    PrivateKeyInvalid,
    BindingMismatch,
}

pub struct OpcUaCredentialMaterial {
    trusted_server_certificates_der: Vec<Zeroizing<Vec<u8>>>,
    issuer_certificates_der: Vec<Zeroizing<Vec<u8>>>,
    revocation_lists_der: Vec<Zeroizing<Vec<u8>>>,
    client_certificate_der: Zeroizing<Vec<u8>>,
    client_private_key_pkcs8_der: Zeroizing<Vec<u8>>,
}

impl fmt::Debug for OpcUaCredentialMaterial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpcUaCredentialMaterial")
            .field("trusted_server_certificates", &self.trusted_server_certificates_der.len())
            .field("issuer_certificates", &self.issuer_certificates_der.len())
            .field("revocation_lists", &self.revocation_lists_der.len())
            .field("client_certificate", &"[REDACTED]")
            .field("client_private_key", &"[REDACTED]")
            .finish()
    }
}

impl OpcUaCredentialMaterial {
    pub fn new(
        trusted_server_certificates_der: Vec<Vec<u8>>,
        issuer_certificates_der: Vec<Vec<u8>>,
        revocation_lists_der: Vec<Vec<u8>>,
        client_certificate_der: Vec<u8>,
        client_private_key_pkcs8_der: Vec<u8>,
    ) -> Result<Self, OpcUaCredentialError> {
        let trust_bytes = trusted_server_certificates_der
            .iter()
            .chain(issuer_certificates_der.iter())
            .chain(revocation_lists_der.iter())
            .try_fold(0usize, |total, certificate| total.checked_add(certificate.len()))
            .ok_or(OpcUaCredentialError::TrustBundleInvalid)?;
        if trusted_server_certificates_der.is_empty()
            || trusted_server_certificates_der.len() > OPCUA_MAX_TRUSTED_CERTIFICATES
            || issuer_certificates_der.len() > OPCUA_MAX_TRUSTED_CERTIFICATES
            || revocation_lists_der.len() > OPCUA_MAX_REVOCATION_LISTS
            || trust_bytes == 0 || trust_bytes > OPCUA_MAX_TRUST_BUNDLE_BYTES
            || trusted_server_certificates_der.iter().chain(issuer_certificates_der.iter())
                .any(|v| v.is_empty() || v.len() > OPCUA_MAX_CERTIFICATE_BYTES)
            || revocation_lists_der.iter().any(|v| v.is_empty() || v.len() > OPCUA_MAX_CERTIFICATE_BYTES)
        {
            return Err(OpcUaCredentialError::TrustBundleInvalid);
        }
        if client_certificate_der.is_empty()
            || client_certificate_der.len() > OPCUA_MAX_CERTIFICATE_BYTES
        {
            return Err(OpcUaCredentialError::ClientCertificateInvalid);
        }
        if client_private_key_pkcs8_der.is_empty()
            || client_private_key_pkcs8_der.len() > OPCUA_MAX_PRIVATE_KEY_BYTES
        {
            return Err(OpcUaCredentialError::PrivateKeyInvalid);
        }
        Ok(Self {
            trusted_server_certificates_der: trusted_server_certificates_der
                .into_iter().map(Zeroizing::new).collect(),
            issuer_certificates_der: issuer_certificates_der
                .into_iter().map(Zeroizing::new).collect(),
            revocation_lists_der: revocation_lists_der
                .into_iter().map(Zeroizing::new).collect(),
            client_certificate_der: Zeroizing::new(client_certificate_der),
            client_private_key_pkcs8_der: Zeroizing::new(client_private_key_pkcs8_der),
        })
    }

    pub fn trusted_server_certificates_der(&self) -> impl Iterator<Item = &[u8]> {
        self.trusted_server_certificates_der.iter().map(|v| v.as_slice())
    }

    pub fn issuer_certificates_der(&self) -> impl Iterator<Item = &[u8]> {
        self.issuer_certificates_der.iter().map(|v| v.as_slice())
    }

    pub fn revocation_lists_der(&self) -> impl Iterator<Item = &[u8]> {
        self.revocation_lists_der.iter().map(|v| v.as_slice())
    }

    pub fn client_certificate_der(&self) -> &[u8] {
        self.client_certificate_der.as_slice()
    }

    /// The private key is exposed only as a borrowed slice to the immediate
    /// OS handoff operation. Callers must not clone, log, serialize or persist it.
    pub fn with_client_private_key<T>(&self, operation: impl FnOnce(&[u8]) -> T) -> T {
        operation(self.client_private_key_pkcs8_der.as_slice())
    }

    pub fn trust_bundle_sha256(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        for cert in self.trusted_server_certificates_der.iter()
            .chain(self.issuer_certificates_der.iter())
            .chain(self.revocation_lists_der.iter())
        {
            digest.update((cert.len() as u64).to_be_bytes());
            digest.update(cert.as_slice());
        }
        digest.finalize().into()
    }
}

pub struct OpcUaCredentialLease {
    request: OpcUaCredentialLeaseRequest,
    issued_at_monotonic_ms: u64,
    expires_at_monotonic_ms: u64,
    material: OpcUaCredentialMaterial,
}

impl fmt::Debug for OpcUaCredentialLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpcUaCredentialLease")
            .field("worker_id", &self.request.scope.worker_id)
            .field("driver_instance_id", &self.request.scope.driver_instance_id)
            .field("artifact_generation", &self.request.artifact_generation)
            .field("runtime_generation", &self.request.runtime_generation)
            .field("session_id", &self.request.session_id)
            .field("expires_at_monotonic_ms", &self.expires_at_monotonic_ms)
            .field("material", &self.material)
            .finish()
    }
}

impl OpcUaCredentialLease {
    pub fn new(
        request: OpcUaCredentialLeaseRequest,
        issued_at_monotonic_ms: u64,
        expires_at_monotonic_ms: u64,
        material: OpcUaCredentialMaterial,
    ) -> Result<Self, OpcUaCredentialError> {
        request.validate()?;
        if expires_at_monotonic_ms <= issued_at_monotonic_ms {
            return Err(OpcUaCredentialError::InvalidLease);
        }
        if expires_at_monotonic_ms - issued_at_monotonic_ms > OPCUA_CREDENTIAL_LEASE_MAX_TTL_MS {
            return Err(OpcUaCredentialError::LeaseTooLong);
        }
        Ok(Self { request, issued_at_monotonic_ms, expires_at_monotonic_ms, material })
    }

    pub fn validate_for(
        &self,
        expected: &OpcUaCredentialLeaseRequest,
        now_monotonic_ms: u64,
    ) -> Result<(), OpcUaCredentialError> {
        if &self.request != expected {
            return Err(OpcUaCredentialError::BindingMismatch);
        }
        if now_monotonic_ms < self.issued_at_monotonic_ms
            || now_monotonic_ms >= self.expires_at_monotonic_ms
        {
            return Err(OpcUaCredentialError::LeaseExpired);
        }
        expected.validate()
    }

    pub fn expires_at_monotonic_ms(&self) -> u64 {
        self.expires_at_monotonic_ms
    }

    pub fn material(&self) -> &OpcUaCredentialMaterial {
        &self.material
    }
}

impl Drop for OpcUaCredentialLease {
    fn drop(&mut self) {
        // Zeroizing wrappers clear all credential byte buffers. Explicitly
        // clear non-secret reference strings to reduce residual metadata too.
        self.request.server_trust_ref.zeroize();
        self.request.client_identity_ref.zeroize();
    }
}

/// Host-side provider contract. A production implementation must resolve refs
/// from the service-owned secret provider and bind the result to the measured
/// process identity; it must not accept Worker-supplied paths or raw key bytes.
pub trait OpcUaCredentialProvider: Send + Sync {
    fn issue_lease(
        &self,
        request: &OpcUaCredentialLeaseRequest,
        now_monotonic_ms: u64,
    ) -> Result<OpcUaCredentialLease, OpcUaCredentialError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> OpcUaCredentialLeaseRequest {
        OpcUaCredentialLeaseRequest {
            scope: WorkerScope {
                installation_id: "install".into(),
                project_id: "project".into(),
                station_id: "station".into(),
                driver_instance_id: "opcua-instance".into(),
                worker_id: "123e4567-e89b-42d3-a456-426614174000".into(),
            },
            artifact_id: "opcua/1.0.0/windows-x86_64/sha256:abc".into(),
            artifact_generation: 3,
            runtime_generation: 9,
            epoch: 4,
            session_id: "session-9".into(),
            process_identity: ProcessIdentity {
                pid: 1234,
                start_token: 5678,
                executable_sha256: "a".repeat(64),
            },
            server_trust_ref: "trust-ref-1".into(),
            client_identity_ref: "identity-ref-1".into(),
            purpose: OpcUaCredentialPurpose::ClientSession,
        }
    }

    fn material() -> OpcUaCredentialMaterial {
        OpcUaCredentialMaterial::new(
            vec![vec![1, 2, 3]],
            vec![],
            vec![],
            vec![4, 5, 6],
            vec![7, 8, 9],
        ).unwrap()
    }

    #[test]
    fn lease_is_scoped_to_exact_worker_generation_session_and_process() {
        let request = request();
        let lease = OpcUaCredentialLease::new(request.clone(), 100, 200, material()).unwrap();
        assert_eq!(lease.validate_for(&request, 150), Ok(()));
        let mut other = request.clone();
        other.runtime_generation += 1;
        assert_eq!(
            lease.validate_for(&other, 150),
            Err(OpcUaCredentialError::BindingMismatch)
        );
        other = request.clone();
        other.process_identity.pid += 1;
        assert_eq!(
            lease.validate_for(&other, 150),
            Err(OpcUaCredentialError::BindingMismatch)
        );
    }

    #[test]
    fn lease_expiry_and_maximum_ttl_are_enforced() {
        let request = request();
        let lease = OpcUaCredentialLease::new(request.clone(), 100, 200, material()).unwrap();
        assert_eq!(
            lease.validate_for(&request, 200),
            Err(OpcUaCredentialError::LeaseExpired)
        );
        assert_eq!(
            OpcUaCredentialLease::new(
                request.clone(), 100, 100 + OPCUA_CREDENTIAL_LEASE_MAX_TTL_MS + 1, material()
            ).err(),
            Some(OpcUaCredentialError::LeaseTooLong)
        );
    }

    #[test]
    fn empty_or_oversized_trust_material_is_rejected() {
        assert_eq!(
            OpcUaCredentialMaterial::new(vec![], vec![], vec![], vec![1], vec![2]).err(),
            Some(OpcUaCredentialError::TrustBundleInvalid)
        );
        assert_eq!(
            OpcUaCredentialMaterial::new(
                vec![vec![1; OPCUA_MAX_CERTIFICATE_BYTES + 1]],
                vec![], vec![], vec![1], vec![2]
            ).err(),
            Some(OpcUaCredentialError::TrustBundleInvalid)
        );
    }

    #[test]
    fn debug_output_redacts_certificate_and_private_key() {
        let debug = format!("{:?}", material());
        assert!(!debug.contains("[7, 8, 9]"));
        assert!(debug.contains("[REDACTED]"));
    }
}

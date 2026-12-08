//! Immutable bridge between the compiled FBD Station artifact and the
//! exact set of signature-verified Worker manifests admitted for deployment.
//!
//! This envelope is a content-addressed, unsigned deployment candidate. It
//! deliberately does not mint trust or perform Stage/Activate. A deployment
//! authority must sign the exact envelope bytes before a target may stage it.

use crate::host_control::ResolvedPointManifest;
use crate::station_artifact_resolver::validate_artifact_identifier;
use crate::station_manifest_set::{
    StationDeploymentScope, StationManifestSetError, VerifiedStationManifestSet,
};
use avic_engineering_core::station_artifact_draft::StationArtifactDraft;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const STATION_DEPLOYMENT_ENVELOPE_SCHEMA_VERSION: u16 = 1;
const MAX_ENVELOPE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationDeploymentEnvelopePayload {
    pub schema_version: u16,
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub generation: u64,
    pub artifact_id: String,
    pub artifact_payload_sha256: String,
    pub worker_manifest_set_sha256: String,
    pub worker_manifest_count: usize,
    pub worker_point_count: usize,
    pub station_artifact: StationArtifactDraft,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationDeploymentEnvelope {
    /// Content-addressed envelope identifier: "avdep-" + SHA-256 hex.
    pub envelope_id: String,
    pub payload_sha256: String,
    pub payload: StationDeploymentEnvelopePayload,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationDeploymentEnvelopeError {
    ArtifactDigestInvalid,
    ArtifactIdentityMismatch,
    ManifestSetNotSealed,
    ManifestSetIdentityMismatch,
    ManifestSetGenerationMismatch,
    RequiredPointUnresolved(String),
    InvalidInstallationId,
    Serialization,
    PayloadTooLarge,
}

impl From<StationManifestSetError> for StationDeploymentEnvelopeError {
    fn from(_: StationManifestSetError) -> Self {
        Self::ManifestSetIdentityMismatch
    }
}

impl StationDeploymentEnvelope {
    /// Bind one FBD artifact to the exact sealed set of verified Worker manifests.
    /// No raw/unverified manifest can be passed here: the input type is the
    /// sealed VerifiedStationManifestSet produced by the trusted resolver flow.
    pub fn from_verified_manifest_set(
        installation_id: &str,
        artifact: &StationArtifactDraft,
        manifests: &VerifiedStationManifestSet,
    ) -> Result<Self, StationDeploymentEnvelopeError> {
        validate_artifact_identifier(installation_id, "invalid_installation_id")
            .map_err(|_| StationDeploymentEnvelopeError::InvalidInstallationId)?;
        if !artifact
            .verify_digest()
            .map_err(|_| StationDeploymentEnvelopeError::ArtifactDigestInvalid)?
        {
            return Err(StationDeploymentEnvelopeError::ArtifactDigestInvalid);
        }

        let scope: &StationDeploymentScope = manifests.scope();
        let identity = manifests
            .deployment_identity()
            .ok_or(StationDeploymentEnvelopeError::ManifestSetNotSealed)?;
        if identity.installation_id() != installation_id
            || identity.project_id() != artifact.payload.project_id
            || identity.station_id() != artifact.payload.station_id
            || scope.installation_id != installation_id
            || scope.project_id != artifact.payload.project_id
            || scope.station_id != artifact.payload.station_id
        {
            return Err(StationDeploymentEnvelopeError::ManifestSetIdentityMismatch);
        }
        if identity.generation() != artifact.payload.deployment_generation
            || scope.artifact_generation != artifact.payload.deployment_generation
        {
            return Err(StationDeploymentEnvelopeError::ManifestSetGenerationMismatch);
        }

        // Every FBD input binding must resolve to a Point owned by this exact
        // verified Worker set. No guessed or orphan Point IDs enter the envelope.
        for binding in &artifact.payload.bindings {
            if manifests.point_source(&binding.point_id).is_none() {
                return Err(StationDeploymentEnvelopeError::RequiredPointUnresolved(
                    binding.point_id.clone(),
                ));
            }
        }

        let payload = StationDeploymentEnvelopePayload {
            schema_version: STATION_DEPLOYMENT_ENVELOPE_SCHEMA_VERSION,
            installation_id: installation_id.to_owned(),
            project_id: artifact.payload.project_id.clone(),
            station_id: artifact.payload.station_id.clone(),
            generation: artifact.payload.deployment_generation,
            artifact_id: artifact.artifact_id.clone(),
            artifact_payload_sha256: artifact.payload_sha256.clone(),
            worker_manifest_set_sha256: hex_lower(identity.manifest_set_sha256()),
            worker_manifest_count: identity.manifest_count(),
            worker_point_count: identity.point_count(),
            station_artifact: artifact.clone(),
        };
        let bytes = encode_payload(&payload)?;
        let payload_sha256 = hex_lower(&Sha256::digest(&bytes));
        let envelope_id = format!("avdep-{payload_sha256}");
        Ok(Self {
            envelope_id,
            payload_sha256,
            payload,
        })
    }

    /// Recompute both nested and outer digests before signing or staging.
    pub fn verify_digest(&self) -> Result<bool, StationDeploymentEnvelopeError> {
        if !self
            .payload
            .station_artifact
            .verify_digest()
            .map_err(|_| StationDeploymentEnvelopeError::ArtifactDigestInvalid)?
        {
            return Ok(false);
        }
        if self.payload.artifact_id != self.payload.station_artifact.artifact_id
            || self.payload.artifact_payload_sha256
                != self.payload.station_artifact.payload_sha256
            || self.payload.generation
                != self.payload.station_artifact.payload.deployment_generation
            || self.payload.project_id != self.payload.station_artifact.payload.project_id
            || self.payload.station_id != self.payload.station_artifact.payload.station_id
        {
            return Ok(false);
        }
        let bytes = encode_payload(&self.payload)?;
        let digest = hex_lower(&Sha256::digest(&bytes));
        Ok(self.payload_sha256 == digest && self.envelope_id == format!("avdep-{digest}"))
    }

    /// Exact canonical JSON payload bytes to be signed by the trusted deployment authority.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, StationDeploymentEnvelopeError> {
        let bytes = encode_payload(&self.payload)?;
        if bytes.is_empty() || bytes.len() > MAX_ENVELOPE_BYTES {
            return Err(StationDeploymentEnvelopeError::PayloadTooLarge);
        }
        Ok(bytes)
    }
}

fn encode_payload(
    payload: &StationDeploymentEnvelopePayload,
) -> Result<Vec<u8>, StationDeploymentEnvelopeError> {
    let bytes = serde_json::to_vec(payload).map_err(|_| StationDeploymentEnvelopeError::Serialization)?;
    if bytes.is_empty() || bytes.len() > MAX_ENVELOPE_BYTES {
        return Err(StationDeploymentEnvelopeError::PayloadTooLarge);
    }
    Ok(bytes)
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}


/// Detached signature emitted by the deployment authority. The signature
/// covers the exact bytes returned by StationDeploymentEnvelope::signing_bytes.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeploymentSignatureEnvelope {
    pub key_id: String,
    pub signature_hex: String,
}

/// A dedicated allow-list for deployment-authority keys. Do not reuse the
/// Worker-manifest allow-list: the two signing roles have different authority.
#[derive(Clone, Debug)]
pub struct DeploymentAuthorityTrust {
    trusted_key_ids: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedStationDeploymentEnvelope {
    envelope_id: String,
    payload_sha256: String,
    signing_key_id: String,
}

impl VerifiedStationDeploymentEnvelope {
    pub fn envelope_id(&self) -> &str {
        &self.envelope_id
    }

    pub fn payload_sha256(&self) -> &str {
        &self.payload_sha256
    }

    pub fn signing_key_id(&self) -> &str {
        &self.signing_key_id
    }
}

impl DeploymentAuthorityTrust {
    pub fn new(
        trusted_key_ids: impl IntoIterator<Item = String>,
    ) -> Result<Self, StationDeploymentEnvelopeError> {
        let mut keys = BTreeSet::new();
        for key_id in trusted_key_ids {
            validate_artifact_identifier(&key_id, "invalid_deployment_key_id")
                .map_err(|_| StationDeploymentEnvelopeError::UntrustedSigningKey)?;
            if !keys.insert(key_id) {
                return Err(StationDeploymentEnvelopeError::UntrustedSigningKey);
            }
        }
        if keys.is_empty() {
            return Err(StationDeploymentEnvelopeError::UntrustedSigningKey);
        }
        Ok(Self { trusted_key_ids: keys })
    }

    /// Verify the deployment authority's detached Ed25519 signature.
    ///
    /// trusted_public_key_bytes MUST be obtained by the caller from the
    /// deployment service's protected trust store, never from the envelope,
    /// Worker IPC, or a project-controlled path.
    pub fn verify(
        &self,
        envelope: &StationDeploymentEnvelope,
        raw_signature_envelope: &[u8],
        trusted_public_key_bytes: &[u8],
    ) -> Result<VerifiedStationDeploymentEnvelope, StationDeploymentEnvelopeError> {
        use ed25519_dalek::{Signature, VerifyingKey};

        if !envelope.verify_digest()? {
            return Err(StationDeploymentEnvelopeError::EnvelopeDigestInvalid);
        }
        if raw_signature_envelope.is_empty() || raw_signature_envelope.len() > 4096 {
            return Err(StationDeploymentEnvelopeError::InvalidSignatureEnvelope);
        }
        let signature_envelope: DeploymentSignatureEnvelope =
            serde_json::from_slice(raw_signature_envelope)
                .map_err(|_| StationDeploymentEnvelopeError::InvalidSignatureEnvelope)?;
        validate_artifact_identifier(&signature_envelope.key_id, "invalid_deployment_key_id")
            .map_err(|_| StationDeploymentEnvelopeError::InvalidSignatureEnvelope)?;
        if !self.trusted_key_ids.contains(&signature_envelope.key_id) {
            return Err(StationDeploymentEnvelopeError::UntrustedSigningKey);
        }
        let public_key: [u8; 32] = trusted_public_key_bytes
            .try_into()
            .map_err(|_| StationDeploymentEnvelopeError::InvalidPublicKey)?;
        let verifying_key = VerifyingKey::from_bytes(&public_key)
            .map_err(|_| StationDeploymentEnvelopeError::InvalidPublicKey)?;
        let signature_bytes = decode_fixed_hex::<64>(&signature_envelope.signature_hex)
            .map_err(|_| StationDeploymentEnvelopeError::InvalidSignatureEnvelope)?;
        let signature = Signature::from_bytes(&signature_bytes);
        let signing_bytes = envelope.signing_bytes()?;
        verifying_key
            .verify_strict(&signing_bytes, &signature)
            .map_err(|_| StationDeploymentEnvelopeError::SignatureVerificationFailed)?;

        Ok(VerifiedStationDeploymentEnvelope {
            envelope_id: envelope.envelope_id.clone(),
            payload_sha256: envelope.payload_sha256.clone(),
            signing_key_id: signature_envelope.key_id,
        })
    }
}

fn decode_fixed_hex<const N: usize>(
    input: &str,
) -> Result<[u8; N], StationDeploymentEnvelopeError> {
    if input.len() != N * 2 || !input.is_ascii() {
        return Err(StationDeploymentEnvelopeError::InvalidSignatureEnvelope);
    }
    let mut output = [0u8; N];
    for (index, byte) in output.iter_mut().enumerate() {
        let high = hex_nibble(input.as_bytes()[index * 2])
            .ok_or(StationDeploymentEnvelopeError::InvalidSignatureEnvelope)?;
        let low = hex_nibble(input.as_bytes()[index * 2 + 1])
            .ok_or(StationDeploymentEnvelopeError::InvalidSignatureEnvelope)?;
        *byte = (high << 4) | low;
    }
    Ok(output)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}


#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedStationDeploymentEnvelope {
    pub schema_version: u16,
    pub signing_key_id: String,
    pub algorithm: String,
    pub envelope: StationDeploymentEnvelope,
    pub signature_hex: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeploymentSignatureError {
    InvalidKeyId,
    InvalidSignatureEncoding,
    UnknownSigningKey,
    EnvelopeDigestInvalid,
    SignatureInvalid,
}

impl SignedStationDeploymentEnvelope {
    pub fn sign(
        envelope: StationDeploymentEnvelope,
        signing_key_id: &str,
        signing_key: &ed25519_dalek::SigningKey,
    ) -> Result<Self, DeploymentSignatureError> {
        use ed25519_dalek::Signer;
        validate_artifact_identifier(signing_key_id, "invalid_deployment_signing_key_id")
            .map_err(|_| DeploymentSignatureError::InvalidKeyId)?;
        if !envelope.verify_digest().map_err(|_| DeploymentSignatureError::EnvelopeDigestInvalid)? {
            return Err(DeploymentSignatureError::EnvelopeDigestInvalid);
        }
        let bytes = deployment_signature_bytes(&envelope)
            .map_err(|_| DeploymentSignatureError::EnvelopeDigestInvalid)?;
        let signature = signing_key.sign(&bytes);
        Ok(Self {
            schema_version: 1,
            signing_key_id: signing_key_id.to_owned(),
            algorithm: "Ed25519".to_owned(),
            envelope,
            signature_hex: hex_lower(&signature.to_bytes()),
        })
    }

    /// Verify with a deployment-authority-only trust map. Do not pass the
    /// Worker-manifest signing key map here.
    pub fn verify(
        &self,
        trusted_keys: &std::collections::BTreeMap<String, ed25519_dalek::VerifyingKey>,
    ) -> Result<(), DeploymentSignatureError> {
        // trusted_keys must come from the deployment-authority trust store,
        // never from Worker manifests, project data, or IPC.
        validate_artifact_identifier(&self.signing_key_id, "invalid_deployment_signing_key_id")
            .map_err(|_| DeploymentSignatureError::InvalidKeyId)?;
        if self.schema_version != 1 || self.algorithm != "Ed25519" {
            return Err(DeploymentSignatureError::InvalidSignatureEncoding);
        }
        if !self.envelope.verify_digest().map_err(|_| DeploymentSignatureError::EnvelopeDigestInvalid)? {
            return Err(DeploymentSignatureError::EnvelopeDigestInvalid);
        }
        let key = trusted_keys.get(&self.signing_key_id)
            .ok_or(DeploymentSignatureError::UnknownSigningKey)?;
        let signature_bytes = decode_signature_hex(&self.signature_hex)
            .ok_or(DeploymentSignatureError::InvalidSignatureEncoding)?;
        let signature = ed25519_dalek::Signature::from_bytes(&signature_bytes);
        let bytes = deployment_signature_bytes(&self.envelope)
            .map_err(|_| DeploymentSignatureError::EnvelopeDigestInvalid)?;
        key.verify_strict(&bytes, &signature)
            .map_err(|_| DeploymentSignatureError::SignatureInvalid)
    }
}

fn deployment_signature_bytes(
    envelope: &StationDeploymentEnvelope,
) -> Result<Vec<u8>, StationDeploymentEnvelopeError> {
    let payload = envelope.signing_bytes()?;
    let mut bytes = Vec::with_capacity(96 + payload.len());
    bytes.extend_from_slice(b"AVIC-STATION-DEPLOYMENT-ENVELOPE-SIGNATURE-V1");
    bytes.extend_from_slice(&(envelope.envelope_id.len() as u64).to_be_bytes());
    bytes.extend_from_slice(envelope.envelope_id.as_bytes());
    bytes.extend_from_slice(&(envelope.payload_sha256.len() as u64).to_be_bytes());
    bytes.extend_from_slice(envelope.payload_sha256.as_bytes());
    bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    bytes.extend_from_slice(&payload);
    Ok(bytes)
}

fn decode_signature_hex(value: &str) -> Option<[u8; 64]> {
    if value.len() != 128 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut output = [0u8; 64];
    for (index, pair) in value.as_bytes().chunks_exact(2).enumerate() {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        };
        output[index] = (digit(pair[0])? << 4) | digit(pair[1])?;
    }
    Some(output)
}

#[cfg(test)]
mod signature_tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use std::collections::BTreeMap;


    fn fixture_artifact() -> StationArtifactDraft {
        use avic_engineering_core::point_binding_store::FbdPointBinding;
        use avic_engineering_core::transactional_engineering_store::CompiledStationApplication;
        use avic_engineering_core::{CompiledBlock, FbdIr};
        let compiled = CompiledStationApplication {
            snapshot_generation: "cfg-17".into(),
            project_id: "project-a".into(),
            project_revision: 3,
            application_id: "app-a".into(),
            application_revision: 5,
            station_id: "station-a".into(),
            station_revision: 7,
            station_document_revision: 9,
            binding_document_revision: 11,
            bindings: vec![FbdPointBinding {
                binding_id: "binding-a".into(),
                point_id: "ahu.sat".into(),
                point_revision: 4,
                block_id: "supply-temp".into(),
                port_id: "IN".into(),
            }],
            ir: FbdIr {
                schema_version: 1,
                compiler_version: 1,
                blocks: vec![CompiledBlock {
                    id: "supply-temp".into(),
                    type_id: "avic.logic.identity".into(),
                    type_version: 1,
                    stateful: false,
                }],
                connections: vec![],
                combinational_order: vec!["supply-temp".into()],
                stateful_blocks: vec![],
            },
        };
        StationArtifactDraft::from_compiled_station(&compiled, 12).unwrap()
    }

    fn fixture_manifest_set() -> VerifiedStationManifestSet {
        use crate::driver_admission::DriverProtocol;
        use crate::host_control::{ResolvedPointManifest, VerifiedStationArtifactIdentity};
        use crate::station_manifest_set::StationDeploymentScope;
        let mut set = VerifiedStationManifestSet::new(StationDeploymentScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            artifact_generation: 12,
        }).unwrap();
        let resolved = ResolvedPointManifest {
            identity: Some(VerifiedStationArtifactIdentity {
                installation_id: "install-a".into(),
                project_id: "project-a".into(),
                station_id: "station-a".into(),
                driver_instance_id: "bacnet-1".into(),
                artifact_id: "worker-artifact-a".into(),
                generation: 12,
            }),
            verified_manifest_sha256: Some("a".repeat(64)),
            artifact_generation: 12,
            protocol: DriverProtocol::BacnetIp,
            source_id: "bacnet:device-1".into(),
            point_ids: vec!["ahu.sat".into()],
            point_bindings: serde_json::Value::Null,
            fbd_input_bindings: vec![],
            serial_config: None,
        };
        set.register_verified_manifest(&resolved).unwrap();
        set.seal_deployment_identity().unwrap();
        set
    }

    #[test]
    fn verifies_signature_with_pinned_trusted_key_and_rejects_mutation() {
        let signing_key = SigningKey::from_bytes(&[7u8; 32]);
        let envelope = StationDeploymentEnvelope::from_verified_manifest_set(
            "install-a",
            &fixture_artifact(),
            &fixture_manifest_set(),
        ).unwrap();
        let signed = SignedStationDeploymentEnvelope::sign(
            envelope, "deployment-key-1", &signing_key
        ).unwrap();

        let mut trusted = BTreeMap::new();
        trusted.insert("deployment-key-1".to_owned(), signing_key.verifying_key());
        assert_eq!(signed.verify(&trusted), Ok(()));

        let mut changed = signed.clone();
        changed.envelope.payload.worker_point_count += 1;
        assert_eq!(
            changed.verify(&trusted),
            Err(DeploymentSignatureError::EnvelopeDigestInvalid)
        );
    }

    #[test]
    fn rejects_unknown_key_and_wrong_public_key() {
        let signing_key = SigningKey::from_bytes(&[7u8; 32]);
        let envelope = StationDeploymentEnvelope::from_verified_manifest_set(
            "install-a",
            &fixture_artifact(),
            &fixture_manifest_set(),
        ).unwrap();
        let signed = SignedStationDeploymentEnvelope::sign(
            envelope, "deployment-key-1", &signing_key
        ).unwrap();

        let mut unknown = BTreeMap::new();
        assert_eq!(
            signed.verify(&unknown),
            Err(DeploymentSignatureError::UnknownSigningKey)
        );
        unknown.insert(
            "deployment-key-1".to_owned(),
            SigningKey::from_bytes(&[8u8; 32]).verifying_key(),
        );
        assert_eq!(
            signed.verify(&unknown),
            Err(DeploymentSignatureError::SignatureInvalid)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_admission::DriverProtocol;
    use crate::host_control::VerifiedStationArtifactIdentity;
    use crate::station_manifest_set::StationDeploymentScope;
    use avic_engineering_core::point_binding_store::FbdPointBinding;
    use avic_engineering_core::transactional_engineering_store::CompiledStationApplication;
    use avic_engineering_core::{CompiledBlock, FbdIr};

    fn artifact() -> StationArtifactDraft {
        let compiled = CompiledStationApplication {
            snapshot_generation: "cfg-17".into(),
            project_id: "project-a".into(),
            project_revision: 3,
            application_id: "app-a".into(),
            application_revision: 5,
            station_id: "station-a".into(),
            station_revision: 7,
            station_document_revision: 9,
            binding_document_revision: 11,
            bindings: vec![FbdPointBinding {
                binding_id: "binding-a".into(),
                point_id: "ahu.sat".into(),
                point_revision: 4,
                block_id: "supply-temp".into(),
                port_id: "IN".into(),
            }],
            ir: FbdIr {
                schema_version: 1,
                compiler_version: 1,
                blocks: vec![CompiledBlock {
                    id: "supply-temp".into(),
                    type_id: "avic.logic.identity".into(),
                    type_version: 1,
                    stateful: false,
                }],
                connections: vec![],
                combinational_order: vec!["supply-temp".into()],
                stateful_blocks: vec![],
            },
        };
        StationArtifactDraft::from_compiled_station(&compiled, 12).unwrap()
    }

    fn manifest_set(point_ids: &[&str]) -> VerifiedStationManifestSet {
        let mut set = VerifiedStationManifestSet::new(StationDeploymentScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            artifact_generation: 12,
        })
        .unwrap();
        let resolved = ResolvedPointManifest {
            identity: Some(VerifiedStationArtifactIdentity {
                installation_id: "install-a".into(),
                project_id: "project-a".into(),
                station_id: "station-a".into(),
                driver_instance_id: "bacnet-1".into(),
                artifact_id: "worker-artifact-a".into(),
                generation: 12,
            }),
            verified_manifest_sha256: Some("a".repeat(64)),
            artifact_generation: 12,
            protocol: DriverProtocol::BacnetIp,
            source_id: "bacnet:device-1".into(),
            point_ids: point_ids.iter().map(|value| (*value).to_owned()).collect(),
            point_bindings: serde_json::Value::Null,
            fbd_input_bindings: vec![],
            serial_config: None,
        };
        set.register_verified_manifest(&resolved).unwrap();
        set.seal_deployment_identity().unwrap();
        set
    }


    #[test]
    fn deployment_authority_trust_rejects_untrusted_key_before_crypto() {
        let trust = DeploymentAuthorityTrust::new(vec!["release-key-1".into()]).unwrap();
        let envelope = StationDeploymentEnvelope::from_verified_manifest_set(
            "install-a",
            &artifact(),
            &manifest_set(&["ahu.sat"]),
        )
        .unwrap();
        let signature = br#"{"key_id":"other-key","signature_hex":"00"}"#;
        assert_eq!(
            trust.verify(&envelope, signature, &[0u8; 32]),
            Err(StationDeploymentEnvelopeError::UntrustedSigningKey)
        );
    }

    #[test]
    fn deployment_authority_trust_rejects_malformed_signature_envelope() {
        let trust = DeploymentAuthorityTrust::new(vec!["release-key-1".into()]).unwrap();
        let envelope = StationDeploymentEnvelope::from_verified_manifest_set(
            "install-a",
            &artifact(),
            &manifest_set(&["ahu.sat"]),
        )
        .unwrap();
        assert_eq!(
            trust.verify(&envelope, b"not-json", &[0u8; 32]),
            Err(StationDeploymentEnvelopeError::InvalidSignatureEnvelope)
        );
    }

    #[test]
    fn envelope_binds_fbd_artifact_to_exact_verified_worker_manifest_set() {
        let artifact = artifact();
        let set = manifest_set(&["ahu.sat"]);
        let envelope =
            StationDeploymentEnvelope::from_verified_manifest_set("install-a", &artifact, &set)
                .unwrap();
        assert!(envelope.verify_digest().unwrap());
        assert_eq!(envelope.payload.generation, 12);
        assert_eq!(envelope.payload.worker_manifest_count, 1);
        assert_eq!(envelope.payload.worker_point_count, 1);
        assert_eq!(
            envelope.payload.artifact_id,
            envelope.payload.station_artifact.artifact_id
        );
        assert!(!envelope.signing_bytes().unwrap().is_empty());
    }

    #[test]
    fn envelope_rejects_unsealed_manifest_set() {
        let mut set = VerifiedStationManifestSet::new(StationDeploymentScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            artifact_generation: 12,
        })
        .unwrap();
        let resolved = ResolvedPointManifest {
            identity: Some(VerifiedStationArtifactIdentity {
                installation_id: "install-a".into(),
                project_id: "project-a".into(),
                station_id: "station-a".into(),
                driver_instance_id: "bacnet-1".into(),
                artifact_id: "worker-artifact-a".into(),
                generation: 12,
            }),
            verified_manifest_sha256: Some("a".repeat(64)),
            artifact_generation: 12,
            protocol: DriverProtocol::BacnetIp,
            source_id: "bacnet:device-1".into(),
            point_ids: vec!["ahu.sat".into()],
            point_bindings: serde_json::Value::Null,
            fbd_input_bindings: vec![],
            serial_config: None,
        };
        set.register_verified_manifest(&resolved).unwrap();
        assert_eq!(
            StationDeploymentEnvelope::from_verified_manifest_set("install-a", &artifact(), &set),
            Err(StationDeploymentEnvelopeError::ManifestSetNotSealed)
        );
    }

    #[test]
    fn envelope_rejects_unresolved_fbd_input_point() {
        let set = manifest_set(&["ahu.rat"]);
        assert_eq!(
            StationDeploymentEnvelope::from_verified_manifest_set("install-a", &artifact(), &set),
            Err(StationDeploymentEnvelopeError::RequiredPointUnresolved(
                "ahu.sat".into()
            ))
        );
    }

    #[test]
    fn envelope_rejects_generation_mismatch() {
        let mut compiled = match artifact().payload {
            payload => payload,
        };
        compiled.deployment_generation = 13;
        let draft_bytes = serde_json::to_vec(&compiled).unwrap();
        let digest = hex_lower(&Sha256::digest(&draft_bytes));
        let draft = StationArtifactDraft {
            artifact_id: format!("sta-{digest}"),
            payload_sha256: digest,
            payload: compiled,
        };
        let set = manifest_set(&["ahu.sat"]);
        assert_eq!(
            StationDeploymentEnvelope::from_verified_manifest_set("install-a", &draft, &set),
            Err(StationDeploymentEnvelopeError::ManifestSetGenerationMismatch)
        );
    }

    #[test]
    fn envelope_digest_detects_payload_mutation() {
        let set = manifest_set(&["ahu.sat"]);
        let mut envelope =
            StationDeploymentEnvelope::from_verified_manifest_set("install-a", &artifact(), &set)
                .unwrap();
        envelope.payload.worker_point_count += 1;
        assert!(!envelope.verify_digest().unwrap());
    }
}

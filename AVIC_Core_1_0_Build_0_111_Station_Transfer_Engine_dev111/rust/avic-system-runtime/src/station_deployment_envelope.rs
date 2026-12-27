//! Immutable bridge between the compiled FBD Station artifact and the
//! exact set of signature-verified Worker manifests admitted for deployment.
//!
//! This envelope is a content-addressed, unsigned deployment candidate. It
//! deliberately does not mint trust or perform Stage/Activate. A deployment
//! authority must sign the exact envelope bytes before a target may stage it.

use crate::station_artifact_resolver::validate_artifact_identifier;
use crate::station_manifest_set::{
    StationDeploymentScope, StationManifestSetError, VerifiedStationManifestSet,
};
use crate::station_transfer_preflight::StationTransferRequirements;
use avic_engineering_core::station_artifact_draft::StationArtifactDraft;
use avic_engineering_core::station_model::{
    bacnet_device_instance_from_protocol_address, NetworkKind, PointOwner,
};
use crate::driver_admission::DriverProtocol;
use crate::host_control::BacnetPointPortBinding;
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
    pub transfer_requirements: Option<StationTransferRequirements>,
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
    BacnetStationTopologyMismatch(String),
    InvalidInstallationId,
    Serialization,
    PayloadTooLarge,
}

fn validate_signed_bacnet_topology(
    artifact: &StationArtifactDraft,
    manifests: &VerifiedStationManifestSet,
) -> Result<(), StationDeploymentEnvelopeError> {
    let station = &artifact.payload.station;
    let has_bacnet_model = station
        .networks
        .iter()
        .any(|network| network.kind == NetworkKind::Bacnet)
        || station
            .points
            .iter()
            .any(|point| point.bacnet_proxy.is_some());
    if !has_bacnet_model {
        return Ok(());
    }

    let mut mapped_points = std::collections::BTreeSet::new();
    for record in manifests.manifest_records() {
        let driver_location = station.networks.iter().find_map(|network| {
            network
                .drivers
                .iter()
                .find(|driver| driver.id == record.driver_instance_id)
                .map(|driver| (network, driver))
        });
        let Some((network, driver)) = driver_location else {
            return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                record.driver_instance_id.clone(),
            ));
        };
        let catalog = artifact.payload.driver_catalog.iter().find(|entry| {
            entry.id == driver.manifest_id && entry.version == driver.manifest_version
        });
        let catalog_is_bacnet = catalog.is_some_and(|entry| entry.protocol.0 == "bacnet");

        if record.protocol != DriverProtocol::BacnetIp {
            if catalog_is_bacnet
                || network.kind == NetworkKind::Bacnet
                || !record.bacnet_port_dispatches.is_empty()
                || !record.bacnet_point_ports.is_empty()
            {
                return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                    record.driver_instance_id.clone(),
                ));
            }
            continue;
        }
        if !catalog_is_bacnet || network.kind != NetworkKind::Bacnet {
            return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                record.driver_instance_id.clone(),
            ));
        }

        // A Niagara BACnet Network is one shared stack with all enabled links.
        // The signed Worker manifest must contain exactly this Network's ports,
        // not an unsigned subset or an extra port borrowed from another network.
        let configured_ports: Vec<_> = network
            .drivers
            .iter()
            .flat_map(|candidate| candidate.bacnet_ports.iter().cloned())
            .collect();
        let expected_network =
            avic_engineering_core::bacnet_port_contract::dispatch_bacnet_network(
                &configured_ports,
            )
            .map_err(|_| {
                StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                    record.driver_instance_id.clone(),
                )
            })?;
        if expected_network.network_id != network.id {
            return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                record.driver_instance_id.clone(),
            ));
        }
        let mut expected_dispatches = expected_network.ports;
        expected_dispatches.sort_by(|a, b| a.port_id.cmp(&b.port_id));
        let mut actual_dispatches = record.bacnet_port_dispatches.clone();
        actual_dispatches.sort_by(|a, b| a.port_id.cmp(&b.port_id));
        if expected_dispatches != actual_dispatches {
            return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                record.driver_instance_id.clone(),
            ));
        }

        let mut expected = Vec::<BacnetPointPortBinding>::new();
        for point in &station.points {
            let (owner_network_id, owner_driver_id, device_id) = match &point.owner {
                PointOwner::Physical {
                    network_id,
                    driver_id,
                    device_id,
                    ..
                } => (network_id, driver_id, device_id),
                _ if point.bacnet_proxy.is_some() => {
                    return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                        point.id.clone(),
                    ));
                }
                _ => continue,
            };
            let Some(proxy) = point.bacnet_proxy.as_ref() else {
                continue;
            };
            if owner_network_id != &network.id || owner_driver_id != &driver.id {
                continue;
            }
            if !record.point_ids.iter().any(|id| id == &point.id)
                || !mapped_points.insert(point.id.clone())
            {
                return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                    point.id.clone(),
                ));
            }
            let device = driver
                .devices
                .iter()
                .find(|device| device.id == *device_id)
                .ok_or_else(|| {
                    StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                        point.id.clone(),
                    )
                })?;
            if bacnet_device_instance_from_protocol_address(&device.protocol_address)
                != Some(proxy.device_instance)
            {
                return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                    point.id.clone(),
                ));
            }
            let port_id = device
                .port_id
                .as_ref()
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| {
                    StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                        point.id.clone(),
                    )
                })?;
            let port = network
                .drivers
                .iter()
                .flat_map(|candidate| candidate.bacnet_ports.iter())
                .find(|port| {
                    port.identity.network_id == network.id
                        && port.identity.port_id == *port_id
                        && port.enabled
                })
                .ok_or_else(|| {
                    StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                        point.id.clone(),
                    )
                })?;
            if !record.bacnet_port_dispatches.iter().any(|dispatch| {
                dispatch.network_id == network.id
                    && dispatch.port_id == *port_id
                    && dispatch.network_number == port.identity.network_number
            }) {
                return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                    point.id.clone(),
                ));
            }
            expected.push(BacnetPointPortBinding {
                point_id: point.id.clone(),
                device_instance: proxy.device_instance,
                port_id: port_id.clone(),
                network_number: port.identity.network_number,
            });
        }
        let mut actual = record.bacnet_point_ports.clone();
        expected.sort_by(|a, b| a.point_id.cmp(&b.point_id));
        actual.sort_by(|a, b| a.point_id.cmp(&b.point_id));
        if expected != actual {
            return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                record.driver_instance_id.clone(),
            ));
        }
    }

    // Every BACnet driver in the signed Station topology must have one
    // verified Worker manifest, even when it currently owns zero points.
    // Otherwise an empty/missing manifest could silently omit a configured
    // Niagara Device Manager link from the deployed Station.
    for network in station
        .networks
        .iter()
        .filter(|network| network.kind == NetworkKind::Bacnet)
    {
        for driver in &network.drivers {
            let catalog_is_bacnet = artifact.payload.driver_catalog.iter().any(|entry| {
                entry.id == driver.manifest_id
                    && entry.version == driver.manifest_version
                    && entry.protocol.0 == "bacnet"
            });
            let has_verified_manifest = manifests
                .manifest_records()
                .any(|record| record.driver_instance_id == driver.id
                    && record.protocol == DriverProtocol::BacnetIp);
            if !catalog_is_bacnet || !has_verified_manifest {
                return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                    driver.id.clone(),
                ));
            }
        }
    }

    for point in &station.points {
        if point.bacnet_proxy.is_none() {
            continue;
        }
        if !mapped_points.contains(&point.id) {
            return Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(
                point.id.clone(),
            ));
        }
    }
    Ok(())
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

        validate_signed_bacnet_topology(artifact, manifests)?;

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
            transfer_requirements: None,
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

    /// Attach compatibility requirements to the signed deployment payload.
    /// The requirements become immutable once the envelope is signed.
    pub fn with_transfer_requirements(
        mut self,
        requirements: StationTransferRequirements,
    ) -> Result<Self, StationDeploymentEnvelopeError> {
        if requirements.station_id != self.payload.station_id
            || requirements.station_id.trim().is_empty()
        {
            return Err(StationDeploymentEnvelopeError::ArtifactIdentityMismatch);
        }
        self.payload.transfer_requirements = Some(requirements);
        let bytes = encode_payload(&self.payload)?;
        self.payload_sha256 = hex_lower(&Sha256::digest(&bytes));
        self.envelope_id = format!("avdep-{}", self.payload_sha256);
        Ok(self)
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
            || self.payload.artifact_payload_sha256 != self.payload.station_artifact.payload_sha256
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
    let bytes =
        serde_json::to_vec(payload).map_err(|_| StationDeploymentEnvelopeError::Serialization)?;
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
        if !envelope
            .verify_digest()
            .map_err(|_| DeploymentSignatureError::EnvelopeDigestInvalid)?
        {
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
        if !self
            .envelope
            .verify_digest()
            .map_err(|_| DeploymentSignatureError::EnvelopeDigestInvalid)?
        {
            return Err(DeploymentSignatureError::EnvelopeDigestInvalid);
        }
        let key = trusted_keys
            .get(&self.signing_key_id)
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
    for (index, pair) in value.as_bytes().chunks(2).enumerate() {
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

/// Explicit deployment transaction state. This is a deterministic state
/// machine; durable journaling and transport orchestration belong to the
/// Deployment Manager host and are not implied by this in-memory type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationDeploymentPhase {
    Staged,
    Activated,
    Confirmed,
    RolledBack,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationDeploymentRecord {
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub generation: u64,
    pub envelope_id: String,
    pub phase: StationDeploymentPhase,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationDeploymentTransitionError {
    Signature(DeploymentSignatureError),
    TargetMismatch,
    StaleGeneration,
    GenerationNotIncreasing,
    NoStagedGeneration,
    AlreadyStaged,
    InvalidTransition,
}

impl From<DeploymentSignatureError> for StationDeploymentTransitionError {
    fn from(value: DeploymentSignatureError) -> Self {
        Self::Signature(value)
    }
}

/// Single-Station fencing ledger. A production host must persist this ledger
/// atomically before acknowledging transitions and replicate its epoch for HA.
#[derive(Clone, Debug, Default)]
pub struct StationDeploymentLedger {
    active: Option<StationDeploymentRecord>,
    previous_confirmed: Option<StationDeploymentRecord>,
    staged: Option<StationDeploymentRecord>,
    /// Monotonic generation high-water mark. Rollback restores service state,
    /// never rewinds deployment identity or permits reuse of a failed generation.
    highest_seen_generation: u64,
}

impl StationDeploymentLedger {
    pub fn active(&self) -> Option<&StationDeploymentRecord> {
        self.active.as_ref()
    }
    pub fn staged(&self) -> Option<&StationDeploymentRecord> {
        self.staged.as_ref()
    }
    pub fn highest_seen_generation(&self) -> u64 {
        self.highest_seen_generation
    }

    pub fn stage(
        &mut self,
        signed: &SignedStationDeploymentEnvelope,
        trusted_keys: &std::collections::BTreeMap<String, ed25519_dalek::VerifyingKey>,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> Result<&StationDeploymentRecord, StationDeploymentTransitionError> {
        signed.verify(trusted_keys)?;
        let payload = &signed.envelope.payload;
        if payload.installation_id != installation_id
            || payload.project_id != project_id
            || payload.station_id != station_id
        {
            return Err(StationDeploymentTransitionError::TargetMismatch);
        }
        if self.staged.is_some() {
            return Err(StationDeploymentTransitionError::AlreadyStaged);
        }
        // Do not allow another generation to be staged while the current
        // activation is awaiting confirmation or rollback. Otherwise a
        // second activation could overwrite the only confirmed rollback
        // target with an unconfirmed generation.
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.phase != StationDeploymentPhase::Confirmed)
        {
            return Err(StationDeploymentTransitionError::InvalidTransition);
        }
        if payload.generation <= self.highest_seen_generation
            || self
                .active
                .as_ref()
                .is_some_and(|active| payload.generation <= active.generation)
        {
            return Err(StationDeploymentTransitionError::StaleGeneration);
        }
        self.highest_seen_generation = payload.generation;
        self.staged = Some(StationDeploymentRecord {
            installation_id: payload.installation_id.clone(),
            project_id: payload.project_id.clone(),
            station_id: payload.station_id.clone(),
            generation: payload.generation,
            envelope_id: signed.envelope.envelope_id.clone(),
            phase: StationDeploymentPhase::Staged,
        });
        Ok(self
            .staged
            .as_ref()
            .expect("staged record was just inserted"))
    }

    /// Switch the active generation only after staging. The caller must
    /// perform runtime readiness checks before invoking this transition.
    pub fn activate(
        &mut self,
    ) -> Result<&StationDeploymentRecord, StationDeploymentTransitionError> {
        let mut next = self
            .staged
            .take()
            .ok_or(StationDeploymentTransitionError::NoStagedGeneration)?;
        if self
            .active
            .as_ref()
            .is_some_and(|active| next.generation <= active.generation)
        {
            self.staged = Some(next);
            return Err(StationDeploymentTransitionError::StaleGeneration);
        }
        if let Some(active) = self.active.take() {
            self.previous_confirmed = Some(active);
        }
        next.phase = StationDeploymentPhase::Activated;
        self.active = Some(next);
        Ok(self
            .active
            .as_ref()
            .expect("active record was just inserted"))
    }

    pub fn confirm(
        &mut self,
    ) -> Result<&StationDeploymentRecord, StationDeploymentTransitionError> {
        let active = self
            .active
            .as_mut()
            .ok_or(StationDeploymentTransitionError::InvalidTransition)?;
        if active.phase != StationDeploymentPhase::Activated {
            return Err(StationDeploymentTransitionError::InvalidTransition);
        }
        active.phase = StationDeploymentPhase::Confirmed;
        self.previous_confirmed = None;
        Ok(self.active.as_ref().expect("active record remains present"))
    }

    pub fn rollback(
        &mut self,
    ) -> Result<&StationDeploymentRecord, StationDeploymentTransitionError> {
        if self.previous_confirmed.is_none() {
            return Err(StationDeploymentTransitionError::InvalidTransition);
        }
        let active = self
            .active
            .as_mut()
            .ok_or(StationDeploymentTransitionError::InvalidTransition)?;
        if active.phase != StationDeploymentPhase::Activated {
            return Err(StationDeploymentTransitionError::InvalidTransition);
        }
        active.phase = StationDeploymentPhase::RolledBack;
        let previous = self
            .previous_confirmed
            .take()
            .ok_or(StationDeploymentTransitionError::InvalidTransition)?;
        self.active = Some(StationDeploymentRecord {
            phase: StationDeploymentPhase::Confirmed,
            ..previous
        });
        Ok(self
            .active
            .as_ref()
            .expect("previous active record was restored"))
    }
}

#[cfg(test)]
pub(crate) mod signature_tests {
    use super::*;
    use avic_engineering_core::{
        bacnet_port_contract as bacnet,
        driver_protocol_config::DriverProtocolConfiguration,
        station_model as model,
    };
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
            station: model::Station {
                id: "station-a".into(),
                name: "Station A".into(),
                revision: 7,
                networks: vec![model::Network {
                    id: "network-a".into(),
                    name: "BACnet Network".into(),
                    revision: 1,
                    kind: model::NetworkKind::Bacnet,
                    configuration: Some(model::NetworkConfiguration::Bacnet),
                    drivers: vec![model::DriverInstance {
                        id: "bacnet-1".into(),
                        name: "BACnet/IP".into(),
                        revision: 1,
                        manifest_id: "bacnet-profile".into(),
                        manifest_version: 1,
                        transport: model::TransportBinding::Ip {
                            host: "127.0.0.1".into(),
                            port: 47808,
                        },
                        protocol_configuration: Some(
                            DriverProtocolConfiguration::Unconfigured {
                                protocol_id: "bacnet".into(),
                                transport: model::TransportKind::Ip,
                            },
                        ),
                        bacnet_ports: vec![bacnet::BacnetNetworkPort {
                            identity: bacnet::BacnetPortIdentity {
                                network_id: "network-a".into(),
                                port_id: "ip/uplink".into(),
                                network_number: 100,
                            },
                            transport: bacnet::BacnetPortTransport::Ip,
                            enabled: true,
                            mstp: None,
                        }],
                        devices: vec![model::Device {
                            id: "device-1".into(),
                            name: "AHU-1".into(),
                            revision: 1,
                            protocol_address: "device:1001".into(),
                            port_id: Some("ip/uplink".into()),
                            origin: model::DeviceOrigin::RealDevice,
                            verified_identity: None,
                        }],
                    }],
                }],
                points: vec![model::Point {
                    id: "ahu.sat".into(),
                    name: "Supply Air Temperature".into(),
                    revision: 4,
                    value_type: model::PointValueType {
                        scalar: model::ScalarType::F32,
                        dimension: model::UnitDimension::Temperature,
                        unit_code: "degC".into(),
                    },
                    direction: model::PointDirection::Input,
                    access: model::PointAccess::ReadOnly,
                    owner: model::PointOwner::Physical {
                        network_id: "network-a".into(),
                        driver_id: "bacnet-1".into(),
                        device_id: "device-1".into(),
                        source_binding: "bacnet://device/1001/object/analog-input:1/property/85".into(),
                    },
                    quality_semantics: model::QualitySemantics::ReportedBySource,
                    bacnet_proxy: Some(model::BacnetProxyExt {
                        device_instance: 1001,
                        object_type: 0,
                        object_instance: 1,
                        property_id: 85,
                        array_index: None,
                        write_priority: 16,
                    }),
                }],
                bacnet_schedules: vec![],
                bacnet_calendars: vec![],
                bacnet_notification_classes: vec![],
                bacnet_event_enrollments: vec![],
                bacnet_trend_logs: vec![],
                interlocks: vec![],
            },
            driver_catalog: vec![model::DriverManifest {
                id: "bacnet-profile".into(),
                version: 1,
                protocol: model::ProtocolId("bacnet".into()),
                supported_transports: vec![model::TransportKind::Ip],
            }],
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

    pub(crate) fn fixture_signed_envelope() -> (
        SignedStationDeploymentEnvelope,
        BTreeMap<String, ed25519_dalek::VerifyingKey>,
    ) {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let mut trusted = BTreeMap::new();
        trusted.insert("deployment-key-1".to_owned(), key.verifying_key());
        let signed = SignedStationDeploymentEnvelope::sign(
            StationDeploymentEnvelope::from_verified_manifest_set(
                "install-a",
                &fixture_artifact(),
                &fixture_manifest_set(),
            )
            .unwrap()
            .with_transfer_requirements(
                crate::station_transfer_preflight::StationTransferRequirements {
                    station_id: "station-a".into(),
                    minimum_station_runtime: crate::station_transfer_preflight::RuntimeVersion::new(
                        1, 0, 0,
                    ),
                    required_runtime_api_major: 1,
                    supported_platforms: vec![
                        crate::station_transfer_preflight::StationPlatform::Windows,
                        crate::station_transfer_preflight::StationPlatform::Linux,
                    ],
                    workers: vec![crate::station_transfer_preflight::WorkerRequirement {
                        driver_instance_id: "bacnet-1".into(),
                        protocol: crate::driver_admission::DriverProtocol::BacnetIp,
                        profile_id: "bacnet-ip-v1".into(),
                        minimum_version: crate::station_transfer_preflight::RuntimeVersion::new(
                            1, 0, 0,
                        ),
                        ipc_abi_major: 1,
                    }],
                },
            )
            .unwrap(),
            "deployment-key-1",
            &key,
        )
        .unwrap();
        (signed, trusted)
    }

    fn fixture_manifest_set() -> VerifiedStationManifestSet {
        fixture_manifest_set_with_port("ip/uplink", 100)
    }

    fn fixture_manifest_set_with_port(
        port_id: &str,
        network_number: u16,
    ) -> VerifiedStationManifestSet {
        use crate::driver_admission::DriverProtocol;
        use crate::host_control::{ResolvedPointManifest, VerifiedStationArtifactIdentity};
        use crate::station_manifest_set::StationDeploymentScope;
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
            bacnet_port_dispatches: vec![bacnet::BacnetPortDispatch {
                network_id: "network-a".into(),
                port_id: "ip/uplink".into(),
                network_number: 100,
                transport: bacnet::BacnetPortTransport::Ip,
                mstp: None,
                backend: bacnet::BacnetPortWorkerBackend::BacnetCWorker,
            }],
            bacnet_point_ports: vec![crate::host_control::BacnetPointPortBinding {
                point_id: "ahu.sat".into(),
                device_instance: 1001,
                port_id: port_id.into(),
                network_number,
            }],
            serial_config: None,
        };
        set.register_verified_manifest(&resolved).unwrap();
        set.seal_deployment_identity().unwrap();
        set
    }

    #[test]
    fn deployment_envelope_rejects_bacnet_driver_without_verified_manifest() {
        let mut artifact = fixture_artifact();
        let second_driver = artifact.payload.station.networks[0].drivers[0].clone();
        let mut second_driver = second_driver;
        second_driver.id = "bacnet-2".into();
        second_driver.devices.clear();
        second_driver.bacnet_ports.clear();
        artifact.payload.station.networks[0]
            .drivers
            .push(second_driver);

        let payload = serde_json::to_vec(&artifact.payload).unwrap();
        let digest = hex_lower(&Sha256::digest(&payload));
        artifact.payload_sha256 = digest.clone();
        artifact.artifact_id = format!("sta-{digest}");

        let manifests = fixture_manifest_set();
        assert!(matches!(
            StationDeploymentEnvelope::from_verified_manifest_set(
                "install-a",
                &artifact,
                &manifests,
            ),
            Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(driver))
                if driver == "bacnet-2"
        ));
    }

    #[test]
    fn deployment_envelope_rejects_worker_point_port_that_disagrees_with_station_device() {
        let artifact = fixture_artifact();
        let wrong_port = fixture_manifest_set_with_port("mstp/floor-2", 200);
        assert!(matches!(
            StationDeploymentEnvelope::from_verified_manifest_set(
                "install-a",
                &artifact,
                &wrong_port,
            ),
            Err(StationDeploymentEnvelopeError::BacnetStationTopologyMismatch(_))
        ));
    }

    #[test]
    fn deployment_ledger_enforces_stage_activate_confirm_and_stale_fencing() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let mut trusted = BTreeMap::new();
        trusted.insert("deployment-key-1".to_owned(), key.verifying_key());
        let signed = SignedStationDeploymentEnvelope::sign(
            StationDeploymentEnvelope::from_verified_manifest_set(
                "install-a",
                &fixture_artifact(),
                &fixture_manifest_set(),
            )
            .unwrap(),
            "deployment-key-1",
            &key,
        )
        .unwrap();

        let mut ledger = StationDeploymentLedger::default();
        assert_eq!(
            ledger.activate(),
            Err(StationDeploymentTransitionError::NoStagedGeneration)
        );
        assert_eq!(
            ledger.stage(&signed, &trusted, "wrong-install", "project-a", "station-a"),
            Err(StationDeploymentTransitionError::TargetMismatch)
        );
        assert_eq!(
            ledger
                .stage(&signed, &trusted, "install-a", "project-a", "station-a")
                .unwrap()
                .phase,
            StationDeploymentPhase::Staged
        );
        assert_eq!(
            ledger.activate().unwrap().phase,
            StationDeploymentPhase::Activated
        );
        // A second stage is forbidden until this generation is confirmed or
        // rolled back; the previous confirmed generation must remain intact.
        assert_eq!(
            ledger.stage(&signed, &trusted, "install-a", "project-a", "station-a"),
            Err(StationDeploymentTransitionError::InvalidTransition)
        );
        assert_eq!(
            ledger.confirm().unwrap().phase,
            StationDeploymentPhase::Confirmed
        );
        assert_eq!(
            ledger.stage(&signed, &trusted, "install-a", "project-a", "station-a"),
            Err(StationDeploymentTransitionError::StaleGeneration)
        );
    }

    #[test]
    fn verifies_signature_with_pinned_trusted_key_and_rejects_mutation() {
        let signing_key = SigningKey::from_bytes(&[7u8; 32]);
        let envelope = StationDeploymentEnvelope::from_verified_manifest_set(
            "install-a",
            &fixture_artifact(),
            &fixture_manifest_set(),
        )
        .unwrap();
        let signed =
            SignedStationDeploymentEnvelope::sign(envelope, "deployment-key-1", &signing_key)
                .unwrap();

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
    fn signed_envelope_binds_exact_station_artifact_id_into_runtime_identity() {
        let (signed, trusted) = fixture_signed_envelope();
        let mut manifests = fixture_manifest_set();
        let identity = manifests
            .seal_deployment_identity_for_signed_envelope(&signed, &trusted)
            .unwrap();
        assert_eq!(
            identity.station_artifact_id(),
            Some(signed.envelope.payload.artifact_id.as_str())
        );
        assert_eq!(identity.generation(), signed.envelope.payload.generation);
    }

    #[test]
    fn runtime_identity_rejects_tampered_signed_station_artifact() {
        let (mut signed, trusted) = fixture_signed_envelope();
        signed.envelope.payload.artifact_id = format!("sta-{}", "b".repeat(64));
        let mut manifests = fixture_manifest_set();
        assert_eq!(
            manifests.seal_deployment_identity_for_signed_envelope(&signed, &trusted),
            Err(crate::station_manifest_set::StationManifestSetError::DeploymentSignatureInvalid)
        );
        assert_eq!(
            manifests
                .deployment_identity()
                .unwrap()
                .station_artifact_id(),
            None
        );
    }

    #[test]
    fn rejects_unknown_key_and_wrong_public_key() {
        let signing_key = SigningKey::from_bytes(&[7u8; 32]);
        let envelope = StationDeploymentEnvelope::from_verified_manifest_set(
            "install-a",
            &fixture_artifact(),
            &fixture_manifest_set(),
        )
        .unwrap();
        let signed =
            SignedStationDeploymentEnvelope::sign(envelope, "deployment-key-1", &signing_key)
                .unwrap();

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
    use crate::host_control::ResolvedPointManifest;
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
            station: avic_engineering_core::station_model::Station {
                id: "station-a".into(),
                name: "Station A".into(),
                revision: 7,
                networks: vec![],
                points: vec![],
                bacnet_schedules: vec![],
                bacnet_calendars: vec![],
                bacnet_notification_classes: vec![],
                bacnet_event_enrollments: vec![],
                bacnet_trend_logs: vec![],
                interlocks: vec![],
            },
            driver_catalog: vec![],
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
            bacnet_port_dispatches: vec![],
            bacnet_point_ports: Vec::new(),
            serial_config: None,
        };
        set.register_verified_manifest(&resolved).unwrap();
        set.seal_deployment_identity().unwrap();
        set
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
            bacnet_port_dispatches: vec![],
            bacnet_point_ports: Vec::new(),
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
        let mut compiled = artifact().payload;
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

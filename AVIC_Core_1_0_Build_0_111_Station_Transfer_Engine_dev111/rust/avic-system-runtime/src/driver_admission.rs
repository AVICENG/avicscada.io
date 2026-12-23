//! Mandatory per-Worker driver admission gate.
//!
//! Approval is scoped to one concrete Worker instance and protocol profile.
//! A protocol-family pass never approves another Worker or driver instance.

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DriverProtocol {
    BacnetIp,
    BacnetMstp,
    ModbusTcp,
    ModbusRtu,
    Mqtt,
    OpcUa,
    SiemensS7,
    KnxXknx,
    KnxNetIp,
    Other(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DriverAdmissionEvidence {
    registry_binding: bool,
    os_authenticated_channel: bool,
    resource_isolation: bool,
    fairness_verified: bool,
    fault_isolation_verified: bool,
    sequence_generation_verified: bool,
    quality_mapping_verified: bool,
    exclusive_lifecycle_verified: bool,
    observability_verified: bool,
    ci_acceptance_passed: bool,
}

impl DriverAdmissionEvidence {
    pub fn all_passed(self) -> bool {
        self.registry_binding
            && self.os_authenticated_channel
            && self.resource_isolation
            && self.fairness_verified
            && self.fault_isolation_verified
            && self.sequence_generation_verified
            && self.quality_mapping_verified
            && self.exclusive_lifecycle_verified
            && self.observability_verified
            && self.ci_acceptance_passed
    }

    pub fn missing(self) -> Vec<&'static str> {
        let checks = [
            (self.registry_binding, "registry_binding"),
            (self.os_authenticated_channel, "os_authenticated_channel"),
            (self.resource_isolation, "resource_isolation"),
            (self.fairness_verified, "fairness_verified"),
            (self.fault_isolation_verified, "fault_isolation_verified"),
            (
                self.sequence_generation_verified,
                "sequence_generation_verified",
            ),
            (self.quality_mapping_verified, "quality_mapping_verified"),
            (
                self.exclusive_lifecycle_verified,
                "exclusive_lifecycle_verified",
            ),
            (self.observability_verified, "observability_verified"),
            (self.ci_acceptance_passed, "ci_acceptance_passed"),
        ];
        checks
            .into_iter()
            .filter_map(|(passed, name)| (!passed).then_some(name))
            .collect()
    }
}

/// Unforgeable approval value: fields are private and it can only be created
/// after all ten checks pass for this exact Worker ID and protocol profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverAdmissionApproval {
    worker_id: String,
    protocol: DriverProtocol,
}

impl DriverAdmissionApproval {
    pub fn worker_id(&self) -> &str {
        &self.worker_id
    }
    pub fn protocol(&self) -> &DriverProtocol {
        &self.protocol
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverAdmissionError {
    InvalidWorkerId,
    MissingEvidence(Vec<&'static str>),
}

pub struct DriverAdmissionGate;

#[cfg(test)]
pub(crate) fn test_complete_evidence() -> DriverAdmissionEvidence {
    DriverAdmissionEvidence {
        registry_binding: true,
        os_authenticated_channel: true,
        resource_isolation: true,
        fairness_verified: true,
        fault_isolation_verified: true,
        sequence_generation_verified: true,
        quality_mapping_verified: true,
        exclusive_lifecycle_verified: true,
        observability_verified: true,
        ci_acceptance_passed: true,
    }
}

impl DriverAdmissionGate {
    pub fn evaluate(
        worker_id: impl Into<String>,
        protocol: DriverProtocol,
        evidence: DriverAdmissionEvidence,
    ) -> Result<DriverAdmissionApproval, DriverAdmissionError> {
        let worker_id = worker_id.into();
        if worker_id.trim().is_empty()
            || worker_id.len() >= 64
            || !worker_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            return Err(DriverAdmissionError::InvalidWorkerId);
        }
        let missing = evidence.missing();
        if !missing.is_empty() {
            return Err(DriverAdmissionError::MissingEvidence(missing));
        }
        Ok(DriverAdmissionApproval {
            worker_id,
            protocol,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete() -> DriverAdmissionEvidence {
        DriverAdmissionEvidence {
            registry_binding: true,
            os_authenticated_channel: true,
            resource_isolation: true,
            fairness_verified: true,
            fault_isolation_verified: true,
            sequence_generation_verified: true,
            quality_mapping_verified: true,
            exclusive_lifecycle_verified: true,
            observability_verified: true,
            ci_acceptance_passed: true,
        }
    }

    #[test]
    fn missing_evidence_fails_closed_and_lists_every_gap() {
        let error = DriverAdmissionGate::evaluate(
            "bacnet-site-a",
            DriverProtocol::BacnetIp,
            DriverAdmissionEvidence::default(),
        )
        .unwrap_err();
        assert!(matches!(error, DriverAdmissionError::MissingEvidence(gaps) if gaps.len() == 10));
    }

    #[test]
    fn approval_is_scoped_to_one_worker_and_protocol() {
        let approval =
            DriverAdmissionGate::evaluate("modbus-site-a", DriverProtocol::ModbusTcp, complete())
                .unwrap();
        assert_eq!(approval.worker_id(), "modbus-site-a");
        assert_eq!(approval.protocol(), &DriverProtocol::ModbusTcp);
    }

    #[test]
    fn invalid_worker_identity_cannot_be_approved() {
        assert_eq!(
            DriverAdmissionGate::evaluate("../bacnet", DriverProtocol::BacnetIp, complete()),
            Err(DriverAdmissionError::InvalidWorkerId)
        );
    }

    #[test]
    fn bacnet_mstp_has_its_own_signed_transport_admission_identity() {
        assert_eq!(
            parse_protocol("bacnet-mstp"),
            Some(DriverProtocol::BacnetMstp)
        );
        assert_ne!(parse_protocol("bacnet-mstp"), parse_protocol("bacnet-ip"));
    }

    #[test]
    fn knxnet_ip_is_a_distinct_native_c_protocol_identity() {
        assert_eq!(parse_protocol("knxnet-ip"), Some(DriverProtocol::KnxNetIp));
        assert_ne!(parse_protocol("knxnet-ip"), parse_protocol("knx-xknx"));
    }

    #[test]
    fn one_missing_ci_result_prevents_admission() {
        let mut evidence = complete();
        evidence.ci_acceptance_passed = false;
        assert_eq!(
            DriverAdmissionGate::evaluate("knx-edge", DriverProtocol::KnxXknx, evidence),
            Err(DriverAdmissionError::MissingEvidence(vec![
                "ci_acceptance_passed"
            ]))
        );
    }
}

// ---- Signed production release evidence ------------------------------------

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_SIGNED_ADMISSION_CATALOG_BYTES: usize = 1024 * 1024;
const ADMISSION_CATALOG_SCHEMA: u32 = 1;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SignedAdmissionEnvelope {
    key_id: String,
    payload: SignedAdmissionPayload,
    signature_hex: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SignedAdmissionPayload {
    schema_version: u32,
    release_id: String,
    issued_at_unix: u64,
    expires_at_unix: u64,
    entries: Vec<SignedAdmissionEntry>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SignedAdmissionEntry {
    worker_id: String,
    profile_id: String,
    protocol: String,
    executable_sha256: String,
    source_commit: String,
    ci_run_id: String,
    evidence: SignedAdmissionEvidence,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SignedAdmissionEvidence {
    registry_binding: bool,
    os_authenticated_channel: bool,
    resource_isolation: bool,
    fairness_verified: bool,
    fault_isolation_verified: bool,
    sequence_generation_verified: bool,
    quality_mapping_verified: bool,
    exclusive_lifecycle_verified: bool,
    observability_verified: bool,
    ci_acceptance_passed: bool,
}

impl From<SignedAdmissionEvidence> for DriverAdmissionEvidence {
    fn from(value: SignedAdmissionEvidence) -> Self {
        Self {
            registry_binding: value.registry_binding,
            os_authenticated_channel: value.os_authenticated_channel,
            resource_isolation: value.resource_isolation,
            fairness_verified: value.fairness_verified,
            fault_isolation_verified: value.fault_isolation_verified,
            sequence_generation_verified: value.sequence_generation_verified,
            quality_mapping_verified: value.quality_mapping_verified,
            exclusive_lifecycle_verified: value.exclusive_lifecycle_verified,
            observability_verified: value.observability_verified,
            ci_acceptance_passed: value.ci_acceptance_passed,
        }
    }
}

#[derive(Clone, Debug)]
struct VerifiedAdmissionEntry {
    profile_id: String,
    protocol: DriverProtocol,
    executable_sha256: String,
    evidence: DriverAdmissionEvidence,
}

/// Verifies a service-pinned, Ed25519-signed release evidence catalog once at
/// startup, then scopes every approval to Worker ID + profile + protocol +
/// exact executable digest. The caller must load catalog bytes from a
/// service-owned, non-user-writable location; this type never accepts paths
/// from Host Control requests and never trusts unsigned CI status flags.
#[derive(Clone, Debug)]
pub struct SignedDriverAdmissionAuthority {
    release_id: String,
    expires_at_unix: u64,
    entries: BTreeMap<String, VerifiedAdmissionEntry>,
}

impl SignedDriverAdmissionAuthority {
    pub fn from_signed_catalog(
        bytes: &[u8],
        trusted_key_id: &str,
        trusted_public_key: [u8; 32],
    ) -> Result<Self, &'static str> {
        if bytes.is_empty() || bytes.len() > MAX_SIGNED_ADMISSION_CATALOG_BYTES {
            return Err("admission_catalog_size_invalid");
        }
        let envelope: SignedAdmissionEnvelope =
            serde_json::from_slice(bytes).map_err(|_| "admission_catalog_parse_failed")?;
        if envelope.key_id != trusted_key_id
            || envelope.key_id.trim().is_empty()
            || envelope.key_id.len() > 128
        {
            return Err("admission_catalog_key_id_untrusted");
        }
        let signature_bytes = decode_hex::<64>(&envelope.signature_hex)
            .ok_or("admission_catalog_signature_encoding_invalid")?;
        let signature = Signature::from_bytes(&signature_bytes);
        let verifying_key = VerifyingKey::from_bytes(&trusted_public_key)
            .map_err(|_| "admission_catalog_public_key_invalid")?;
        // Typed serde structs have a fixed field order; unknown and duplicate
        // fields are rejected, so this serialization is the signed canonical
        // payload representation used by the release publisher.
        let canonical_payload = serde_json::to_vec(&envelope.payload)
            .map_err(|_| "admission_catalog_canonicalization_failed")?;
        verifying_key
            .verify(&canonical_payload, &signature)
            .map_err(|_| "admission_catalog_signature_invalid")?;

        let payload = envelope.payload;
        if payload.schema_version != ADMISSION_CATALOG_SCHEMA
            || !valid_release_token(&payload.release_id)
            || payload.issued_at_unix == 0
            || payload.expires_at_unix <= payload.issued_at_unix
        {
            return Err("admission_catalog_metadata_invalid");
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "system_clock_before_unix_epoch")?
            .as_secs();
        if now < payload.issued_at_unix || now >= payload.expires_at_unix {
            return Err("admission_catalog_expired_or_not_yet_valid");
        }
        if payload.entries.is_empty() || payload.entries.len() > 256 {
            return Err("admission_catalog_entry_count_invalid");
        }

        let mut entries = BTreeMap::new();
        for entry in payload.entries {
            if !valid_worker_token(&entry.worker_id)
                || !valid_release_token(&entry.profile_id)
                || !valid_sha256(&entry.executable_sha256)
                || !valid_git_commit(&entry.source_commit)
                || !valid_ci_run_id(&entry.ci_run_id)
            {
                return Err("admission_catalog_entry_metadata_invalid");
            }
            let protocol =
                parse_protocol(&entry.protocol).ok_or("admission_catalog_protocol_invalid")?;
            let evidence = DriverAdmissionEvidence::from(entry.evidence);
            if !evidence.all_passed() {
                return Err("admission_catalog_evidence_incomplete");
            }
            let verified = VerifiedAdmissionEntry {
                profile_id: entry.profile_id,
                protocol,
                executable_sha256: entry.executable_sha256.to_ascii_lowercase(),
                evidence,
            };
            if entries.insert(entry.worker_id, verified).is_some() {
                return Err("admission_catalog_duplicate_worker");
            }
        }

        Ok(Self {
            release_id: payload.release_id,
            expires_at_unix: payload.expires_at_unix,
            entries,
        })
    }

    pub fn release_id(&self) -> &str {
        &self.release_id
    }

    /// Re-evaluate a bounded remote registration request against this Station's
    /// already-verified, service-pinned signed release catalog. This method
    /// creates the unforgeable approval locally; callers must bind worker_id
    /// to the authenticated session before invoking it.
    pub fn approve_station_request(
        &self,
        worker_id: &str,
        profile_id: &str,
        protocol: &DriverProtocol,
        executable_sha256: &str,
    ) -> Result<DriverAdmissionApproval, &'static str> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "system_clock_before_unix_epoch")?
            .as_secs();
        if now >= self.expires_at_unix {
            return Err("admission_catalog_expired");
        }
        let entry = self
            .entries
            .get(worker_id)
            .ok_or("admission_worker_not_in_signed_release")?;
        if entry.profile_id != profile_id
            || &entry.protocol != protocol
            || !entry
                .executable_sha256
                .eq_ignore_ascii_case(executable_sha256)
        {
            return Err("admission_release_scope_mismatch");
        }
        DriverAdmissionGate::evaluate(worker_id, protocol.clone(), entry.evidence)
            .map_err(|_| "admission_evidence_rejected")
    }
}

impl crate::host_control::DriverAdmissionAuthority for SignedDriverAdmissionAuthority {
    fn approve(
        &self,
        prepared: &crate::worker_registry::PreparedWorkerInstance,
        protocol: &DriverProtocol,
    ) -> Result<DriverAdmissionApproval, &'static str> {
        self.approve_station_request(
            &prepared.spec.id,
            &prepared.profile_id,
            protocol,
            &prepared.spec.expected_executable_sha256,
        )
    }
}

fn parse_protocol(value: &str) -> Option<DriverProtocol> {
    match value {
        "bacnet-ip" => Some(DriverProtocol::BacnetIp),
        "bacnet-mstp" => Some(DriverProtocol::BacnetMstp),
        "modbus-tcp" => Some(DriverProtocol::ModbusTcp),
        "modbus-rtu" => Some(DriverProtocol::ModbusRtu),
        "mqtt" => Some(DriverProtocol::Mqtt),
        "opc-ua" => Some(DriverProtocol::OpcUa),
        "siemens-s7" => Some(DriverProtocol::SiemensS7),
        "knx-xknx" => Some(DriverProtocol::KnxXknx),
        "knxnet-ip" => Some(DriverProtocol::KnxNetIp),
        _ => None,
    }
}

fn valid_release_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

fn valid_worker_token(value: &str) -> bool {
    valid_release_token(value) && value.len() < 64
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_git_commit(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_ci_run_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 32 && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn decode_hex<const N: usize>(value: &str) -> Option<[u8; N]> {
    if value.len() != N * 2 {
        return None;
    }
    let mut output = [0u8; N];
    for (index, pair) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let high = hex_nibble(pair[0])?;
        let low = hex_nibble(pair[1])?;
        output[index] = (high << 4) | low;
    }
    Some(output)
}

fn hex_nibble(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod signed_admission_tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn signed_catalog(evidence: SignedAdmissionEvidence) -> (Vec<u8>, SigningKey) {
        let signing_key = SigningKey::from_bytes(&[0x37; 32]);
        let payload = SignedAdmissionPayload {
            schema_version: ADMISSION_CATALOG_SCHEMA,
            release_id: "release-2026-12-04".to_owned(),
            issued_at_unix: 1,
            expires_at_unix: u64::MAX,
            entries: vec![SignedAdmissionEntry {
                worker_id: "modbus-worker-a".to_owned(),
                profile_id: "modbus-tcp-v1".to_owned(),
                protocol: "modbus-tcp".to_owned(),
                executable_sha256: "ab".repeat(32),
                source_commit: "cd".repeat(20),
                ci_run_id: "47392731179".to_owned(),
                evidence,
            }],
        };
        let canonical = serde_json::to_vec(&payload).unwrap();
        let signature = signing_key.sign(&canonical);
        let envelope = SignedAdmissionEnvelope {
            key_id: "avic-release-key-1".to_owned(),
            payload,
            signature_hex: signature
                .to_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        };
        (serde_json::to_vec(&envelope).unwrap(), signing_key)
    }

    fn complete_evidence() -> SignedAdmissionEvidence {
        SignedAdmissionEvidence {
            registry_binding: true,
            os_authenticated_channel: true,
            resource_isolation: true,
            fairness_verified: true,
            fault_isolation_verified: true,
            sequence_generation_verified: true,
            quality_mapping_verified: true,
            exclusive_lifecycle_verified: true,
            observability_verified: true,
            ci_acceptance_passed: true,
        }
    }

    #[test]
    fn signed_driver_release_approval_does_not_authorize_physical_point_writes() {
        let (bytes, signing_key) = signed_catalog(complete_evidence());
        let authority = SignedDriverAdmissionAuthority::from_signed_catalog(
            &bytes,
            "avic-release-key-1",
            signing_key.verifying_key().to_bytes(),
        )
        .unwrap();
        let request = crate::host_control::PointCommandAdmissionRequest {
            command_id: "cmd-1".into(),
            installation_id: "install-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "driver-1".into(),
            principal_id: "engineer-1".into(),
            worker_id: "modbus-worker-a".into(),
            artifact_id: "artifact-1".into(),
            worker_session_id: "worker-session-1".into(),
            generation: 1,
            fencing_epoch: 1,
            point_id: "point-1".into(),
            device_instance: 1,
            object_type: 0,
            object_instance: 1,
            property_id: 85,
            bacnet_priority: 8,
            value: crate::command_admission::CommandValue::Boolean(true),
            deadline_ns: 10_000,
            now_ns: 1_000,
        };

        // A signed release catalog proves that this exact Worker binary may
        // run. It is not operator LEASE, Station ARB, point VALID or write
        // audit evidence. The production implementation must stay fail-closed.
        assert_eq!(
            crate::host_control::DriverAdmissionAuthority::point_command_admission(
                &authority,
                &request,
            ),
            Err("point_command_admission_not_configured")
        );
    }

    #[test]
    fn signed_release_evidence_approves_only_exact_worker_profile_protocol_and_binary() {
        let (bytes, signing_key) = signed_catalog(complete_evidence());
        let authority = SignedDriverAdmissionAuthority::from_signed_catalog(
            &bytes,
            "avic-release-key-1",
            signing_key.verifying_key().to_bytes(),
        )
        .unwrap();

        let approval = authority
            .approve_station_request(
                "modbus-worker-a",
                "modbus-tcp-v1",
                &DriverProtocol::ModbusTcp,
                &"ab".repeat(32),
            )
            .unwrap();
        assert_eq!(approval.worker_id(), "modbus-worker-a");

        assert_eq!(
            authority.approve_station_request(
                "other-worker",
                "modbus-tcp-v1",
                &DriverProtocol::ModbusTcp,
                &"ab".repeat(32),
            ),
            Err("admission_worker_not_in_signed_release")
        );
        assert_eq!(
            authority.approve_station_request(
                "modbus-worker-a",
                "modbus-tcp-v1",
                &DriverProtocol::ModbusRtu,
                &"ab".repeat(32),
            ),
            Err("admission_release_scope_mismatch")
        );
        assert_eq!(
            authority.approve_station_request(
                "modbus-worker-a",
                "modbus-tcp-v1",
                &DriverProtocol::ModbusTcp,
                &"ef".repeat(32),
            ),
            Err("admission_release_scope_mismatch")
        );
    }

    #[test]
    fn tampered_signed_payload_is_rejected() {
        let (mut bytes, signing_key) = signed_catalog(complete_evidence());
        let position = bytes
            .windows(b"modbus-worker-a".len())
            .position(|window| window == b"modbus-worker-a")
            .unwrap();
        bytes[position] = b'M';
        assert_eq!(
            SignedDriverAdmissionAuthority::from_signed_catalog(
                &bytes,
                "avic-release-key-1",
                signing_key.verifying_key().to_bytes(),
            )
            .unwrap_err(),
            "admission_catalog_signature_invalid"
        );
    }

    #[test]
    fn incomplete_signed_evidence_is_rejected_even_with_valid_signature() {
        let mut evidence = complete_evidence();
        evidence.ci_acceptance_passed = false;
        let (bytes, signing_key) = signed_catalog(evidence);
        assert_eq!(
            SignedDriverAdmissionAuthority::from_signed_catalog(
                &bytes,
                "avic-release-key-1",
                signing_key.verifying_key().to_bytes(),
            )
            .unwrap_err(),
            "admission_catalog_evidence_incomplete"
        );
    }

    #[test]
    fn wrong_trust_key_id_is_rejected_before_admission() {
        let (bytes, signing_key) = signed_catalog(complete_evidence());
        assert_eq!(
            SignedDriverAdmissionAuthority::from_signed_catalog(
                &bytes,
                "untrusted-key",
                signing_key.verifying_key().to_bytes(),
            )
            .unwrap_err(),
            "admission_catalog_key_id_untrusted"
        );
    }
}

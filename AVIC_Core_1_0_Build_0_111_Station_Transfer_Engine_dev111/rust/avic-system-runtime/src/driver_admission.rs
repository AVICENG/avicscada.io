//! Mandatory per-Worker driver admission gate.
//!
//! Approval is scoped to one concrete Worker instance and protocol profile.
//! A protocol-family pass never approves another Worker or driver instance.

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DriverProtocol {
    BacnetIp,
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
    fn bacnet_mstp_is_a_port_transport_not_a_separate_driver_protocol() {
        assert_eq!(parse_protocol("bacnet-ip"), Some(DriverProtocol::BacnetIp));
        assert_eq!(parse_protocol("bacnet-mstp"), None);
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
use std::collections::{BTreeMap, BTreeSet};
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

    fn point_command_admission(
        &self,
        _request: &crate::host_control::PointCommandAdmissionRequest,
    ) -> Result<crate::host_control::PointCommandAdmissionContext, &'static str> {
        Err("point_command_authority_requires_station_runtime")
    }
}

fn parse_protocol(value: &str) -> Option<DriverProtocol> {
    match value {
        "bacnet-ip" => Some(DriverProtocol::BacnetIp),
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
                &authority, &request,
            ),
            Err("point_command_authority_requires_station_runtime")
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
/// Production point admission: combines the signed Worker release authority
/// with current Station LEASE, ARB and VALID evidence and a durable audit record.
pub struct StationBackedDriverAdmissionAuthority {
    worker: Box<dyn crate::host_control::DriverAdmissionAuthority>,
    station: std::sync::Arc<dyn crate::host_control::StationRuntimeControlClient>,
    audit: std::sync::Arc<avic_security_core::audit::AuditChain>,
    max_point_age_ns: u64,
}

impl StationBackedDriverAdmissionAuthority {
    pub fn new(
        worker: Box<dyn crate::host_control::DriverAdmissionAuthority>,
        station: std::sync::Arc<dyn crate::host_control::StationRuntimeControlClient>,
        audit: std::sync::Arc<avic_security_core::audit::AuditChain>,
        max_point_age_ns: u64,
    ) -> Result<Self, &'static str> {
        if max_point_age_ns == 0 {
            return Err("command_admission_point_age_policy_invalid");
        }
        Ok(Self {
            worker,
            station,
            audit,
            max_point_age_ns,
        })
    }

    fn decide(
        &self,
        r: &crate::host_control::PointCommandAdmissionRequest,
    ) -> Result<crate::host_control::PointCommandAdmissionContext, &'static str> {
        use crate::command_admission::{
            AccessLease, CommandOperation, CommandPriority, CommandRequest,
        };
        if r.command_id.trim().is_empty()
            || r.installation_id.trim().is_empty()
            || r.project_id.trim().is_empty()
            || r.station_id.trim().is_empty()
            || r.driver_instance_id.trim().is_empty()
            || r.principal_id.trim().is_empty()
            || r.worker_id.trim().is_empty()
            || r.artifact_id.trim().is_empty()
            || r.worker_session_id.trim().is_empty()
            || r.point_id.trim().is_empty()
            || r.generation == 0
            || r.fencing_epoch == 0
            || r.now_ns == 0
            || r.deadline_ns <= r.now_ns
            || !(1..=16).contains(&r.bacnet_priority)
        {
            return Err("bacnet_point_command_admission_request_invalid");
        }

        let op = if matches!(r.value, crate::command_admission::CommandValue::Null) {
            "relinquish"
        } else {
            "write"
        };
        let auth = self.station.command_authority_snapshot_for_principal(
            &r.principal_id,
            &r.point_id,
            op,
            r.now_ns,
        )?;
        if auth.generation != r.generation || auth.fencing_epoch != r.fencing_epoch {
            return Err("station_command_authority_generation_fenced");
        }
        let durable = auth
            .lease
            .as_ref()
            .ok_or("station_command_lease_missing_or_expired")?;
        if durable.station_id != r.station_id
            || durable.principal_id != r.principal_id
            || durable.generation != r.generation
            || durable.fencing_epoch != r.fencing_epoch
            || durable.expires_at_ns <= r.now_ns
            || !durable.point_scope.contains(&r.point_id)
            || !durable.operations.contains(op)
        {
            return Err("station_command_lease_scope_mismatch");
        }

        let arbitration =
            self.station
                .station_command_arbitration_snapshot(&r.point_id, op, r.now_ns)?;
        if arbitration.active_generation != r.generation
            || arbitration.active_fencing_epoch != r.fencing_epoch
        {
            return Err("station_command_arbitration_generation_fenced");
        }
        match (&auth.owner, &arbitration.owner) {
            (None, None) => {}
            (Some(d), Some(a))
                if d.point_id == r.point_id
                    && d.command_id == a.command_id
                    && d.principal_id == a.principal_id
                    && d.command_priority == a.priority => {}
            _ => return Err("station_command_authority_arbitration_mismatch"),
        }

        let point = self
            .station
            .bacnet_point_command_snapshot(&r.point_id, r.now_ns, self.max_point_age_ns)?
            .ok_or("station_bacnet_point_command_snapshot_missing")?;
        if point.station_id != r.station_id
            || point.point_id != r.point_id
            || point.driver_id != r.driver_instance_id
            || point.generation != r.generation
            || !point.matches_bacnet_target(
                r.device_instance,
                r.object_type,
                r.object_instance,
                r.property_id,
                r.bacnet_priority,
            )
        {
            return Err("station_bacnet_proxy_binding_mismatch");
        }

        let mut operations = BTreeSet::new();
        for value in &durable.operations {
            operations.insert(match value.as_str() {
                "write" => CommandOperation::Write,
                "start" => CommandOperation::Start,
                "stop" => CommandOperation::Stop,
                "relinquish" => CommandOperation::Relinquish,
                _ => return Err("station_command_lease_operation_invalid"),
            });
        }
        let lease = AccessLease {
            lease_id: durable.lease_id.clone(),
            principal_id: durable.principal_id.clone(),
            station_id: durable.station_id.clone(),
            point_scope: durable.point_scope.clone(),
            operations,
            allowed_bacnet_priorities: durable.allowed_bacnet_priorities.clone(),
            expires_at_ns: durable.expires_at_ns,
            revoked: false,
        };
        let command = CommandRequest {
            command_id: r.command_id.clone(),
            principal_id: r.principal_id.clone(),
            station_id: r.station_id.clone(),
            point_id: r.point_id.clone(),
            operation: if op == "write" {
                CommandOperation::Write
            } else {
                CommandOperation::Relinquish
            },
            generation: r.generation,
            fencing_epoch: r.fencing_epoch,
            value: r.value,
            deadline_ns: r.deadline_ns,
        };
        // This Host endpoint is the authenticated operator path; the Station
        // source registry independently constrains it to Operator ownership.
        let priority = CommandPriority::Operator;
        // BACnet Priority_Array slot delegation applies to both writes and
        // relinquishes. A relinquish is still a command against the selected
        // priority slot; it must not bypass the lease's allowed slot set.
        let admitted = crate::command_admission::admit_bacnet_command(
            &command,
            Some(&lease),
            &arbitration,
            &point.contract,
            priority,
            r.bacnet_priority,
            r.now_ns,
        )
        .map_err(|_| "bacnet_point_command_admission_denied")?;
        if admitted.lease_id != durable.lease_id
            || admitted.station_id != r.station_id
            || admitted.point_id != r.point_id
            || admitted.generation != r.generation
            || admitted.fencing_epoch != r.fencing_epoch
        {
            return Err("bacnet_point_command_admission_scope_mismatch");
        }
        Ok(crate::host_control::PointCommandAdmissionContext {
            lease,
            arbitration,
            station_point: point,
            trusted_priority: priority,
        })
    }

    fn audit(
        &self,
        r: &crate::host_control::PointCommandAdmissionRequest,
        result: &Result<crate::host_control::PointCommandAdmissionContext, &'static str>,
    ) -> Result<(), &'static str> {
        use sha2::Digest as _;
        let seed = format!("{}:{}:{}", r.station_id, r.command_id, r.now_ns);
        let hash = sha2::Sha256::digest(seed.as_bytes());
        let event_id = format!(
            "bacnet-admission-{}",
            hash.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let (outcome, reason) = match result {
            Ok(_) => ("authorized", None),
            Err(e) => ("denied", Some(*e)),
        };
        self.audit
            .append(avic_security_core::audit::AuditEvent {
                event_id,
                occurred_at: format!("station-monotonic-ns:{}", r.now_ns),
                actor_id: if r.principal_id.trim().is_empty() {
                    "unauthenticated".into()
                } else {
                    r.principal_id.clone()
                },
                action: "bacnet.point_command.admission".into(),
                resource_type: "bacnet_point_command".into(),
                resource_id: if r.point_id.trim().is_empty() {
                    "invalid-point".into()
                } else {
                    r.point_id.clone()
                },
                outcome: outcome.into(),
                details: serde_json::json!({
                    "command_id": r.command_id, "driver_instance_id": r.driver_instance_id,
                    "worker_id": r.worker_id, "artifact_id": r.artifact_id, "point_id": r.point_id,
                    "generation": r.generation, "fencing_epoch": r.fencing_epoch,
                    "device_instance": r.device_instance, "object_type": r.object_type,
                    "object_instance": r.object_instance, "property_id": r.property_id,
                    "bacnet_priority": r.bacnet_priority, "value": format!("{:?}", r.value),
                    "reason": reason
                }),
            })
            .map(|_| ())
            .map_err(|_| "bacnet_point_command_admission_audit_failed")
    }
}

impl crate::host_control::DriverAdmissionAuthority for StationBackedDriverAdmissionAuthority {
    fn approve(
        &self,
        prepared: &crate::worker_registry::PreparedWorkerInstance,
        protocol: &DriverProtocol,
    ) -> Result<DriverAdmissionApproval, &'static str> {
        self.worker.approve(prepared, protocol)
    }

    fn point_command_admission(
        &self,
        request: &crate::host_control::PointCommandAdmissionRequest,
    ) -> Result<crate::host_control::PointCommandAdmissionContext, &'static str> {
        let result = self.decide(request);
        self.audit(request, &result)?;
        result
    }
}

#[cfg(test)]
mod station_backed_admission_tests {
    use super::*;
    use crate::command_admission::CommandValue;
    use crate::host_control::{
        DriverAdmissionAuthority, PointCommandAdmissionRequest, StationRuntimeControlClient,
    };
    use avic_security_core::audit::AuditChain;
    use std::sync::Arc;

    struct TestWorkerAuthority;
    impl DriverAdmissionAuthority for TestWorkerAuthority {
        fn approve(
            &self,
            prepared: &crate::worker_registry::PreparedWorkerInstance,
            protocol: &DriverProtocol,
        ) -> Result<super::DriverAdmissionApproval, &'static str> {
            DriverAdmissionGate::evaluate(
                prepared.spec.id.clone(),
                protocol.clone(),
                test_complete_evidence(),
            )
            .map_err(|_| "test_worker_admission_failed")
        }

        fn point_command_admission(
            &self,
            _request: &PointCommandAdmissionRequest,
        ) -> Result<crate::host_control::PointCommandAdmissionContext, &'static str> {
            Err("point_command_authority_requires_station_runtime")
        }
    }

    struct UnconfiguredStation;
    impl StationRuntimeControlClient for UnconfiguredStation {
        fn register_worker_lane(
            &self,
            _approval: super::DriverAdmissionApproval,
            _source_id: &str,
            _allowed_point_ids: Vec<String>,
        ) -> Result<(), &'static str> {
            Err("station_runtime_not_configured")
        }

        fn unregister_worker_lane(&self, _worker_id: &str) -> Result<(), &'static str> {
            Err("station_runtime_not_configured")
        }

        fn prepare_binding(
            &self,
            _descriptor: crate::control_sync::BindingDescriptor,
            _verified_session: crate::session_auth::VerifiedSession,
        ) -> Result<(), &'static str> {
            Err("station_runtime_not_configured")
        }

        fn worker_ready(
            &self,
            _session_id: &str,
            _process_identity: crate::control_sync::ProcessIdentity,
        ) -> Result<(), &'static str> {
            Err("station_runtime_not_configured")
        }

        fn activate_binding(
            &self,
            _session_id: &str,
        ) -> Result<crate::worker_ingress::TrustedWorkerIngressBinding, &'static str> {
            Err("station_runtime_not_configured")
        }

        fn revoke_binding(&self, _session_id: &str) -> Result<(), &'static str> {
            Err("station_runtime_not_configured")
        }

        fn command_authority_snapshot_for_principal(
            &self,
            _principal_id: &str,
            _point_id: &str,
            _operation: &str,
            _now_ns: u64,
        ) -> Result<crate::command_authority::CommandAuthoritySnapshot, &'static str> {
            Err("station_principal_command_authority_snapshot_not_configured")
        }

        fn monotonic_now_ms(&self) -> Result<u64, &'static str> {
            Err("station_runtime_not_configured")
        }

        fn confirm_process_reaped(
            &self,
            _session_id: &str,
            _process_identity: crate::control_sync::ProcessIdentity,
        ) -> Result<(), &'static str> {
            Err("station_runtime_not_configured")
        }
    }

    #[test]
    fn station_snapshot_failure_is_audited_and_denied() {
        let path = std::env::temp_dir().join(format!(
            "avic-bacnet-admission-audit-{}.wal",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let audit = Arc::new(AuditChain::open(&path).unwrap());
        let authority = StationBackedDriverAdmissionAuthority::new(
            Box::new(TestWorkerAuthority),
            Arc::new(UnconfiguredStation),
            Arc::clone(&audit),
            5_000_000_000,
        )
        .unwrap();
        let request = PointCommandAdmissionRequest {
            command_id: "command-audit-deny".into(),
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "bacnet-a".into(),
            principal_id: "operator-a".into(),
            worker_id: "worker-a".into(),
            artifact_id: "artifact-a".into(),
            worker_session_id: "session-a".into(),
            generation: 7,
            fencing_epoch: 3,
            point_id: "plant.room.temp".into(),
            device_instance: 1001,
            object_type: 2,
            object_instance: 1,
            property_id: 85,
            bacnet_priority: 8,
            value: CommandValue::Number(21.5),
            deadline_ns: 20_000_000,
            now_ns: 10_000_000,
        };

        assert_eq!(
            authority.point_command_admission(&request),
            Err("station_principal_command_authority_snapshot_not_configured")
        );
        let verification = audit.verify().unwrap();
        assert_eq!(verification.records, 1);
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("\"outcome\":\"denied\""));
        assert!(content.contains("bacnet.point_command.admission"));
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod station_backed_admission_success_tests {
    use super::*;
    use crate::command_admission::{
        ArbitrationSnapshot, CommandValue, PointContract, PointDataType,
    };
    use crate::command_authority::{CommandAuthoritySnapshot, CommandLease};
    use crate::host_control::{DriverAdmissionAuthority, StationRuntimeControlClient};
    use crate::station_runtime::StationPointCommandSnapshot;
    use avic_security_core::audit::AuditChain;
    use std::sync::Arc;

    struct ValidStation;

    impl StationRuntimeControlClient for ValidStation {
        fn command_authority_snapshot_for_principal(
            &self,
            principal_id: &str,
            point_id: &str,
            operation: &str,
            now_ns: u64,
        ) -> Result<CommandAuthoritySnapshot, &'static str> {
            assert_eq!(principal_id, "operator-a");
            assert_eq!(point_id, "plant.room.temp");
            assert_eq!(operation, "write");
            assert_eq!(now_ns, 10_000_000);
            Ok(CommandAuthoritySnapshot {
                generation: 7,
                fencing_epoch: 3,
                lease: Some(CommandLease {
                    lease_id: "lease-a".into(),
                    principal_id: principal_id.into(),
                    station_id: "station-a".into(),
                    point_scope: [point_id.into()].into_iter().collect(),
                    operations: [operation.into()].into_iter().collect(),
                    allowed_bacnet_priorities: [8].into_iter().collect(),
                    expires_at_ns: 30_000_000,
                    generation: 7,
                    fencing_epoch: 3,
                }),
                owner: None,
            })
        }

        fn station_command_arbitration_snapshot(
            &self,
            point_id: &str,
            operation: &str,
            now_ns: u64,
        ) -> Result<ArbitrationSnapshot, &'static str> {
            assert_eq!(point_id, "plant.room.temp");
            assert_eq!(operation, "write");
            assert_eq!(now_ns, 10_000_000);
            Ok(ArbitrationSnapshot {
                active_generation: 7,
                active_fencing_epoch: 3,
                owner: None,
            })
        }

        fn bacnet_point_command_snapshot(
            &self,
            point_id: &str,
            now_ns: u64,
            max_age_ns: u64,
        ) -> Result<Option<StationPointCommandSnapshot>, &'static str> {
            assert_eq!(point_id, "plant.room.temp");
            assert_eq!(now_ns, 10_000_000);
            assert_eq!(max_age_ns, 5_000_000_000);
            Ok(Some(StationPointCommandSnapshot {
                station_id: "station-a".into(),
                point_id: point_id.into(),
                point_revision: 4,
                generation: 7,
                network_id: "bacnet-network".into(),
                driver_id: "bacnet-main".into(),
                device_id: "ahu-1".into(),
                proxy: avic_engineering_core::station_model::BacnetProxyExt {
                    device_instance: 1001,
                    object_type: 2,
                    object_instance: 1,
                    property_id: 85,
                    array_index: None,
                    write_priority: 8,
                    enabled: true,
                    tuning_policy_name: None,
                    asn_type: None,
                    facets: None,
                    device_facets: None,
                    conversion: None,
                    description: None,
                    niagara_type: None,
                    property_name: None,
                },
                contract: PointContract {
                    data_type: PointDataType::Number,
                    writable: true,
                    quality_good: true,
                    fresh: true,
                    interlocks_permissive: true,
                    minimum: Some(5.0),
                    maximum: Some(35.0),
                },
            }))
        }
    }

    struct SignedWorkerAuthority;

    impl crate::host_control::DriverAdmissionAuthority for SignedWorkerAuthority {
        fn approve(
            &self,
            prepared: &crate::worker_registry::PreparedWorkerInstance,
            protocol: &DriverProtocol,
        ) -> Result<DriverAdmissionApproval, &'static str> {
            DriverAdmissionGate::evaluate(
                prepared.spec.id.clone(),
                protocol.clone(),
                test_complete_evidence(),
            )
            .map_err(|_| "test_worker_admission_failed")
        }

        fn point_command_admission(
            &self,
            _request: &crate::host_control::PointCommandAdmissionRequest,
        ) -> Result<crate::host_control::PointCommandAdmissionContext, &'static str> {
            Err("point_command_authority_requires_station_runtime")
        }
    }

    #[test]
    fn production_station_authority_admits_current_lease_arb_valid_and_audits() {
        let path = std::env::temp_dir().join(format!(
            "avic-bacnet-admission-success-{}.wal",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let audit = Arc::new(AuditChain::open(&path).unwrap());
        let authority = StationBackedDriverAdmissionAuthority::new(
            Box::new(SignedWorkerAuthority),
            Arc::new(ValidStation),
            Arc::clone(&audit),
            5_000_000_000,
        )
        .unwrap();
        let request = crate::host_control::PointCommandAdmissionRequest {
            command_id: "command-admit-a".into(),
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "bacnet-main".into(),
            principal_id: "operator-a".into(),
            worker_id: "bacnet-worker-a".into(),
            artifact_id: "artifact-a".into(),
            worker_session_id: "session-a".into(),
            generation: 7,
            fencing_epoch: 3,
            point_id: "plant.room.temp".into(),
            device_instance: 1001,
            object_type: 2,
            object_instance: 1,
            property_id: 85,
            bacnet_priority: 8,
            value: CommandValue::Number(21.5),
            deadline_ns: 20_000_000,
            now_ns: 10_000_000,
        };

        let admitted = authority.point_command_admission(&request).unwrap();
        assert_eq!(admitted.lease.lease_id, "lease-a");
        assert_eq!(admitted.station_point.point_revision, 4);
        assert_eq!(admitted.station_point.proxy.device_instance, 1001);
        assert_eq!(
            admitted.trusted_priority,
            crate::command_admission::CommandPriority::Operator
        );
        assert_eq!(audit.verify().unwrap().records, 1);

        drop(authority);
        drop(audit);
        let _ = std::fs::remove_file(path);
    }
}

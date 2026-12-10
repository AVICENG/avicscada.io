//! Signed, compiler-produced cyclic acquisition plan for one Station Artifact.
//!
//! The plan carries read policy and protocol operation tuples only. It never
//! carries network endpoints, serial settings, Worker credentials, or runtime
//! session identity; those remain Host/Supervisor-owned configuration.

use crate::acquisition_scheduler::AcquisitionTransport;
use crate::driver_admission::DriverProtocol;
use crate::host_control::ResolvedPointManifest;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::time::Duration;

pub const STATION_ACQUISITION_PLAN_VERSION: u64 = 1;
pub const MAX_STATION_ACQUISITION_PLAN_BYTES: usize = 1024 * 1024;
pub const MAX_STATION_ACQUISITION_TASKS: usize = 65_536;
pub const MIN_INTERVAL_MS: u64 = 50;
pub const MAX_INTERVAL_MS: u64 = 86_400_000;
pub const MIN_TIMEOUT_MS: u64 = 10;
pub const MAX_TIMEOUT_MS: u64 = 60_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionPlanError {
    TooLarge,
    ParseFailed,
    InvalidSchema(&'static str),
    ArtifactIdentityMissing,
    ArtifactIdentityMismatch,
    ManifestDigestMissing,
    WorkerProfileMissing,
    ManifestDigestMismatch,
    GenerationMismatch,
    UnsupportedProtocol,
    DuplicateTask,
    DuplicatePoint,
    PointNotInManifest,
    OperationDoesNotMatchManifest,
    InvalidInterval,
    InvalidTimeout,
    InvalidIdentifier,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionPlanOperation {
    ModbusRead {
        unit_id: u8,
        function: u8,
        address: u16,
    },
    BacnetReadProperty {
        object_type: u16,
        object_instance: u32,
        property_id: u32,
        array_index: Option<u32>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcquisitionPlanTask {
    pub task_id: String,
    pub driver_instance_id: String,
    pub point_id: String,
    pub transport: AcquisitionTransport,
    pub operation: AcquisitionPlanOperation,
    pub interval: Duration,
    pub timeout: Duration,
}

impl AcquisitionPlanTask {
    /// Materialize a scheduler task only from an authenticated active binding.
    /// The BACnet device instance is supplied by Host from the trusted Worker
    /// profile; it is deliberately absent from the signed plan.
    pub(crate) fn to_scheduler_task(
        &self,
        binding: &crate::worker_ingress::TrustedWorkerIngressBinding,
        bacnet_device_instance: Option<u32>,
        now: std::time::Instant,
    ) -> Result<crate::acquisition_scheduler::AcquisitionTask, AcquisitionPlanError> {
        if binding.driver_instance_id() != self.driver_instance_id {
            return Err(AcquisitionPlanError::ArtifactIdentityMismatch);
        }
        let operation = match &self.operation {
            AcquisitionPlanOperation::ModbusRead {
                unit_id,
                function,
                address,
            } => crate::acquisition_scheduler::AcquisitionOperation::ModbusRead {
                unit_id: *unit_id,
                function: *function,
                address: *address,
                count: 1,
            },
            AcquisitionPlanOperation::BacnetReadProperty {
                object_type,
                object_instance,
                property_id,
                array_index,
            } => crate::acquisition_scheduler::AcquisitionOperation::BacnetReadProperty {
                device_instance: bacnet_device_instance
                    .filter(|value| *value <= 4_194_303)
                    .ok_or(AcquisitionPlanError::WorkerProfileMissing)?,
                object_type: *object_type,
                object_instance: *object_instance,
                property_id: *property_id,
                array_index: *array_index,
            },
        };
        Ok(crate::acquisition_scheduler::AcquisitionTask {
            task_id: self.task_id.clone(),
            worker_id: binding.worker_id().to_owned(),
            driver_instance_id: self.driver_instance_id.clone(),
            worker_epoch: binding.epoch(),
            worker_session_id: binding.session_id().to_owned(),
            transport: self.transport,
            point_ids: vec![self.point_id.clone()],
            operation,
            interval: self.interval,
            timeout: self.timeout,
            first_deadline: now + self.interval,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationAcquisitionPlanV1 {
    pub artifact_id: String,
    pub artifact_generation: u64,
    pub plan_revision: u64,
    pub manifest_sha256: String,
    pub tasks: Vec<AcquisitionPlanTask>,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn exact_object<'a>(
    value: &'a Value,
    required: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>, AcquisitionPlanError> {
    let object = value
        .as_object()
        .ok_or(AcquisitionPlanError::InvalidSchema("object_required"))?;
    if required.iter().any(|key| !object.contains_key(*key))
        || object
            .keys()
            .any(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
    {
        return Err(AcquisitionPlanError::InvalidSchema("object_keys_invalid"));
    }
    Ok(object)
}

fn string<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, AcquisitionPlanError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or(AcquisitionPlanError::InvalidSchema("string_required"))
}

fn number(object: &Map<String, Value>, key: &str) -> Result<u64, AcquisitionPlanError> {
    object
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(AcquisitionPlanError::InvalidSchema(
            "unsigned_integer_required",
        ))
}

fn digest_valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn binding_for_point<'a>(
    manifest: &'a ResolvedPointManifest,
    point_id: &str,
) -> Result<&'a Value, AcquisitionPlanError> {
    manifest
        .point_bindings
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("point_id").and_then(Value::as_str) == Some(point_id))
        })
        .ok_or(AcquisitionPlanError::PointNotInManifest)
}

/// Parse and validate a Station Acquisition Plan v1 against the already
/// signature-verified manifest. This function does not verify signatures itself.
pub fn parse_station_acquisition_plan_v1(
    raw: &[u8],
    expected_artifact_id: &str,
    expected_generation: u64,
    expected_manifest_sha256: &str,
    manifest: &ResolvedPointManifest,
) -> Result<StationAcquisitionPlanV1, AcquisitionPlanError> {
    if raw.is_empty() || raw.len() > MAX_STATION_ACQUISITION_PLAN_BYTES {
        return Err(AcquisitionPlanError::TooLarge);
    }
    let value: Value =
        serde_json::from_slice(raw).map_err(|_| AcquisitionPlanError::ParseFailed)?;
    let root = exact_object(
        &value,
        &[
            "plan_version",
            "artifact_id",
            "artifact_generation",
            "plan_revision",
            "manifest_sha256",
            "tasks",
        ],
        &[],
    )?;
    if number(root, "plan_version")? != STATION_ACQUISITION_PLAN_VERSION {
        return Err(AcquisitionPlanError::InvalidSchema(
            "unsupported_plan_version",
        ));
    }
    let artifact_id = string(root, "artifact_id")?;
    if !valid_id(artifact_id) || !valid_id(expected_artifact_id) {
        return Err(AcquisitionPlanError::InvalidIdentifier);
    }
    if artifact_id != expected_artifact_id {
        return Err(AcquisitionPlanError::ArtifactIdentityMismatch);
    }
    let generation = number(root, "artifact_generation")?;
    if generation == 0
        || generation != expected_generation
        || generation != manifest.artifact_generation
    {
        return Err(AcquisitionPlanError::GenerationMismatch);
    }
    let verified_identity = manifest
        .identity
        .as_ref()
        .ok_or(AcquisitionPlanError::ArtifactIdentityMissing)?;
    if verified_identity.artifact_id != artifact_id || verified_identity.generation != generation {
        return Err(AcquisitionPlanError::ArtifactIdentityMismatch);
    }
    let plan_revision = number(root, "plan_revision")?;
    if plan_revision == 0 {
        return Err(AcquisitionPlanError::InvalidSchema("plan_revision_invalid"));
    }
    let digest = string(root, "manifest_sha256")?;
    if !digest_valid(digest) || !digest_valid(expected_manifest_sha256) {
        return Err(AcquisitionPlanError::ManifestDigestMissing);
    }
    if digest != expected_manifest_sha256
        || manifest.verified_manifest_sha256.as_deref() != Some(expected_manifest_sha256)
    {
        return Err(AcquisitionPlanError::ManifestDigestMismatch);
    }
    let transport = match &manifest.protocol {
        DriverProtocol::BacnetIp => AcquisitionTransport::BacnetIp,
        DriverProtocol::ModbusTcp => AcquisitionTransport::ModbusTcp,
        DriverProtocol::ModbusRtu => AcquisitionTransport::ModbusRtu,
        _ => return Err(AcquisitionPlanError::UnsupportedProtocol),
    };
    let tasks = root
        .get("tasks")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty() && items.len() <= MAX_STATION_ACQUISITION_TASKS)
        .ok_or(AcquisitionPlanError::InvalidSchema(
            "task_count_out_of_bounds",
        ))?;
    let mut task_ids = BTreeSet::new();
    let mut point_ids = BTreeSet::new();
    let mut parsed = Vec::with_capacity(tasks.len());
    for task in tasks {
        let item = exact_object(
            task,
            &[
                "task_id",
                "driver_instance_id",
                "point_id",
                "interval_ms",
                "timeout_ms",
                "operation",
            ],
            &[],
        )?;
        let task_id = string(item, "task_id")?.to_owned();
        let driver_instance_id = string(item, "driver_instance_id")?.to_owned();
        let point_id = string(item, "point_id")?.to_owned();
        if !valid_id(&task_id) || !valid_id(&driver_instance_id) || !valid_id(&point_id) {
            return Err(AcquisitionPlanError::InvalidIdentifier);
        }
        if verified_identity.driver_instance_id != driver_instance_id {
            return Err(AcquisitionPlanError::ArtifactIdentityMismatch);
        }
        if !task_ids.insert(task_id.clone()) {
            return Err(AcquisitionPlanError::DuplicateTask);
        }
        if !point_ids.insert(point_id.clone()) {
            return Err(AcquisitionPlanError::DuplicatePoint);
        }
        let interval_ms = number(item, "interval_ms")?;
        if !(MIN_INTERVAL_MS..=MAX_INTERVAL_MS).contains(&interval_ms) {
            return Err(AcquisitionPlanError::InvalidInterval);
        }
        let timeout_ms = number(item, "timeout_ms")?;
        if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout_ms) || timeout_ms > interval_ms {
            return Err(AcquisitionPlanError::InvalidTimeout);
        }
        let binding = binding_for_point(manifest, &point_id)?;
        let operation_value = item
            .get("operation")
            .ok_or(AcquisitionPlanError::InvalidSchema("operation_required"))?;
        let operation = match transport {
            AcquisitionTransport::ModbusTcp | AcquisitionTransport::ModbusRtu => {
                let op = exact_object(
                    operation_value,
                    &["kind", "unit_id", "function", "address"],
                    &[],
                )?;
                if string(op, "kind")? != "modbus_read" {
                    return Err(AcquisitionPlanError::InvalidSchema(
                        "operation_kind_mismatch",
                    ));
                }
                let unit_id = u8::try_from(number(op, "unit_id")?)
                    .map_err(|_| AcquisitionPlanError::InvalidSchema("unit_id_invalid"))?;
                let function = u8::try_from(number(op, "function")?)
                    .map_err(|_| AcquisitionPlanError::InvalidSchema("function_invalid"))?;
                let address = u16::try_from(number(op, "address")?)
                    .map_err(|_| AcquisitionPlanError::InvalidSchema("address_invalid"))?;
                if !(1..=247).contains(&unit_id) || !(1..=4).contains(&function) {
                    return Err(AcquisitionPlanError::InvalidSchema(
                        "modbus_read_range_invalid",
                    ));
                }
                if binding.get("unit_id").and_then(Value::as_u64) != Some(u64::from(unit_id))
                    || binding.get("function").and_then(Value::as_u64) != Some(u64::from(function))
                    || binding.get("address").and_then(Value::as_u64) != Some(u64::from(address))
                {
                    return Err(AcquisitionPlanError::OperationDoesNotMatchManifest);
                }
                AcquisitionPlanOperation::ModbusRead {
                    unit_id,
                    function,
                    address,
                }
            }
            AcquisitionTransport::BacnetIp => {
                let op = exact_object(
                    operation_value,
                    &["kind", "object_type", "object_instance", "property_id"],
                    &["array_index"],
                )?;
                if string(op, "kind")? != "bacnet_read_property" {
                    return Err(AcquisitionPlanError::InvalidSchema(
                        "operation_kind_mismatch",
                    ));
                }
                let object_type = u16::try_from(number(op, "object_type")?)
                    .map_err(|_| AcquisitionPlanError::InvalidSchema("object_type_invalid"))?;
                let object_instance = u32::try_from(number(op, "object_instance")?)
                    .map_err(|_| AcquisitionPlanError::InvalidSchema("object_instance_invalid"))?;
                let property_id = u32::try_from(number(op, "property_id")?)
                    .map_err(|_| AcquisitionPlanError::InvalidSchema("property_id_invalid"))?;
                let array_index = op
                    .get("array_index")
                    .map(|value| {
                        value
                            .as_u64()
                            .and_then(|index| u32::try_from(index).ok())
                            .ok_or(AcquisitionPlanError::InvalidSchema("array_index_invalid"))
                    })
                    .transpose()?;
                let binding_array_index = binding
                    .get("array_index")
                    .and_then(Value::as_u64)
                    .and_then(|index| u32::try_from(index).ok());
                if binding.get("object_type").and_then(Value::as_u64)
                    != Some(u64::from(object_type))
                    || binding.get("object_instance").and_then(Value::as_u64)
                        != Some(u64::from(object_instance))
                    || binding.get("property_id").and_then(Value::as_u64)
                        != Some(u64::from(property_id))
                    || binding_array_index != array_index
                {
                    return Err(AcquisitionPlanError::OperationDoesNotMatchManifest);
                }
                AcquisitionPlanOperation::BacnetReadProperty {
                    object_type,
                    object_instance,
                    property_id,
                    array_index,
                }
            }
            AcquisitionTransport::BacnetMstp => {
                return Err(AcquisitionPlanError::UnsupportedProtocol)
            }
        };
        parsed.push(AcquisitionPlanTask {
            task_id,
            driver_instance_id,
            point_id,
            transport,
            operation,
            interval: Duration::from_millis(interval_ms),
            timeout: Duration::from_millis(timeout_ms),
        });
    }
    Ok(StationAcquisitionPlanV1 {
        artifact_id: artifact_id.to_owned(),
        artifact_generation: generation,
        plan_revision,
        manifest_sha256: digest.to_owned(),
        tasks: parsed,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionPlanAuthenticationError {
    EmptyOrTooLarge,
    DigestMismatch,
    InvalidSignatureEnvelope,
    UntrustedSigningKey,
    SigningKeyMismatch,
    InvalidPublicKey,
    SignatureVerificationFailed,
    Plan(AcquisitionPlanError),
}

/// Verify exact plan bytes with the service-pinned release trust store.
/// expected_signing_key_id must come from trusted Artifact release metadata,
/// never from a browser or from the plan payload itself.
pub fn authenticate_and_parse_station_acquisition_plan_v1(
    raw_plan_bytes: &[u8],
    raw_signature_envelope: &[u8],
    expected_sha256_hex: &str,
    expected_signing_key_id: &str,
    config: &crate::station_artifact_resolver::TrustStoreConfig,
    trusted_public_key_bytes: &[u8],
    manifest: &ResolvedPointManifest,
) -> Result<StationAcquisitionPlanV1, AcquisitionPlanAuthenticationError> {
    use ed25519_dalek::{Signature, VerifyingKey};
    use sha2::{Digest, Sha256};

    if raw_plan_bytes.is_empty() || raw_plan_bytes.len() > MAX_STATION_ACQUISITION_PLAN_BYTES {
        return Err(AcquisitionPlanAuthenticationError::EmptyOrTooLarge);
    }
    let expected_digest = decode_fixed_hex::<32>(expected_sha256_hex)
        .ok_or(AcquisitionPlanAuthenticationError::DigestMismatch)?;
    let actual_digest: [u8; 32] = Sha256::digest(raw_plan_bytes).into();
    if actual_digest != expected_digest {
        return Err(AcquisitionPlanAuthenticationError::DigestMismatch);
    }
    if raw_signature_envelope.is_empty() || raw_signature_envelope.len() > 4 * 1024 {
        return Err(AcquisitionPlanAuthenticationError::InvalidSignatureEnvelope);
    }
    let envelope: Value = serde_json::from_slice(raw_signature_envelope)
        .map_err(|_| AcquisitionPlanAuthenticationError::InvalidSignatureEnvelope)?;
    let object = envelope
        .as_object()
        .filter(|value| value.len() == 2)
        .ok_or(AcquisitionPlanAuthenticationError::InvalidSignatureEnvelope)?;
    let key_id = object
        .get("key_id")
        .and_then(Value::as_str)
        .ok_or(AcquisitionPlanAuthenticationError::InvalidSignatureEnvelope)?;
    let signature_hex = object
        .get("signature_hex")
        .and_then(Value::as_str)
        .ok_or(AcquisitionPlanAuthenticationError::InvalidSignatureEnvelope)?;
    crate::station_artifact_resolver::validate_artifact_identifier(
        key_id,
        "invalid_plan_signing_key_id",
    )
    .map_err(|_| AcquisitionPlanAuthenticationError::UntrustedSigningKey)?;
    if !config.is_key_trusted(key_id) {
        return Err(AcquisitionPlanAuthenticationError::UntrustedSigningKey);
    }
    if key_id != expected_signing_key_id {
        return Err(AcquisitionPlanAuthenticationError::SigningKeyMismatch);
    }
    let public_key: [u8; 32] = trusted_public_key_bytes
        .try_into()
        .map_err(|_| AcquisitionPlanAuthenticationError::InvalidPublicKey)?;
    let verifying_key = VerifyingKey::from_bytes(&public_key)
        .map_err(|_| AcquisitionPlanAuthenticationError::InvalidPublicKey)?;
    let signature_bytes = decode_fixed_hex::<64>(signature_hex)
        .ok_or(AcquisitionPlanAuthenticationError::InvalidSignatureEnvelope)?;
    verifying_key
        .verify_strict(raw_plan_bytes, &Signature::from_bytes(&signature_bytes))
        .map_err(|_| AcquisitionPlanAuthenticationError::SignatureVerificationFailed)?;

    let expected_digest_lower = expected_sha256_hex.to_ascii_lowercase();
    let artifact_id = manifest
        .identity
        .as_ref()
        .map(|identity| identity.artifact_id.as_str())
        .ok_or_else(|| {
            AcquisitionPlanAuthenticationError::Plan(AcquisitionPlanError::ArtifactIdentityMissing)
        })?;
    parse_station_acquisition_plan_v1(
        raw_plan_bytes,
        artifact_id,
        manifest.artifact_generation,
        &expected_digest_lower,
        manifest,
    )
    .map_err(AcquisitionPlanAuthenticationError::Plan)
}

fn decode_fixed_hex<const N: usize>(value: &str) -> Option<[u8; N]> {
    if value.len() != N * 2 || !value.is_ascii() {
        return None;
    }
    let mut bytes = [0u8; N];
    for (index, output) in bytes.iter_mut().enumerate() {
        let high = hex_nibble(value.as_bytes()[index * 2])?;
        let low = hex_nibble(value.as_bytes()[index * 2 + 1])?;
        *output = (high << 4) | low;
    }
    Some(bytes)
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
mod tests {
    use super::*;
    use crate::host_control::VerifiedStationArtifactIdentity;
    use serde_json::json;

    fn manifest(protocol: DriverProtocol, point_bindings: Value) -> ResolvedPointManifest {
        ResolvedPointManifest {
            identity: Some(VerifiedStationArtifactIdentity {
                installation_id: "install-a".into(),
                project_id: "project-a".into(),
                station_id: "station-a".into(),
                driver_instance_id: "driver-a".into(),
                artifact_id: "artifact-7".into(),
                generation: 7,
            }),
            verified_manifest_sha256: Some("a".repeat(64)),
            artifact_generation: 7,
            protocol,
            source_id: "source-a".into(),
            point_ids: point_bindings
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value["point_id"].as_str().unwrap().to_owned())
                .collect(),
            point_bindings,
            fbd_input_bindings: Vec::new(),
            serial_config: None,
        }
    }

    fn plan(task: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "plan_version": 1,
            "artifact_id": "artifact-7",
            "artifact_generation": 7,
            "plan_revision": 1,
            "manifest_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "tasks": [task]
        }))
        .unwrap()
    }

    #[test]
    fn modbus_plan_must_match_signed_point_tuple_and_has_explicit_timing() {
        let manifest = manifest(
            DriverProtocol::ModbusTcp,
            json!([{
                "point_id": "supply_temp", "unit_id": 1, "function": 3, "address": 100
            }]),
        );
        let raw = plan(json!({
            "task_id": "poll-supply-temp", "driver_instance_id": "driver-a",
            "point_id": "supply_temp", "interval_ms": 1000, "timeout_ms": 500,
            "operation": {"kind": "modbus_read", "unit_id": 1, "function": 3, "address": 100}
        }));
        let parsed =
            parse_station_acquisition_plan_v1(&raw, "artifact-7", 7, &"a".repeat(64), &manifest)
                .unwrap();
        assert_eq!(parsed.tasks[0].interval, Duration::from_secs(1));
        assert_eq!(parsed.tasks[0].timeout, Duration::from_millis(500));
        assert_eq!(parsed.tasks[0].transport, AcquisitionTransport::ModbusTcp);
    }

    #[test]
    fn bacnet_plan_matches_signed_object_property_and_worker_device_is_not_in_plan() {
        let manifest = manifest(
            DriverProtocol::BacnetIp,
            json!([{
                "point_id": "supply_temp", "object_type": 2, "object_instance": 17,
                "property_id": 85, "array_index": 0
            }]),
        );
        let raw = plan(json!({
            "task_id": "poll-supply-temp", "driver_instance_id": "driver-a",
            "point_id": "supply_temp", "interval_ms": 2000, "timeout_ms": 1000,
            "operation": {"kind": "bacnet_read_property", "object_type": 2,
                "object_instance": 17, "property_id": 85, "array_index": 0}
        }));
        let parsed =
            parse_station_acquisition_plan_v1(&raw, "artifact-7", 7, &"a".repeat(64), &manifest)
                .unwrap();
        assert!(matches!(
            parsed.tasks[0].operation,
            AcquisitionPlanOperation::BacnetReadProperty { .. }
        ));
        // Device instance and Worker session are intentionally absent from the plan.
    }

    #[test]
    fn rejects_manifest_digest_generation_and_point_tuple_mismatch() {
        let manifest = manifest(
            DriverProtocol::ModbusTcp,
            json!([{
                "point_id": "supply_temp", "unit_id": 1, "function": 3, "address": 100
            }]),
        );
        let raw = plan(json!({
            "task_id": "poll-supply-temp", "driver_instance_id": "driver-a",
            "point_id": "supply_temp", "interval_ms": 1000, "timeout_ms": 500,
            "operation": {"kind": "modbus_read", "unit_id": 1, "function": 3, "address": 101}
        }));
        assert_eq!(
            parse_station_acquisition_plan_v1(&raw, "artifact-7", 7, &"a".repeat(64), &manifest,),
            Err(AcquisitionPlanError::OperationDoesNotMatchManifest)
        );
        assert_eq!(
            parse_station_acquisition_plan_v1(&raw, "artifact-7", 8, &"a".repeat(64), &manifest,),
            Err(AcquisitionPlanError::GenerationMismatch)
        );
        assert_eq!(
            parse_station_acquisition_plan_v1(&raw, "artifact-7", 7, &"b".repeat(64), &manifest,),
            Err(AcquisitionPlanError::ManifestDigestMismatch)
        );
    }

    #[test]
    fn rejects_duplicate_tasks_points_and_invalid_timing() {
        let manifest = manifest(
            DriverProtocol::ModbusTcp,
            json!([
                {"point_id": "p1", "unit_id": 1, "function": 3, "address": 100},
                {"point_id": "p2", "unit_id": 1, "function": 3, "address": 101}
            ]),
        );
        let task = json!({
            "task_id": "poll-p1", "driver_instance_id": "driver-a", "point_id": "p1",
            "interval_ms": 1000, "timeout_ms": 500,
            "operation": {"kind": "modbus_read", "unit_id": 1, "function": 3, "address": 100}
        });
        let duplicated = serde_json::to_vec(&json!({
            "plan_version": 1, "artifact_id": "artifact-7", "artifact_generation": 7,
            "plan_revision": 1,
            "manifest_sha256":
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "tasks": [task.clone(), task.clone()]
        }))
        .unwrap();
        assert_eq!(
            parse_station_acquisition_plan_v1(
                &duplicated,
                "artifact-7",
                7,
                &"a".repeat(64),
                &manifest,
            ),
            Err(AcquisitionPlanError::DuplicateTask)
        );
        let invalid = plan(json!({
            "task_id": "poll-p1", "driver_instance_id": "driver-a", "point_id": "p1",
            "interval_ms": 40, "timeout_ms": 500,
            "operation": {"kind": "modbus_read", "unit_id": 1, "function": 3, "address": 100}
        }));
        assert_eq!(
            parse_station_acquisition_plan_v1(
                &invalid,
                "artifact-7",
                7,
                &"a".repeat(64),
                &manifest,
            ),
            Err(AcquisitionPlanError::InvalidInterval)
        );
    }

    #[test]
    fn plan_cannot_supply_endpoint_or_serial_configuration() {
        let raw = serde_json::to_vec(&json!({
            "plan_version": 1, "artifact_id": "artifact-7", "artifact_generation": 7,
            "manifest_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "host": "attacker.example", "tasks": [{
                "task_id": "poll-p1", "driver_instance_id": "driver-a", "point_id": "p1",
                "interval_ms": 1000, "timeout_ms": 500,
                "operation": {"kind": "modbus_read", "unit_id": 1, "function": 3, "address": 100}
            }]
        }))
        .unwrap();
        let manifest = manifest(
            DriverProtocol::ModbusTcp,
            json!([{
                "point_id": "p1", "unit_id": 1, "function": 3, "address": 100
            }]),
        );
        assert_eq!(
            parse_station_acquisition_plan_v1(&raw, "artifact-7", 7, &"a".repeat(64), &manifest,),
            Err(AcquisitionPlanError::InvalidSchema("object_keys_invalid"))
        );
    }
}

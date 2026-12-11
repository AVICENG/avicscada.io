//! Bounded, protocol-aware Discovery request/reply validation.
//!
//! Discovery observations are deliberately not configuration. They are
//! returned to the Station Inbox for explicit engineering review.
use crate::ipc::{IpcEnvelope, WorkerScope};
use avic_engineering_core::station_model::{
    DiscoveryObservation, IdentityEvidence, IdentityField, ProtocolId,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const BACNET_DISCOVERY_TIMEOUT_MIN_MS: u32 = 100;
pub const BACNET_DISCOVERY_TIMEOUT_MAX_MS: u32 = 10_000;
pub const BACNET_DISCOVERY_MAX_DEVICES: u32 = 128;
pub const BACNET_MAX_DEVICE_INSTANCE: u32 = 4_194_303;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetDiscoveryRequest {
    pub low_device_instance: u32,
    pub high_device_instance: u32,
    pub timeout_ms: u32,
    pub max_devices: u32,
}

impl BacnetDiscoveryRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.low_device_instance > self.high_device_instance
            || self.high_device_instance > BACNET_MAX_DEVICE_INSTANCE
        {
            return Err("invalid_device_instance_range");
        }
        if !(BACNET_DISCOVERY_TIMEOUT_MIN_MS..=BACNET_DISCOVERY_TIMEOUT_MAX_MS)
            .contains(&self.timeout_ms)
        {
            return Err("discovery_timeout_out_of_range");
        }
        if !(1..=BACNET_DISCOVERY_MAX_DEVICES).contains(&self.max_devices) {
            return Err("discovery_device_limit_out_of_range");
        }
        Ok(())
    }

    pub fn to_payload(&self) -> Value {
        serde_json::json!({
            "low_device_instance": self.low_device_instance,
            "high_device_instance": self.high_device_instance,
            "timeout_ms": self.timeout_ms,
            "max_devices": self.max_devices
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValidatedDiscoveryReply {
    pub devices: Vec<Value>,
    pub complete: bool,
    pub overflow: bool,
    pub elapsed_ms: u64,
}

/// Validate a reply after Supervisor mailbox delivery. The caller supplies the
/// immutable scope and active runtime generation captured at dispatch time.
pub fn validate_bacnet_discovery_reply(
    body: &[u8],
    expected_scope: &WorkerScope,
    expected_generation: u64,
    request_message_id: &str,
    request: &BacnetDiscoveryRequest,
) -> Result<ValidatedDiscoveryReply, &'static str> {
    request
        .validate()
        .map_err(|_| "invalid_discovery_request")?;
    if !(1..=BACNET_DISCOVERY_MAX_DEVICES).contains(&request.max_devices) {
        return Err("invalid_discovery_device_limit");
    }
    let envelope = IpcEnvelope::parse(body).map_err(|_| "invalid_ipc_envelope")?;
    envelope
        .validate_scope(expected_scope)
        .map_err(|_| "discovery_scope_mismatch")?;
    envelope
        .validate_fence(expected_generation, 0)
        .map_err(|_| "discovery_generation_mismatch")?;
    if envelope.correlation_id.as_deref() != Some(request_message_id) {
        return Err("discovery_correlation_mismatch");
    }
    if envelope.kind == "discover_error" {
        return Err("worker_discovery_failed");
    }
    if envelope.kind != "discover_result" {
        return Err("unexpected_discovery_reply_kind");
    }
    let payload = envelope.payload;
    let devices = payload
        .get("devices")
        .and_then(Value::as_array)
        .ok_or("discovery_devices_missing")?;
    if devices.len() > request.max_devices as usize {
        return Err("discovery_result_exceeds_requested_limit");
    }
    let response_count = payload
        .get("response_count")
        .and_then(Value::as_u64)
        .ok_or("discovery_response_count_missing")?;
    if response_count != devices.len() as u64 {
        return Err("discovery_response_count_mismatch");
    }
    let complete = payload
        .get("complete")
        .and_then(Value::as_bool)
        .ok_or("discovery_complete_flag_missing")?;
    let overflow = payload
        .get("overflow")
        .and_then(Value::as_bool)
        .ok_or("discovery_overflow_flag_missing")?;
    if complete == overflow {
        return Err("discovery_completion_flags_inconsistent");
    }
    let elapsed_ms = payload
        .get("elapsed_ms")
        .and_then(Value::as_u64)
        .ok_or("discovery_elapsed_time_missing")?;
    for device in devices {
        let instance = device.get("device_instance").and_then(Value::as_u64);
        let vendor = device.get("vendor_id").and_then(Value::as_u64);
        let network = device.get("source_network").and_then(Value::as_u64);
        let mac = device.get("source_mac_hex").and_then(Value::as_str);
        let mac_length = device.get("source_mac_length").and_then(Value::as_u64);
        let address = device.get("source_address_hex").and_then(Value::as_str);
        let shape_valid = device.is_object()
            && instance.is_some_and(|value| {
                value >= u64::from(request.low_device_instance)
                    && value <= u64::from(request.high_device_instance)
            })
            && vendor.is_some_and(|value| value <= u16::MAX as u64)
            && network.is_some_and(|value| value <= u16::MAX as u64)
            && mac.is_some_and(|value| {
                value.len() <= 2 * 6
                    && value.len() % 2 == 0
                    && value.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            && mac_length.is_some_and(|length| {
                length <= 6 && mac.is_some_and(|value| value.len() == length as usize * 2)
            })
            && address.is_some_and(|value| {
                value.len() <= 2 * 6
                    && value.len() % 2 == 0
                    && value.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            && device.get("max_apdu").and_then(Value::as_u64).is_some()
            && device.get("segmentation").and_then(Value::as_u64).is_some()
            && device
                .get("address_conflict")
                .and_then(Value::as_bool)
                .is_some();
        if !shape_valid {
            return Err("discovery_device_observation_invalid");
        }
    }
    Ok(ValidatedDiscoveryReply {
        devices: devices.clone(),
        complete,
        overflow,
        elapsed_ms,
    })
}

/// Convert only validated BACnet I-Am fields into durable Inbox evidence.
/// Manufacturer/model are intentionally absent: BACnet vendor_id is not a
/// manufacturer string and must not be promoted into one.
pub fn to_engineering_observations(
    reply: &ValidatedDiscoveryReply,
    source_driver_id: &str,
    request_message_id: &str,
    observed_at_unix_ms: u64,
) -> Result<Vec<DiscoveryObservation>, &'static str> {
    if source_driver_id.trim().is_empty()
        || source_driver_id.len() > 128
        || request_message_id.trim().is_empty()
        || request_message_id.len() > 128
        || observed_at_unix_ms == 0
        || reply.devices.len() > BACNET_DISCOVERY_MAX_DEVICES as usize
    {
        return Err("invalid_discovery_observation_context");
    }
    let mut observations = Vec::with_capacity(reply.devices.len());
    for device in &reply.devices {
        let instance = device
            .get("device_instance")
            .and_then(Value::as_u64)
            .ok_or("discovery_device_instance_missing")?;
        let vendor = device
            .get("vendor_id")
            .and_then(Value::as_u64)
            .filter(|value| *value <= u16::MAX as u64)
            .ok_or("discovery_vendor_id_invalid")?;
        let network = device
            .get("source_network")
            .and_then(Value::as_u64)
            .filter(|value| *value <= u16::MAX as u64)
            .ok_or("discovery_source_network_invalid")?;
        let mac = device
            .get("source_mac_hex")
            .and_then(Value::as_str)
            .ok_or("discovery_source_mac_missing")?;
        let address = device
            .get("source_address_hex")
            .and_then(Value::as_str)
            .ok_or("discovery_source_address_missing")?;
        let conflict = device
            .get("address_conflict")
            .and_then(Value::as_bool)
            .ok_or("discovery_address_conflict_missing")?;
        let protocol_address = format!(
            "device:{instance}/network:{network}/mac:{mac}/address:{address}/conflict:{conflict}"
        );
        let identity_seed = format!(
            "{request_message_id}|{source_driver_id}|{instance}|{network}|{mac}|{address}"
        );
        let digest = Sha256::digest(identity_seed.as_bytes());
        let id = format!(
            "bacnet-{}",
            digest[..16]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        observations.push(DiscoveryObservation {
            id: id.clone(),
            source_driver_id: source_driver_id.to_owned(),
            protocol: ProtocolId("bacnet".to_owned()),
            protocol_address,
            observed_at_unix_ms,
            confidence_basis_points: 10_000,
            identity_evidence: vec![IdentityEvidence {
                id: format!("{id}-vendor"),
                field: IdentityField::VendorIdentifier,
                value: vendor.to_string(),
                source: "bacnet-i-am".to_owned(),
            }],
        });
    }
    Ok(observations)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> WorkerScope {
        WorkerScope {
            installation_id: "install-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "bacnet-1".into(),
            worker_id: "123e4567-e89b-12d3-a456-426614174000".into(),
        }
    }

    fn reply(kind: &str, generation: u64, correlation: &str, payload: Value) -> Vec<u8> {
        let scope = scope();
        serde_json::to_vec(&serde_json::json!({
            "contract": "avic.driver.ipc",
            "version": 1,
            "message_id": "123e4567-e89b-12d3-a456-426614174001",
            "kind": kind,
            "installation_id": scope.installation_id,
            "project_id": scope.project_id,
            "station_id": scope.station_id,
            "driver_instance_id": scope.driver_instance_id,
            "worker_id": scope.worker_id,
            "generation": generation,
            "sequence": 2,
            "sent_at": "2026-12-11T00:00:00Z",
            "correlation_id": correlation,
            "payload": payload
        }))
        .unwrap()
    }

    #[test]
    fn bounds_bacnet_discovery_inputs() {
        let valid = BacnetDiscoveryRequest {
            low_device_instance: 0,
            high_device_instance: BACNET_MAX_DEVICE_INSTANCE,
            timeout_ms: 10_000,
            max_devices: 128,
        };
        assert_eq!(valid.validate(), Ok(()));
        assert_eq!(
            BacnetDiscoveryRequest {
                timeout_ms: 99,
                ..valid.clone()
            }
            .validate(),
            Err("discovery_timeout_out_of_range")
        );
        assert_eq!(
            BacnetDiscoveryRequest {
                max_devices: 129,
                ..valid.clone()
            }
            .validate(),
            Err("discovery_device_limit_out_of_range")
        );
        assert_eq!(
            BacnetDiscoveryRequest {
                low_device_instance: 10,
                high_device_instance: 9,
                ..valid
            }
            .validate(),
            Err("invalid_device_instance_range")
        );
    }

    #[test]
    fn accepts_only_bounded_correlated_current_generation_discovery() {
        let scope = scope();
        let payload = serde_json::json!({
            "devices": [{
                "device_instance": 1001,
                "max_apdu": 1476,
                "segmentation": 0,
                "vendor_id": 42,
                "source_network": 0,
                "source_mac_hex": "0A0A0A02BAC0",
                "source_mac_length": 6,
                "source_address_hex": "",
                "address_conflict": false
            }],
            "response_count": 1,
            "complete": true,
            "overflow": false,
            "elapsed_ms": 125
        });
        let bytes = reply(
            "discover_result",
            7,
            "123e4567-e89b-12d3-a456-426614174002",
            payload,
        );
        let request = BacnetDiscoveryRequest {
            low_device_instance: 0,
            high_device_instance: 2000,
            timeout_ms: 1000,
            max_devices: 8,
        };
        let accepted = validate_bacnet_discovery_reply(
            &bytes,
            &scope,
            7,
            "123e4567-e89b-12d3-a456-426614174002",
            &request,
        )
        .unwrap();
        assert_eq!(accepted.devices.len(), 1);
        assert!(accepted.complete);
        assert_eq!(accepted.elapsed_ms, 125);
    }

    #[test]
    fn rejects_stale_generation_wrong_correlation_and_oversized_results() {
        let scope = scope();
        let payload = serde_json::json!({
            "devices": [],
            "response_count": 0,
            "complete": true,
            "overflow": false,
            "elapsed_ms": 1
        });
        let bytes = reply(
            "discover_result",
            6,
            "123e4567-e89b-12d3-a456-426614174002",
            payload.clone(),
        );
        let request = BacnetDiscoveryRequest {
            low_device_instance: 0,
            high_device_instance: 100,
            timeout_ms: 1000,
            max_devices: 8,
        };
        assert_eq!(
            validate_bacnet_discovery_reply(
                &bytes,
                &scope,
                7,
                "123e4567-e89b-12d3-a456-426614174002",
                &request
            ),
            Err("discovery_generation_mismatch")
        );
        let bytes = reply(
            "discover_result",
            7,
            "123e4567-e89b-12d3-a456-426614174003",
            payload,
        );
        assert_eq!(
            validate_bacnet_discovery_reply(
                &bytes,
                &scope,
                7,
                "123e4567-e89b-12d3-a456-426614174002",
                &request
            ),
            Err("discovery_correlation_mismatch")
        );
        let devices = (0..2)
            .map(|id| {
                serde_json::json!({
                    "device_instance": id,
                    "max_apdu": 1476,
                    "segmentation": 0,
                    "vendor_id": 1,
                    "source_network": 0,
                    "source_mac_hex": "7F000001BAC0",
                    "source_mac_length": 6,
                    "source_address_hex": "",
                    "address_conflict": false
                })
            })
            .collect::<Vec<_>>();
        let payload = serde_json::json!({
            "devices": devices,
            "response_count": 2,
            "complete": true,
            "overflow": false,
            "elapsed_ms": 1
        });
        let bytes = reply(
            "discover_result",
            7,
            "123e4567-e89b-12d3-a456-426614174002",
            payload,
        );
        let small_limit = BacnetDiscoveryRequest {
            max_devices: 1,
            ..request
        };
        assert_eq!(
            validate_bacnet_discovery_reply(
                &bytes,
                &scope,
                7,
                "123e4567-e89b-12d3-a456-426614174002",
                &small_limit
            ),
            Err("discovery_result_exceeds_requested_limit")
        );
    }
}


#[cfg(test)]
mod engineering_observation_mapping_tests {
    use super::*;

    #[test]
    fn maps_only_protocol_evidence_and_keeps_retry_ids_stable() {
        let reply = ValidatedDiscoveryReply {
            devices: vec![serde_json::json!({
                "device_instance": 1001,
                "vendor_id": 42,
                "source_network": 0,
                "source_mac_hex": "0A0A0A02BAC0",
                "source_mac_length": 6,
                "source_address_hex": "",
                "max_apdu": 1476,
                "segmentation": 0,
                "address_conflict": false
            })],
            complete: true,
            overflow: false,
            elapsed_ms: 125,
        };
        let first = to_engineering_observations(
            &reply,
            "bacnet-driver-1",
            "request-123",
            1_800_000_000_000,
        )
        .unwrap();
        let retry = to_engineering_observations(
            &reply,
            "bacnet-driver-1",
            "request-123",
            1_800_000_000_000,
        )
        .unwrap();
        assert_eq!(first, retry);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].protocol, ProtocolId("bacnet".into()));
        assert!(first[0].protocol_address.contains("device:1001"));
        assert_eq!(first[0].identity_evidence.len(), 1);
        assert_eq!(
            first[0].identity_evidence[0].field,
            IdentityField::VendorIdentifier
        );
        assert_eq!(first[0].identity_evidence[0].value, "42");
        assert_eq!(first[0].identity_evidence[0].source, "bacnet-i-am");
        assert_eq!(
            to_engineering_observations(&reply, "", "request-123", 1_800_000_000_000),
            Err("invalid_discovery_observation_context")
        );
    }
}

//! Strict validation for the shared AVIC Driver IPC v1 envelope.
//!
//! The Supervisor validates the transport envelope and generation/sequence
//! fence only. Protocol payloads remain opaque to this crate.
use serde_json::Value;
use std::collections::BTreeSet;

const REQUIRED_FIELDS: [&str; 14] = [
    "contract",
    "version",
    "message_id",
    "kind",
    "installation_id",
    "project_id",
    "station_id",
    "driver_instance_id",
    "worker_id",
    "generation",
    "sequence",
    "sent_at",
    "correlation_id",
    "payload",
];

/// Trusted scope copied from the verified Supervisor launch descriptor.
/// Every inbound envelope must match this immutable identity exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerScope {
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub driver_instance_id: String,
    pub worker_id: String,
}

impl WorkerScope {
    pub fn validate(&self) -> Result<(), String> {
        for (field, value) in [
            ("installation_id", self.installation_id.as_str()),
            ("project_id", self.project_id.as_str()),
            ("station_id", self.station_id.as_str()),
            ("driver_instance_id", self.driver_instance_id.as_str()),
        ] {
            if value.trim().is_empty() || value.len() > 128 {
                return Err(format!(
                    "trusted worker scope {field} must contain 1..128 bytes"
                ));
            }
        }
        if !is_uuid(&self.worker_id) {
            return Err("trusted worker scope worker_id must be a UUID".to_owned());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct IpcEnvelope {
    pub message_id: String,
    pub kind: String,
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub driver_instance_id: String,
    pub worker_id: String,
    pub generation: u64,
    pub sequence: u64,
    pub sent_at: String,
    pub correlation_id: Option<String>,
    pub payload: Value,
}

impl IpcEnvelope {
    /// Parse and validate one complete UTF-8 JSON envelope.
    pub fn parse(body: &[u8]) -> Result<Self, String> {
        let value: Value =
            serde_json::from_slice(body).map_err(|error| format!("invalid IPC JSON: {error}"))?;
        let object = value
            .as_object()
            .ok_or_else(|| "IPC envelope must be a JSON object".to_owned())?;

        if object.len() != REQUIRED_FIELDS.len()
            || REQUIRED_FIELDS
                .iter()
                .any(|field| !object.contains_key(*field))
        {
            return Err("IPC envelope fields do not match v1 schema".to_owned());
        }

        let string = |field: &str| -> Result<String, String> {
            object
                .get(field)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("IPC envelope field {field} must be a string"))
        };
        let number = |field: &str| -> Result<u64, String> {
            object
                .get(field)
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("IPC envelope field {field} must be an unsigned integer"))
        };

        if string("contract")? != "avic.driver.ipc" || number("version")? != 1 {
            return Err("unsupported IPC contract/version".to_owned());
        }

        let message_id = string("message_id")?;
        let kind = string("kind")?;
        let installation_id = string("installation_id")?;
        let project_id = string("project_id")?;
        let station_id = string("station_id")?;
        let driver_instance_id = string("driver_instance_id")?;
        let worker_id = string("worker_id")?;
        let generation = number("generation")?;
        let sequence = number("sequence")?;
        let sent_at = string("sent_at")?;
        let correlation_id = match object.get("correlation_id") {
            Some(Value::Null) => None,
            Some(Value::String(value)) => Some(value.clone()),
            _ => return Err("IPC correlation_id must be a UUID string or null".to_owned()),
        };
        let payload = object
            .get("payload")
            .filter(|value| value.is_object())
            .cloned()
            .ok_or_else(|| "IPC payload must be an object".to_owned())?;

        if kind.is_empty() || kind.len() > 64 {
            return Err("IPC kind must contain 1..64 bytes".to_owned());
        }
        for (field, value) in [
            ("installation_id", &installation_id),
            ("project_id", &project_id),
            ("station_id", &station_id),
            ("driver_instance_id", &driver_instance_id),
        ] {
            if value.trim().is_empty() || value.len() > 128 {
                return Err(format!("IPC {field} must contain 1..128 bytes"));
            }
        }
        if !is_uuid(&message_id) || !is_uuid(&worker_id) {
            return Err("IPC message_id and worker_id must be UUIDs".to_owned());
        }
        if correlation_id
            .as_deref()
            .is_some_and(|value| !is_uuid(value))
        {
            return Err("IPC correlation_id must be a UUID".to_owned());
        }
        if generation == 0 || sequence == 0 {
            return Err("IPC generation and sequence must be positive".to_owned());
        }
        if !is_utc_rfc3339(&sent_at) {
            return Err("IPC sent_at must be UTC RFC3339 ending in Z".to_owned());
        }

        Ok(Self {
            message_id,
            kind,
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            worker_id,
            generation,
            sequence,
            sent_at,
            correlation_id,
            payload,
        })
    }

    /// Reject messages whose scope differs from the immutable launch descriptor.
    pub fn validate_scope(&self, expected: &WorkerScope) -> Result<(), String> {
        expected.validate()?;
        for (field, actual, trusted) in [
            (
                "installation_id",
                self.installation_id.as_str(),
                expected.installation_id.as_str(),
            ),
            (
                "project_id",
                self.project_id.as_str(),
                expected.project_id.as_str(),
            ),
            (
                "station_id",
                self.station_id.as_str(),
                expected.station_id.as_str(),
            ),
            (
                "driver_instance_id",
                self.driver_instance_id.as_str(),
                expected.driver_instance_id.as_str(),
            ),
            (
                "worker_id",
                self.worker_id.as_str(),
                expected.worker_id.as_str(),
            ),
        ] {
            if actual != trusted {
                return Err(format!("IPC trusted scope mismatch: {field}"));
            }
        }
        Ok(())
    }
    /// Accept only a response correlated to an outstanding request or a
    /// recognized asynchronous event that intentionally has no correlation.
    pub fn validate_inbound_correlation(
        &self,
        outstanding_ids: &BTreeSet<String>,
    ) -> Result<(), String> {
        let asynchronous = matches!(
            self.kind.as_str(),
            "event"
                | "bacnet_server_request"
                | "sample"
                | "device_discovered"
                | "point_discovered"
                | "fault"
                | "diagnostics"
                | "status"
        );
        match self.correlation_id.as_deref() {
            Some(correlation_id) => {
                if asynchronous && self.kind != "status" {
                    return Err("asynchronous IPC event must not have a correlation_id".to_owned());
                }
                if !outstanding_ids.contains(correlation_id) {
                    return Err(
                        "IPC response correlation_id is unknown, expired or already consumed"
                            .to_owned(),
                    );
                }
                Ok(())
            }
            None if asynchronous => Ok(()),
            None => Err("IPC response is missing correlation_id".to_owned()),
        }
    }

    /// Validate an outbound request before it crosses the process boundary.
    /// The first request must be initialize/sequence 1; subsequent requests
    /// must use a strictly increasing sequence and cannot reinitialize the stream.
    pub fn validate_outbound_request(
        &self,
        expected_scope: &WorkerScope,
        expected_generation: u64,
        previous_sequence: u64,
    ) -> Result<(), String> {
        self.validate_scope(expected_scope)?;
        self.validate_fence(expected_generation, previous_sequence)?;
        if self.correlation_id.is_some() {
            return Err("outbound IPC request must not carry a correlation_id".to_owned());
        }
        if previous_sequence == 0 && (self.sequence != 1 || self.kind != "initialize") {
            return Err("first outbound IPC request must be initialize with sequence 1".to_owned());
        }
        if previous_sequence > 0 && self.kind == "initialize" {
            return Err("initialize may only be sent once per Worker generation".to_owned());
        }
        Ok(())
    }
    /// Validate the process generation and monotonically increasing stream sequence.
    pub fn validate_fence(
        &self,
        expected_generation: u64,
        previous_sequence: u64,
    ) -> Result<(), String> {
        if self.generation != expected_generation {
            return Err(format!(
                "stale IPC generation: expected {expected_generation}, got {}",
                self.generation
            ));
        }
        if self.sequence <= previous_sequence {
            return Err(format!(
                "non-monotonic IPC sequence: previous {previous_sequence}, got {}",
                self.sequence
            ));
        }
        Ok(())
    }
}

fn is_uuid(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    value.bytes().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) {
            byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    })
}

fn is_utc_rfc3339(value: &str) -> bool {
    let Some(stamp) = value.strip_suffix('Z') else {
        return false;
    };
    let bytes = stamp.as_bytes();
    if bytes.len() < 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        let separator = matches!(index, 4 | 7 | 10 | 13 | 16);
        let fraction_separator = index == 19 && bytes.len() > 19;
        if !separator && !fraction_separator && !byte.is_ascii_digit() {
            return false;
        }
    }
    bytes.len() == 19 || (bytes.len() >= 21 && bytes[19] == b'.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid_envelope() -> Value {
        json!({
            "contract": "avic.driver.ipc",
            "version": 1,
            "message_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d4",
            "kind": "sample",
            "installation_id": "installation-1",
            "project_id": "project-1",
            "station_id": "station-1",
            "driver_instance_id": "driver-1",
            "worker_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5",
            "generation": 3,
            "sequence": 8,
            "sent_at": "2026-11-29T16:40:00.123Z",
            "correlation_id": null,
            "payload": {"value": 21.5, "quality": "GOOD"}
        })
    }

    #[test]
    fn parses_valid_v1_envelope_without_interpreting_payload() {
        let raw = serde_json::to_vec(&valid_envelope()).unwrap();
        let envelope = IpcEnvelope::parse(&raw).unwrap();
        assert_eq!(envelope.kind, "sample");
        assert_eq!(envelope.generation, 3);
        assert_eq!(envelope.sequence, 8);
        assert_eq!(envelope.payload["value"], 21.5);
        assert_eq!(envelope.correlation_id, None);
    }

    #[test]
    fn rejects_unknown_missing_and_wrongly_typed_fields() {
        let mut unknown = valid_envelope();
        unknown["unexpected"] = json!(true);
        assert!(IpcEnvelope::parse(&serde_json::to_vec(&unknown).unwrap()).is_err());

        let mut missing = valid_envelope();
        missing.as_object_mut().unwrap().remove("station_id");
        assert!(IpcEnvelope::parse(&serde_json::to_vec(&missing).unwrap()).is_err());

        let mut wrong_type = valid_envelope();
        wrong_type["generation"] = json!(-1);
        assert!(IpcEnvelope::parse(&serde_json::to_vec(&wrong_type).unwrap()).is_err());
    }

    #[test]
    fn rejects_invalid_contract_identity_timestamp_and_payload() {
        for (field, value) in [
            ("contract", json!("other.contract")),
            ("worker_id", json!("not-a-uuid")),
            ("sent_at", json!("2026-11-29T16:40:00+03:00")),
            ("payload", json!([])),
            ("correlation_id", json!("bad-id")),
        ] {
            let mut item = valid_envelope();
            item[field] = value;
            assert!(
                IpcEnvelope::parse(&serde_json::to_vec(&item).unwrap()).is_err(),
                "field {field} must be rejected"
            );
        }
    }

    #[test]
    fn trusted_scope_rejects_cross_install_project_station_driver_and_worker_messages() {
        let envelope = IpcEnvelope::parse(&serde_json::to_vec(&valid_envelope()).unwrap()).unwrap();
        let expected = WorkerScope {
            installation_id: "installation-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "driver-1".into(),
            worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
        };
        assert!(envelope.validate_scope(&expected).is_ok());
        let mut changed = expected.clone();
        changed.station_id = "other-station".into();
        assert!(envelope.validate_scope(&changed).is_err());
        changed = expected.clone();
        changed.worker_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6".into();
        assert!(envelope.validate_scope(&changed).is_err());
        changed = expected.clone();
        changed.project_id = "other-project".into();
        assert!(envelope.validate_scope(&changed).is_err());
        changed = expected.clone();
        changed.installation_id = "other-installation".into();
        assert!(envelope.validate_scope(&changed).is_err());
        changed = expected.clone();
        changed.driver_instance_id = "other-driver".into();
        assert!(envelope.validate_scope(&changed).is_err());
    }

    #[test]
    fn trusted_scope_rejects_invalid_worker_identity_and_empty_scope() {
        let mut expected = WorkerScope {
            installation_id: "installation-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "driver-1".into(),
            worker_id: "not-a-uuid".into(),
        };
        assert!(expected.validate().is_err());
        expected.worker_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into();
        expected.station_id = " ".into();
        assert!(expected.validate().is_err());
    }
    #[test]
    fn inbound_correlation_accepts_known_responses_and_unpaired_async_events_only() {
        let mut raw = valid_envelope();
        raw["kind"] = json!("sample");
        raw["correlation_id"] = json!(null);
        let sample = IpcEnvelope::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(sample
            .validate_inbound_correlation(&BTreeSet::new())
            .is_ok());

        raw["kind"] = json!("bacnet_server_request");
        let bacnet_request = IpcEnvelope::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(bacnet_request
            .validate_inbound_correlation(&BTreeSet::new())
            .is_ok());

        raw["kind"] = json!("initialized");
        let unpaired = IpcEnvelope::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(unpaired
            .validate_inbound_correlation(&BTreeSet::new())
            .is_err());

        raw["correlation_id"] = json!("f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d4");
        let response = IpcEnvelope::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(response
            .validate_inbound_correlation(&BTreeSet::new())
            .is_err());
        let outstanding = ["f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d4".to_owned()]
            .into_iter()
            .collect();
        assert!(response.validate_inbound_correlation(&outstanding).is_ok());

        raw["kind"] = json!("sample");
        let correlated_sample = IpcEnvelope::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(correlated_sample
            .validate_inbound_correlation(&outstanding)
            .is_err());

        raw["kind"] = json!("status");
        let correlated_status = IpcEnvelope::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(correlated_status
            .validate_inbound_correlation(&outstanding)
            .is_ok());
    }

    #[test]
    fn outbound_requests_require_trusted_scope_generation_and_initialize_first() {
        let mut raw = valid_envelope();
        raw["kind"] = json!("initialize");
        raw["sequence"] = json!(1);
        let envelope = IpcEnvelope::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
        let scope = WorkerScope {
            installation_id: "installation-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "driver-1".into(),
            worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
        };
        assert!(envelope.validate_outbound_request(&scope, 3, 0).is_ok());
        assert!(envelope.validate_outbound_request(&scope, 2, 0).is_err());
        assert!(envelope.validate_outbound_request(&scope, 3, 1).is_err());
        let mut wrong_first = raw.clone();
        wrong_first["kind"] = json!("configure");
        let wrong_first = IpcEnvelope::parse(&serde_json::to_vec(&wrong_first).unwrap()).unwrap();
        assert!(wrong_first.validate_outbound_request(&scope, 3, 0).is_err());
        let mut correlated = raw;
        correlated["correlation_id"] = json!("f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6");
        let correlated = IpcEnvelope::parse(&serde_json::to_vec(&correlated).unwrap()).unwrap();
        assert!(correlated.validate_outbound_request(&scope, 3, 0).is_err());
    }
    #[test]
    fn generation_and_sequence_fence_rejects_stale_or_replayed_messages() {
        let envelope = IpcEnvelope::parse(&serde_json::to_vec(&valid_envelope()).unwrap()).unwrap();
        assert!(envelope.validate_fence(3, 7).is_ok());
        assert!(envelope.validate_fence(2, 7).is_err());
        assert!(envelope.validate_fence(3, 8).is_err());
    }
}

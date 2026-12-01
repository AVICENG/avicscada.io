//! Correlated, versioned Worker STOP/ACK contract primitives.
//!
//! The Supervisor still owns the OS process lifecycle. This module validates
//! the application-level graceful-stop acknowledgement; it does not terminate
//! processes, persist telemetry, or claim that physical equipment is stopped.
use crate::ipc::{IpcEnvelope, WorkerScope};

pub const WORKER_STOP_PROTOCOL_VERSION: u64 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StopAckExpectation {
    pub worker_id: String,
    pub generation: u64,
    pub correlation_id: String,
    pub lifecycle_attempt_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerStopOutcome {
    StopAcknowledged,
    GracefulTimeoutForced,
    ProcessExitedBeforeAck,
    StopRequestBuildFailedForced,
    StopSendFailedForced,
    StopRejectedForced,
    InvalidAckForced,
    ProcessIdentityMismatchForced,
    AckedProcessExitTimeoutForced,
    AlreadyStopped,
    ForceTerminationFailed,
    ReapTimeout,
}

/// Build one immutable STOP v1 request and the exact ACK expectation for it.
/// The caller supplies fresh CSPRNG UUIDs and a UTC RFC3339 timestamp.
pub fn build_stop_request(
    scope: &WorkerScope,
    generation: u64,
    sequence: u64,
    message_id: &str,
    lifecycle_attempt_id: &str,
    sent_at: &str,
) -> Result<(Vec<u8>, StopAckExpectation), String> {
    scope.validate()?;
    if generation == 0 || sequence == 0 {
        return Err("STOP generation and sequence must be positive".to_owned());
    }
    if !is_uuid(message_id) || !is_uuid(lifecycle_attempt_id) {
        return Err("STOP message and lifecycle attempt IDs must be RFC 4122 UUIDs".to_owned());
    }
    if message_id == lifecycle_attempt_id {
        return Err("STOP message and lifecycle attempt IDs must be independent".to_owned());
    }
    let envelope = serde_json::json!({
        "contract": "avic.driver.ipc",
        "version": 1,
        "message_id": message_id,
        "kind": "stop",
        "installation_id": scope.installation_id,
        "project_id": scope.project_id,
        "station_id": scope.station_id,
        "driver_instance_id": scope.driver_instance_id,
        "worker_id": scope.worker_id,
        "generation": generation,
        "sequence": sequence,
        "sent_at": sent_at,
        "correlation_id": null,
        "payload": {
            "stop_version": WORKER_STOP_PROTOCOL_VERSION,
            "lifecycle_attempt_id": lifecycle_attempt_id,
        }
    });
    let body = serde_json::to_vec(&envelope)
        .map_err(|error| format!("STOP request serialization failed: {error}"))?;
    let parsed = IpcEnvelope::parse(&body)?;
    if parsed.kind != "stop" || parsed.correlation_id.is_some() {
        return Err("constructed STOP request violates request envelope semantics".to_owned());
    }
    let expectation = StopAckExpectation {
        worker_id: scope.worker_id.clone(),
        generation,
        // IPC correlation points to the request message_id; the lifecycle
        // attempt is independently bound in the STOP_ACK payload.
        correlation_id: message_id.to_owned(),
        lifecycle_attempt_id: lifecycle_attempt_id.to_owned(),
    };
    Ok((body, expectation))
}

impl StopAckExpectation {
    pub fn validate(&self, scope: &WorkerScope, envelope: &IpcEnvelope) -> Result<(), String> {
        scope.validate()?;
        envelope.validate_scope(scope)?;
        if self.worker_id != scope.worker_id || envelope.worker_id != self.worker_id {
            return Err("STOP_ACK worker identity mismatch".to_owned());
        }
        if self.generation == 0 || envelope.generation != self.generation {
            return Err("STOP_ACK Generation mismatch".to_owned());
        }
        if envelope.kind != "stop_ack" {
            return Err("expected STOP_ACK response kind".to_owned());
        }
        if envelope.correlation_id.as_deref() != Some(self.correlation_id.as_str()) {
            return Err("STOP_ACK correlation mismatch, stale ACK or replay".to_owned());
        }
        if !is_uuid(&self.lifecycle_attempt_id) {
            return Err("STOP lifecycle attempt identity must be a UUID".to_owned());
        }
        let payload = envelope
            .payload
            .as_object()
            .ok_or_else(|| "STOP_ACK payload must be an object".to_owned())?;
        if payload.len() != 2
            || payload
                .get("stop_version")
                .and_then(serde_json::Value::as_u64)
                != Some(WORKER_STOP_PROTOCOL_VERSION)
            || payload
                .get("lifecycle_attempt_id")
                .and_then(serde_json::Value::as_str)
                != Some(self.lifecycle_attempt_id.as_str())
        {
            return Err("STOP_ACK version or lifecycle attempt mismatch".to_owned());
        }
        Ok(())
    }
}
 
fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    value.len() == 36
        && bytes[14].is_ascii_hexdigit()
        && matches!(bytes[14].to_ascii_lowercase(), b'1'..=b'8')
        && matches!(bytes[19].to_ascii_lowercase(), b'8' | b'9' | b'a' | b'b')
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> (WorkerScope, StopAckExpectation, IpcEnvelope) {
        let scope = WorkerScope {
            installation_id: "installation-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "driver-1".into(),
            worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
        };
        let expectation = StopAckExpectation {
            worker_id: scope.worker_id.clone(),
            generation: 9,
            correlation_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6".into(),
            lifecycle_attempt_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7".into(),
        };
        let envelope = IpcEnvelope::parse(&serde_json::to_vec(&json!({
            "contract":"avic.driver.ipc","version":1,
            "message_id":"f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d8",
            "kind":"stop_ack","installation_id":"installation-1",
            "project_id":"project-1","station_id":"station-1",
            "driver_instance_id":"driver-1",
            "worker_id":"f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5",
            "generation":9,"sequence":12,"sent_at":"2026-12-01T12:00:00Z",
            "correlation_id":"f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6",
            "payload":{"stop_version":1,"lifecycle_attempt_id":"f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7"}
        })).unwrap()).unwrap();
        (scope, expectation, envelope)
    }

    #[test]
    fn stop_request_builder_binds_request_correlation_and_lifecycle_attempt_separately() {
        let (scope, _, _) = fixture();
        let request_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6";
        let attempt_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7";
        let (body, expectation) = build_stop_request(
            &scope,
            9,
            13,
            request_id,
            attempt_id,
            "2026-12-01T12:00:00.000Z",
        )
        .unwrap();
        let request = IpcEnvelope::parse(&body).unwrap();
        assert_eq!(request.kind, "stop");
        assert_eq!(request.message_id, request_id);
        assert_eq!(request.correlation_id, None);
        assert_eq!(request.payload["stop_version"], 1);
        assert_eq!(request.payload["lifecycle_attempt_id"], attempt_id);
        assert_eq!(expectation.correlation_id, request_id);
        assert_eq!(expectation.lifecycle_attempt_id, attempt_id);
    }

    #[test]
    fn stop_request_builder_rejects_invalid_ids_generation_sequence_and_timestamp() {
        let (mut scope, _, _) = fixture();
        let valid = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6";
        assert!(
            build_stop_request(&scope, 0, 1, valid, valid, "2026-12-01T12:00:00Z").is_err()
        );
        assert!(
            build_stop_request(&scope, 1, 0, valid, valid, "2026-12-01T12:00:00Z").is_err()
        );
        assert!(
            build_stop_request(&scope, 1, 1, "bad-id", valid, "2026-12-01T12:00:00Z").is_err()
        );
        assert!(
            build_stop_request(&scope, 1, 1, valid, valid, "2026-12-01T12:00:00+03:00").is_err()
        );
        scope.worker_id = "not-a-uuid".into();
        assert!(
            build_stop_request(&scope, 1, 1, valid, valid, "2026-12-01T12:00:00Z").is_err()
        );
        assert!(
            build_stop_request(
                &scope,
                1,
                1,
                valid,
                "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7",
                "2026-12-01T12:00:00Z",
            )
            .is_err()
        );
    }

    #[test]
    fn stop_ack_accepts_only_exact_worker_generation_correlation_and_attempt() {
        let (scope, expectation, envelope) = fixture();
        assert!(expectation.validate(&scope, &envelope).is_ok());
    }

    #[test]
    fn stop_ack_rejects_wrong_correlation_and_generation() {
        let (scope, expectation, mut envelope) = fixture();
        envelope.correlation_id = Some("f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d9".into());
        assert!(expectation.validate(&scope, &envelope).is_err());
        let (scope, expectation, mut envelope) = fixture();
        envelope.generation += 1;
        assert!(expectation.validate(&scope, &envelope).is_err());
    }

    #[test]
    fn stop_ack_rejects_cross_station_or_driver_scope() {
        let (mut scope, expectation, envelope) = fixture();
        scope.station_id = "other-station".into();
        assert!(expectation.validate(&scope, &envelope).is_err());
        let (mut scope, expectation, envelope) = fixture();
        scope.driver_instance_id = "other-driver".into();
        assert!(expectation.validate(&scope, &envelope).is_err());
    }

    #[test]
    fn stop_ack_rejects_wrong_worker_kind_version_and_attempt_replay() {
        let (scope, expectation, mut envelope) = fixture();
        envelope.worker_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d9".into();
        assert!(expectation.validate(&scope, &envelope).is_err());
        let (scope, expectation, mut envelope) = fixture();
        envelope.kind = "status".into();
        assert!(expectation.validate(&scope, &envelope).is_err());
        let (scope, expectation, mut envelope) = fixture();
        envelope.payload["stop_version"] = json!(2);
        assert!(expectation.validate(&scope, &envelope).is_err());
        let (scope, expectation, mut envelope) = fixture();
        envelope.payload["lifecycle_attempt_id"] = json!("stale-attempt");
        assert!(expectation.validate(&scope, &envelope).is_err());
    }
}

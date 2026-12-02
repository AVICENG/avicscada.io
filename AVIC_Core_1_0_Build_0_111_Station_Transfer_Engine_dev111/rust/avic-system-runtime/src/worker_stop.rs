//! Strict Worker STOP v1 acknowledgement contract.
//!
//! This module validates the application-level STOP acknowledgement only.
//! The caller must independently verify the OS process identity before and
//! after receiving the ACK, then perform bounded process-tree reap. A valid
//! ACK is not proof that the process has exited.
use crate::ipc::{IpcEnvelope, WorkerScope};

pub const WORKER_STOP_VERSION: u64 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StopAckExpectation {
    pub scope: WorkerScope,
    pub generation: u64,
    pub correlation_id: String,
    pub lifecycle_attempt_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerStopAck {
    pub lifecycle_attempt_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerStopAckError {
    InvalidExpectation,
    ScopeMismatch,
    GenerationMismatch,
    CorrelationMismatch,
    UnexpectedMessageKind,
    InvalidPayload,
    UnsupportedVersion,
    LifecycleAttemptMismatch,
}

impl std::fmt::Display for WorkerStopAckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Worker STOP v1 acknowledgement rejected: {self:?}")
    }
}

impl std::error::Error for WorkerStopAckError {}

/// Validate an exact STOP v1 ACK against the immutable launch scope and the
/// one outstanding lifecycle attempt. This does not inspect or trust PID data.
pub fn validate_stop_ack(
    envelope: &IpcEnvelope,
    expected: &StopAckExpectation,
) -> Result<WorkerStopAck, WorkerStopAckError> {
    if expected.generation == 0
        || !is_uuid(&expected.correlation_id)
        || !is_uuid(&expected.lifecycle_attempt_id)
        || expected.scope.validate().is_err()
    {
        return Err(WorkerStopAckError::InvalidExpectation);
    }
    envelope
        .validate_scope(&expected.scope)
        .map_err(|_| WorkerStopAckError::ScopeMismatch)?;
    if envelope.generation != expected.generation {
        return Err(WorkerStopAckError::GenerationMismatch);
    }
    if envelope.correlation_id.as_deref() != Some(expected.correlation_id.as_str()) {
        return Err(WorkerStopAckError::CorrelationMismatch);
    }
    if envelope.kind != "stop_ack" {
        return Err(WorkerStopAckError::UnexpectedMessageKind);
    }
    let payload = envelope
        .payload
        .as_object()
        .ok_or(WorkerStopAckError::InvalidPayload)?;
    if payload.len() != 2
        || !payload.contains_key("stop_version")
        || !payload.contains_key("lifecycle_attempt_id")
    {
        return Err(WorkerStopAckError::InvalidPayload);
    }
    if payload
        .get("stop_version")
        .and_then(serde_json::Value::as_u64)
        != Some(WORKER_STOP_VERSION)
    {
        return Err(WorkerStopAckError::UnsupportedVersion);
    }
    let attempt = payload
        .get("lifecycle_attempt_id")
        .and_then(serde_json::Value::as_str)
        .ok_or(WorkerStopAckError::InvalidPayload)?;
    if !is_uuid(attempt) || attempt != expected.lifecycle_attempt_id {
        return Err(WorkerStopAckError::LifecycleAttemptMismatch);
    }
    Ok(WorkerStopAck {
        lifecycle_attempt_id: attempt.to_owned(),
    })
}

fn is_uuid(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    for (index, byte) in value.bytes().enumerate() {
        if matches!(index, 8 | 13 | 18 | 23) {
            if byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WORKER_ID: &str = "11111111-1111-4111-8111-111111111111";
    const CORRELATION_ID: &str = "22222222-2222-4222-8222-222222222222";
    const ATTEMPT_ID: &str = "33333333-3333-4333-8333-333333333333";

    fn expectation() -> StopAckExpectation {
        StopAckExpectation {
            scope: WorkerScope {
                installation_id: "install-a".into(),
                project_id: "project-a".into(),
                station_id: "station-a".into(),
                driver_instance_id: "driver-a".into(),
                worker_id: WORKER_ID.into(),
            },
            generation: 42,
            correlation_id: CORRELATION_ID.into(),
            lifecycle_attempt_id: ATTEMPT_ID.into(),
        }
    }

    fn envelope() -> IpcEnvelope {
        IpcEnvelope {
            message_id: "44444444-4444-4444-8444-444444444444".into(),
            kind: "stop_ack".into(),
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_id: WORKER_ID.into(),
            generation: 42,
            sequence: 99,
            sent_at: "2026-12-02T08:00:00.000Z".into(),
            correlation_id: Some(CORRELATION_ID.into()),
            payload: json!({
                "stop_version": 1,
                "lifecycle_attempt_id": ATTEMPT_ID
            }),
        }
    }

    #[test]
    fn accepts_only_exact_stop_v1_ack() {
        let ack = validate_stop_ack(&envelope(), &expectation()).unwrap();
        assert_eq!(ack.lifecycle_attempt_id, ATTEMPT_ID);
    }

    #[test]
    fn rejects_wrong_kind_or_correlation() {
        let mut frame = envelope();
        frame.kind = "status".into();
        assert_eq!(
            validate_stop_ack(&frame, &expectation()),
            Err(WorkerStopAckError::UnexpectedMessageKind)
        );
        let mut frame = envelope();
        frame.correlation_id = None;
        assert_eq!(
            validate_stop_ack(&frame, &expectation()),
            Err(WorkerStopAckError::CorrelationMismatch)
        );
    }

    #[test]
    fn rejects_stale_generation_and_foreign_scope() {
        let mut frame = envelope();
        frame.generation = 41;
        assert_eq!(
            validate_stop_ack(&frame, &expectation()),
            Err(WorkerStopAckError::GenerationMismatch)
        );
        let mut frame = envelope();
        frame.worker_id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into();
        assert_eq!(
            validate_stop_ack(&frame, &expectation()),
            Err(WorkerStopAckError::ScopeMismatch)
        );
    }

    #[test]
    fn rejects_wrong_attempt_and_duplicate_or_unknown_payload_fields() {
        let mut frame = envelope();
        frame.payload["lifecycle_attempt_id"] = json!("55555555-5555-4555-8555-555555555555");
        assert_eq!(
            validate_stop_ack(&frame, &expectation()),
            Err(WorkerStopAckError::LifecycleAttemptMismatch)
        );
        let mut frame = envelope();
        frame.payload["unexpected"] = json!(true);
        assert_eq!(
            validate_stop_ack(&frame, &expectation()),
            Err(WorkerStopAckError::InvalidPayload)
        );
    }

    #[test]
    fn rejects_unsupported_stop_version_and_invalid_attempt_identifier() {
        let mut frame = envelope();
        frame.payload["stop_version"] = json!(2);
        assert_eq!(
            validate_stop_ack(&frame, &expectation()),
            Err(WorkerStopAckError::UnsupportedVersion)
        );
        let mut expected = expectation();
        expected.lifecycle_attempt_id = "not-a-uuid".into();
        assert_eq!(
            validate_stop_ack(&envelope(), &expected),
            Err(WorkerStopAckError::InvalidExpectation)
        );
    }
}

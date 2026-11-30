//! Strict, versioned local control-plane request envelope.
//!
//! DEV340-B starts with read-only operations. Mutations are gated until the
//! trusted driver catalog, client authentication and platform ACL layers exist.

use serde_json::Value;

pub const HOST_CONTROL_CONTRACT: &str = "avic.runtime.host";
pub const HOST_CONTROL_VERSION: u64 = 1;
pub const MAX_HOST_CONTROL_FRAME_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostControlOperation {
    Ping,
    ListWorkers,
    WorkerStatus { worker_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostControlRequest {
    pub request_id: String,
    pub operation: HostControlOperation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostControlError {
    FrameTooLarge,
    InvalidJson,
    InvalidEnvelope,
    UnsupportedContract,
    UnsupportedVersion,
    InvalidRequestId,
    UnknownOperation,
    InvalidPayload,
}

impl HostControlRequest {
    /// Parse one JSON body. Unknown envelope/payload fields are rejected so a
    /// newer client cannot silently smuggle unreviewed options into v1.
    pub fn parse(bytes: &[u8]) -> Result<Self, HostControlError> {
        if bytes.is_empty() || bytes.len() > MAX_HOST_CONTROL_FRAME_BYTES {
            return Err(HostControlError::FrameTooLarge);
        }
        let value: Value =
            serde_json::from_slice(bytes).map_err(|_| HostControlError::InvalidJson)?;
        let object = value.as_object().ok_or(HostControlError::InvalidEnvelope)?;
        if object.len() != 5
            || !["contract", "version", "request_id", "operation", "payload"]
                .iter()
                .all(|key| object.contains_key(*key))
        {
            return Err(HostControlError::InvalidEnvelope);
        }
        if object.get("contract").and_then(Value::as_str) != Some(HOST_CONTROL_CONTRACT) {
            return Err(HostControlError::UnsupportedContract);
        }
        if object.get("version").and_then(Value::as_u64) != Some(HOST_CONTROL_VERSION) {
            return Err(HostControlError::UnsupportedVersion);
        }
        let request_id = object
            .get("request_id")
            .and_then(Value::as_str)
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 128
                    && value.bytes().all(|byte| byte.is_ascii_graphic())
            })
            .ok_or(HostControlError::InvalidRequestId)?
            .to_owned();
        let operation = object
            .get("operation")
            .and_then(Value::as_str)
            .ok_or(HostControlError::UnknownOperation)?;
        let payload = object
            .get("payload")
            .and_then(Value::as_object)
            .ok_or(HostControlError::InvalidPayload)?;

        let operation = match operation {
            "ping" | "list_workers" if payload.is_empty() => {
                if operation == "ping" {
                    HostControlOperation::Ping
                } else {
                    HostControlOperation::ListWorkers
                }
            }
            "worker_status" if payload.len() == 1 && payload.contains_key("worker_id") => {
                let worker_id = payload
                    .get("worker_id")
                    .and_then(Value::as_str)
                    .filter(|value| {
                        !value.trim().is_empty()
                            && value.len() <= 128
                            && value.bytes().all(|byte| !byte.is_ascii_control())
                    })
                    .ok_or(HostControlError::InvalidPayload)?;
                HostControlOperation::WorkerStatus {
                    worker_id: worker_id.to_owned(),
                }
            }
            "ping" | "list_workers" | "worker_status" => {
                return Err(HostControlError::InvalidPayload)
            }
            _ => return Err(HostControlError::UnknownOperation),
        };

        Ok(Self {
            request_id,
            operation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(operation: &str, payload: Value) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_VERSION,
            "request_id": "req-001",
            "operation": operation,
            "payload": payload
        }))
        .unwrap()
    }

    #[test]
    fn accepts_only_the_initial_read_only_operations() {
        assert_eq!(
            HostControlRequest::parse(&envelope("ping", serde_json::json!({})))
                .unwrap()
                .operation,
            HostControlOperation::Ping
        );
        assert_eq!(
            HostControlRequest::parse(&envelope("list_workers", serde_json::json!({})))
                .unwrap()
                .operation,
            HostControlOperation::ListWorkers
        );
        assert_eq!(
            HostControlRequest::parse(&envelope(
                "worker_status",
                serde_json::json!({"worker_id":"modbus-main"})
            ))
            .unwrap()
            .operation,
            HostControlOperation::WorkerStatus {
                worker_id: "modbus-main".to_owned()
            }
        );
    }

    #[test]
    fn rejects_unknown_envelope_fields_and_wrong_contract_version() {
        let mut extra: Value =
            serde_json::from_slice(&envelope("ping", serde_json::json!({}))).unwrap();
        extra["shell"] = Value::String("not-allowed".to_owned());
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&extra).unwrap()),
            Err(HostControlError::InvalidEnvelope)
        );

        let mut wrong: Value =
            serde_json::from_slice(&envelope("ping", serde_json::json!({}))).unwrap();
        wrong["version"] = Value::from(2);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&wrong).unwrap()),
            Err(HostControlError::UnsupportedVersion)
        );
    }

    #[test]
    fn rejects_unknown_operations_and_extra_payload_fields() {
        assert_eq!(
            HostControlRequest::parse(&envelope("start_worker", serde_json::json!({}))),
            Err(HostControlError::UnknownOperation)
        );
        assert_eq!(
            HostControlRequest::parse(&envelope(
                "worker_status",
                serde_json::json!({"worker_id":"w1","pid":123})
            )),
            Err(HostControlError::InvalidPayload)
        );
    }

    #[test]
    fn rejects_invalid_request_ids_and_oversized_frames() {
        let mut invalid: Value =
            serde_json::from_slice(&envelope("ping", serde_json::json!({}))).unwrap();
        invalid["request_id"] = Value::String("bad id".to_owned());
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&invalid).unwrap()),
            Err(HostControlError::InvalidRequestId)
        );
        assert_eq!(
            HostControlRequest::parse(&vec![b'x'; MAX_HOST_CONTROL_FRAME_BYTES + 1]),
            Err(HostControlError::FrameTooLarge)
        );
    }
}

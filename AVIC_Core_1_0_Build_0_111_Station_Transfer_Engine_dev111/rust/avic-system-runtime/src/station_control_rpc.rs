//! Versioned Station Control RPC payloads carried only inside an authenticated AVCS session.
//!
//! This module defines the bounded request/response contract; it does not authenticate peers,
//! create trusted bindings, or dispatch operations. The transport MUST first complete the
//! Station Control mutual handshake and wrap these bytes in the authenticated control envelope.
//! Operation payloads are untrusted DTOs. The Station owner must reconstruct and validate every
//! capability locally; serialized Trusted* values and session key material are never accepted.
use serde::{Deserialize, Serialize};
use std::io;

pub const STATION_CONTROL_RPC_VERSION: u16 = 1;
pub const MAX_STATION_CONTROL_RPC_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_STATION_CONTROL_RPC_BODY_BYTES: usize = 12 * 1024;
const ID_BYTES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StationControlRpcOperation {
    RuntimeIdentity,
    TakeDueBacnetPollLists,
    RequeueBacnetPollList,
    RecordBacnetPollDuration,
    RegisterWorkerLane,
    UnregisterWorkerLane,
    PrepareBinding,
    WorkerReady,
    ActivateBinding,
    RevokeBinding,
    ConfirmProcessReaped,
    RevokeWorkerBinding,
    ReserveCommand,
    BacnetPriority,
    ClaimCovDelivery,
    CompleteCovDelivery,
    FailCovDelivery,
    BacnetServerRequest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationControlRpcRequest {
    pub version: u16,
    pub request_id: [u8; ID_BYTES],
    pub sequence: u64,
    pub deadline_monotonic_ns: u64,
    pub station_id: String,
    pub generation: u64,
    pub epoch: u64,
    pub operation: StationControlRpcOperation,
    /// Operation-specific, bounded DTO bytes; never a serialized trusted capability.
    pub body: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StationControlRpcStatus {
    Ok,
    Rejected,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationControlRpcResponse {
    pub version: u16,
    pub request_id: [u8; ID_BYTES],
    pub sequence: u64,
    pub status: StationControlRpcStatus,
    pub error_code: Option<String>,
    /// Operation-specific response DTO, bounded independently of the transport frame.
    pub body: Vec<u8>,
}

impl StationControlRpcRequest {
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        self.validate()?;
        encode_bounded(self)
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let request: Self = decode_bounded(bytes)?;
        request.validate()?;
        Ok(request)
    }

    fn validate(&self) -> io::Result<()> {
        if self.version != STATION_CONTROL_RPC_VERSION
            || self.request_id.iter().all(|byte| *byte == 0)
            || self.sequence == 0
            || self.deadline_monotonic_ns == 0
            || self.generation == 0
            || self.epoch == 0
            || !valid_identifier(&self.station_id)
            || self.body.len() > MAX_STATION_CONTROL_RPC_BODY_BYTES
        {
            return Err(invalid_data(
                "invalid or oversized Station Control RPC request",
            ));
        }
        Ok(())
    }
}

impl StationControlRpcResponse {
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        self.validate()?;
        encode_bounded(self)
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let response: Self = decode_bounded(bytes)?;
        response.validate()?;
        Ok(response)
    }

    fn validate(&self) -> io::Result<()> {
        let valid_error = self.error_code.as_ref().is_none_or(|value| valid_identifier(value));
        if self.version != STATION_CONTROL_RPC_VERSION
            || self.request_id.iter().all(|byte| *byte == 0)
            || self.sequence == 0
            || !valid_error
            || self.body.len() > MAX_STATION_CONTROL_RPC_BODY_BYTES
            || (self.status == StationControlRpcStatus::Ok && self.error_code.is_some())
            || (self.status != StationControlRpcStatus::Ok && self.error_code.is_none())
        {
            return Err(invalid_data(
                "invalid or oversized Station Control RPC response",
            ));
        }
        Ok(())
    }
}

fn encode_bounded<T: Serialize>(value: &T) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| invalid_data("Station Control RPC serialization failed"))?;
    if bytes.is_empty() || bytes.len() > MAX_STATION_CONTROL_RPC_FRAME_BYTES {
        return Err(invalid_data("Station Control RPC frame exceeds its bound"));
    }
    Ok(bytes)
}

fn decode_bounded<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> io::Result<T> {
    if bytes.is_empty() || bytes.len() > MAX_STATION_CONTROL_RPC_FRAME_BYTES {
        return Err(invalid_data("Station Control RPC frame length is outside its bound"));
    }
    serde_json::from_slice(bytes)
        .map_err(|_| invalid_data("invalid Station Control RPC frame"))
}

fn valid_identifier(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 128
        && !value.bytes().any(|byte| byte.is_ascii_control())
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> StationControlRpcRequest {
        StationControlRpcRequest {
            version: STATION_CONTROL_RPC_VERSION,
            request_id: [7; ID_BYTES],
            sequence: 1,
            deadline_monotonic_ns: 10_000,
            station_id: "station-1".to_owned(),
            generation: 4,
            epoch: 2,
            operation: StationControlRpcOperation::RuntimeIdentity,
            body: Vec::new(),
        }
    }

    #[test]
    fn request_round_trips_with_station_fencing_context() {
        let request = request();
        let encoded = request.encode().unwrap();
        assert_eq!(StationControlRpcRequest::decode(&encoded).unwrap(), request);
    }

    #[test]
    fn rejects_zero_ids_and_stale_or_missing_fencing_fields() {
        let mut request = request();
        request.request_id = [0; ID_BYTES];
        assert!(request.encode().is_err());

        let mut request = request();
        request.epoch = 0;
        assert!(request.encode().is_err());

        let mut request = request();
        request.generation = 0;
        assert!(request.encode().is_err());
    }

    #[test]
    fn rejects_oversized_operation_payload_and_frame() {
        let mut request = request();
        request.body = vec![0; MAX_STATION_CONTROL_RPC_BODY_BYTES + 1];
        assert!(request.encode().is_err());
        let oversized_frame = vec![b'x'; MAX_STATION_CONTROL_RPC_FRAME_BYTES + 1];
        assert!(StationControlRpcRequest::decode(&oversized_frame).is_err());
    }

    #[test]
    fn response_requires_correlated_terminal_status() {
        let response = StationControlRpcResponse {
            version: STATION_CONTROL_RPC_VERSION,
            request_id: [9; ID_BYTES],
            sequence: 3,
            status: StationControlRpcStatus::Rejected,
            error_code: Some("station_generation_mismatch".to_owned()),
            body: Vec::new(),
        };
        let encoded = response.encode().unwrap();
        assert_eq!(StationControlRpcResponse::decode(&encoded).unwrap(), response);

        let invalid = StationControlRpcResponse {
            status: StationControlRpcStatus::Ok,
            error_code: Some("should_not_be_present".to_owned()),
            ..response
        };
        assert!(invalid.encode().is_err());
    }

    #[test]
    fn rejects_unknown_fields_instead_of_silently_accepting_contract_drift() {
        let bytes = br#"{"version":1,"request_id":[7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7],"sequence":1,"deadline_monotonic_ns":10,"station_id":"station-1","generation":1,"epoch":1,"operation":"runtime_identity","body":[],"trusted":true}"#;
        assert!(StationControlRpcRequest::decode(bytes).is_err());
    }
}

//! Versioned Station Control RPC payloads carried only inside an authenticated AVCS session.
//!
//! This module defines the bounded request/response contract; it does not authenticate peers,
//! create trusted bindings, or dispatch operations. The transport MUST first complete the
//! Station Control mutual handshake and wrap these bytes in the authenticated control envelope.
//! Operation payloads are untrusted DTOs. The Station owner must reconstruct and validate every
//! capability locally; serialized Trusted* values and session key material are never accepted.
use serde::{Deserialize, Serialize};
use std::io;
use std::time::Duration;

use crate::session_auth::SessionContext;
use crate::station_control_service::StationRuntimeControlClient;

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


/// Remote registration request. Worker identity is deliberately absent:
/// Station derives it from the mutually authenticated session context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationControlRegisterWorkerLane {
    pub profile_id: String,
    pub protocol: String,
    pub executable_sha256: String,
    pub allowed_point_ids: Vec<String>,
}

/// Bounded telemetry for Niagara's adaptive BACnet polling scheduler.
/// The bucket is encoded as a closed string set so the engineering-core enum
/// does not need to expose wire-format/serde concerns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationControlRecordPollDuration {
    pub frequency: String,
    pub duration_ms: u64,
}

/// Read-only response projection. It deliberately omits mutable internal Runtime
/// objects and never serializes a deployment capability or session secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationControlRuntimeIdentity {
    pub schema_version: u16,
    pub runtime_version: String,
    pub runtime_api_major: u16,
    pub control_protocol_version: u16,
    pub station_id: String,
    pub generation: u64,
    pub runtime_state: String,
    pub capabilities: Vec<String>,
    pub readiness: String,
}

/// Dispatch bounded Station RPC operations after the UDS mutual handshake.
///
/// The caller MUST pass the immutable SessionContext from the just-authenticated
/// handshake, not values copied from the RPC body. Generation and epoch are
/// checked against that context before the Station owner queue is touched.
pub fn dispatch_authenticated_read_only(
    client: &StationRuntimeControlClient,
    authenticated_context: &SessionContext,
    request: &StationControlRpcRequest,
    now_monotonic_ns: u64,
) -> io::Result<StationControlRpcResponse> {
    request.validate()?;
    if now_monotonic_ns == 0
        || request.deadline_monotonic_ns <= now_monotonic_ns
        || request.deadline_monotonic_ns - now_monotonic_ns > 30_000_000_000
        || request.station_id != authenticated_context.station_id
        || request.generation != authenticated_context.generation
        || request.epoch != authenticated_context.epoch
    {
        return Err(invalid_data("Station Control RPC authentication scope or deadline mismatch"));
    }

    let remaining = Duration::from_nanos(request.deadline_monotonic_ns - now_monotonic_ns);
    let result = match request.operation {
        StationControlRpcOperation::RecordBacnetPollDuration => {
            let measurement: StationControlRecordPollDuration =
                serde_json::from_slice(&request.body)
                    .map_err(|_| invalid_data("invalid BACnet poll duration DTO"))?;
            if measurement.duration_ms > 600_000 {
                return Err(invalid_data("BACnet poll duration exceeds its bound"));
            }
            let frequency = match measurement.frequency.as_str() {
                "fast" => avic_engineering_core::bacnet_manager_contract::NiagaraPollFrequency::Fast,
                "normal" => avic_engineering_core::bacnet_manager_contract::NiagaraPollFrequency::Normal,
                "slow" => avic_engineering_core::bacnet_manager_contract::NiagaraPollFrequency::Slow,
                _ => return Err(invalid_data("invalid BACnet poll frequency")),
            };
            client.record_bacnet_poll_duration(frequency, measurement.duration_ms, remaining)
                .map_err(|_| io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station Runtime rejected BACnet poll timing",
                ))?;
            StationControlRpcResponse {
                version: STATION_CONTROL_RPC_VERSION,
                request_id: request.request_id,
                sequence: request.sequence,
                status: StationControlRpcStatus::Ok,
                error_code: None,
                body: Vec::new(),
            }
        }
        StationControlRpcOperation::UnregisterWorkerLane => {
            if !request.body.is_empty() {
                return Err(invalid_data("UnregisterWorkerLane RPC does not accept a request body"));
            }
            // The target is derived exclusively from the mutually authenticated
            // session context. A caller cannot nominate another Worker in its DTO.
            client
                .unregister_worker_lane(authenticated_context.worker_id.clone(), remaining)
                .map_err(|_| io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station Runtime rejected Worker lane unregister",
                ))?;
            StationControlRpcResponse {
                version: STATION_CONTROL_RPC_VERSION,
                request_id: request.request_id,
                sequence: request.sequence,
                status: StationControlRpcStatus::Ok,
                error_code: None,
                body: Vec::new(),
            }
        }
        StationControlRpcOperation::RuntimeIdentity => {
            if !request.body.is_empty() {
                return Err(invalid_data("RuntimeIdentity RPC does not accept a request body"));
            }
            let snapshot = client.runtime_identity(remaining).map_err(|_| {
                io::Error::new(io::ErrorKind::PermissionDenied, "Station Runtime identity read rejected")
            })?;
            if snapshot.station_id != authenticated_context.station_id
                || snapshot.generation != authenticated_context.generation
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station Runtime identity no longer matches authenticated generation",
                ));
            }
            let identity = StationControlRuntimeIdentity {
                schema_version: snapshot.schema_version,
                runtime_version: snapshot.runtime_version,
                runtime_api_major: snapshot.runtime_api_major,
                control_protocol_version: snapshot.control_protocol_version,
                station_id: snapshot.station_id,
                generation: snapshot.generation,
                runtime_state: format!("{:?}", snapshot.runtime_state),
                capabilities: snapshot.capabilities,
                readiness: format!("{:?}", snapshot.readiness),
            };
            let body = serde_json::to_vec(&identity)
                .map_err(|_| invalid_data("cannot encode Station Runtime identity response"))?;
            if body.len() > MAX_STATION_CONTROL_RPC_BODY_BYTES {
                return Err(invalid_data("Station Runtime identity response exceeds its bound"));
            }
            StationControlRpcResponse {
                version: STATION_CONTROL_RPC_VERSION,
                request_id: request.request_id,
                sequence: request.sequence,
                status: StationControlRpcStatus::Ok,
                error_code: None,
                body,
            }
        }
        _ => StationControlRpcResponse {
            version: STATION_CONTROL_RPC_VERSION,
            request_id: request.request_id,
            sequence: request.sequence,
            status: StationControlRpcStatus::Unsupported,
            error_code: Some("rpc_operation_not_enabled".to_owned()),
            body: Vec::new(),
        },
    };
    result.validate()?;
    Ok(result)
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
    fn authenticated_runtime_identity_dispatches_through_station_owner() {
        let mut runtime = crate::station_runtime::StationRuntime::new("station-rpc-test", 4)
            .unwrap();
        runtime.start().unwrap();
        let service = crate::station_control_service::StationRuntimeControlService::start(
            runtime,
            crate::station_control_service::StationMonotonicClock::new(),
        )
        .unwrap();
        let context = SessionContext {
            station_id: "station-rpc-test".to_owned(),
            worker_id: "worker-1".to_owned(),
            driver_instance_id: "driver-1".to_owned(),
            artifact_id: "artifact-1".to_owned(),
            generation: 4,
            epoch: 2,
            session_id: "session-1".to_owned(),
            lease_id: "lease-1".to_owned(),
            control_revision: 1,
            protocol_version: 1,
        };
        let request = StationControlRpcRequest {
            version: STATION_CONTROL_RPC_VERSION,
            request_id: [3; ID_BYTES],
            sequence: 1,
            deadline_monotonic_ns: 2_000_000_000,
            station_id: context.station_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            operation: StationControlRpcOperation::RuntimeIdentity,
            body: Vec::new(),
        };
        let response = dispatch_authenticated_read_only(
            &service.client(),
            &context,
            &request,
            1_000_000_000,
        )
        .unwrap();
        assert_eq!(response.status, StationControlRpcStatus::Ok);
        assert_eq!(response.request_id, request.request_id);
        let identity: StationControlRuntimeIdentity =
            serde_json::from_slice(&response.body).unwrap();
        assert_eq!(identity.station_id, context.station_id);
        assert_eq!(identity.generation, context.generation);
        assert_eq!(identity.runtime_state, "Running");
        service.shutdown().unwrap();
    }

    #[test]
    fn authenticated_bacnet_poll_timing_dispatches_through_station_owner() {
        let mut runtime = crate::station_runtime::StationRuntime::new("station-poll-rpc-test", 4)
            .unwrap();
        runtime.start().unwrap();
        let service = crate::station_control_service::StationRuntimeControlService::start(
            runtime,
            crate::station_control_service::StationMonotonicClock::new(),
        )
        .unwrap();
        let context = SessionContext {
            station_id: "station-poll-rpc-test".to_owned(),
            worker_id: "worker-1".to_owned(),
            driver_instance_id: "driver-1".to_owned(),
            artifact_id: "artifact-1".to_owned(),
            generation: 4,
            epoch: 2,
            session_id: "session-1".to_owned(),
            lease_id: "lease-1".to_owned(),
            control_revision: 1,
            protocol_version: 1,
        };
        let request = StationControlRpcRequest {
            version: STATION_CONTROL_RPC_VERSION,
            request_id: [0x35; ID_BYTES],
            sequence: 1,
            deadline_monotonic_ns: 2_000_000_000,
            station_id: context.station_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            operation: StationControlRpcOperation::RecordBacnetPollDuration,
            body: serde_json::to_vec(&StationControlRecordPollDuration {
                frequency: "fast".to_owned(),
                duration_ms: 125,
            })
            .unwrap(),
        };
        let response = dispatch_authenticated_read_only(
            &service.client(),
            &context,
            &request,
            1_000_000_000,
        )
        .unwrap();
        assert_eq!(response.status, StationControlRpcStatus::Ok);
        assert_eq!(response.request_id, request.request_id);
        assert!(response.body.is_empty());
        service.shutdown().unwrap();
    }

    #[test]
    fn unregister_worker_lane_targets_only_authenticated_worker() {
        let mut runtime = crate::station_runtime::StationRuntime::new("station-unregister-rpc-test", 4)
            .unwrap();
        runtime.start().unwrap();
        let service = crate::station_control_service::StationRuntimeControlService::start(
            runtime,
            crate::station_control_service::StationMonotonicClock::new(),
        )
        .unwrap();
        let context = SessionContext {
            station_id: "station-unregister-rpc-test".to_owned(),
            worker_id: "worker-from-session".to_owned(),
            driver_instance_id: "driver-1".to_owned(),
            artifact_id: "artifact-1".to_owned(),
            generation: 4,
            epoch: 2,
            session_id: "session-1".to_owned(),
            lease_id: "lease-1".to_owned(),
            control_revision: 1,
            protocol_version: 1,
        };
        let request = StationControlRpcRequest {
            version: STATION_CONTROL_RPC_VERSION,
            request_id: [0x36; ID_BYTES],
            sequence: 1,
            deadline_monotonic_ns: 2_000_000_000,
            station_id: context.station_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            operation: StationControlRpcOperation::UnregisterWorkerLane,
            body: Vec::new(),
        };
        // No lane was registered: the owner rejects the operation. This proves
        // the request reached the owner, while the target remains session-bound.
        let error = dispatch_authenticated_read_only(
            &service.client(),
            &context,
            &request,
            1_000_000_000,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        service.shutdown().unwrap();
    }

    #[test]
    fn authenticated_runtime_identity_rejects_wrong_epoch_before_owner_dispatch() {
        let mut runtime = crate::station_runtime::StationRuntime::new("station-rpc-fence-test", 4)
            .unwrap();
        runtime.start().unwrap();
        let service = crate::station_control_service::StationRuntimeControlService::start(
            runtime,
            crate::station_control_service::StationMonotonicClock::new(),
        )
        .unwrap();
        let context = SessionContext {
            station_id: "station-rpc-fence-test".to_owned(),
            worker_id: "worker-1".to_owned(),
            driver_instance_id: "driver-1".to_owned(),
            artifact_id: "artifact-1".to_owned(),
            generation: 4,
            epoch: 2,
            session_id: "session-1".to_owned(),
            lease_id: "lease-1".to_owned(),
            control_revision: 1,
            protocol_version: 1,
        };
        let mut request = StationControlRpcRequest {
            version: STATION_CONTROL_RPC_VERSION,
            request_id: [4; ID_BYTES],
            sequence: 1,
            deadline_monotonic_ns: 2_000_000_000,
            station_id: context.station_id.clone(),
            generation: context.generation,
            epoch: 3,
            operation: StationControlRpcOperation::RuntimeIdentity,
            body: Vec::new(),
        };
        assert!(dispatch_authenticated_read_only(
            &service.client(),
            &context,
            &request,
            1_000_000_000,
        )
        .is_err());
        request.epoch = context.epoch;
        request.deadline_monotonic_ns = 1_000_000_000;
        assert!(dispatch_authenticated_read_only(
            &service.client(),
            &context,
            &request,
            1_000_000_000,
        )
        .is_err());
        service.shutdown().unwrap();
    }

    #[test]
    fn avcs_authenticated_rpc_round_trips_through_uds_owner_submission_path() {
        use crate::control_protocol::{ControlEnvelope, ControlMessageType};
        use crate::session_auth::derive_session_key;
        use crate::station_control_service::{StationMonotonicClock, StationRuntimeControlService};
        use crate::station_runtime::{RuntimeControlOutcome, StationRuntime};

        let mut runtime = StationRuntime::new("station-rpc-wire-test", 9).unwrap();
        runtime.start().unwrap();
        let clock = StationMonotonicClock::new();
        let service = StationRuntimeControlService::start(runtime, clock.clone()).unwrap();
        let context = SessionContext {
            station_id: "station-rpc-wire-test".to_owned(),
            worker_id: "worker-wire".to_owned(),
            driver_instance_id: "driver-wire".to_owned(),
            artifact_id: "artifact-wire".to_owned(),
            generation: 9,
            epoch: 5,
            session_id: "session-wire".to_owned(),
            lease_id: "lease-wire".to_owned(),
            control_revision: 1,
            protocol_version: crate::control_protocol::CONTROL_PROTOCOL_VERSION,
        };
        let capability_digest = [0x5a; 32];
        let key = derive_session_key(
            "rpc-test-key",
            &[0x33; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
        )
        .unwrap();
        let now_ns = clock.now_ns();
        let request = StationControlRpcRequest {
            version: STATION_CONTROL_RPC_VERSION,
            request_id: [0x44; ID_BYTES],
            sequence: 1,
            deadline_monotonic_ns: now_ns + 2_000_000_000,
            station_id: context.station_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            operation: StationControlRpcOperation::RuntimeIdentity,
            body: Vec::new(),
        };
        let envelope = ControlEnvelope {
            message_type: ControlMessageType::StationRpcRequest,
            message_id: request.request_id,
            correlation_id: [0; ID_BYTES],
            control_revision: context.control_revision,
            sequence: request.sequence,
            deadline_monotonic_ns: request.deadline_monotonic_ns,
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            key_id: key.key_id().to_owned(),
            capability_digest,
            payload: request.encode().unwrap(),
        };
        let frame = envelope.encode_authenticated(&key).unwrap();
        let reply_key = derive_session_key(
            "rpc-test-key",
            &[0x33; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
        )
        .unwrap();
        service
            .client()
            .register_session_key(
                key,
                context.clone(),
                capability_digest,
                Duration::from_secs(2),
            )
            .unwrap();
        let (outcome, reply_frame) = service
            .client()
            .submit_frame(frame, Duration::from_secs(2))
            .unwrap();
        assert_eq!(outcome, RuntimeControlOutcome::StationRpc);

        let reply = ControlEnvelope::decode_authenticated(
            &reply_frame,
            &reply_key,
            clock.now_ns(),
        )
        .unwrap();
        assert_eq!(reply.message_type, ControlMessageType::StationRpcResponse);
        assert_eq!(reply.correlation_id, request.request_id);
        let rpc_response = StationControlRpcResponse::decode(&reply.payload).unwrap();
        assert_eq!(rpc_response.request_id, request.request_id);
        assert_eq!(rpc_response.sequence, request.sequence);
        assert_eq!(rpc_response.status, StationControlRpcStatus::Ok);
        let identity: StationControlRuntimeIdentity =
            serde_json::from_slice(&rpc_response.body).unwrap();
        assert_eq!(identity.station_id, context.station_id);
        assert_eq!(identity.generation, context.generation);
        assert_eq!(identity.runtime_state, "Running");
        service.shutdown().unwrap();
    }

    #[test]
    fn rejects_unknown_fields_instead_of_silently_accepting_contract_drift() {
        let bytes = br#"{"version":1,"request_id":[7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7],"sequence":1,"deadline_monotonic_ns":10,"station_id":"station-1","generation":1,"epoch":1,"operation":"runtime_identity","body":[],"trusted":true}"#;
        assert!(StationControlRpcRequest::decode(bytes).is_err());
    }
}

//! Strict, versioned local control-plane request envelope.
//!
//! DEV340-B starts with read-only operations. Mutations are gated until the
//! trusted driver catalog, client authentication and platform ACL layers exist.

use crate::worker_registry::WorkerRegistry;
use serde_json::Value;

pub const HOST_CONTROL_CONTRACT: &str = "avic.runtime.host";
pub const HOST_CONTROL_VERSION: u64 = 1;
pub const HOST_CONTROL_MUTATION_VERSION: u64 = 2;
pub const MAX_HOST_CONTROL_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_HOST_CONTROL_RESPONSE_BYTES: usize = 64 * 1024;
pub const MAX_HOST_CONTROL_WORKERS_PER_RESPONSE: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostControlOperation {
    Ping,
    SupervisorEpoch,
    ListWorkers,
    WorkerStatus { worker_id: String },
    StartWorker { worker_id: String },
    StopWorker { worker_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostControlRequest {
    pub version: u64,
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
        let version = object
            .get("version")
            .and_then(Value::as_u64)
            .filter(|value| {
                *value == HOST_CONTROL_VERSION || *value == HOST_CONTROL_MUTATION_VERSION
            })
            .ok_or(HostControlError::UnsupportedVersion)?;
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
            "ping" | "supervisor_epoch" | "list_workers"
                if payload.is_empty()
                    && (version == HOST_CONTROL_VERSION
                        || version == HOST_CONTROL_MUTATION_VERSION) =>
            {
                match operation {
                    "ping" => HostControlOperation::Ping,
                    "supervisor_epoch" => HostControlOperation::SupervisorEpoch,
                    _ => HostControlOperation::ListWorkers,
                }
            }
            "worker_status"
                if (version == HOST_CONTROL_VERSION
                    || version == HOST_CONTROL_MUTATION_VERSION)
                    && payload.len() == 1
                    && payload.contains_key("worker_id") =>
            {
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
            "start_worker" | "stop_worker"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 1
                    && payload.contains_key("worker_id") =>
            {
                let worker_id = payload
                    .get("worker_id")
                    .and_then(Value::as_str)
                    .filter(|value| {
                        !value.trim().is_empty()
                            && value.len() <= 128
                            && value.bytes().all(|byte| !byte.is_ascii_control())
                    })
                    .ok_or(HostControlError::InvalidPayload)?
                    .to_owned();
                if operation == "start_worker" {
                    HostControlOperation::StartWorker { worker_id }
                } else {
                    HostControlOperation::StopWorker { worker_id }
                }
            }
            "start_worker" | "stop_worker" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "start_worker" | "stop_worker" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }
            "ping" | "supervisor_epoch" | "list_workers" | "worker_status" => {
                return Err(HostControlError::InvalidPayload)
            }
            _ => return Err(HostControlError::UnknownOperation),
        };

        Ok(Self {
            version,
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
        wrong["version"] = Value::from(3);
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

impl HostControlRequest {
    /// Compatibility dispatch for read-only v1 callers and unit tests.
    pub fn dispatch(self, supervisor: &mut crate::WorkerSupervisor) -> Vec<u8> {
        self.dispatch_inner(supervisor, None)
    }

    /// Dispatch authenticated Host Control requests. Mutating v2 operations
    /// resolve only IDs in the startup-loaded trusted registry; no IPC request
    /// can provide paths, arguments, executable hashes or process parameters.
    pub fn dispatch_with_registry(
        self,
        supervisor: &mut crate::WorkerSupervisor,
        registry: &WorkerRegistry,
    ) -> Vec<u8> {
        self.dispatch_inner(supervisor, Some(registry))
    }

    fn dispatch_inner(
        self,
        supervisor: &mut crate::WorkerSupervisor,
        registry: Option<&WorkerRegistry>,
    ) -> Vec<u8> {
        let request_id = self.request_id;
        let version = self.version;
        let result: Result<Value, &'static str> = match self.operation {
            HostControlOperation::Ping => Ok(serde_json::json!({
                "service": HOST_CONTROL_CONTRACT,
                "api_version": version
            })),
            HostControlOperation::SupervisorEpoch => {
                let epoch = supervisor.supervisor_epoch_u64();
                if epoch == 0 {
                    Err("supervisor_epoch_unavailable")
                } else {
                    Ok(serde_json::json!({ "epoch": epoch }))
                }
            }
            HostControlOperation::ListWorkers => {
                if supervisor.worker_count() > MAX_HOST_CONTROL_WORKERS_PER_RESPONSE {
                    Err("inventory_limit_exceeded")
                } else {
                    supervisor
                        .list_statuses()
                        .map(|statuses| {
                            Value::Array(statuses.iter().map(worker_status_value).collect())
                        })
                        .map_err(|_| "supervisor_error")
                }
            }
            HostControlOperation::WorkerStatus { worker_id } => supervisor
                .status(&worker_id)
                .map(|status| worker_status_value(&status))
                .map_err(|error| match error {
                    crate::SupervisorError::UnknownWorker(_) => "worker_not_found",
                    _ => "supervisor_error",
                }),
            HostControlOperation::StartWorker { worker_id } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else {
                    match registry.and_then(|catalog| catalog.get(&worker_id)) {
                        None => Err("worker_not_registered"),
                        Some(registered) => supervisor
                            .start(registered.spec.clone())
                            .map(|status| worker_status_value(&status))
                            .map_err(|error| match error {
                                crate::SupervisorError::DuplicateWorker(_) => {
                                    "worker_already_started"
                                }
                                crate::SupervisorError::InvalidExecutable => {
                                    "worker_executable_rejected"
                                }
                                crate::SupervisorError::InvalidPolicy => "worker_policy_rejected",
                                _ => "worker_start_failed",
                            }),
                    }
                }
            }
            HostControlOperation::StopWorker { worker_id } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else {
                    supervisor
                        .stop(&worker_id)
                        .map(|status| worker_status_value(&status))
                        .map_err(|error| match error {
                            crate::SupervisorError::UnknownWorker(_) => "worker_not_started",
                            _ => "worker_stop_failed",
                        })
                }
            }
        };

        let response = match result {
            Ok(value) => serde_json::json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": version,
                "request_id": request_id,
                "ok": true,
                "result": value
            }),
            Err(code) => host_control_error_response(&request_id, version, code),
        };
        let encoded = serde_json::to_vec(&response).unwrap_or_else(|_| b"{}".to_vec());
        if encoded.len() <= MAX_HOST_CONTROL_RESPONSE_BYTES {
            return encoded;
        }
        serde_json::to_vec(&host_control_error_response(
            &request_id,
            version,
            "response_too_large",
        ))
        .unwrap_or_else(|_| b"{}".to_vec())
    }
}

fn host_control_error_response(request_id: &str, version: u64, code: &str) -> Value {
    serde_json::json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": version,
        "request_id": request_id,
        "ok": false,
        "error": {"code": code}
    })
}

fn worker_status_value(status: &crate::WorkerStatus) -> Value {
    let state = match status.state {
        crate::WorkerState::Starting => "starting",
        crate::WorkerState::Ready => "ready",
        crate::WorkerState::Running => "running",
        crate::WorkerState::Backoff => "backoff",
        crate::WorkerState::Quarantined => "quarantined",
        crate::WorkerState::Exited => "exited",
        crate::WorkerState::Stopped => "stopped",
        crate::WorkerState::RestartLimitReached => "restart_limit_reached",
    };
    serde_json::json!({
        "worker_id": &status.id,
        "state": state,
        "restart_count": status.restart_count,
        "last_exit_code": status.last_exit_code,
        "last_signal_termination": status.last_signal_termination
    })
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;

    fn request(operation: &str, payload: Value) -> HostControlRequest {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_VERSION,
            "request_id": "dispatch-01",
            "operation": operation,
            "payload": payload
        }))
        .unwrap();
        HostControlRequest::parse(&bytes).unwrap()
    }

    #[test]
    fn dispatches_ping_and_empty_inventory_with_correlated_responses() {
        let mut supervisor = crate::WorkerSupervisor::new();
        let ping_bytes = request("ping", serde_json::json!({})).dispatch(&mut supervisor);
        assert!(ping_bytes.len() <= MAX_HOST_CONTROL_RESPONSE_BYTES);
        let ping: Value = serde_json::from_slice(&ping_bytes).unwrap();
        assert_eq!(ping["request_id"], "dispatch-01");
        assert_eq!(ping["ok"], true);
        assert_eq!(ping["result"]["service"], HOST_CONTROL_CONTRACT);

        let epoch_bytes =
            request("supervisor_epoch", serde_json::json!({})).dispatch(&mut supervisor);
        let epoch: Value = serde_json::from_slice(&epoch_bytes).unwrap();
        assert_eq!(epoch["ok"], false);
        assert_eq!(epoch["error"]["code"], "supervisor_epoch_unavailable");

        let inventory_bytes =
            request("list_workers", serde_json::json!({})).dispatch(&mut supervisor);
        assert!(inventory_bytes.len() <= MAX_HOST_CONTROL_RESPONSE_BYTES);
        let inventory: Value = serde_json::from_slice(&inventory_bytes).unwrap();
        assert_eq!(inventory["ok"], true);
        assert_eq!(inventory["result"], serde_json::json!([]));
    }

    #[test]
    fn worker_status_failure_is_structured_and_does_not_leak_host_details() {
        let mut supervisor = crate::WorkerSupervisor::new();
        let response_bytes = request(
            "worker_status",
            serde_json::json!({"worker_id": "missing-worker"}),
        )
        .dispatch(&mut supervisor);
        let response: Value = serde_json::from_slice(&response_bytes).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["error"]["code"], "worker_not_found");
        assert!(response.get("pid").is_none());
        assert!(response.get("executable").is_none());
    }
}

#[cfg(test)]
mod lifecycle_v2_tests {
    use super::*;
    use serde_json::json;

    fn raw(version: u64, operation: &str, payload: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": version,
            "request_id": "lifecycle-v2-test",
            "operation": operation,
            "payload": payload
        }))
        .unwrap()
    }

    #[test]
    fn v2_mutations_accept_only_registered_worker_ids_and_v1_stays_read_only() {
        let start = HostControlRequest::parse(&raw(
            HOST_CONTROL_MUTATION_VERSION,
            "start_worker",
            json!({"worker_id":"modbus-instance-1"}),
        ))
        .unwrap();
        assert_eq!(
            start.operation,
            HostControlOperation::StartWorker {
                worker_id: "modbus-instance-1".to_owned()
            }
        );

        let ping_v2 =
            HostControlRequest::parse(&raw(HOST_CONTROL_MUTATION_VERSION, "ping", json!({})))
                .unwrap();
        assert_eq!(ping_v2.version, HOST_CONTROL_MUTATION_VERSION);
        assert_eq!(ping_v2.operation, HostControlOperation::Ping);

        let status_v2 = HostControlRequest::parse(&raw(
            HOST_CONTROL_MUTATION_VERSION,
            "worker_status",
            json!({"worker_id":"modbus-instance-1"}),
        ))
        .unwrap();
        assert_eq!(status_v2.version, HOST_CONTROL_MUTATION_VERSION);
        assert_eq!(
            status_v2.operation,
            HostControlOperation::WorkerStatus {
                worker_id: "modbus-instance-1".to_owned()
            }
        );

        let stop = HostControlRequest::parse(&raw(
            HOST_CONTROL_MUTATION_VERSION,
            "stop_worker",
            json!({"worker_id":"modbus-instance-1"}),
        ))
        .unwrap();
        assert_eq!(
            stop.operation,
            HostControlOperation::StopWorker {
                worker_id: "modbus-instance-1".to_owned()
            }
        );

        assert_eq!(
            HostControlRequest::parse(&raw(
                HOST_CONTROL_VERSION,
                "start_worker",
                json!({"worker_id":"w1"})
            )),
            Err(HostControlError::UnknownOperation)
        );
        assert_eq!(
            HostControlRequest::parse(&raw(
                HOST_CONTROL_MUTATION_VERSION,
                "start_worker",
                json!({"worker_id":"w1","executable":"/tmp/evil"})
            )),
            Err(HostControlError::InvalidPayload)
        );
    }

    #[test]
    fn v2_start_never_accepts_an_executable_from_the_ipc_request() {
        let request = HostControlRequest::parse(&raw(
            HOST_CONTROL_MUTATION_VERSION,
            "start_worker",
            json!({"worker_id":"unregistered-worker"}),
        ))
        .unwrap();
        let mut supervisor = crate::WorkerSupervisor::new();
        let response = request.dispatch_with_registry(&mut supervisor, &WorkerRegistry::empty());
        let response: Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(response["version"], HOST_CONTROL_MUTATION_VERSION);
        assert_eq!(response["ok"], false);
        assert_eq!(response["error"]["code"], "worker_not_registered");
    }
}

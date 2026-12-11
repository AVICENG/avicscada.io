//! Typed, protocol-neutral acquisition dispatch contract.
//!
//! This DTO is the boundary between the Station acquisition scheduler and
//! the Rust Supervisor adapter. It contains only verified scheduler work and
//! correlation fences; it does not perform I/O or publish telemetry.
//! Protocol-specific wire encoding remains the responsibility of C Workers.

use crate::acquisition_scheduler::{
    AcquisitionJob, AcquisitionOperation, AcquisitionTransport, MAX_POINTS_PER_TASK,
};
use crate::ipc::{IpcEnvelope, WorkerScope};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::time::Duration;

pub const MAX_ACQUISITION_DISPATCH_BYTES: usize = 64 * 1024;

/// Immutable protocol endpoint/settings copied from the verified Worker
/// configuration in the active Station Artifact. It contains no credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerReadProfile {
    BacnetIp {
        host: String,
        device_instance: u32,
        timeout_ms: u32,
    },
    ModbusTcp {
        host: String,
        port: u16,
        configured_unit_id: u8,
        timeout_ms: u32,
    },
    ModbusRtu {
        serial_port: String,
        baud_rate: u32,
        parity: char,
        data_bits: u8,
        stop_bits: u8,
        rts_mode: String,
        configured_unit_ids: Vec<u8>,
        timeout_ms: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionDispatchError {
    InvalidStation,
    InvalidGeneration,
    InvalidWorkerId,
    InvalidWorkerEpoch,
    InvalidWorkerSession,
    InvalidTaskId,
    InvalidDriverInstance,
    InvalidDispatchSequence,
    InvalidPointBindings,
    InvalidOperation,
    PayloadTooLarge,
    InvalidEnvelopeScope,
    InvalidEnvelopeIdentity,
    InvalidIpcSequence,
    InvalidTimestamp,
    EnvelopeSerialization,
    WorkerProfileMismatch,
    UnsupportedWorkerTransport,
    InvalidReadReply,
    StaleReadReply,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AcquisitionReadOutcome {
    Result(Value),
    Error(Value),
}

#[derive(Clone, Debug, PartialEq)]
pub struct AcquisitionReadReply {
    /// The original typed dispatch is restored from the Supervisor's
    /// outstanding-message map; the C Worker echoes only correlation_id.
    pub dispatch: AcquisitionDispatch,
    pub worker_message_id: String,
    pub worker_sequence: u64,
    pub outcome: AcquisitionReadOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcquisitionDispatch {
    pub station_id: String,
    pub generation: u64,
    pub worker_id: String,
    pub worker_epoch: u64,
    pub worker_session_id: String,
    pub driver_instance_id: String,
    pub task_id: String,
    pub dispatch_sequence: u64,
    pub transport: AcquisitionTransport,
    pub point_ids: Vec<String>,
    pub operation: AcquisitionOperation,
    pub timeout: Duration,
}

fn valid_id(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn valid_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

impl TryFrom<&AcquisitionJob> for AcquisitionDispatch {
    type Error = AcquisitionDispatchError;

    fn try_from(job: &AcquisitionJob) -> Result<Self, Self::Error> {
        if !valid_id(&job.station_id) {
            return Err(AcquisitionDispatchError::InvalidStation);
        }
        if job.generation == 0 {
            return Err(AcquisitionDispatchError::InvalidGeneration);
        }
        if !valid_uuid(&job.worker_id) {
            return Err(AcquisitionDispatchError::InvalidWorkerId);
        }
        if job.epoch == 0 {
            return Err(AcquisitionDispatchError::InvalidWorkerEpoch);
        }
        if !valid_id(&job.worker_session_id) {
            return Err(AcquisitionDispatchError::InvalidWorkerSession);
        }
        if !valid_id(&job.driver_instance_id) {
            return Err(AcquisitionDispatchError::InvalidDriverInstance);
        }
        if !valid_id(&job.task_id) {
            return Err(AcquisitionDispatchError::InvalidTaskId);
        }
        if job.dispatch_sequence == 0 {
            return Err(AcquisitionDispatchError::InvalidDispatchSequence);
        }
        if job.point_ids.is_empty()
            || job.point_ids.len() > MAX_POINTS_PER_TASK
            || job.point_ids.iter().any(|point| !valid_id(point))
        {
            return Err(AcquisitionDispatchError::InvalidPointBindings);
        }

        let operation_valid = match (&job.transport, &job.operation) {
            (
                AcquisitionTransport::ModbusTcp | AcquisitionTransport::ModbusRtu,
                AcquisitionOperation::ModbusRead {
                    unit_id,
                    function,
                    address,
                    count,
                },
            ) => {
                (1..=247).contains(unit_id)
                    && (1..=4).contains(function)
                    && *count > 0
                    && if *function <= 2 {
                        *count <= 2_000
                    } else {
                        *count <= 125
                    }
                    && u32::from(*address) + u32::from(*count) <= 65_536
            }
            (
                AcquisitionTransport::BacnetIp | AcquisitionTransport::BacnetMstp,
                AcquisitionOperation::BacnetReadProperty {
                    device_instance,
                    object_type,
                    object_instance,
                    ..
                },
            ) => {
                *device_instance <= 4_194_303
                    && *object_type <= 1_023
                    && *object_instance <= 4_194_303
            }
            _ => false,
        };
        if !operation_valid {
            return Err(AcquisitionDispatchError::InvalidOperation);
        }

        let dispatch = Self {
            station_id: job.station_id.clone(),
            generation: job.generation,
            worker_id: job.worker_id.clone(),
            worker_epoch: job.epoch,
            worker_session_id: job.worker_session_id.clone(),
            driver_instance_id: job.driver_instance_id.clone(),
            task_id: job.task_id.clone(),
            dispatch_sequence: job.dispatch_sequence,
            transport: job.transport,
            point_ids: job.point_ids.clone(),
            operation: job.operation.clone(),
            timeout: job.timeout,
        };
        let encoded = serde_json::to_vec(&dispatch.to_payload())
            .map_err(|_| AcquisitionDispatchError::PayloadTooLarge)?;
        if encoded.len() > MAX_ACQUISITION_DISPATCH_BYTES {
            return Err(AcquisitionDispatchError::PayloadTooLarge);
        }
        Ok(dispatch)
    }
}

impl AcquisitionDispatch {
    /// Encode the typed read as the existing strict avic.driver.ipc v1
    /// request frame. Scope is taken from the verified Supervisor launch
    /// descriptor; message UUID and UTC timestamp are supplied by the host.
    /// Sequence 1 is reserved for the Supervisor's initialize handshake.
    pub fn encode_ipc_read_request(
        &self,
        scope: &WorkerScope,
        profile: &WorkerReadProfile,
        message_id: &str,
        ipc_sequence: u64,
        sent_at_utc: &str,
    ) -> Result<Vec<u8>, AcquisitionDispatchError> {
        scope
            .validate()
            .map_err(|_| AcquisitionDispatchError::InvalidEnvelopeScope)?;
        if scope.station_id != self.station_id
            || scope.driver_instance_id != self.driver_instance_id
            || scope.worker_id != self.worker_id
        {
            return Err(AcquisitionDispatchError::InvalidEnvelopeScope);
        }
        if !valid_uuid(message_id) {
            return Err(AcquisitionDispatchError::InvalidEnvelopeIdentity);
        }
        if ipc_sequence < 2 {
            return Err(AcquisitionDispatchError::InvalidIpcSequence);
        }
        let envelope = json!({
            "contract": "avic.driver.ipc",
            "version": 1,
            "message_id": message_id,
            "kind": "read",
            "installation_id": scope.installation_id,
            "project_id": scope.project_id,
            "station_id": scope.station_id,
            "driver_instance_id": scope.driver_instance_id,
            "worker_id": scope.worker_id,
            "generation": self.worker_epoch,
            "sequence": ipc_sequence,
            "sent_at": sent_at_utc,
            "correlation_id": null,
            "payload": self.worker_read_payload(profile)?
        });
        let bytes = serde_json::to_vec(&envelope)
            .map_err(|_| AcquisitionDispatchError::EnvelopeSerialization)?;
        if bytes.len() > MAX_ACQUISITION_DISPATCH_BYTES {
            return Err(AcquisitionDispatchError::PayloadTooLarge);
        }
        let parsed =
            IpcEnvelope::parse(&bytes).map_err(|_| AcquisitionDispatchError::InvalidTimestamp)?;
        parsed
            .validate_outbound_request(scope, self.worker_epoch, ipc_sequence - 1)
            .map_err(|_| AcquisitionDispatchError::InvalidEnvelopeIdentity)?;
        Ok(bytes)
    }

    /// Translate the neutral operation into the exact read payload accepted
    /// by the implemented C Worker executable. Profile data must come from
    /// the active verified Artifact/Worker configuration.
    pub fn worker_read_payload(
        &self,
        profile: &WorkerReadProfile,
    ) -> Result<Value, AcquisitionDispatchError> {
        match (&self.transport, &self.operation, profile) {
            (
                AcquisitionTransport::BacnetIp,
                AcquisitionOperation::BacnetReadProperty {
                    device_instance,
                    object_type,
                    object_instance,
                    property_id,
                    array_index,
                },
                WorkerReadProfile::BacnetIp {
                    host,
                    device_instance: configured_device,
                    timeout_ms,
                },
            ) => {
                if !valid_id(host)
                    || *configured_device != *device_instance
                    || *timeout_ms < 100
                    || *timeout_ms > 30_000
                    || self.timeout < Duration::from_millis(u64::from(*timeout_ms))
                {
                    return Err(AcquisitionDispatchError::WorkerProfileMismatch);
                }
                Ok(json!({
                    "host": host,
                    "device_instance": device_instance,
                    "object_type": object_type,
                    "object_instance": object_instance,
                    "property_id": property_id,
                    "array_index": array_index.unwrap_or(u32::MAX),
                    "timeout_ms": timeout_ms
                }))
            }
            (
                AcquisitionTransport::ModbusTcp,
                AcquisitionOperation::ModbusRead {
                    unit_id,
                    function,
                    address,
                    count,
                },
                WorkerReadProfile::ModbusTcp {
                    host,
                    port,
                    configured_unit_id,
                    timeout_ms,
                },
            ) => {
                if !valid_id(host)
                    || *port == 0
                    || *configured_unit_id != *unit_id
                    || *timeout_ms < 100
                    || *timeout_ms > 10_000
                    || self.timeout < Duration::from_millis(u64::from(*timeout_ms))
                {
                    return Err(AcquisitionDispatchError::WorkerProfileMismatch);
                }
                Ok(json!({
                    "protocol": "modbus-tcp",
                    "host": host,
                    "port": port,
                    "unit_id": unit_id,
                    "function": function,
                    "address": address,
                    "count": count,
                    "timeout_ms": timeout_ms
                }))
            }
            (
                AcquisitionTransport::ModbusRtu,
                AcquisitionOperation::ModbusRead {
                    unit_id,
                    function,
                    address,
                    count,
                },
                WorkerReadProfile::ModbusRtu {
                    serial_port,
                    baud_rate,
                    parity,
                    data_bits,
                    stop_bits,
                    rts_mode,
                    configured_unit_ids,
                    timeout_ms,
                },
            ) => {
                if !valid_id(serial_port)
                    || !matches!(
                        *baud_rate,
                        1200 | 2400 | 4800 | 9600 | 19200 | 38400 | 57600 | 115200
                    )
                    || !matches!(*parity, 'N' | 'E' | 'O')
                    || !(5..=8).contains(data_bits)
                    || !matches!(*stop_bits, 1 | 2)
                    || !matches!(rts_mode.as_str(), "none" | "up" | "down")
                    || configured_unit_ids.is_empty()
                    || configured_unit_ids.len() > 247
                    || configured_unit_ids.iter().any(|id| !(1..=247).contains(id))
                    || configured_unit_ids
                        .iter()
                        .copied()
                        .collect::<BTreeSet<_>>()
                        .len()
                        != configured_unit_ids.len()
                    || configured_unit_ids
                        .iter()
                        .filter(|id| **id == *unit_id)
                        .count()
                        != 1
                    || *timeout_ms < 100
                    || *timeout_ms > 10_000
                    || self.timeout < Duration::from_millis(u64::from(*timeout_ms))
                {
                    return Err(AcquisitionDispatchError::WorkerProfileMismatch);
                }
                Ok(json!({
                    "protocol": "modbus-rtu",
                    "serial_port": serial_port,
                    "baud_rate": baud_rate,
                    "parity": parity.to_string(),
                    "data_bits": data_bits,
                    "stop_bits": stop_bits,
                    "rts_mode": rts_mode,
                    "unit_id": unit_id,
                    "function": function,
                    "address": address,
                    "count": count,
                    "timeout_ms": timeout_ms
                }))
            }
            // MS/TP has codec primitives only; its executable remains fail-closed.
            _ => Err(AcquisitionDispatchError::UnsupportedWorkerTransport),
        }
    }

    /// Validate a correlated C Worker read completion. The caller must
    /// retrieve the dispatch from its outstanding-message map using
    /// request_message_id before calling this method. Data Plane telemetry
    /// remains the authoritative Point update; this reply only completes the
    /// request/timeout lifecycle.
    pub fn validate_read_reply(
        &self,
        body: &[u8],
        scope: &WorkerScope,
        request_message_id: &str,
        expected_worker_epoch: u64,
        previous_worker_sequence: u64,
    ) -> Result<AcquisitionReadReply, AcquisitionDispatchError> {
        if !valid_uuid(request_message_id)
            || self.worker_epoch != expected_worker_epoch
            || self.station_id != scope.station_id
            || self.driver_instance_id != scope.driver_instance_id
            || self.worker_id != scope.worker_id
        {
            return Err(AcquisitionDispatchError::StaleReadReply);
        }
        let envelope =
            IpcEnvelope::parse(body).map_err(|_| AcquisitionDispatchError::InvalidReadReply)?;
        envelope
            .validate_scope(scope)
            .map_err(|_| AcquisitionDispatchError::StaleReadReply)?;
        envelope
            .validate_fence(expected_worker_epoch, previous_worker_sequence)
            .map_err(|_| AcquisitionDispatchError::StaleReadReply)?;
        let mut outstanding = BTreeSet::new();
        outstanding.insert(request_message_id.to_owned());
        envelope
            .validate_inbound_correlation(&outstanding)
            .map_err(|_| AcquisitionDispatchError::StaleReadReply)?;
        let outcome = match envelope.kind.as_str() {
            "read_result" => AcquisitionReadOutcome::Result(envelope.payload),
            "read_error" => AcquisitionReadOutcome::Error(envelope.payload),
            _ => return Err(AcquisitionDispatchError::InvalidReadReply),
        };
        Ok(AcquisitionReadReply {
            dispatch: self.clone(),
            worker_message_id: envelope.message_id,
            worker_sequence: envelope.sequence,
            outcome,
        })
    }

    /// Stable, protocol-neutral payload to embed in an avic.driver.ipc v1
    /// envelope with kind="read". The envelope's installation/project scope,
    /// message UUID and UTC timestamp must come from the trusted host adapter.
    pub fn to_payload(&self) -> Value {
        let transport = match self.transport {
            AcquisitionTransport::BacnetIp => "bacnet_ip",
            AcquisitionTransport::BacnetMstp => "bacnet_mstp",
            AcquisitionTransport::ModbusTcp => "modbus_tcp",
            AcquisitionTransport::ModbusRtu => "modbus_rtu",
        };
        let operation = match &self.operation {
            AcquisitionOperation::ModbusRead {
                unit_id,
                function,
                address,
                count,
            } => json!({
                "type": "modbus_read",
                "unit_id": unit_id,
                "function": function,
                "address": address,
                "count": count
            }),
            AcquisitionOperation::BacnetReadProperty {
                device_instance,
                object_type,
                object_instance,
                property_id,
                array_index,
            } => json!({
                "type": "bacnet_read_property",
                "device_instance": device_instance,
                "object_type": object_type,
                "object_instance": object_instance,
                "property_id": property_id,
                "array_index": array_index
            }),
        };
        json!({
            "schema": "avic.acquisition.dispatch",
            "version": 1,
            "station_id": self.station_id,
            "generation": self.generation,
            "worker_id": self.worker_id,
            "worker_epoch": self.worker_epoch,
            "worker_session_id": self.worker_session_id,
            "driver_instance_id": self.driver_instance_id,
            "task_id": self.task_id,
            "dispatch_sequence": self.dispatch_sequence,
            "transport": transport,
            "point_ids": self.point_ids,
            "operation": operation
        })
    }

    /// The correlation tuple is intentionally explicit and stable across
    /// serialization; adapters must compare every member on completion.
    pub fn correlation_key(&self) -> (&str, u64, &str, u64, &str, &str, u64) {
        (
            &self.station_id,
            self.generation,
            &self.worker_id,
            self.worker_epoch,
            &self.worker_session_id,
            &self.task_id,
            self.dispatch_sequence,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn job(transport: AcquisitionTransport, operation: AcquisitionOperation) -> AcquisitionJob {
        AcquisitionJob {
            station_id: "station-1".into(),
            generation: 9,
            epoch: 4,
            task_id: "task-ahu-1".into(),
            worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
            driver_instance_id: "driver-1".into(),
            worker_session_id: "session-4".into(),
            transport,
            point_ids: vec!["point-supply-temp".into()],
            operation,
            dispatch_sequence: 12,
            timeout: Duration::from_secs(2),
            deadline: Instant::now() + Duration::from_secs(2),
        }
    }

    #[test]
    fn converts_modbus_tcp_and_rtu_jobs_to_the_same_typed_contract() {
        let operation = AcquisitionOperation::ModbusRead {
            unit_id: 1,
            function: 3,
            address: 100,
            count: 2,
        };
        for transport in [
            AcquisitionTransport::ModbusTcp,
            AcquisitionTransport::ModbusRtu,
        ] {
            let dispatch =
                AcquisitionDispatch::try_from(&job(transport, operation.clone())).unwrap();
            assert_eq!(dispatch.to_payload()["schema"], "avic.acquisition.dispatch");
            assert_eq!(dispatch.to_payload()["operation"]["type"], "modbus_read");
            assert_eq!(dispatch.to_payload()["dispatch_sequence"], 12);
            assert_eq!(dispatch.correlation_key().1, 9);
        }
    }

    #[test]
    fn converts_bacnet_ip_and_mstp_jobs_to_the_same_typed_contract() {
        let operation = AcquisitionOperation::BacnetReadProperty {
            device_instance: 1001,
            object_type: 0,
            object_instance: 2,
            property_id: 85,
            array_index: None,
        };
        for transport in [
            AcquisitionTransport::BacnetIp,
            AcquisitionTransport::BacnetMstp,
        ] {
            let dispatch =
                AcquisitionDispatch::try_from(&job(transport, operation.clone())).unwrap();
            assert_eq!(
                dispatch.to_payload()["operation"]["type"],
                "bacnet_read_property"
            );
            assert_eq!(
                dispatch.to_payload()["transport"],
                match transport {
                    AcquisitionTransport::BacnetIp => "bacnet_ip",
                    _ => "bacnet_mstp",
                }
            );
        }
    }

    #[test]
    fn rejects_invalid_worker_identity_generation_and_operation_mismatch() {
        let mut item = job(
            AcquisitionTransport::ModbusTcp,
            AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 0,
                count: 1,
            },
        );
        item.worker_id = "worker-not-uuid".into();
        assert_eq!(
            AcquisitionDispatch::try_from(&item),
            Err(AcquisitionDispatchError::InvalidWorkerId)
        );
        item.worker_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into();
        item.generation = 0;
        assert_eq!(
            AcquisitionDispatch::try_from(&item),
            Err(AcquisitionDispatchError::InvalidGeneration)
        );
        item.generation = 9;
        item.transport = AcquisitionTransport::BacnetIp;
        assert_eq!(
            AcquisitionDispatch::try_from(&item),
            Err(AcquisitionDispatchError::InvalidOperation)
        );
    }

    #[test]
    fn encodes_strict_ipc_read_request_from_trusted_worker_scope() {
        let job = job(
            AcquisitionTransport::ModbusTcp,
            AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 100,
                count: 2,
            },
        );
        let dispatch = AcquisitionDispatch::try_from(&job).unwrap();
        let scope = WorkerScope {
            installation_id: "install-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "driver-1".into(),
            worker_id: job.worker_id.clone(),
        };
        let bytes = dispatch
            .encode_ipc_read_request(
                &scope,
                &WorkerReadProfile::ModbusTcp {
                    host: "10.10.10.2".into(),
                    port: 502,
                    configured_unit_id: 1,
                    timeout_ms: 2000,
                },
                "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6",
                2,
                "2026-12-07T12:00:00.000Z",
            )
            .unwrap();
        let envelope = IpcEnvelope::parse(&bytes).unwrap();
        assert_eq!(envelope.kind, "read");
        assert_eq!(envelope.generation, 9);
        assert_eq!(envelope.sequence, 2);
        assert_eq!(envelope.payload["protocol"], "modbus-tcp");
        assert_eq!(envelope.payload["function"], 3);
        assert_eq!(envelope.payload["address"], 100);
        assert_eq!(envelope.payload["count"], 2);
        assert_eq!(envelope.payload["timeout_ms"], 2000);
    }

    #[test]
    fn emits_exact_modbus_rtu_read_fields_required_by_worker() {
        let job = job(
            AcquisitionTransport::ModbusRtu,
            AcquisitionOperation::ModbusRead {
                unit_id: 7,
                function: 4,
                address: 12,
                count: 3,
            },
        );
        let dispatch = AcquisitionDispatch::try_from(&job).unwrap();
        let payload = dispatch
            .worker_read_payload(&WorkerReadProfile::ModbusRtu {
                serial_port: "COM10".into(),
                baud_rate: 19200,
                parity: 'E',
                data_bits: 8,
                stop_bits: 1,
                rts_mode: "none".into(),
                configured_unit_ids: vec![7, 8],
                timeout_ms: 1500,
            })
            .unwrap();
        assert_eq!(payload["protocol"], "modbus-rtu");
        assert_eq!(payload["serial_port"], "COM10");
        assert_eq!(payload["baud_rate"], 19200);
        assert_eq!(payload["parity"], "E");
        assert_eq!(payload["unit_id"], 7);
        assert_eq!(payload["function"], 4);
        assert_eq!(payload["timeout_ms"], 1500);
        assert!(payload.get("operation").is_none());
    }

    #[test]
    fn emits_exact_bacnet_ip_read_property_fields_required_by_worker() {
        let job = job(
            AcquisitionTransport::BacnetIp,
            AcquisitionOperation::BacnetReadProperty {
                device_instance: 1001,
                object_type: 0,
                object_instance: 2,
                property_id: 85,
                array_index: None,
            },
        );
        let dispatch = AcquisitionDispatch::try_from(&job).unwrap();
        let payload = dispatch
            .worker_read_payload(&WorkerReadProfile::BacnetIp {
                host: "10.10.10.2".into(),
                device_instance: 1001,
                timeout_ms: 2000,
            })
            .unwrap();
        assert_eq!(payload["host"], "10.10.10.2");
        assert_eq!(payload["device_instance"], 1001);
        assert_eq!(payload["object_type"], 0);
        assert_eq!(payload["object_instance"], 2);
        assert_eq!(payload["property_id"], 85);
        assert_eq!(payload["timeout_ms"], 2000);
        assert!(payload.get("transport").is_none());
        assert!(payload.get("operation").is_none());
    }

    #[test]
    fn rejects_worker_profile_transport_mismatch_and_unavailable_mstp() {
        let modbus = job(
            AcquisitionTransport::ModbusTcp,
            AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 0,
                count: 1,
            },
        );
        let dispatch = AcquisitionDispatch::try_from(&modbus).unwrap();
        assert_eq!(
            dispatch.worker_read_payload(&WorkerReadProfile::ModbusRtu {
                serial_port: "COM4".into(),
                baud_rate: 9600,
                parity: 'N',
                data_bits: 8,
                stop_bits: 1,
                rts_mode: "none".into(),
                configured_unit_ids: vec![1],
                timeout_ms: 2000,
            }),
            Err(AcquisitionDispatchError::UnsupportedWorkerTransport)
        );
        let mstp = job(
            AcquisitionTransport::BacnetMstp,
            AcquisitionOperation::BacnetReadProperty {
                device_instance: 1001,
                object_type: 0,
                object_instance: 2,
                property_id: 85,
                array_index: None,
            },
        );
        let dispatch = AcquisitionDispatch::try_from(&mstp).unwrap();
        assert_eq!(
            dispatch.worker_read_payload(&WorkerReadProfile::BacnetIp {
                host: "10.10.10.2".into(),
                device_instance: 1001,
                timeout_ms: 2000,
            }),
            Err(AcquisitionDispatchError::UnsupportedWorkerTransport)
        );
    }

    #[test]
    fn validates_correlated_read_result_and_preserves_dispatch_identity() {
        let task = job(
            AcquisitionTransport::ModbusTcp,
            AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 100,
                count: 2,
            },
        );
        let dispatch = AcquisitionDispatch::try_from(&task).unwrap();
        let scope = WorkerScope {
            installation_id: "install-1".into(),
            project_id: "project-1".into(),
            station_id: task.station_id.clone(),
            driver_instance_id: task.driver_instance_id.clone(),
            worker_id: task.worker_id.clone(),
        };
        let request_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6";
        let response = json!({
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7",
            "kind": "read_result", "installation_id": "install-1",
            "project_id": "project-1", "station_id": "station-1",
            "driver_instance_id": "driver-1",
            "worker_id": task.worker_id, "generation": 4, "sequence": 8,
            "sent_at": "2026-12-07T12:00:01Z",
            "correlation_id": request_id,
            "payload": {"transport_ok": true, "result": {"values": [21, 22]}}
        });
        let reply = dispatch
            .validate_read_reply(
                &serde_json::to_vec(&response).unwrap(),
                &scope,
                request_id,
                4,
                7,
            )
            .unwrap();
        assert_eq!(reply.dispatch.task_id, "task-ahu-1");
        assert_eq!(reply.dispatch.dispatch_sequence, 12);
        assert_eq!(reply.worker_sequence, 8);
        assert!(matches!(reply.outcome, AcquisitionReadOutcome::Result(_)));
    }

    #[test]
    fn rejects_stale_generation_wrong_correlation_and_non_read_response() {
        let task = job(
            AcquisitionTransport::ModbusTcp,
            AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 100,
                count: 2,
            },
        );
        let dispatch = AcquisitionDispatch::try_from(&task).unwrap();
        let scope = WorkerScope {
            installation_id: "install-1".into(),
            project_id: "project-1".into(),
            station_id: task.station_id.clone(),
            driver_instance_id: task.driver_instance_id.clone(),
            worker_id: task.worker_id.clone(),
        };
        let request_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6";
        let base = json!({
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d7",
            "kind": "read_error", "installation_id": "install-1",
            "project_id": "project-1", "station_id": "station-1",
            "driver_instance_id": "driver-1", "worker_id": task.worker_id,
            "generation": 4, "sequence": 8, "sent_at": "2026-12-07T12:00:01Z",
            "correlation_id": request_id, "payload": {"code": "TIMEOUT"}
        });
        let mut stale = base.clone();
        // Station generation (9) is not Worker process epoch (4).
        stale["generation"] = json!(9);
        assert_eq!(
            dispatch.validate_read_reply(
                &serde_json::to_vec(&stale).unwrap(),
                &scope,
                request_id,
                4,
                7
            ),
            Err(AcquisitionDispatchError::StaleReadReply)
        );
        let mut wrong_correlation = base.clone();
        wrong_correlation["correlation_id"] = json!("f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d8");
        assert_eq!(
            dispatch.validate_read_reply(
                &serde_json::to_vec(&wrong_correlation).unwrap(),
                &scope,
                request_id,
                4,
                7
            ),
            Err(AcquisitionDispatchError::StaleReadReply)
        );
        let mut wrong_kind = base;
        wrong_kind["kind"] = json!("status");
        assert_eq!(
            dispatch.validate_read_reply(
                &serde_json::to_vec(&wrong_kind).unwrap(),
                &scope,
                request_id,
                4,
                7
            ),
            Err(AcquisitionDispatchError::InvalidReadReply)
        );
    }

    #[test]
    fn rejects_scope_mismatch_and_reserved_initialize_sequence() {
        let job = job(
            AcquisitionTransport::ModbusTcp,
            AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 100,
                count: 2,
            },
        );
        let dispatch = AcquisitionDispatch::try_from(&job).unwrap();
        let mut scope = WorkerScope {
            installation_id: "install-1".into(),
            project_id: "project-1".into(),
            station_id: "wrong-station".into(),
            driver_instance_id: "driver-1".into(),
            worker_id: job.worker_id.clone(),
        };
        assert_eq!(
            dispatch.encode_ipc_read_request(
                &scope,
                &WorkerReadProfile::ModbusTcp {
                    host: "10.10.10.2".into(),
                    port: 502,
                    configured_unit_id: 1,
                    timeout_ms: 2000,
                },
                "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6",
                2,
                "2026-12-07T12:00:00Z",
            ),
            Err(AcquisitionDispatchError::InvalidEnvelopeScope)
        );
        scope.station_id = "station-1".into();
        let encoded = dispatch
            .encode_ipc_read_request(
                &scope,
                &WorkerReadProfile::ModbusTcp {
                    host: "10.10.10.2".into(),
                    port: 502,
                    configured_unit_id: 1,
                    timeout_ms: 2000,
                },
                "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6",
                2,
                "2026-12-07T12:00:00Z",
            )
            .unwrap();
        let encoded_envelope = IpcEnvelope::parse(&encoded).unwrap();
        assert_eq!(encoded_envelope.generation, 4);
        assert_ne!(encoded_envelope.generation, dispatch.generation);
        assert_eq!(encoded_envelope.sequence, 2);
        assert_eq!(
            dispatch.encode_ipc_read_request(
                &scope,
                &WorkerReadProfile::ModbusTcp {
                    host: "10.10.10.2".into(),
                    port: 502,
                    configured_unit_id: 1,
                    timeout_ms: 2000,
                },
                "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d6",
                1,
                "2026-12-07T12:00:00Z",
            ),
            Err(AcquisitionDispatchError::InvalidIpcSequence)
        );
    }

    #[test]
    fn rejects_empty_or_oversized_point_binding_lists() {
        let mut item = job(
            AcquisitionTransport::ModbusTcp,
            AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 0,
                count: 1,
            },
        );
        item.point_ids.clear();
        assert_eq!(
            AcquisitionDispatch::try_from(&item),
            Err(AcquisitionDispatchError::InvalidPointBindings)
        );
    }
}

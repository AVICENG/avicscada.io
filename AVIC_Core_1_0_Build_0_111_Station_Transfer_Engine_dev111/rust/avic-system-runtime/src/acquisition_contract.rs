//! Versioned, read-only acquisition request/result semantics.
//!
//! This module defines strict message schemas and cross-message validation.
//! It does not open IPC endpoints, dispatch jobs, own Worker processes, or
//! publish Point values. Runtime-owned dispatch and authenticated ingress are
//! separate implementation layers.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

pub const ACQUISITION_CONTRACT_ID: &str = "avic.worker.acquisition";
pub const ACQUISITION_CONTRACT_MAJOR: u16 = 1;
pub const ACQUISITION_CONTRACT_MINOR: u16 = 0;
pub const ACQUISITION_MAX_BINDINGS: usize = 4_096;
pub const ACQUISITION_MAX_RESULTS: usize = 4_096;
pub const ACQUISITION_MAX_MESSAGE_BYTES: usize = 1_048_576;
pub const ACQUISITION_MAX_TIMEOUT_MS: u32 = 60_000;

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && value.bytes().all(|byte| byte.is_ascii_graphic())
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AcquisitionTransport {
    BacnetIp,
    BacnetMstp,
    ModbusTcp,
    ModbusRtu,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AcquisitionOperation {
    ModbusRead {
        unit_id: u8,
        function: u8,
        address: u16,
        count: u16,
    },
    BacnetReadProperty {
        device_instance: u32,
        object_type: u16,
        object_instance: u32,
        property_id: u32,
        array_index: Option<u32>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AcquisitionPointBinding {
    pub point_id: String,
    /// Index in the decoded protocol operation result, not a byte offset.
    pub value_index: u16,
    /// Versioned driver-defined decoder identifier, e.g. "modbus.uint16".
    pub value_encoding: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AcquisitionReadRequest {
    pub contract: String,
    pub major_version: u16,
    pub minor_version: u16,
    pub station_id: String,
    pub artifact_id: String,
    pub generation: u64,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub worker_epoch: u64,
    pub worker_session_id: String,
    pub task_id: String,
    pub dispatch_sequence: u64,
    pub correlation_id: u64,
    pub transport: AcquisitionTransport,
    pub operation: AcquisitionOperation,
    pub point_bindings: Vec<AcquisitionPointBinding>,
    pub issued_at_ns: u64,
    pub deadline_ns: u64,
    pub timeout_ms: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AcquisitionOutcome {
    Success,
    Partial,
    ProtocolError,
    Timeout,
    Unsupported,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AcquisitionQuality {
    Good,
    Uncertain,
    Bad,
    CommLost,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AcquisitionProtocolStatus {
    ResponseReceived,
    ProtocolError,
    Timeout,
    Abort,
    Reject,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AcquisitionDispatchRejectCode {
    WorkerNotReady,
    StaleGeneration,
    StaleSession,
    QueueFull,
    UnsupportedOperation,
    DeadlineExpired,
    InvalidBinding,
    Internal,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AcquisitionDispatchReceipt {
    pub contract: String,
    pub major_version: u16,
    pub minor_version: u16,
    pub station_id: String,
    pub artifact_id: String,
    pub generation: u64,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub worker_epoch: u64,
    pub worker_session_id: String,
    pub task_id: String,
    pub dispatch_sequence: u64,
    pub correlation_id: u64,
    pub accepted_at_ns: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AcquisitionProtocolResponse {
    pub contract: String,
    pub major_version: u16,
    pub minor_version: u16,
    pub station_id: String,
    pub artifact_id: String,
    pub generation: u64,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub worker_epoch: u64,
    pub worker_session_id: String,
    pub task_id: String,
    pub dispatch_sequence: u64,
    pub correlation_id: u64,
    pub status: AcquisitionProtocolStatus,
    pub received_at_ns: u64,
    pub protocol_error_code: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AcquisitionDispatchNack {
    pub contract: String,
    pub major_version: u16,
    pub minor_version: u16,
    pub station_id: String,
    pub artifact_id: String,
    pub generation: u64,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub worker_epoch: u64,
    pub worker_session_id: String,
    pub task_id: String,
    pub dispatch_sequence: u64,
    pub correlation_id: u64,
    pub rejected_at_ns: u64,
    pub reject_code: AcquisitionDispatchRejectCode,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AcquisitionPointResult {
    pub point_id: String,
    pub value: Value,
    pub quality: AcquisitionQuality,
    pub source_timestamp_ns: Option<u64>,
    pub status_code: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AcquisitionReadResult {
    pub contract: String,
    pub major_version: u16,
    pub minor_version: u16,
    pub station_id: String,
    pub artifact_id: String,
    pub generation: u64,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub worker_epoch: u64,
    pub worker_session_id: String,
    pub task_id: String,
    pub dispatch_sequence: u64,
    pub correlation_id: u64,
    pub outcome: AcquisitionOutcome,
    pub completed_at_ns: u64,
    pub results: Vec<AcquisitionPointResult>,
    pub diagnostic_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionContractError {
    InvalidContract,
    UnsupportedVersion,
    InvalidIdentity,
    InvalidGenerationOrSequence,
    InvalidDeadline,
    InvalidTimeout,
    OperationTransportMismatch,
    InvalidOperation,
    InvalidBindings,
    DuplicateBinding,
    TooManyBindings,
    MessageTooLarge,
    InvalidResult,
    ResultIdentityMismatch,
    UnknownResultPoint,
    DuplicateResultPoint,
    InconsistentOutcome,
    InvalidTimestamp,
    InvalidEncoding,
}

pub fn encode_read_request(
    request: &AcquisitionReadRequest,
) -> Result<Vec<u8>, AcquisitionContractError> {
    request.validate()?;
    let bytes =
        serde_json::to_vec(request).map_err(|_| AcquisitionContractError::InvalidEncoding)?;
    if bytes.len() > ACQUISITION_MAX_MESSAGE_BYTES {
        return Err(AcquisitionContractError::MessageTooLarge);
    }
    Ok(bytes)
}

pub fn decode_read_request(
    bytes: &[u8],
) -> Result<AcquisitionReadRequest, AcquisitionContractError> {
    if bytes.len() > ACQUISITION_MAX_MESSAGE_BYTES {
        return Err(AcquisitionContractError::MessageTooLarge);
    }
    let request: AcquisitionReadRequest =
        serde_json::from_slice(bytes).map_err(|_| AcquisitionContractError::InvalidEncoding)?;
    request.validate()?;
    Ok(request)
}

pub fn encode_read_result(
    result: &AcquisitionReadResult,
    request: &AcquisitionReadRequest,
) -> Result<Vec<u8>, AcquisitionContractError> {
    result.validate_for(request)?;
    let bytes =
        serde_json::to_vec(result).map_err(|_| AcquisitionContractError::InvalidEncoding)?;
    if bytes.len() > ACQUISITION_MAX_MESSAGE_BYTES {
        return Err(AcquisitionContractError::MessageTooLarge);
    }
    Ok(bytes)
}

pub fn decode_read_result(
    bytes: &[u8],
    request: &AcquisitionReadRequest,
) -> Result<AcquisitionReadResult, AcquisitionContractError> {
    if bytes.len() > ACQUISITION_MAX_MESSAGE_BYTES {
        return Err(AcquisitionContractError::MessageTooLarge);
    }
    let result: AcquisitionReadResult =
        serde_json::from_slice(bytes).map_err(|_| AcquisitionContractError::InvalidEncoding)?;
    result.validate_for(request)?;
    Ok(result)
}

impl AcquisitionReadRequest {
    pub fn validate(&self) -> Result<(), AcquisitionContractError> {
        if self.contract != ACQUISITION_CONTRACT_ID {
            return Err(AcquisitionContractError::InvalidContract);
        }
        if self.major_version != ACQUISITION_CONTRACT_MAJOR
            || self.minor_version > ACQUISITION_CONTRACT_MINOR
        {
            return Err(AcquisitionContractError::UnsupportedVersion);
        }
        if ![
            self.station_id.as_str(),
            self.artifact_id.as_str(),
            self.worker_id.as_str(),
            self.driver_instance_id.as_str(),
            self.worker_session_id.as_str(),
            self.task_id.as_str(),
        ]
        .into_iter()
        .all(valid_id)
        {
            return Err(AcquisitionContractError::InvalidIdentity);
        }
        if self.generation == 0
            || self.worker_epoch == 0
            || self.dispatch_sequence == 0
            || self.correlation_id == 0
        {
            return Err(AcquisitionContractError::InvalidGenerationOrSequence);
        }
        if self.issued_at_ns == 0 || self.deadline_ns <= self.issued_at_ns {
            return Err(AcquisitionContractError::InvalidDeadline);
        }
        if self.timeout_ms == 0
            || self.timeout_ms > ACQUISITION_MAX_TIMEOUT_MS
            || u64::from(self.timeout_ms).saturating_mul(1_000_000)
                > self.deadline_ns.saturating_sub(self.issued_at_ns)
        {
            return Err(AcquisitionContractError::InvalidTimeout);
        }
        match (&self.transport, &self.operation) {
            (
                AcquisitionTransport::ModbusTcp | AcquisitionTransport::ModbusRtu,
                AcquisitionOperation::ModbusRead {
                    unit_id,
                    function,
                    address,
                    count,
                },
            ) => {
                if !(1..=247).contains(unit_id)
                    || !(1..=4).contains(function)
                    || *count == 0
                    || (*function <= 2 && *count > 2_000)
                    || (*function >= 3 && *count > 125)
                    || u32::from(*address) + u32::from(*count) > 65_536
                {
                    return Err(AcquisitionContractError::InvalidOperation);
                }
            }
            (
                AcquisitionTransport::BacnetIp | AcquisitionTransport::BacnetMstp,
                AcquisitionOperation::BacnetReadProperty {
                    device_instance,
                    object_type,
                    object_instance,
                    property_id: _,
                    array_index: _,
                },
            ) => {
                if *device_instance > 4_194_303
                    || *object_type > 1_023
                    || *object_instance > 4_194_303
                {
                    return Err(AcquisitionContractError::InvalidOperation);
                }
            }
            _ => return Err(AcquisitionContractError::OperationTransportMismatch),
        }
        if self.point_bindings.is_empty() {
            return Err(AcquisitionContractError::InvalidBindings);
        }
        if self.point_bindings.len() > ACQUISITION_MAX_BINDINGS {
            return Err(AcquisitionContractError::TooManyBindings);
        }
        let mut point_ids = BTreeSet::new();
        let mut value_indices = BTreeSet::new();
        for binding in &self.point_bindings {
            if !valid_id(&binding.point_id) || !valid_id(&binding.value_encoding) {
                return Err(AcquisitionContractError::InvalidBindings);
            }
            if !point_ids.insert(binding.point_id.as_str())
                || !value_indices.insert(binding.value_index)
            {
                return Err(AcquisitionContractError::DuplicateBinding);
            }
            match &self.operation {
                AcquisitionOperation::ModbusRead { count, .. } if binding.value_index >= *count => {
                    return Err(AcquisitionContractError::InvalidBindings);
                }
                AcquisitionOperation::BacnetReadProperty { .. } if binding.value_index != 0 => {
                    return Err(AcquisitionContractError::InvalidBindings);
                }
                _ => {}
            }
        }
        let encoded =
            serde_json::to_vec(self).map_err(|_| AcquisitionContractError::InvalidEncoding)?;
        if encoded.len() > ACQUISITION_MAX_MESSAGE_BYTES {
            return Err(AcquisitionContractError::MessageTooLarge);
        }
        Ok(())
    }
}

fn validate_common_identity(
    contract: &str,
    major_version: u16,
    minor_version: u16,
    station_id: &str,
    artifact_id: &str,
    generation: u64,
    worker_id: &str,
    driver_instance_id: &str,
    worker_epoch: u64,
    worker_session_id: &str,
    task_id: &str,
    dispatch_sequence: u64,
    correlation_id: u64,
    request: &AcquisitionReadRequest,
) -> Result<(), AcquisitionContractError> {
    if contract != ACQUISITION_CONTRACT_ID
        || major_version != ACQUISITION_CONTRACT_MAJOR
        || minor_version > ACQUISITION_CONTRACT_MINOR
    {
        return Err(AcquisitionContractError::UnsupportedVersion);
    }
    if station_id != request.station_id
        || artifact_id != request.artifact_id
        || generation != request.generation
        || worker_id != request.worker_id
        || driver_instance_id != request.driver_instance_id
        || worker_epoch != request.worker_epoch
        || worker_session_id != request.worker_session_id
        || task_id != request.task_id
        || dispatch_sequence != request.dispatch_sequence
        || correlation_id != request.correlation_id
    {
        return Err(AcquisitionContractError::ResultIdentityMismatch);
    }
    Ok(())
}

impl AcquisitionDispatchReceipt {
    pub fn validate_for(
        &self,
        request: &AcquisitionReadRequest,
    ) -> Result<(), AcquisitionContractError> {
        request.validate()?;
        validate_common_identity(
            &self.contract,
            self.major_version,
            self.minor_version,
            &self.station_id,
            &self.artifact_id,
            self.generation,
            &self.worker_id,
            &self.driver_instance_id,
            self.worker_epoch,
            &self.worker_session_id,
            &self.task_id,
            self.dispatch_sequence,
            self.correlation_id,
            request,
        )?;
        if self.accepted_at_ns < request.issued_at_ns || self.accepted_at_ns > request.deadline_ns {
            return Err(AcquisitionContractError::InvalidTimestamp);
        }
        Ok(())
    }
}

impl AcquisitionProtocolResponse {
    pub fn validate_for(
        &self,
        request: &AcquisitionReadRequest,
    ) -> Result<(), AcquisitionContractError> {
        request.validate()?;
        validate_common_identity(
            &self.contract,
            self.major_version,
            self.minor_version,
            &self.station_id,
            &self.artifact_id,
            self.generation,
            &self.worker_id,
            &self.driver_instance_id,
            self.worker_epoch,
            &self.worker_session_id,
            &self.task_id,
            self.dispatch_sequence,
            self.correlation_id,
            request,
        )?;
        if self.received_at_ns < request.issued_at_ns || self.received_at_ns > request.deadline_ns {
            return Err(AcquisitionContractError::InvalidTimestamp);
        }
        let has_error = self.protocol_error_code.as_deref().is_some_and(valid_id);
        if self.protocol_error_code.is_some() && !has_error {
            return Err(AcquisitionContractError::InvalidResult);
        }
        match self.status {
            AcquisitionProtocolStatus::ResponseReceived if self.protocol_error_code.is_none() => {
                Ok(())
            }
            AcquisitionProtocolStatus::ResponseReceived => {
                Err(AcquisitionContractError::InvalidResult)
            }
            AcquisitionProtocolStatus::ProtocolError
            | AcquisitionProtocolStatus::Abort
            | AcquisitionProtocolStatus::Reject
                if has_error =>
            {
                Ok(())
            }
            AcquisitionProtocolStatus::ProtocolError
            | AcquisitionProtocolStatus::Abort
            | AcquisitionProtocolStatus::Reject => Err(AcquisitionContractError::InvalidResult),
            AcquisitionProtocolStatus::Timeout if self.protocol_error_code.is_none() => Ok(()),
            AcquisitionProtocolStatus::Timeout => Err(AcquisitionContractError::InvalidResult),
        }
    }
}

impl AcquisitionDispatchNack {
    pub fn validate_for(
        &self,
        request: &AcquisitionReadRequest,
    ) -> Result<(), AcquisitionContractError> {
        request.validate()?;
        validate_common_identity(
            &self.contract,
            self.major_version,
            self.minor_version,
            &self.station_id,
            &self.artifact_id,
            self.generation,
            &self.worker_id,
            &self.driver_instance_id,
            self.worker_epoch,
            &self.worker_session_id,
            &self.task_id,
            self.dispatch_sequence,
            self.correlation_id,
            request,
        )?;
        if self.rejected_at_ns < request.issued_at_ns || self.rejected_at_ns > request.deadline_ns {
            return Err(AcquisitionContractError::InvalidTimestamp);
        }
        Ok(())
    }
}

impl AcquisitionReadResult {
    pub fn validate_for(
        &self,
        request: &AcquisitionReadRequest,
    ) -> Result<(), AcquisitionContractError> {
        request.validate()?;
        if self.contract != ACQUISITION_CONTRACT_ID
            || self.major_version != ACQUISITION_CONTRACT_MAJOR
            || self.minor_version > ACQUISITION_CONTRACT_MINOR
        {
            return Err(AcquisitionContractError::UnsupportedVersion);
        }
        if self.station_id != request.station_id
            || self.artifact_id != request.artifact_id
            || self.generation != request.generation
            || self.worker_id != request.worker_id
            || self.driver_instance_id != request.driver_instance_id
            || self.worker_epoch != request.worker_epoch
            || self.worker_session_id != request.worker_session_id
            || self.task_id != request.task_id
            || self.dispatch_sequence != request.dispatch_sequence
            || self.correlation_id != request.correlation_id
        {
            return Err(AcquisitionContractError::ResultIdentityMismatch);
        }
        if self.completed_at_ns == 0 {
            return Err(AcquisitionContractError::InvalidTimestamp);
        }
        if self.results.len() > ACQUISITION_MAX_RESULTS {
            return Err(AcquisitionContractError::TooManyBindings);
        }
        let allowed: BTreeSet<&str> = request
            .point_bindings
            .iter()
            .map(|binding| binding.point_id.as_str())
            .collect();
        let mut seen = BTreeSet::new();
        for result in &self.results {
            if !valid_id(&result.point_id) {
                return Err(AcquisitionContractError::InvalidResult);
            }
            if !allowed.contains(result.point_id.as_str()) {
                return Err(AcquisitionContractError::UnknownResultPoint);
            }
            if !seen.insert(result.point_id.as_str()) {
                return Err(AcquisitionContractError::DuplicateResultPoint);
            }
            if result.source_timestamp_ns == Some(0) {
                return Err(AcquisitionContractError::InvalidTimestamp);
            }
            if result
                .status_code
                .as_deref()
                .is_some_and(|code| !valid_id(code))
            {
                return Err(AcquisitionContractError::InvalidResult);
            }
        }
        match self.outcome {
            AcquisitionOutcome::Success if self.results.len() != allowed.len() => {
                return Err(AcquisitionContractError::InconsistentOutcome)
            }
            AcquisitionOutcome::Partial
                if self.results.is_empty() || self.results.len() >= allowed.len() =>
            {
                return Err(AcquisitionContractError::InconsistentOutcome)
            }
            AcquisitionOutcome::ProtocolError
            | AcquisitionOutcome::Timeout
            | AcquisitionOutcome::Unsupported
            | AcquisitionOutcome::Cancelled
                if !self.results.is_empty() =>
            {
                return Err(AcquisitionContractError::InconsistentOutcome)
            }
            _ => {}
        }
        let encoded =
            serde_json::to_vec(self).map_err(|_| AcquisitionContractError::InvalidEncoding)?;
        if encoded.len() > ACQUISITION_MAX_MESSAGE_BYTES {
            return Err(AcquisitionContractError::MessageTooLarge);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn request() -> AcquisitionReadRequest {
        AcquisitionReadRequest {
            contract: ACQUISITION_CONTRACT_ID.into(),
            major_version: 1,
            minor_version: 0,
            station_id: "station-a".into(),
            artifact_id: "artifact-a".into(),
            generation: 7,
            worker_id: "modbus-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_epoch: 3,
            worker_session_id: "session-a".into(),
            task_id: "task-a".into(),
            dispatch_sequence: 9,
            correlation_id: 11,
            transport: AcquisitionTransport::ModbusTcp,
            operation: AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 100,
                count: 2,
            },
            point_bindings: vec![
                AcquisitionPointBinding {
                    point_id: "ahu.supply_temp".into(),
                    value_index: 0,
                    value_encoding: "modbus.uint16".into(),
                },
                AcquisitionPointBinding {
                    point_id: "ahu.return_temp".into(),
                    value_index: 1,
                    value_encoding: "modbus.uint16".into(),
                },
            ],
            issued_at_ns: 1_000_000_000,
            deadline_ns: 3_000_000_000,
            timeout_ms: 2_000,
        }
    }

    pub(crate) fn dispatch_receipt(request: &AcquisitionReadRequest) -> AcquisitionDispatchReceipt {
        AcquisitionDispatchReceipt {
            contract: request.contract.clone(),
            major_version: request.major_version,
            minor_version: request.minor_version,
            station_id: request.station_id.clone(),
            artifact_id: request.artifact_id.clone(),
            generation: request.generation,
            worker_id: request.worker_id.clone(),
            driver_instance_id: request.driver_instance_id.clone(),
            worker_epoch: request.worker_epoch,
            worker_session_id: request.worker_session_id.clone(),
            task_id: request.task_id.clone(),
            dispatch_sequence: request.dispatch_sequence,
            correlation_id: request.correlation_id,
            accepted_at_ns: 1_500_000_000,
        }
    }

    pub(crate) fn protocol_response(
        request: &AcquisitionReadRequest,
    ) -> AcquisitionProtocolResponse {
        AcquisitionProtocolResponse {
            contract: request.contract.clone(),
            major_version: request.major_version,
            minor_version: request.minor_version,
            station_id: request.station_id.clone(),
            artifact_id: request.artifact_id.clone(),
            generation: request.generation,
            worker_id: request.worker_id.clone(),
            driver_instance_id: request.driver_instance_id.clone(),
            worker_epoch: request.worker_epoch,
            worker_session_id: request.worker_session_id.clone(),
            task_id: request.task_id.clone(),
            dispatch_sequence: request.dispatch_sequence,
            correlation_id: request.correlation_id,
            status: AcquisitionProtocolStatus::ResponseReceived,
            received_at_ns: 1_800_000_000,
            protocol_error_code: None,
        }
    }

    pub(crate) fn dispatch_nack(request: &AcquisitionReadRequest) -> AcquisitionDispatchNack {
        AcquisitionDispatchNack {
            contract: request.contract.clone(),
            major_version: request.major_version,
            minor_version: request.minor_version,
            station_id: request.station_id.clone(),
            artifact_id: request.artifact_id.clone(),
            generation: request.generation,
            worker_id: request.worker_id.clone(),
            driver_instance_id: request.driver_instance_id.clone(),
            worker_epoch: request.worker_epoch,
            worker_session_id: request.worker_session_id.clone(),
            task_id: request.task_id.clone(),
            dispatch_sequence: request.dispatch_sequence,
            correlation_id: request.correlation_id,
            rejected_at_ns: 1_500_000_000,
            reject_code: AcquisitionDispatchRejectCode::QueueFull,
        }
    }

    pub(crate) fn success_result(request: &AcquisitionReadRequest) -> AcquisitionReadResult {
        AcquisitionReadResult {
            contract: ACQUISITION_CONTRACT_ID.into(),
            major_version: 1,
            minor_version: 0,
            station_id: request.station_id.clone(),
            artifact_id: request.artifact_id.clone(),
            generation: request.generation,
            worker_id: request.worker_id.clone(),
            driver_instance_id: request.driver_instance_id.clone(),
            worker_epoch: request.worker_epoch,
            worker_session_id: request.worker_session_id.clone(),
            task_id: request.task_id.clone(),
            dispatch_sequence: request.dispatch_sequence,
            correlation_id: request.correlation_id,
            outcome: AcquisitionOutcome::Success,
            completed_at_ns: 2_000_000_000,
            results: vec![
                AcquisitionPointResult {
                    point_id: "ahu.supply_temp".into(),
                    value: Value::from(215),
                    quality: AcquisitionQuality::Good,
                    source_timestamp_ns: Some(1_900_000_000),
                    status_code: None,
                },
                AcquisitionPointResult {
                    point_id: "ahu.return_temp".into(),
                    value: Value::from(198),
                    quality: AcquisitionQuality::Good,
                    source_timestamp_ns: None,
                    status_code: None,
                },
            ],
            diagnostic_code: None,
        }
    }

    #[test]
    fn request_round_trips_and_validates_strictly() {
        let request = request();
        request.validate().unwrap();
        let encoded = encode_read_request(&request).unwrap();
        let decoded = decode_read_request(&encoded).unwrap();
        assert_eq!(decoded, request);
        assert_eq!(
            decode_read_request(&vec![b' '; ACQUISITION_MAX_MESSAGE_BYTES + 1]),
            Err(AcquisitionContractError::MessageTooLarge)
        );
    }

    #[test]
    fn request_rejects_unknown_fields_and_transport_mismatch() {
        let mut value = serde_json::to_value(request()).unwrap();
        value["unexpected"] = Value::Bool(true);
        assert!(serde_json::from_value::<AcquisitionReadRequest>(value).is_err());

        let mut invalid = request();
        invalid.transport = AcquisitionTransport::BacnetIp;
        assert_eq!(
            invalid.validate(),
            Err(AcquisitionContractError::OperationTransportMismatch)
        );
    }

    #[test]
    fn request_rejects_invalid_timeout_and_duplicate_bindings() {
        let mut invalid = request();
        invalid.timeout_ms = ACQUISITION_MAX_TIMEOUT_MS + 1;
        assert_eq!(
            invalid.validate(),
            Err(AcquisitionContractError::InvalidTimeout)
        );

        let mut duplicate = request();
        duplicate.point_bindings[1].point_id = duplicate.point_bindings[0].point_id.clone();
        assert_eq!(
            duplicate.validate(),
            Err(AcquisitionContractError::DuplicateBinding)
        );
    }

    #[test]
    fn result_must_match_dispatch_identity_and_exact_point_set() {
        let request = request();
        let result = success_result(&request);
        result.validate_for(&request).unwrap();
        let encoded = encode_read_result(&result, &request).unwrap();
        let decoded = decode_read_result(&encoded, &request).unwrap();
        assert_eq!(decoded, result);

        let mut stale = success_result(&request);
        stale.generation += 1;
        assert_eq!(
            stale.validate_for(&request),
            Err(AcquisitionContractError::ResultIdentityMismatch)
        );

        let mut unknown = success_result(&request);
        unknown.results[0].point_id = "not.bound".into();
        assert_eq!(
            unknown.validate_for(&request),
            Err(AcquisitionContractError::UnknownResultPoint)
        );
    }

    #[test]
    fn partial_and_error_outcomes_have_explicit_shapes() {
        let request = request();
        let mut partial = success_result(&request);
        partial.outcome = AcquisitionOutcome::Partial;
        partial.results.pop();
        partial.validate_for(&request).unwrap();

        let mut invalid = success_result(&request);
        invalid.outcome = AcquisitionOutcome::Timeout;
        assert_eq!(
            invalid.validate_for(&request),
            Err(AcquisitionContractError::InconsistentOutcome)
        );
    }

    #[test]
    fn result_rejects_duplicate_point_results() {
        let request = request();
        let mut result = success_result(&request);
        result.results[1].point_id = result.results[0].point_id.clone();
        assert_eq!(
            result.validate_for(&request),
            Err(AcquisitionContractError::DuplicateResultPoint)
        );
    }
}

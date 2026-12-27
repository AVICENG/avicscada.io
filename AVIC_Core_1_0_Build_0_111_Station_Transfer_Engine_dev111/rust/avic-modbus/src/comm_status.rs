//! Niagara BCommStatus / BCommStatusEnum ordinals and error-code mapping.

use crate::protocol::WireError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum CommStatusKind {
    Ok = 0,
    IllegalFunction = 1,
    IllegalDataAddress = 2,
    IllegalDataValue = 3,
    SlaveDeviceFailure = 4,
    Acknowledge = 5,
    SlaveDeviceBusy = 6,
    NegativeAcknowledge = 7,
    MemoryParityError = 8,
    DeviceTimeout = 9,
    GatewayPathUnavailable = 10,
    GatewayTargetDeviceFailedToRespond = 11,
    CrcError = 12,
    LrcError = 13,
    OtherError = 14,
    OkNotActive = 15,
    Down = 16,
    Fault = 17,
    Disabled = 18,
    Unknown = 19,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NiagaraCommStatus {
    pub error_code: i32,
    pub description: CommStatusKind,
}

impl NiagaraCommStatus {
    /// Mirrors BCommStatus(int): error codes -8..-1 are local runtime
    /// statuses; 0..11 are Modbus exception/communication statuses.
    pub const fn from_error_code(error_code: i32) -> Self {
        let description = match error_code {
            0 => CommStatusKind::Ok,
            1 => CommStatusKind::IllegalFunction,
            2 => CommStatusKind::IllegalDataAddress,
            3 => CommStatusKind::IllegalDataValue,
            4 => CommStatusKind::SlaveDeviceFailure,
            5 => CommStatusKind::Acknowledge,
            6 => CommStatusKind::SlaveDeviceBusy,
            7 => CommStatusKind::NegativeAcknowledge,
            8 => CommStatusKind::MemoryParityError,
            9 => CommStatusKind::DeviceTimeout,
            10 => CommStatusKind::GatewayPathUnavailable,
            11 => CommStatusKind::GatewayTargetDeviceFailedToRespond,
            -1 => CommStatusKind::CrcError,
            -2 => CommStatusKind::OkNotActive,
            -3 => CommStatusKind::Unknown,
            -5 => CommStatusKind::LrcError,
            -6 => CommStatusKind::Down,
            -7 => CommStatusKind::Fault,
            -8 => CommStatusKind::Disabled,
            _ => CommStatusKind::OtherError,
        };
        Self { error_code, description }
    }

    pub fn from_wire_error(error: &WireError) -> Self {
        let code = match error {
            WireError::InvalidCrc => -1,
            WireError::InvalidLrc => -5,
            WireError::ModbusException { exception_code, .. } => i32::from(*exception_code),
            WireError::TransactionIdMismatch { .. }
            | WireError::InvalidMbapProtocolId(_)
            | WireError::InvalidMbapLength { .. } => 10,
            _ => -4,
        };
        Self::from_error_code(code)
    }

    pub const fn is_ok(self) -> bool { matches!(self.description, CommStatusKind::Ok) }
}

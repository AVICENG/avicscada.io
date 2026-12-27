//! Niagara Modbus server request dispatcher.
//!
//! Converts validated Modbus request PDUs into register-memory reads or
//! Station-admitted writes. This is the single server dispatch path for TCP,
//! RTU and ASCII after transport framing has been removed.

use crate::protocol::constants;
use crate::server::{ServerDeviceMemory, ServerMemoryError};
use crate::station_bridge::{BridgeError, StationCommandAdmission, StationModbusBridge};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerDispatchError {
    MalformedRequest,
    UnsupportedFunction(u8),
    Memory(ServerMemoryError),
    Station(BridgeError),
}

impl From<ServerMemoryError> for ServerDispatchError {
    fn from(value: ServerMemoryError) -> Self { Self::Memory(value) }
}
impl From<BridgeError> for ServerDispatchError {
    fn from(value: BridgeError) -> Self { Self::Station(value) }
}

impl ServerDispatchError {
    pub const fn exception_code(&self) -> u8 {
        match self {
            Self::MalformedRequest => 3,
            Self::UnsupportedFunction(_) => 1,
            Self::Memory(error) => error.modbus_exception_code(),
            Self::Station(_) => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerDispatchResult {
    Read { function_code: u8, data: Vec<u8> },
    WriteEcho { function_code: u8, address: u16, value_or_quantity: u16 },
    Exception { function_code: u8, exception_code: u8 },
}

impl ServerDispatchResult {
    /// Encode unit/function/data PDU payload for RTU/ASCII or MBAP transport.
    pub fn encode_payload(&self, unit_id: u8) -> Vec<u8> {
        match self {
            Self::Read { function_code, data } => {
                let mut out = vec![unit_id, *function_code, data.len() as u8];
                out.extend_from_slice(data);
                out
            }
            Self::WriteEcho { function_code, address, value_or_quantity } => {
                let mut out = vec![unit_id, *function_code];
                out.extend_from_slice(&address.to_be_bytes());
                out.extend_from_slice(&value_or_quantity.to_be_bytes());
                out
            }
            Self::Exception { function_code, exception_code } =>
                vec![unit_id, function_code | constants::ERROR_FUNCTION, *exception_code],
        }
    }
}

/// Dispatch one request body (unit, function, address, quantity/data) against
/// the configured device memory. Remote writes must pass Station admission.
pub fn dispatch_server_request(
    request: &[u8],
    memory: &ServerDeviceMemory,
    bridge: &StationModbusBridge,
    admission: &mut impl StationCommandAdmission,
) -> ServerDispatchResult {
    let unit = request.first().copied().unwrap_or(0);
    let function = request.get(1).copied().unwrap_or(0);
    let result = dispatch_inner(request, memory, bridge, admission);
    match result {
        Ok(result) => result,
        Err(error) => ServerDispatchResult::Exception {
            function_code: function,
            exception_code: error.exception_code(),
        },
    }
}

fn dispatch_inner(
    request: &[u8],
    memory: &ServerDeviceMemory,
    bridge: &StationModbusBridge,
    admission: &mut impl StationCommandAdmission,
) -> Result<ServerDispatchResult, ServerDispatchError> {
    if request.len() < 6 { return Err(ServerDispatchError::MalformedRequest); }
    let function = request[1];
    let address = u16::from_be_bytes([request[2], request[3]]);
    let quantity_or_value = u16::from_be_bytes([request[4], request[5]]);
    let address32 = u32::from(address);
    match function {
        constants::READ_COIL_STATUS | constants::READ_INPUT_STATUS
        | constants::READ_HOLDING_REGISTER | constants::READ_INPUT_REGISTER => {
            if request.len() != 6 || quantity_or_value == 0 {
                return Err(ServerDispatchError::MalformedRequest);
            }
            let data = match function {
                constants::READ_COIL_STATUS => memory.read_coils(address32, quantity_or_value)?,
                constants::READ_INPUT_STATUS => memory.read_discrete_inputs(address32, quantity_or_value)?,
                constants::READ_HOLDING_REGISTER => memory.read_holding_registers(address32, quantity_or_value)?,
                _ => memory.read_input_registers(address32, quantity_or_value)?,
            };
            Ok(ServerDispatchResult::Read { function_code: function, data })
        }
        constants::FORCE_SINGLE_COIL => {
            if request.len() != 6 || !matches!(quantity_or_value, 0x0000 | 0xff00) {
                return Err(ServerDispatchError::MalformedRequest);
            }
            bridge.admit_server_write(function, address32, 1, &quantity_or_value.to_be_bytes(), admission)?;
            Ok(ServerDispatchResult::WriteEcho { function_code: function, address, value_or_quantity: quantity_or_value })
        }
        constants::PRESET_SINGLE_REGISTER => {
            if request.len() != 6 { return Err(ServerDispatchError::MalformedRequest); }
            bridge.admit_server_write(function, address32, 1, &quantity_or_value.to_be_bytes(), admission)?;
            Ok(ServerDispatchResult::WriteEcho { function_code: function, address, value_or_quantity: quantity_or_value })
        }
        constants::FORCE_MULTIPLE_COILS | constants::PRESET_MULTIPLE_REGISTER => {
            if request.len() < 7 { return Err(ServerDispatchError::MalformedRequest); }
            let byte_count = usize::from(request[6]);
            if request.len() != 7 + byte_count || quantity_or_value == 0 {
                return Err(ServerDispatchError::MalformedRequest);
            }
            let data = &request[7..];
            let expected = if function == constants::FORCE_MULTIPLE_COILS {
                (usize::from(quantity_or_value) + 7) / 8
            } else {
                usize::from(quantity_or_value) * 2
            };
            if byte_count != expected { return Err(ServerDispatchError::MalformedRequest); }
            bridge.admit_server_write(function, address32, quantity_or_value, data, admission)?;
            Ok(ServerDispatchResult::WriteEcho { function_code: function, address, value_or_quantity: quantity_or_value })
        }
        constants::READ_FILE_RECORD | constants::WRITE_FILE_RECORD =>
            Err(ServerDispatchError::UnsupportedFunction(function)),
        other => Err(ServerDispatchError::UnsupportedFunction(other)),
    }
}

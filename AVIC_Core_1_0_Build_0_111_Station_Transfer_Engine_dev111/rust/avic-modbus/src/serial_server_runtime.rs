//! Niagara Modbus serial server request/response path.
//! Physical UART ownership stays in the Station serial-port adapter; this
//! module owns RTU/ASCII framing, integrity checks and shared dispatch.
use crate::protocol::{calc_lrc, decode_ascii_frame, niagara_crc_value, verify_crc, TransportMode};
use crate::server::ServerDeviceMemory;
use crate::server_dispatch::{dispatch_server_request, ServerDispatchResult};
use crate::station_bridge::{StationCommandAdmission, StationModbusBridge};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialServerError {
    UnsupportedMode,
    InvalidFrame,
    ResponseTooLarge(usize),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialServerResponse {
    pub unit_id: u8,
    pub function_code: u8,
    pub result: ServerDispatchResult,
    pub frame: Vec<u8>,
}

fn encode_ascii(payload: &[u8]) -> Vec<u8> {
    let mut bytes = payload.to_vec();
    bytes.push(calc_lrc(&bytes));
    let mut frame = Vec::with_capacity(1 + bytes.len() * 2 + 2);
    frame.push(b':');
    for byte in bytes {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        frame.push(HEX[(byte >> 4) as usize]);
        frame.push(HEX[(byte & 0x0f) as usize]);
    }
    frame.extend_from_slice(b"\r\n");
    frame
}

/// Multi-device serial slave path. Unit ID selects a single configured
/// Niagara slave device; unknown or disabled addresses produce no response.
pub fn dispatch_serial_server_frame_for_units(
    mode: TransportMode,
    frame: &[u8],
    registry: &mut crate::server_units::ServerUnitRegistry,
    admission: &mut impl StationCommandAdmission,
) -> Result<Option<SerialServerResponse>, SerialServerError> {
    let payload = match mode {
        TransportMode::Rtu => {
            if frame.len() < 4 || !verify_crc(frame) { return Err(SerialServerError::InvalidFrame); }
            frame[..frame.len()-2].to_vec()
        }
        TransportMode::Ascii => decode_ascii_frame(frame).map_err(|_| SerialServerError::InvalidFrame)?,
        TransportMode::Tcp => return Err(SerialServerError::UnsupportedMode),
    };
    if payload.len() < 2 { return Err(SerialServerError::InvalidFrame); }
    let unit_id = payload[0];
    let function_code = payload[1];
    let Some(device) = registry.get_mut(unit_id) else { return Ok(None); };
    let Some(result) = crate::server_dispatch::dispatch_server_request_for_unit(
        &payload, device, admission,
    ) else { return Ok(None); };
    let response_payload = result.encode_payload(unit_id);
    let response_frame = match mode {
        TransportMode::Rtu => {
            let crc = niagara_crc_value(&response_payload);
            let mut out = response_payload;
            out.push((crc >> 8) as u8);
            out.push(crc as u8);
            out
        }
        TransportMode::Ascii => encode_ascii(&response_payload),
        TransportMode::Tcp => unreachable!(),
    };
    if response_frame.len() > 1024 { return Err(SerialServerError::ResponseTooLarge(response_frame.len())); }
    Ok(Some(SerialServerResponse { unit_id, function_code, result, frame: response_frame }))
}

/// Process exactly one complete RTU or ASCII frame. RTU CRC / ASCII LRC are
/// validated before Station dispatch; replies preserve the request Unit ID.
pub fn dispatch_serial_server_frame(
    mode: TransportMode,
    frame: &[u8],
    memory: &mut ServerDeviceMemory,
    bridge: &StationModbusBridge,
    admission: &mut impl StationCommandAdmission,
) -> Result<SerialServerResponse, SerialServerError> {
    let payload = match mode {
        TransportMode::Rtu => {
            if frame.len() < 4 || !verify_crc(frame) { return Err(SerialServerError::InvalidFrame); }
            frame[..frame.len()-2].to_vec()
        }
        TransportMode::Ascii => decode_ascii_frame(frame).map_err(|_| SerialServerError::InvalidFrame)?,
        TransportMode::Tcp => return Err(SerialServerError::UnsupportedMode),
    };
    if payload.len() < 2 { return Err(SerialServerError::InvalidFrame); }
    let unit_id = payload[0];
    let function_code = payload[1];
    let result = dispatch_server_request(&payload, memory, bridge, admission);
    let response_payload = result.encode_payload(unit_id);
    let response_frame = match mode {
        TransportMode::Rtu => {
            let crc = niagara_crc_value(&response_payload);
            let mut out = response_payload;
            out.push((crc >> 8) as u8);
            out.push(crc as u8);
            out
        }
        TransportMode::Ascii => encode_ascii(&response_payload),
        TransportMode::Tcp => unreachable!(),
    };
    if response_frame.len() > 1024 { return Err(SerialServerError::ResponseTooLarge(response_frame.len())); }
    Ok(SerialServerResponse { unit_id, function_code, result, frame: response_frame })
}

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


/// Incremental Station-owned RTU/ASCII slave receiver. The Host supplies bytes
/// from one physical serial port and writes any returned response frame. RTU
/// requests are delimited by the configured inter-message quiet interval;
/// ASCII requests end at LF. Every complete frame uses the same Unit ID
/// registry and Station command-admission path as TCP Slave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialServerStationRuntime {
    config: crate::profiles::SerialSlaveNetworkConfig,
    devices: crate::server_units::ServerUnitRegistry,
    receive_buffer: Vec<u8>,
    last_character_ms: Option<u64>,
    minimum_rtu_gap_ms: u64,
}
impl SerialServerStationRuntime {
    pub fn new(
        config: crate::profiles::SerialSlaveNetworkConfig,
        devices: crate::server_units::ServerUnitRegistry,
    ) -> Self {
        Self {
            config,
            devices,
            receive_buffer: Vec::with_capacity(256),
            last_character_ms: None,
            minimum_rtu_gap_ms: 4,
        }
    }

    pub fn device_registry(&self) -> &crate::server_units::ServerUnitRegistry {
        &self.devices
    }
    pub fn device_registry_mut(&mut self) -> &mut crate::server_units::ServerUnitRegistry {
        &mut self.devices
    }
    pub fn data_mode(&self) -> crate::profiles::ModbusDataMode { self.config.data_mode }
    pub fn buffered_bytes(&self) -> usize { self.receive_buffer.len() }

    /// Feed one byte from the Station serial-port adapter. ASCII frames are
    /// dispatched on LF; RTU frames wait for the quiet interval in on_idle().
    pub fn feed_byte(
        &mut self,
        byte: u8,
        now_ms: u64,
        admission: &mut impl StationCommandAdmission,
    ) -> Result<Option<SerialServerResponse>, SerialServerError> {
        match self.config.data_mode {
            crate::profiles::ModbusDataMode::Ascii => {
                if byte == b':' {
                    self.receive_buffer.clear();
                    self.receive_buffer.push(byte);
                } else if !self.receive_buffer.is_empty() {
                    if self.receive_buffer.len() >= 1024 {
                        self.reset_receiver();
                        return Err(SerialServerError::InvalidFrame);
                    }
                    self.receive_buffer.push(byte);
                }
                self.last_character_ms = Some(now_ms);
                if byte == b'\n' && !self.receive_buffer.is_empty() {
                    return self.dispatch_buffer(admission);
                }
            }
            crate::profiles::ModbusDataMode::Rtu => {
                if self.receive_buffer.is_empty() {
                    self.receive_buffer.push(byte);
                } else if self.receive_buffer.len() < 256 {
                    self.receive_buffer.push(byte);
                } else {
                    self.receive_buffer.clear();
                    self.last_character_ms = None;
                    return Err(SerialServerError::InvalidFrame);
                }
                self.last_character_ms = Some(now_ms);
            }
        }
        Ok(None)
    }

    /// Complete an RTU request only after the bus has been quiet for the
    /// Niagara inter-message delay (with a conservative protocol floor).
    pub fn on_idle(
        &mut self,
        now_ms: u64,
        admission: &mut impl StationCommandAdmission,
    ) -> Result<Option<SerialServerResponse>, SerialServerError> {
        if self.config.data_mode == crate::profiles::ModbusDataMode::Ascii
            || self.receive_buffer.is_empty()
        {
            return Ok(None);
        }
        let Some(last) = self.last_character_ms else { return Ok(None); };
        let quiet_ms = u64::from(self.config.inter_message_delay_ms)
            .max(self.minimum_rtu_gap_ms);
        if now_ms.saturating_sub(last) < quiet_ms { return Ok(None); }
        self.dispatch_buffer(admission)
    }

    fn dispatch_buffer(
        &mut self,
        admission: &mut impl StationCommandAdmission,
    ) -> Result<Option<SerialServerResponse>, SerialServerError> {
        let frame = std::mem::take(&mut self.receive_buffer);
        self.last_character_ms = None;
        let mode = match self.config.data_mode {
            crate::profiles::ModbusDataMode::Rtu => TransportMode::Rtu,
            crate::profiles::ModbusDataMode::Ascii => TransportMode::Ascii,
        };
        dispatch_serial_server_frame_for_units(mode, &frame, &mut self.devices, admission)
    }

    pub fn reset_receiver(&mut self) {
        self.receive_buffer.clear();
        self.last_character_ms = None;
    }
}

//! Niagara asynchronous serial server stream/session runtime.
//! RTU requests are delimited by the configured inter-character silence;
//! ASCII requests terminate at LF. This layer owns framing and transmit
//! eligibility, while the physical COM handle remains owned by Station.
use std::collections::VecDeque;
use crate::protocol::TransportMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialStreamError {
    UnsupportedMode,
    FrameTooLarge { maximum: usize },
    ClockWentBackwards { previous: u64, current: u64 },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialServerStreamConfig {
    pub mode: TransportMode,
    pub max_inter_character_delay_ms: u64,
    pub inter_message_delay_ms: u64,
    pub maximum_frame_bytes: usize,
    pub rx_priority: bool,
}
impl Default for SerialServerStreamConfig {
    fn default() -> Self {
        Self { mode: TransportMode::Rtu, max_inter_character_delay_ms: 50,
            inter_message_delay_ms: 0, maximum_frame_bytes: 260, rx_priority: false }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialServerStream {
    config: SerialServerStreamConfig,
    frame: Vec<u8>,
    last_byte_ms: Option<u64>,
    last_receive_ms: Option<u64>,
    ready: VecDeque<Vec<u8>>,
    dropped_partial_frames: u64,
}
impl SerialServerStream {
    pub fn new(config: SerialServerStreamConfig) -> Result<Self, SerialStreamError> {
        if config.mode == TransportMode::Tcp { return Err(SerialStreamError::UnsupportedMode); }
        Ok(Self { config, frame: Vec::new(), last_byte_ms: None, last_receive_ms: None,
            ready: VecDeque::new(), dropped_partial_frames: 0 })
    }
    pub fn dropped_partial_frames(&self) -> u64 { self.dropped_partial_frames }
    pub fn queued_frames(&self) -> usize { self.ready.len() }
    pub fn buffered_len(&self) -> usize { self.frame.len() }
    pub fn reset(&mut self) {
        self.frame.clear();
        self.last_byte_ms = None;
        self.last_receive_ms = None;
        self.ready.clear();
    }
    /// Mirrors ModbusAsyncSerialComm's RX thread priority (7 when enabled,
    /// otherwise 5); the setting does not change protocol timing.
    pub fn receiver_thread_priority(&self) -> u8 { if self.config.rx_priority { 7 } else { 5 } }
    /// Apply a scheduling-only Niagara property without discarding a partial
    /// frame; RX priority does not alter Modbus framing or inter-message timing.
    pub fn set_rx_priority(&mut self, enabled: bool) {
        self.config.rx_priority = enabled;
    }
    pub fn can_transmit(&self, tick_ms: u64) -> bool {
        // Never transmit while a frame is still arriving or queued. rxPriority
        // controls the receiver thread scheduling level, not this gate.
        if self.last_byte_ms.is_some() || !self.ready.is_empty() { return false; }
        self.last_receive_ms.is_none_or(|last| tick_ms.saturating_sub(last) >= self.config.inter_message_delay_ms)
    }
    pub fn pop_ready(&mut self) -> Option<Vec<u8>> { self.ready.pop_front() }

    /// Feed one UART byte. ASCII completes on LF; RTU completes only after
    /// inter-character silence, avoiding assumptions about UART read chunks.
    pub fn feed_byte(&mut self, byte: u8, tick_ms: u64) -> Result<Option<Vec<u8>>, SerialStreamError> {
        if let Some(previous) = self.last_byte_ms {
            if tick_ms < previous { return Err(SerialStreamError::ClockWentBackwards { previous, current: tick_ms }); }
            if self.config.mode == TransportMode::Rtu
                && !self.frame.is_empty()
                && tick_ms.saturating_sub(previous) > self.config.max_inter_character_delay_ms {
                if let Some(complete) = self.finish_rtu_frame() { self.ready.push_back(complete); self.last_receive_ms = Some(tick_ms); }
            }
        }
        match self.config.mode {
            TransportMode::Ascii => {
                if byte == b':' { self.frame.clear(); }
                if self.frame.is_empty() && byte != b':' { self.last_byte_ms = Some(tick_ms); return Ok(None); }
                self.frame.push(byte);
                if self.frame.len() > self.config.maximum_frame_bytes {
                    self.frame.clear(); self.last_byte_ms = None;
                    return Err(SerialStreamError::FrameTooLarge { maximum: self.config.maximum_frame_bytes });
                }
                self.last_byte_ms = Some(tick_ms);
                if byte == b'\n' {
                    let completed = std::mem::take(&mut self.frame);
                    self.last_byte_ms = None;
                    self.last_receive_ms = Some(tick_ms);
                    return Ok(Some(completed));
                }
            }
            TransportMode::Rtu => {
                self.frame.push(byte);
                if self.frame.len() > self.config.maximum_frame_bytes {
                    self.frame.clear(); self.last_byte_ms = None;
                    return Err(SerialStreamError::FrameTooLarge { maximum: self.config.maximum_frame_bytes });
                }
                self.last_byte_ms = Some(tick_ms);
            }
            TransportMode::Tcp => return Err(SerialStreamError::UnsupportedMode),
        }
        Ok(None)
    }
    /// Call from the Station serial scheduler after each timer/receive wakeup.
    /// A complete RTU frame is emitted only after the silence threshold.
    pub fn on_idle(&mut self, tick_ms: u64) -> Result<Option<Vec<u8>>, SerialStreamError> {
        // ASCII framing is delimiter-based and must never be completed by an
        // RTU silence timer; only LF terminates an ASCII frame.
        if self.config.mode != TransportMode::Rtu { return Ok(None); }
        if let Some(previous) = self.last_byte_ms {
            if tick_ms < previous { return Err(SerialStreamError::ClockWentBackwards { previous, current: tick_ms }); }
            if !self.frame.is_empty() && tick_ms.saturating_sub(previous) > self.config.max_inter_character_delay_ms {
                if let Some(complete) = self.finish_rtu_frame() { self.ready.push_back(complete); self.last_receive_ms = Some(tick_ms); }
                return Ok(self.ready.pop_front());
            }
        }
        Ok(None)
    }
    fn finish_rtu_frame(&mut self) -> Option<Vec<u8>> {
        self.last_byte_ms = None;
        if self.frame.is_empty() { return None; }
        let frame = std::mem::take(&mut self.frame);
        // CRC is checked by dispatch_serial_server_frame before any Station action.
        Some(frame)
    }
}

/// Drain one complete queued frame through the same Station-gated dispatcher
/// used by TCP. The caller owns UART writes and must honor can_transmit().
pub fn dispatch_next_serial_frame(
    stream: &mut SerialServerStream,
    mode: TransportMode,
    memory: &mut crate::server::ServerDeviceMemory,
    bridge: &crate::station_bridge::StationModbusBridge,
    admission: &mut impl crate::station_bridge::StationCommandAdmission,
) -> Option<Result<crate::serial_server_runtime::SerialServerResponse, crate::serial_server_runtime::SerialServerError>> {
    let frame = stream.pop_ready()?;
    Some(crate::serial_server_runtime::dispatch_serial_server_frame(
        mode, &frame, memory, bridge, admission,
    ))
}

/// Dispatch the next queued serial frame through the multi-device Unit ID
/// registry. None at the outer level means no complete frame is queued;
/// None inside the result means Niagara found no enabled device for that ID.
pub fn dispatch_next_serial_frame_for_units(
    stream: &mut SerialServerStream,
    mode: TransportMode,
    registry: &mut crate::server_units::ServerUnitRegistry,
    admission: &mut impl crate::station_bridge::StationCommandAdmission,
) -> Option<Result<Option<crate::serial_server_runtime::SerialServerResponse>, crate::serial_server_runtime::SerialServerError>> {
    let frame = stream.pop_ready()?;
    Some(crate::serial_server_runtime::dispatch_serial_server_frame_for_units(
        mode, &frame, registry, admission,
    ))
}

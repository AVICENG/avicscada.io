//! Niagara ModbusAsyncSerialComm request/response session.
//! The host owns the COM handle and byte pump; this layer owns RTU/ASCII
//! request framing, expected response length, quiet-window timing and decode.

use crate::exception_status::ExceptionStatusRequest;
use crate::profiles::{AsyncSerialNetworkConfig, ModbusDataMode};
use crate::protocol::{
    decode_ascii_response, decode_ascii_write_response, decode_rtu_response,
    decode_rtu_write_response, DecodedResponse, ReadRequest, WireError, WriteRequest,
};
use crate::serial_rx::{SerialRx, SerialRxError};
use crate::transport_runtime::{SerialBusRuntime, TransportPhase};

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingSerialRequest {
    Read { request: ReadRequest, sent_at_ms: u64 },
    Write { request: WriteRequest, sent_at_ms: u64 },
    ExceptionStatus { request: ExceptionStatusRequest, sent_at_ms: u64 },
}

impl PendingSerialRequest {
    fn unit_id(&self) -> u8 {
        match self {
            Self::Read { request, .. } => request.unit_id,
            Self::Write { request, .. } => request.unit_id,
            Self::ExceptionStatus { request, .. } => request.unit_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialClientSessionError {
    RequestAlreadyPending,
    Stopped,
    WaitForQuietPeriod { remaining_ms: u64 },
    Receiver(SerialRxError),
    Wire(WireError),
}

impl From<SerialRxError> for SerialClientSessionError {
    fn from(value: SerialRxError) -> Self { Self::Receiver(value) }
}

impl From<WireError> for SerialClientSessionError {
    fn from(value: WireError) -> Self { Self::Wire(value) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialClientResponse {
    pub unit_id: u8,
    pub response: DecodedResponse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncSerialClientSession {
    pub config: AsyncSerialNetworkConfig,
    pub receiver: SerialRx,
    pub bus: SerialBusRuntime,
    pending: Option<PendingSerialRequest>,
}

impl AsyncSerialClientSession {
    pub fn new(config: AsyncSerialNetworkConfig, frame_start: u8, generation: u64) -> Self {
        let receiver = SerialRx::new(config.receiver_config(frame_start));
        let bus = SerialBusRuntime::start_with_timing(
            config.data_mode,
            config.inter_message_delay_ms,
            config.min_rx_frame_end_ms,
            config.rx_priority,
            generation,
        );
        Self { config, receiver, bus, pending: None }
    }

    /// Queue the next request from a Niagara poll batch. RTU/ASCII shares
    /// one physical serial bus, so only one request may be pending; the caller
    /// advances this cursor again after the matching response is received.
    /// The cursor changes only after the frame was successfully prepared.
    pub fn queue_next_read_from_batch(
        &mut self, requests: &[ReadRequest], next_index: &mut usize, now_ms: u64,
    ) -> Result<Option<Vec<u8>>, SerialClientSessionError> {
        let Some(request) = requests.get(*next_index).copied() else { return Ok(None); };
        let frame = self.queue_read(request, now_ms)?;
        *next_index = (*next_index).saturating_add(1);
        Ok(Some(frame))
    }

    pub fn queue_read(
        &mut self, request: ReadRequest, now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientSessionError> {
        self.ensure_transmit_ready(now_ms)?;
        self.receiver.prepare_request(request.unit_id, request.rtu_response_size(), now_ms)?;
        let frame = match self.config.data_mode {
            ModbusDataMode::Rtu => request.encode_rtu(),
            ModbusDataMode::Ascii => request.encode_ascii(),
        };
        self.pending = Some(PendingSerialRequest::Read { request, sent_at_ms: now_ms });
        Ok(frame)
    }

    pub fn queue_write(
        &mut self, request: WriteRequest, now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientSessionError> {
        self.ensure_transmit_ready(now_ms)?;
        self.receiver.prepare_request(request.unit_id, request.rtu_response_size(), now_ms)?;
        let frame = match self.config.data_mode {
            ModbusDataMode::Rtu => request.encode_rtu(),
            ModbusDataMode::Ascii => request.encode_ascii(),
        };
        self.pending = Some(PendingSerialRequest::Write { request, sent_at_ms: now_ms });
        Ok(frame)
    }

    pub fn queue_exception_status(
        &mut self, request: ExceptionStatusRequest, now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientSessionError> {
        self.ensure_transmit_ready(now_ms)?;
        self.receiver.prepare_exception_status(request, now_ms)?;
        let frame = match self.config.data_mode {
            ModbusDataMode::Rtu => request.encode_rtu(),
            ModbusDataMode::Ascii => request.encode_ascii(),
        };
        self.pending = Some(PendingSerialRequest::ExceptionStatus { request, sent_at_ms: now_ms });
        Ok(frame)
    }

    fn ensure_transmit_ready(&self, now_ms: u64) -> Result<(), SerialClientSessionError> {
        if self.bus.phase != TransportPhase::Connected { return Err(SerialClientSessionError::Stopped); }
        if self.pending.is_some() { return Err(SerialClientSessionError::RequestAlreadyPending); }
        if !self.bus.transmit_allowed_at(now_ms) {
            let quiet_remaining = self.bus.last_rx_character_ms
                .map(|last| self.bus.min_rx_frame_end_ms.saturating_sub(now_ms.saturating_sub(last)))
                .unwrap_or(0);
            let spacing_remaining = self.bus.last_receive_ms
                .map(|last| u64::from(self.bus.inter_message_delay_ms).saturating_sub(now_ms.saturating_sub(last)))
                .unwrap_or(0);
            return Err(SerialClientSessionError::WaitForQuietPeriod { remaining_ms: quiet_remaining.max(spacing_remaining) });
        }
        Ok(())
    }

    /// Feed one received byte from the Station serial host adapter.
    pub fn feed_byte(
        &mut self, byte: u8, now_ms: u64,
    ) -> Option<Result<SerialClientResponse, SerialClientSessionError>> {
        self.bus.record_rx_character(now_ms);
        let frame = match self.receiver.feed_byte(byte, now_ms) {
            Some(frame) => frame,
            None => return None,
        };
        self.bus.record_receive(now_ms);
        let pending = self.pending.take()?;
        let unit_id = pending.unit_id();
        let decoded = match (self.config.data_mode, pending) {
            (ModbusDataMode::Rtu, PendingSerialRequest::Read { request, .. }) =>
                decode_rtu_response(&request, &frame),
            (ModbusDataMode::Ascii, PendingSerialRequest::Read { request, .. }) =>
                decode_ascii_response(&request, &frame),
            (ModbusDataMode::Rtu, PendingSerialRequest::Write { request, .. }) =>
                decode_rtu_write_response(&request, &frame),
            (ModbusDataMode::Ascii, PendingSerialRequest::Write { request, .. }) =>
                decode_ascii_write_response(&request, &frame),
            (ModbusDataMode::Rtu, PendingSerialRequest::ExceptionStatus { request, .. }) =>
                request.decode_rtu_response(&frame),
            (ModbusDataMode::Ascii, PendingSerialRequest::ExceptionStatus { request, .. }) =>
                request.decode_ascii_response(&frame),
        };
        Some(decoded.map(|response| SerialClientResponse { unit_id, response }).map_err(Into::into))
    }

    /// Mirrors ModbusAsyncRxDriver's partial-frame timeout; the pending
    /// transaction remains until the request timeout expires.
    pub fn on_idle(&mut self, now_ms: u64) -> bool {
        let discarded = self.receiver.on_idle(now_ms);
        if discarded { self.bus.record_rx_character(now_ms); }
        discarded
    }

    pub fn expire_timeout(&mut self, now_ms: u64, timeout_ms: u64) -> Option<u8> {
        let pending = self.pending.as_ref()?;
        let sent_at_ms = match pending {
            PendingSerialRequest::Read { sent_at_ms, .. }
            | PendingSerialRequest::Write { sent_at_ms, .. }
            | PendingSerialRequest::ExceptionStatus { sent_at_ms, .. } => *sent_at_ms,
        };
        if now_ms.saturating_sub(sent_at_ms) < timeout_ms { return None; }
        let unit_id = pending.unit_id();
        self.pending = None;
        Some(unit_id)
    }

    pub fn receiver_thread_priority(&self) -> u8 { self.bus.receiver_thread_priority() }
    pub fn pending_unit_id(&self) -> Option<u8> { self.pending.as_ref().map(PendingSerialRequest::unit_id) }
    pub fn stop(&mut self) {
        self.pending = None;
        self.bus.stop();
    }
}

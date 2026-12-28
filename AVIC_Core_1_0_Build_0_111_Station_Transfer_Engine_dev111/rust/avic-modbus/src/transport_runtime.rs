//! Niagara TCP/serial transport runtime lifecycle.
//! Rust owns all Modbus transport state; this module contains no C worker code.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use crate::profiles::{DeviceDataMode, ModbusDataMode, TcpClientDeviceConfig, TcpSocketStatus, TcpSlaveNetworkConfig};
use crate::protocol::{decode_response_payload, decode_tcp_write_response, DecodedResponse, ReadRequest, WireError, WriteRequest};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportPhase { Stopped, Connecting, Connected, Backoff, Faulted }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    Disabled,
    InvalidEndpoint,
    UnitIdMismatch { expected: u8, actual: u8 },
    ConnectionLimit { maximum: u16 },
    UnknownConnection(u64),
    DuplicateConnection(u64),
    TransactionIdExhausted,
    UnknownTransaction(u16),
    UnexpectedTransactionId { expected: u16, received: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpClientRequestError { Transport(TransportError), Wire(WireError) }
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpClientResponseError {
    ShortFrame,
    Transport(TransportError),
    Wire(WireError),
    InvalidMbapProtocolId(u16),
    InvalidMbapLength { declared: usize },
    BufferLimit { maximum: usize },
}

/// Incremental MBAP decoder for the Niagara TCP client. It retains incomplete
/// headers/bodies and returns every complete ADU in wire order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpClientFrameDecoder {
    buffer: Vec<u8>,
    maximum_buffer_bytes: usize,
}
impl TcpClientFrameDecoder {
    pub fn new(maximum_buffer_bytes: usize) -> Self {
        Self { buffer: Vec::new(), maximum_buffer_bytes: maximum_buffer_bytes.max(6) }
    }
    pub fn buffered_bytes(&self) -> usize { self.buffer.len() }
    pub fn reset(&mut self) { self.buffer.clear(); }

    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, TcpClientResponseError> {
        if self.buffer.len().saturating_add(bytes.len()) > self.maximum_buffer_bytes {
            self.buffer.clear();
            return Err(TcpClientResponseError::BufferLimit { maximum: self.maximum_buffer_bytes });
        }
        self.buffer.extend_from_slice(bytes);
        let mut frames = Vec::new();
        loop {
            if self.buffer.len() < 6 { break; }
            let protocol_id = u16::from_be_bytes([self.buffer[2], self.buffer[3]]);
            if protocol_id != 0 {
                self.buffer.clear();
                return Err(TcpClientResponseError::InvalidMbapProtocolId(protocol_id));
            }
            let declared = usize::from(u16::from_be_bytes([self.buffer[4], self.buffer[5]]));
            if !(2..=254).contains(&declared) {
                self.buffer.clear();
                return Err(TcpClientResponseError::InvalidMbapLength { declared });
            }
            let total = 6 + declared;
            if self.buffer.len() < total { break; }
            frames.push(self.buffer.drain(..total).collect());
        }
        Ok(frames)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpClientRuntime {
    pub phase: TransportPhase,
    pub socket_status: TcpSocketStatus,
    pub endpoint: String,
    pub port: u16,
    pub default_unit_id: Option<u8>,
    pub socket_option_timeout_ms: u64,
    pub transaction_id: u16,
    pub disable_transaction_id_check: bool,
    pub max_transaction_id: u16,
    pub reconnect_attempt: u32,
    pub last_error: Option<String>,
    pending: BTreeSet<u16>,
}

impl TcpClientRuntime {
    /// Shared gateway connection: unlike a direct TCP device, the
    /// gateway has one endpoint and serves multiple Unit IDs over one socket.
    pub fn from_gateway_config(
        config: &crate::profiles::TcpGatewayConfig,
        max_transaction_id: u16,
    ) -> Self {
        Self {
            phase: TransportPhase::Stopped,
            socket_status: config.socket_status,
            endpoint: config.ip_address.clone(),
            port: config.port,
            default_unit_id: None,
            socket_option_timeout_ms: crate::profiles::TcpClientNetworkConfig::default().socket_option_timeout_ms,
            transaction_id: 0,
            disable_transaction_id_check: false,
            max_transaction_id,
            reconnect_attempt: 0,
            last_error: None,
            pending: BTreeSet::new(),
        }
    }

    pub fn from_config(config: &TcpClientDeviceConfig) -> Self {
        Self { phase: TransportPhase::Stopped, socket_status: config.socket_status,
            endpoint: config.ip_address.clone(), port: config.port,
            default_unit_id: Some(config.device_address),
            socket_option_timeout_ms: crate::profiles::TcpClientNetworkConfig::default().socket_option_timeout_ms,
            transaction_id: 0,
            disable_transaction_id_check: config.disable_transaction_id_check,
            max_transaction_id: config.max_transaction_id, reconnect_attempt: 0,
            last_error: None, pending: BTreeSet::new() }
    }
    pub fn apply_network_config(&mut self, config: &crate::profiles::TcpClientNetworkConfig) {
        self.socket_option_timeout_ms = config.socket_option_timeout_ms;
    }

    pub fn begin_connect(&mut self, enabled: bool) -> Result<(), TransportError> {
        if !enabled { self.phase = TransportPhase::Stopped; self.socket_status = TcpSocketStatus::Closed; self.pending.clear(); return Err(TransportError::Disabled); }
        if self.endpoint.trim().is_empty() || self.port == 0 || self.endpoint.contains('#') {
            self.phase = TransportPhase::Faulted; self.socket_status = TcpSocketStatus::OpenFailed; self.pending.clear();
            return Err(TransportError::InvalidEndpoint);
        }
        self.phase = TransportPhase::Connecting;
        self.socket_status = TcpSocketStatus::OpenPending;
        Ok(())
    }
    pub fn connected(&mut self) {
        self.phase = TransportPhase::Connected; self.socket_status = TcpSocketStatus::Opened;
        self.reconnect_attempt = 0; self.last_error = None; self.pending.clear();
    }
    pub fn connect_failed(&mut self, error: impl Into<String>) {
        self.phase = TransportPhase::Backoff; self.socket_status = TcpSocketStatus::OpenFailed;
        self.reconnect_attempt = self.reconnect_attempt.saturating_add(1);
        self.last_error = Some(error.into()); self.pending.clear();
    }
    pub fn disconnected(&mut self) {
        self.phase = TransportPhase::Backoff; self.socket_status = TcpSocketStatus::Closed;
        self.pending.clear();
    }
    pub fn stop(&mut self) {
        self.phase = TransportPhase::Stopped; self.socket_status = TcpSocketStatus::Closed;
        self.pending.clear();
    }
    pub fn cancel_transaction(&mut self, transaction_id: u16) -> bool {
        self.pending.remove(&transaction_id)
    }

    pub fn allocate_transaction_id(&mut self) -> Result<u16, TransportError> {
        if self.phase != TransportPhase::Connected { return Err(TransportError::InvalidEndpoint); }
        let max = self.max_transaction_id;
        for _ in 0..=max {
            self.transaction_id = if self.transaction_id >= max { 0 } else { self.transaction_id + 1 };
            if self.pending.insert(self.transaction_id) { return Ok(self.transaction_id); }
        }
        Err(TransportError::TransactionIdExhausted)
    }
    /// Allocate a Niagara MBAP transaction ID and encode one read request.
    pub(crate) fn validate_unit_id(&self, unit_id: u8) -> Result<(), TransportError> {
        if let Some(expected) = self.default_unit_id {
            if unit_id != expected { return Err(TransportError::UnitIdMismatch { expected, actual: unit_id }); }
        }
        Ok(())
    }

    pub fn encode_read_request(&mut self, request: ReadRequest) -> Result<(u16, Vec<u8>), TransportError> {
        self.validate_unit_id(request.unit_id)?;
        let transaction_id = self.allocate_transaction_id()?;
        Ok((transaction_id, request.encode_tcp(transaction_id).to_vec()))
    }
    /// Allocate a transaction ID and encode a function-specific write ADU.
    pub fn encode_write_request(&mut self, request: &WriteRequest) -> Result<(u16, Vec<u8>), TcpClientRequestError> {
        self.validate_unit_id(request.unit_id).map_err(TcpClientRequestError::Transport)?;
        let transaction_id = self.allocate_transaction_id().map_err(TcpClientRequestError::Transport)?;
        match request.encode_tcp(transaction_id) {
            Ok(frame) => Ok((transaction_id, frame)),
            Err(error) => {
                self.pending.remove(&transaction_id);
                Err(TcpClientRequestError::Wire(error))
            }
        }
    }
    /// Decode a complete TCP ADU against its original read request, then
    /// retire the transaction only after MBAP and PDU validation succeed.
    pub fn decode_read_response(
        &mut self, expected: u16, request: &ReadRequest, frame: &[u8],
    ) -> Result<DecodedResponse, TcpClientResponseError> {
        if frame.len() < 8 { return Err(TcpClientResponseError::ShortFrame); }
        if !self.pending.contains(&expected) {
            return Err(TcpClientResponseError::Transport(TransportError::UnknownTransaction(expected)));
        }
        let received = u16::from_be_bytes([frame[0], frame[1]]);
        if !self.disable_transaction_id_check && expected != received {
            return Err(TcpClientResponseError::Transport(TransportError::UnexpectedTransactionId { expected, received }));
        }
        let protocol_id = u16::from_be_bytes([frame[2], frame[3]]);
        if protocol_id != 0 { return Err(TcpClientResponseError::InvalidMbapProtocolId(protocol_id)); }
        let declared = usize::from(u16::from_be_bytes([frame[4], frame[5]]));
        if declared != frame.len() - 6 || !(2..=254).contains(&declared) {
            return Err(TcpClientResponseError::InvalidMbapLength { declared });
        }
        let decoded = decode_response_payload(request, &frame[6..])
            .map_err(TcpClientResponseError::Wire)?;
        self.pending.remove(&expected);
        Ok(decoded)
    }

    /// Decode a TCP write echo against its original request and retire the
    /// pending transaction only after all response fields have been checked.
    pub fn encode_exception_status_request(
        &mut self, request: crate::exception_status::ExceptionStatusRequest,
    ) -> Result<(u16, Vec<u8>), TransportError> {
        self.validate_unit_id(request.unit_id)?;
        let transaction_id = self.allocate_transaction_id()?;
        Ok((transaction_id, request.encode_tcp(transaction_id)))
    }

    pub fn decode_exception_status_response(
        &mut self, expected: u16, request: crate::exception_status::ExceptionStatusRequest,
        frame: &[u8],
    ) -> Result<DecodedResponse, TcpClientResponseError> {
        if frame.len() < 9 { return Err(TcpClientResponseError::ShortFrame); }
        if !self.pending.contains(&expected) {
            return Err(TcpClientResponseError::Transport(TransportError::UnknownTransaction(expected)));
        }
        let received = u16::from_be_bytes([frame[0], frame[1]]);
        if !self.disable_transaction_id_check && expected != received {
            return Err(TcpClientResponseError::Transport(TransportError::UnexpectedTransactionId { expected, received }));
        }
        let mut normalized = frame.to_vec();
        if self.disable_transaction_id_check {
            normalized[0..2].copy_from_slice(&expected.to_be_bytes());
        }
        let decoded = request.decode_tcp_response(expected, &normalized)
            .map_err(TcpClientResponseError::Wire)?;
        self.pending.remove(&expected);
        Ok(decoded)
    }

    pub fn decode_write_response(
        &mut self, expected: u16, request: &WriteRequest, frame: &[u8],
    ) -> Result<DecodedResponse, TcpClientResponseError> {
        if frame.len() < 8 { return Err(TcpClientResponseError::ShortFrame); }
        if !self.pending.contains(&expected) {
            return Err(TcpClientResponseError::Transport(TransportError::UnknownTransaction(expected)));
        }
        let received = u16::from_be_bytes([frame[0], frame[1]]);
        if !self.disable_transaction_id_check && expected != received {
            return Err(TcpClientResponseError::Transport(TransportError::UnexpectedTransactionId { expected, received }));
        }
        let protocol_id = u16::from_be_bytes([frame[2], frame[3]]);
        if protocol_id != 0 { return Err(TcpClientResponseError::InvalidMbapProtocolId(protocol_id)); }
        let declared = usize::from(u16::from_be_bytes([frame[4], frame[5]]));
        if declared != frame.len() - 6 || !(2..=254).contains(&declared) {
            return Err(TcpClientResponseError::InvalidMbapLength { declared });
        }
        // The shared decoder enforces the transaction ID; when Niagara's
        // explicit override is enabled, normalize only that header field.
        let decoded = if self.disable_transaction_id_check {
            let mut normalized = frame.to_vec();
            normalized[0..2].copy_from_slice(&expected.to_be_bytes());
            decode_tcp_write_response(request, expected, &normalized)
        } else {
            decode_tcp_write_response(request, expected, frame)
        }.map_err(TcpClientResponseError::Wire)?;
        self.pending.remove(&expected);
        Ok(decoded)
    }

    /// Correlate a received MBAP response with its outstanding request.
    pub fn correlate_response(&mut self, expected: u16, frame: &[u8]) -> Result<(), TcpClientResponseError> {
        if frame.len() < 2 { return Err(TcpClientResponseError::ShortFrame); }
        let received = u16::from_be_bytes([frame[0], frame[1]]);
        self.complete_transaction(expected, received).map_err(TcpClientResponseError::Transport)
    }
    pub fn complete_transaction(&mut self, expected: u16, received: u16) -> Result<(), TransportError> {
        if !self.pending.contains(&expected) { return Err(TransportError::UnknownTransaction(expected)); }
        if !self.disable_transaction_id_check && expected != received {
            self.pending.remove(&expected);
            return Err(TransportError::UnexpectedTransactionId { expected, received });
        }
        self.pending.remove(&expected);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpServerConnections {
    pub config: TcpSlaveNetworkConfig,
    active: BTreeMap<u64, String>,
    waiting: VecDeque<(u64, String)>,
}
impl TcpServerConnections {
    pub fn new(config: TcpSlaveNetworkConfig) -> Self {
        Self { config, active: BTreeMap::new(), waiting: VecDeque::new() }
    }
    pub fn accept(&mut self, connection_id: u64, peer: impl Into<String>) -> Result<(), TransportError> {
        if self.active.contains_key(&connection_id) || self.waiting.iter().any(|(id, _)| *id == connection_id) {
            return Err(TransportError::DuplicateConnection(connection_id));
        }
        let peer = peer.into();
        if self.config.maximum_connections == 0 || self.active.len() >= usize::from(self.config.maximum_connections) {
            return Err(TransportError::ConnectionLimit { maximum: self.config.maximum_connections });
        }
        self.active.insert(connection_id, peer);
        self.config.current_connections = self.active.len().min(u16::MAX as usize) as u16;
        Ok(())
    }
    pub fn close(&mut self, connection_id: u64) -> Result<String, TransportError> {
        let peer = self.active.remove(&connection_id).ok_or(TransportError::UnknownConnection(connection_id))?;
        self.config.current_connections = self.active.len().min(u16::MAX as usize) as u16;
        Ok(peer)
    }
    pub fn active_connections(&self) -> impl Iterator<Item = (u64, &str)> {
        self.active.iter().map(|(id, peer)| (*id, peer.as_str()))
    }
    pub fn shutdown(&mut self) -> Vec<u64> {
        let ids = self.active.keys().copied().collect();
        self.active.clear(); self.waiting.clear(); self.config.current_connections = 0;
        ids
    }
}

/// Device-level data mode inherits the network mode unless an explicit
/// per-device override is selected (Niagara DeviceDataMode ordinal 0).
pub const fn resolve_serial_data_mode(device: DeviceDataMode, network: ModbusDataMode) -> ModbusDataMode {
    match device {
        DeviceDataMode::UseNetworkDataMode => network,
        DeviceDataMode::Ascii => ModbusDataMode::Ascii,
        DeviceDataMode::Rtu => ModbusDataMode::Rtu,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialBusRuntime {
    pub phase: TransportPhase,
    pub data_mode: ModbusDataMode,
    pub inter_message_delay_ms: u32,
    pub min_rx_frame_end_ms: u32,
    pub last_receive_ms: Option<u64>,
    pub last_rx_character_ms: Option<u64>,
    /// Niagara uses this only to select the RX thread priority (7 vs 5).
    pub rx_priority: bool,
    pub generation: u64,
}
impl SerialBusRuntime {
    pub fn start(mode: ModbusDataMode, delay_ms: u32, rx_priority: bool, generation: u64) -> Self {
        Self::start_with_timing(mode, delay_ms, 20, rx_priority, generation)
    }
    pub fn start_with_timing(
        mode: ModbusDataMode, delay_ms: u32, min_rx_frame_end_ms: u32,
        rx_priority: bool, generation: u64,
    ) -> Self {
        Self { phase: TransportPhase::Connected, data_mode: mode,
            inter_message_delay_ms: delay_ms, min_rx_frame_end_ms,
            last_receive_ms: None, last_rx_character_ms: None, rx_priority, generation }
    }
    pub fn transmit_allowed_at(&self, now_ms: u64) -> bool {
        let quiet = self.last_rx_character_ms.is_none_or(|last|
            now_ms.saturating_sub(last) >= u64::from(self.min_rx_frame_end_ms));
        let spacing = self.last_receive_ms.is_none_or(|last|
            now_ms.saturating_sub(last) >= u64::from(self.inter_message_delay_ms));
        quiet && spacing
    }
    /// Updated for each received byte; Niagara isRxInProcess uses this tick
    /// and minRxFrameEnd to prevent a new TX during the RX quiet window.
    pub fn record_rx_character(&mut self, now_ms: u64) { self.last_rx_character_ms = Some(now_ms); }
    /// Comm.receive timestamps a completed message; interMessageDelay is
    /// measured from this timestamp, not from the previous transmit.
    pub fn record_receive(&mut self, now_ms: u64) { self.last_receive_ms = Some(now_ms); }
    pub fn receiver_thread_priority(&self) -> u8 { if self.rx_priority { 7 } else { 5 } }
    pub fn stop(&mut self) {
        self.phase = TransportPhase::Stopped;
        self.last_receive_ms = None;
        self.last_rx_character_ms = None;
    }
}

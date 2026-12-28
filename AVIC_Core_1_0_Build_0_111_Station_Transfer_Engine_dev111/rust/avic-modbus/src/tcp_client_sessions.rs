//! Niagara Modbus TCP client connection/session coordinator.
//! The Station host owns the operating-system socket; this module owns the
//! per-connection MBAP decoder, transaction table, request encoding and
//! response correlation so partial/coalesced reads cannot leak across peers.

use std::collections::BTreeMap;

use crate::profiles::TcpClientDeviceConfig;
use crate::protocol::{DecodedResponse, ReadRequest, WriteRequest};
use crate::exception_status::ExceptionStatusRequest;
use crate::transport_runtime::{
    TcpClientFrameDecoder, TcpClientRequestError, TcpClientResponseError, TcpClientRuntime,
    TransportError, TransportPhase,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpClientSessionError {
    Request(TcpClientRequestError),
    Response(TcpClientResponseError),
    Transport(TransportError),
    NotConnected,
    TransactionIdCollision(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingRequest {
    Read { request: ReadRequest, sent_at_ms: u64 },
    Write { request: WriteRequest, sent_at_ms: u64 },
    ExceptionStatus { request: ExceptionStatusRequest, sent_at_ms: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpClientSessionManager {
    pub runtime: TcpClientRuntime,
    decoder: TcpClientFrameDecoder,
    pending: BTreeMap<u16, PendingRequest>,
}

impl TcpClientSessionManager {
    pub fn from_config(config: &TcpClientDeviceConfig, maximum_buffer_bytes: usize) -> Self {
        Self {
            runtime: TcpClientRuntime::from_config(config),
            decoder: TcpClientFrameDecoder::new(maximum_buffer_bytes),
            pending: BTreeMap::new(),
        }
    }

    pub fn from_config_with_network(
        config: &TcpClientDeviceConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
        maximum_buffer_bytes: usize,
    ) -> Self {
        let mut session = Self::from_config(config, maximum_buffer_bytes);
        session.runtime.apply_network_config(network);
        session
    }

    pub fn from_gateway_config_with_network(
        config: &crate::profiles::TcpGatewayConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
        max_transaction_id: u16,
        maximum_buffer_bytes: usize,
    ) -> Self {
        let mut session = Self::from_gateway_config(config, max_transaction_id, maximum_buffer_bytes);
        session.runtime.apply_network_config(network);
        session
    }

    pub fn from_gateway_config(
        config: &crate::profiles::TcpGatewayConfig,
        max_transaction_id: u16,
        maximum_buffer_bytes: usize,
    ) -> Self {
        Self {
            runtime: TcpClientRuntime::from_gateway_config(config, max_transaction_id),
            decoder: TcpClientFrameDecoder::new(maximum_buffer_bytes),
            pending: BTreeMap::new(),
        }
    }

    pub fn begin_connect(&mut self, enabled: bool) -> Result<(), TransportError> {
        let result = self.runtime.begin_connect(enabled);
        if result.is_err() {
            self.decoder.reset();
            self.pending.clear();
        }
        result
    }

    /// Called by the Station host only after the TCP connect succeeds.
    pub fn connected(&mut self) {
        self.runtime.connected();
        self.decoder.reset();
        self.pending.clear();
    }

    /// Queue a complete Niagara poll-group read batch as one logical unit.
    /// If any request cannot be encoded or allocated, all transaction IDs
    /// allocated by this call are retired and no partial batch is returned.
    /// The Station host remains responsible for writing the returned frames.
    pub fn queue_read_batch_at(
        &mut self, requests: &[ReadRequest], now_ms: u64,
    ) -> Result<Vec<(u16, Vec<u8>)>, TcpClientSessionError> {
        if self.runtime.phase != TransportPhase::Connected {
            return Err(TcpClientSessionError::NotConnected);
        }
        let mut queued = Vec::with_capacity(requests.len());
        for request in requests {
            match self.queue_read_at(*request, now_ms) {
                Ok(frame) => queued.push(frame),
                Err(error) => {
                    for (transaction_id, _) in &queued {
                        self.pending.remove(transaction_id);
                        self.runtime.cancel_transaction(*transaction_id);
                    }
                    return Err(error);
                }
            }
        }
        Ok(queued)
    }

    pub fn queue_read(&mut self, request: ReadRequest) -> Result<(u16, Vec<u8>), TcpClientSessionError> {
        self.queue_read_at(request, 0)
    }

    pub fn queue_read_at(
        &mut self, request: ReadRequest, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientSessionError> {
        if self.runtime.phase != TransportPhase::Connected {
            return Err(TcpClientSessionError::NotConnected);
        }
        let (transaction_id, frame) = self.runtime.encode_read_request(request)
            .map_err(TcpClientSessionError::Transport)?;
        if self.pending.contains_key(&transaction_id) {
            self.fail_connection();
            return Err(TcpClientSessionError::TransactionIdCollision(transaction_id));
        }
        self.pending.insert(transaction_id, PendingRequest::Read { request, sent_at_ms: now_ms });
        Ok((transaction_id, frame))
    }

    pub fn queue_exception_status(
        &mut self, request: ExceptionStatusRequest, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientSessionError> {
        if self.runtime.phase != TransportPhase::Connected {
            return Err(TcpClientSessionError::NotConnected);
        }
        let (transaction_id, frame) = self.runtime.encode_exception_status_request(request)
            .map_err(TcpClientSessionError::Transport)?;
        if self.pending.contains_key(&transaction_id) {
            self.fail_connection();
            return Err(TcpClientSessionError::TransactionIdCollision(transaction_id));
        }
        self.pending.insert(transaction_id, PendingRequest::ExceptionStatus { request, sent_at_ms: now_ms });
        Ok((transaction_id, frame))
    }

    pub fn queue_write(&mut self, request: WriteRequest) -> Result<(u16, Vec<u8>), TcpClientSessionError> {
        self.queue_write_at(request, 0)
    }

    pub fn queue_write_at(
        &mut self, request: WriteRequest, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientSessionError> {
        if self.runtime.phase != TransportPhase::Connected {
            return Err(TcpClientSessionError::NotConnected);
        }
        let (transaction_id, frame) = self.runtime.encode_write_request(&request)
            .map_err(TcpClientSessionError::Request)?;
        if self.pending.contains_key(&transaction_id) {
            self.fail_connection();
            return Err(TcpClientSessionError::TransactionIdCollision(transaction_id));
        }
        self.pending.insert(transaction_id, PendingRequest::Write { request, sent_at_ms: now_ms });
        Ok((transaction_id, frame))
    }

    /// Feed an arbitrary socket read. All complete ADUs are decoded in order;
    /// incomplete headers and bodies remain buffered for the next read.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<Vec<(u16, DecodedResponse)>, TcpClientSessionError> {
        self.receive_routed(bytes).map(|items| items.into_iter()
            .map(|(transaction_id, _unit_id, response)| (transaction_id, response)).collect())
    }

    /// Gateway variant retains Unit ID so the Station can update the exact
    /// BModbusTcpGatewayDevice that owns the completed request.
    pub fn receive_routed(&mut self, bytes: &[u8]) -> Result<Vec<(u16, u8, DecodedResponse)>, TcpClientSessionError> {
        let frames = match self.decoder.push(bytes) {
            Ok(frames) => frames,
            Err(error) => {
                self.fail_connection();
                return Err(TcpClientSessionError::Response(error));
            }
        };
        let mut decoded = Vec::with_capacity(frames.len());
        for frame in frames {
            if frame.len() < 2 {
                self.fail_connection();
                return Err(TcpClientSessionError::Response(TcpClientResponseError::ShortFrame));
            }
            let received_id = u16::from_be_bytes([frame[0], frame[1]]);
            let expected_id = if self.pending.contains_key(&received_id) {
                received_id
            } else if self.runtime.disable_transaction_id_check && self.pending.len() == 1 {
                match self.pending.keys().next().copied() {
                    Some(id) => id,
                    None => {
                        self.fail_connection();
                        return Err(TcpClientSessionError::Response(TcpClientResponseError::Transport(
                            TransportError::UnknownTransaction(received_id),
                        )));
                    }
                }
            } else {
                self.fail_connection();
                return Err(TcpClientSessionError::Response(TcpClientResponseError::Transport(
                    TransportError::UnknownTransaction(received_id),
                )));
            };
            let Some(request) = self.pending.get(&expected_id).cloned() else {
                self.fail_connection();
                return Err(TcpClientSessionError::Response(TcpClientResponseError::Transport(
                    TransportError::UnknownTransaction(expected_id),
                )));
            };
            let unit_id = match &request {
                PendingRequest::Read { request, .. } => request.unit_id,
                PendingRequest::Write { request, .. } => request.unit_id,
                PendingRequest::ExceptionStatus { request, .. } => request.unit_id,
            };
            let response = match request {
                PendingRequest::Read { request, .. } => self.runtime.decode_read_response(expected_id, &request, &frame),
                PendingRequest::Write { request, .. } => self.runtime.decode_write_response(expected_id, &request, &frame),
                PendingRequest::ExceptionStatus { request, .. } => self.runtime.decode_exception_status_response(expected_id, request, &frame),
            };
            match response {
                Ok(response) => {
                    self.pending.remove(&expected_id);
                    decoded.push((expected_id, unit_id, response));
                }
                Err(error) => {
                    self.fail_connection();
                    return Err(TcpClientSessionError::Response(error));
                }
            }
        }
        Ok(decoded)
    }

    /// Expire requests whose Niagara sendSync/getResponse timeout elapsed.
    /// A request timeout does not tear down a healthy TCP socket.
    pub fn expire_timeouts(&mut self, now_ms: u64, timeout_ms: u64) -> Vec<(u16, u8)> {
        let expired: Vec<(u16, u8)> = self.pending.iter().filter_map(|(transaction_id, pending)| {
            let (unit_id, sent_at_ms) = match pending {
                PendingRequest::Read { request, sent_at_ms } => (request.unit_id, *sent_at_ms),
                PendingRequest::Write { request, sent_at_ms } => (request.unit_id, *sent_at_ms),
                PendingRequest::ExceptionStatus { request, sent_at_ms } => (request.unit_id, *sent_at_ms),
            };
            (now_ms.saturating_sub(sent_at_ms) >= timeout_ms).then_some((*transaction_id, unit_id))
        }).collect();
        for (transaction_id, _) in &expired {
            self.pending.remove(transaction_id);
            self.runtime.cancel_transaction(*transaction_id);
        }
        expired
    }

    pub fn pending_transactions(&self) -> usize { self.pending.len() }

    /// Retire one request from both the Niagara session table and transaction
    /// allocator without disconnecting the healthy TCP socket.
    pub fn cancel_transaction(&mut self, transaction_id: u16) -> bool {
        let removed = self.pending.remove(&transaction_id).is_some();
        self.runtime.cancel_transaction(transaction_id);
        removed
    }

    pub fn connect_failed(&mut self, error: impl Into<String>) {
        self.runtime.connect_failed(error);
        self.decoder.reset();
        self.pending.clear();
    }

    pub fn disconnected(&mut self) {
        self.runtime.disconnected();
        self.decoder.reset();
        self.pending.clear();
    }

    pub fn stop(&mut self) {
        self.runtime.stop();
        self.decoder.reset();
        self.pending.clear();
    }

    fn fail_connection(&mut self) {
        self.runtime.disconnected();
        self.decoder.reset();
        self.pending.clear();
    }
}

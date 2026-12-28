//! Niagara Modbus TCP client connection/session coordinator.
//! The Station host owns the operating-system socket; this module owns the
//! per-connection MBAP decoder, transaction table, request encoding and
//! response correlation so partial/coalesced reads cannot leak across peers.

use std::collections::{BTreeMap, BTreeSet};

use crate::profiles::TcpClientDeviceConfig;
use crate::protocol::{DecodedResponse, FileRecordReadRequest, FileRecordWriteRequest, ReadRequest, WriteRequest};
use crate::exception_status::ExceptionStatusRequest;
use crate::transport_runtime::{
    TcpClientFrameDecoder, TcpClientRequestError, TcpClientResponseError, TcpClientRuntime,
    TransportError, TransportPhase,
};

/// Niagara BModbusTcpNetwork/BModbusTcpDevice property-change result.
/// Endpoint or transaction identity changes require the Host to close and
/// reopen the socket; socket-option-only changes can be applied in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpClientConfigChange {
    Unchanged,
    SocketOptionsChanged,
    ReconnectRequired {
        previous_endpoint: String,
        next_endpoint: String,
    },
    /// A Niagara property draft is rejected before the active socket, pending
    /// transactions, or Station poll ownership are changed.
    RejectedInvalidEndpoint { address: String, port: u16 },
}

fn valid_tcp_client_endpoint(address: &str, port: u16) -> bool {
    if port == 0 || address.is_empty()
        || address != address.trim()
        || address.chars().any(char::is_whitespace)
    {
        return false;
    }
    if address.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    address.len() <= 253 && address.split('.').all(|label| {
        !label.is_empty() && label.len() <= 63
            && !label.starts_with('-') && !label.ends_with('-')
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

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
    FileRecordRead { request: FileRecordReadRequest, sent_at_ms: u64 },
    FileRecordWrite { request: FileRecordWriteRequest, sent_at_ms: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpClientSessionManager {
    pub runtime: TcpClientRuntime,
    decoder: TcpClientFrameDecoder,
    pending: BTreeMap<u16, PendingRequest>,
    diagnostics: crate::diagnostics::NetworkCommunicationCounters,
}

impl TcpClientSessionManager {
    pub fn from_config(config: &TcpClientDeviceConfig, maximum_buffer_bytes: usize) -> Self {
        Self {
            runtime: TcpClientRuntime::from_config(config),
            decoder: TcpClientFrameDecoder::new(maximum_buffer_bytes),
            pending: BTreeMap::new(),
            diagnostics: crate::diagnostics::NetworkCommunicationCounters::default(),
        }
    }

    pub fn diagnostics(&self) -> crate::diagnostics::NetworkCommunicationCounters { self.diagnostics }
    pub fn spy_snapshot(&self) -> crate::diagnostics::NetworkSpySnapshot { self.diagnostics.spy_snapshot() }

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
            diagnostics: crate::diagnostics::NetworkCommunicationCounters::default(),
        }
    }

    /// Port Niagara's changed() handling for the direct TCP Client profile.
    /// Pending ADUs are retired before an endpoint/Unit-ID/transaction-policy
    /// change is exposed to the Host. The Host owns closing the old socket and
    /// starts a new connect only after observing ReconnectRequired.
    pub fn apply_device_config_change(
        &mut self,
        config: &TcpClientDeviceConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
    ) -> TcpClientConfigChange {
        // Niagara BModbusTcpDevice.changed() must not tear down a working
        // connection for an invalid intermediate Property Sheet value.
        if !valid_tcp_client_endpoint(&config.ip_address, config.port) {
            return TcpClientConfigChange::RejectedInvalidEndpoint {
                address: config.ip_address.clone(),
                port: config.port,
            };
        }
        let previous_endpoint = format!("{}:{}", self.runtime.endpoint, self.runtime.port);
        let endpoint_changed =
            self.runtime.endpoint != config.ip_address || self.runtime.port != config.port;
        let transaction_policy_changed =
            self.runtime.default_unit_id != Some(config.device_address)
            || self.runtime.disable_transaction_id_check != config.disable_transaction_id_check
            || self.runtime.max_transaction_id != config.max_transaction_id;
        let socket_options_changed =
            self.runtime.socket_option_timeout_ms != network.socket_option_timeout_ms;

        if endpoint_changed || transaction_policy_changed {
            self.runtime.stop();
            self.decoder.reset();
            self.pending.clear();
            self.runtime.endpoint = config.ip_address.clone();
            self.runtime.port = config.port;
            self.runtime.default_unit_id = Some(config.device_address);
            self.runtime.disable_transaction_id_check = config.disable_transaction_id_check;
            self.runtime.max_transaction_id = config.max_transaction_id;
            self.runtime.socket_option_timeout_ms = network.socket_option_timeout_ms;
            return TcpClientConfigChange::ReconnectRequired {
                previous_endpoint,
                next_endpoint: format!("{}:{}", config.ip_address, config.port),
            };
        }

        self.runtime.socket_option_timeout_ms = network.socket_option_timeout_ms;
        if socket_options_changed {
            TcpClientConfigChange::SocketOptionsChanged
        } else {
            TcpClientConfigChange::Unchanged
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

    /// Queue a Niagara FC20 File Record read on the shared MBAP transaction lane.
    pub fn queue_file_record_read_at(
        &mut self, request: FileRecordReadRequest, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientSessionError> {
        if self.runtime.phase != TransportPhase::Connected {
            return Err(TcpClientSessionError::NotConnected);
        }
        self.runtime.validate_unit_id(request.unit_id)
            .map_err(TcpClientSessionError::Transport)?;
        let transaction_id = self.runtime.allocate_transaction_id()
            .map_err(TcpClientSessionError::Transport)?;
        let frame = match request.encode_tcp(transaction_id) {
            Ok(frame) => frame,
            Err(error) => {
                self.runtime.cancel_transaction(transaction_id);
                return Err(TcpClientSessionError::Request(TcpClientRequestError::Wire(error)));
            }
        };
        if self.pending.contains_key(&transaction_id) {
            self.fail_connection();
            return Err(TcpClientSessionError::TransactionIdCollision(transaction_id));
        }
        self.pending.insert(transaction_id, PendingRequest::FileRecordRead { request, sent_at_ms: now_ms });
        Ok((transaction_id, frame))
    }

    /// Queue a Niagara FC21 File Record write; its response must echo the complete request.
    pub fn queue_file_record_write_at(
        &mut self, request: FileRecordWriteRequest, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientSessionError> {
        if self.runtime.phase != TransportPhase::Connected {
            return Err(TcpClientSessionError::NotConnected);
        }
        let transaction_id = self.runtime.allocate_transaction_id()
            .map_err(TcpClientSessionError::Transport)?;
        let frame = match request.encode_tcp(transaction_id) {
            Ok(frame) => frame,
            Err(error) => {
                self.runtime.cancel_transaction(transaction_id);
                return Err(TcpClientSessionError::Request(TcpClientRequestError::Wire(error)));
            }
        };
        if self.pending.contains_key(&transaction_id) {
            self.fail_connection();
            return Err(TcpClientSessionError::TransactionIdCollision(transaction_id));
        }
        self.pending.insert(transaction_id, PendingRequest::FileRecordWrite { request, sent_at_ms: now_ms });
        Ok((transaction_id, frame))
    }

    pub fn queue_write(&mut self, request: WriteRequest) -> Result<(u16, Vec<u8>), TcpClientSessionError> {
        self.queue_write_at(request, 0)
    }

    /// Atomically allocate a group of Niagara preset writes. If any frame
    /// cannot be encoded or a transaction ID collides, all earlier allocations
    /// in this logical command are retired before returning the error.
    pub fn queue_write_batch_at(
        &mut self, requests: &[WriteRequest], now_ms: u64,
    ) -> Result<Vec<(u16, Vec<u8>)>, TcpClientSessionError> {
        if self.runtime.phase != TransportPhase::Connected {
            return Err(TcpClientSessionError::NotConnected);
        }
        let mut queued = Vec::with_capacity(requests.len());
        for request in requests {
            match self.queue_write_at(request.clone(), now_ms) {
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
        let buffered_before = self.decoder.buffered_bytes();
        let frames = match self.decoder.push(bytes) {
            Ok(frames) => frames,
            Err(error) => {
                self.fail_connection();
                return Err(TcpClientSessionError::Response(error));
            }
        };
        let decoded_any_frames = !frames.is_empty();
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
                self.diagnostics.record_transaction_id_error();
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
                PendingRequest::FileRecordRead { request, .. } => request.unit_id,
                PendingRequest::FileRecordWrite { request, .. } => request.unit_id,
            };
            let response = match request {
                PendingRequest::Read { request, .. } => self.runtime.decode_read_response(expected_id, &request, &frame),
                PendingRequest::Write { request, .. } => self.runtime.decode_write_response(expected_id, &request, &frame),
                PendingRequest::ExceptionStatus { request, .. } => self.runtime.decode_exception_status_response(expected_id, request, &frame),
                PendingRequest::FileRecordRead { request, .. } => {
                    decode_file_record_tcp_response(expected_id, &frame, !self.runtime.disable_transaction_id_check, |payload| request.decode_response_payload(payload))
                }
                PendingRequest::FileRecordWrite { request, .. } => {
                    decode_file_record_tcp_response(expected_id, &frame, |payload| request.decode_response_payload(payload))
                }
            };
            match response {
                Ok(response) => {
                    self.pending.remove(&expected_id);
                    // FC20/FC21 use their request-owned decoder rather than the
                    // generic transport decoder; retire the shared allocator ID
                    // here as well. This is idempotent for existing request types.
                    self.runtime.cancel_transaction(expected_id);
                    decoded.push((expected_id, unit_id, response));
                }
                Err(error) => {
                    self.fail_connection();
                    return Err(TcpClientSessionError::Response(error));
                }
            }
        }
        if self.decoder.buffered_bytes() > 0 && (buffered_before == 0 || decoded_any_frames) {
            self.diagnostics.record_partial_rx_message();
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
                PendingRequest::FileRecordRead { request, sent_at_ms } => (request.unit_id, *sent_at_ms),
                PendingRequest::FileRecordWrite { request, sent_at_ms } => (request.unit_id, *sent_at_ms),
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



/// Validate MBAP framing and transaction correlation before delegating FC20/FC21
/// PDU validation to the exact original Niagara request.
fn decode_file_record_tcp_response(
    expected_transaction_id: u16,
    frame: &[u8],
    validate_transaction_id: bool,
    decode_payload: impl FnOnce(&[u8]) -> Result<DecodedResponse, crate::protocol::WireError>,
) -> Result<DecodedResponse, TcpClientResponseError> {
    if frame.len() < 9 { return Err(TcpClientResponseError::ShortFrame); }
    let received = u16::from_be_bytes([frame[0], frame[1]]);
    if validate_transaction_id && received != expected_transaction_id {
        return Err(TcpClientResponseError::Transport(TransportError::UnexpectedTransactionId {
            expected: expected_transaction_id, received,
        }));
    }
    let protocol_id = u16::from_be_bytes([frame[2], frame[3]]);
    if protocol_id != 0 { return Err(TcpClientResponseError::InvalidMbapProtocolId(protocol_id)); }
    let declared = usize::from(u16::from_be_bytes([frame[4], frame[5]]));
    if declared != frame.len() - 6 {
        return Err(TcpClientResponseError::InvalidMbapLength { declared });
    }
    decode_payload(&frame[6..]).map_err(TcpClientResponseError::Wire)
}

/// Errors crossing the Niagara TCP Client → PollGroup → Station point path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpClientStationError {
    Session(TcpClientSessionError),
    Poll(crate::poll_group::PollGroupTransportError),
    Bridge(crate::station_bridge::BridgeError),
    PollAlreadyPending(usize),
    PointPollAlreadyPending(u64),
    InvalidSpan(usize),
    IncompleteResponseBatch, 
    BatchIdExhausted,
    Preset(crate::preset::PresetPlanError),
    Ping(crate::config::PingRequestError),
    PingAlreadyPending,
    Discovery(crate::discovery::DiscoveryError),
    Scheduler(crate::poll_scheduler::PollSchedulerError),
    Config(crate::config::PollConfigError),
    ClientStringRecord(crate::client_string_record::ClientStringRecordManagerError),
    ExceptionStatus(crate::exception_status::ExceptionStatusError),
}
impl From<crate::preset::PresetPlanError> for TcpClientStationError {
    fn from(value: crate::preset::PresetPlanError) -> Self { Self::Preset(value) }
}
impl From<crate::discovery::DiscoveryError> for TcpClientStationError {
    fn from(value: crate::discovery::DiscoveryError) -> Self { Self::Discovery(value) }
}
impl From<TcpClientSessionError> for TcpClientStationError {
    fn from(value: TcpClientSessionError) -> Self { Self::Session(value) }
}
impl From<crate::poll_group::PollGroupTransportError> for TcpClientStationError {
    fn from(value: crate::poll_group::PollGroupTransportError) -> Self { Self::Poll(value) }
}
impl From<crate::station_bridge::BridgeError> for TcpClientStationError {
    fn from(value: crate::station_bridge::BridgeError) -> Self { Self::Bridge(value) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingStationPoll {
    span_index: usize,
    chunks: Vec<crate::runtime::ReadChunk>,
    response_buffer_bytes: usize,
    transaction_ids: Vec<u16>,
    responses: Vec<Option<DecodedResponse>>,
}

/// One individual Niagara ProxyExt read, correlated independently from
/// device PollGroup spans but sharing the same MBAP transaction/session lane.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ScheduledDevicePollGroup {
    span_index: usize,
    item: crate::poll_group::PollGroupItem,
    wire_mode: crate::runtime::ClientWireMode,
    unit_id: u8,
    rate: crate::poll_scheduler::PollRate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingStationPointPoll {
    proxy_id: u64,
    chunks: Vec<crate::runtime::ReadChunk>,
    transaction_ids: Vec<u16>,
    response_buffer_bytes: usize,
    responses: Vec<Option<DecodedResponse>>,
}

/// One Station-owned Niagara TCP client device. It coordinates the real
/// socket adapter's connect/read/write callbacks with PollGroup planning,
/// MBAP transaction correlation, original-buffer assembly and proxy fan-out.
/// The OS socket and reconnect timer remain Host-owned.
pub struct TcpClientStationRuntime {
    session: TcpClientSessionManager,
    device: crate::runtime::ClientDeviceRuntime,
    bridge: crate::station_bridge::StationModbusBridge,
    pending_polls: BTreeMap<u64, PendingStationPoll>,
    transaction_to_poll: BTreeMap<u16, u64>,
    span_to_poll: BTreeMap<usize, u64>,
    pending_point_polls: BTreeMap<u64, PendingStationPointPoll>,
    transaction_to_point_poll: BTreeMap<u16, u64>,
    next_poll_id: u64,
    completed_write_responses: Vec<(u16, u8, DecodedResponse)>,
    /// Per-socket correlation keeps identical MBAP IDs on different TCP devices isolated.
    managed_client_string_record_operations: BTreeMap<u16, u64>,
    /// Niagara BModbusClientExceptionStatus components keyed by Station device ID.
    exception_statuses: BTreeMap<u64, crate::exception_status::ExceptionStatusRuntime>,
    exception_status_transactions: BTreeMap<u16, u64>,
    scheduled_exception_status_units: BTreeMap<u64, u8>,
    completed_exception_status_responses: Vec<(u64, DecodedResponse)>,
    expired_write_transactions: Vec<(u16, u8)>,
    pending_discovery_transactions: BTreeMap<u16, (u8, crate::discovery::DiscoveryProbeStrategy)>,
    completed_discovery_responses: Vec<(u8, crate::discovery::DiscoveryProbeStrategy, DecodedResponse)>,
    expired_discovery_unit_ids: Vec<u8>,
    pending_ping_transactions: BTreeSet<u16>,
    poll_scheduler: crate::poll_scheduler::StationPollScheduler,
    scheduled_proxy_unit_ids: BTreeMap<u64, u8>,
    scheduled_device_groups: BTreeMap<u64, ScheduledDevicePollGroup>,
    /// Scheduler group ID -> the ProxyExt members being read individually
    /// because Niagara's Device PollGroup is detached from its device.
    scheduled_fallback_proxy_ids: BTreeMap<u64, BTreeSet<u64>>,
}
impl TcpClientStationRuntime {
    /// Station-level Niagara changed() bridge. Retires all pending point polls
    /// before asking the Host to replace a socket whose endpoint or Unit-ID
    /// identity changed. Socket timeout changes preserve in-flight requests.
    pub fn apply_device_config_change(
        &mut self,
        config: &TcpClientDeviceConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
    ) -> TcpClientConfigChange {
        // Validate before clear_pending(): rejected drafts must leave all
        // Station poll leases and in-flight requests intact.
        if !valid_tcp_client_endpoint(&config.ip_address, config.port) {
            return TcpClientConfigChange::RejectedInvalidEndpoint {
                address: config.ip_address.clone(),
                port: config.port,
            };
        }
        let endpoint_or_identity_changed =
            self.session.runtime.endpoint != config.ip_address
            || self.session.runtime.port != config.port
            || self.session.runtime.default_unit_id != Some(config.device_address)
            || self.session.runtime.disable_transaction_id_check != config.disable_transaction_id_check
            || self.session.runtime.max_transaction_id != config.max_transaction_id;
        if endpoint_or_identity_changed {
            self.clear_pending("TCP client configuration changed; pending poll retired");
        }
        self.session.apply_device_config_change(config, network)
    }

    /// Configuration-change wrapper that also retires this socket's managed
    /// String Record operations when Niagara requires a reconnect.
    pub fn apply_device_config_change_with_managed_client_string_records(
        &mut self,
        config: &TcpClientDeviceConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
    ) -> TcpClientConfigChange {
        let change = self.apply_device_config_change(config, network);
        if matches!(&change, TcpClientConfigChange::ReconnectRequired { .. }) {
            self.cancel_managed_client_string_record_operations(manager);
        }
        change
    }

    /// Niagara BModbusClientProxyExt.started(): register writable ownership in Station.
    pub fn start_client_proxy(&mut self, proxy_id: u64) -> Result<(), TcpClientStationError> {
        self.bridge.start_client_proxy(proxy_id, &mut self.device)
            .map_err(TcpClientStationError::Bridge)
    }

    /// Niagara BModbusClientProxyExt.subscribed(): assign the current Device PollGroup.
    pub fn subscribe_client_proxy(&mut self, proxy_id: u64) -> Result<(), TcpClientStationError> {
        self.bridge.subscribe_client_proxy(proxy_id, &self.device)
            .map_err(TcpClientStationError::Bridge)
    }

    /// Niagara BModbusClientProxyExt.stopped()/unsubscribed(): release writable ownership.
    pub fn stop_client_proxy(&mut self, proxy_id: u64) -> Result<(), TcpClientStationError> {
        self.bridge.stop_client_proxy(proxy_id, &mut self.device)
            .map_err(TcpClientStationError::Bridge)
    }

    /// Niagara ProxyExt changed(dataAddress) update through the canonical Station bridge.
    pub fn update_client_proxy_config(
        &mut self,
        proxy_id: u64,
        config: crate::runtime::ClientProxyConfig,
    ) -> Result<(), TcpClientStationError> {
        if let Some(batch) = self.pending_polls.values().next() {
            return Err(TcpClientStationError::PollAlreadyPending(batch.span_index));
        }
        if let Some(batch) = self.pending_point_polls.values().next() {
            return Err(TcpClientStationError::PointPollAlreadyPending(batch.proxy_id));
        }
        self.bridge.update_client_proxy_config(proxy_id, config, &mut self.device)
            .map_err(TcpClientStationError::Bridge)
    }

    /// Station equivalent of BModbusClientDevice.changed(baseAddress/devicePollConfig):
    /// update poll spans and rebuild every subscribed ProxyExt assignment atomically
    /// with respect to in-flight read batches.
    pub fn set_device_poll_spans_and_rebuild_proxy_subscriptions(
        &mut self,
        spans: Vec<crate::runtime::PollSpan>,
    ) -> Result<usize, TcpClientStationError> {
        if let Some(batch) = self.pending_polls.values().next() {
            return Err(TcpClientStationError::PollAlreadyPending(batch.span_index));
        }
        if let Some(batch) = self.pending_point_polls.values().next() {
            return Err(TcpClientStationError::PointPollAlreadyPending(batch.proxy_id));
        }
        self.device.set_poll_spans(spans);
        let snapshot = self.device.clone();
        self.bridge.rebuild_all_client_proxy_subscriptions(&snapshot)
            .map_err(TcpClientStationError::Bridge)
    }

    pub fn diagnostics(&self) -> crate::diagnostics::NetworkCommunicationCounters { self.session.diagnostics() }
    pub fn network_spy_snapshot(&self) -> crate::diagnostics::NetworkSpySnapshot { self.session.spy_snapshot() }
    pub fn device_diagnostics(&self) -> crate::diagnostics::DeviceCommunicationCounters { self.device.diagnostics() }
    pub fn device_spy_snapshot(&self) -> crate::diagnostics::DeviceSpySnapshot { self.device.spy_snapshot() }
    pub fn from_config(
        config: &TcpClientDeviceConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
        maximum_buffer_bytes: usize,
        max_fails_until_down: u32,
        bridge: crate::station_bridge::StationModbusBridge,
    ) -> Self {
        Self {
            session: TcpClientSessionManager::from_config_with_network(
                config, network, maximum_buffer_bytes,
            ),
            device: crate::runtime::ClientDeviceRuntime::new(max_fails_until_down),
            bridge,
            pending_polls: BTreeMap::new(),
            transaction_to_poll: BTreeMap::new(),
            span_to_poll: BTreeMap::new(),
            pending_point_polls: BTreeMap::new(),
            transaction_to_point_poll: BTreeMap::new(),
            next_poll_id: 1,
            completed_write_responses: Vec::new(),
            managed_client_string_record_operations: BTreeMap::new(),
            exception_statuses: BTreeMap::new(),
            exception_status_transactions: BTreeMap::new(),
            scheduled_exception_status_units: BTreeMap::new(),
            completed_exception_status_responses: Vec::new(),
            expired_write_transactions: Vec::new(),
            pending_discovery_transactions: BTreeMap::new(),
            completed_discovery_responses: Vec::new(),
            expired_discovery_unit_ids: Vec::new(),
            pending_ping_transactions: BTreeSet::new(),
            poll_scheduler: crate::poll_scheduler::StationPollScheduler::new(
                crate::poll_scheduler::PollSchedulerConfig::default(),
            ).expect("default Modbus poll scheduler config is valid"),
            scheduled_proxy_unit_ids: BTreeMap::new(),
            scheduled_device_groups: BTreeMap::new(),
            scheduled_fallback_proxy_ids: BTreeMap::new(),
        }
    }

    /// Register a Station ProxyExt in Niagara's periodic poll scheduler.
    pub fn register_scheduled_proxy_poll(
        &mut self, proxy_id: u64, unit_id: u8, rate: crate::poll_scheduler::PollRate, now_ms: u64,
    ) -> Result<(), TcpClientStationError> {
        self.bridge.client_proxy_poll_config(proxy_id)?;
        self.poll_scheduler.subscribe(proxy_id, rate, now_ms)
            .map_err(TcpClientStationError::Scheduler)?;
        self.scheduled_proxy_unit_ids.insert(proxy_id, unit_id);
        Ok(())
    }

    /// Register a Niagara BModbusClientExceptionStatus.poll() in the shared
    /// Station PollScheduler. Its pollable ID is the Station device/component ID.
    pub fn register_scheduled_exception_status_poll(
        &mut self,
        device_id: u64,
        unit_id: u8,
        rate: crate::poll_scheduler::PollRate,
        now_ms: u64,
    ) -> Result<(), TcpClientStationError> {
        if self.scheduled_proxy_unit_ids.contains_key(&device_id)
            || self.scheduled_device_groups.contains_key(&device_id)
            || self.scheduled_exception_status_units.contains_key(&device_id)
        {
            return Err(TcpClientStationError::Scheduler(
                crate::poll_scheduler::PollSchedulerError::DuplicatePollable(device_id),
            ));
        }
        self.poll_scheduler.subscribe(device_id, rate, now_ms)
            .map_err(TcpClientStationError::Scheduler)?;
        let component = self.exception_statuses.entry(device_id).or_default();
        component.set_poll_frequency(rate);
        let enabled = component.enabled;
        self.scheduled_exception_status_units.insert(device_id, unit_id);
        if !enabled {
            self.poll_scheduler.set_pollable_enabled(device_id, false)
                .map_err(TcpClientStationError::Scheduler)?;
        }
        Ok(())
    }

    pub fn unregister_scheduled_exception_status_poll(
        &mut self,
        device_id: u64,
    ) -> Result<(), TcpClientStationError> {
        self.scheduled_exception_status_units.remove(&device_id)
            .ok_or(TcpClientStationError::Scheduler(
                crate::poll_scheduler::PollSchedulerError::UnknownPollable(device_id),
            ))?;
        if self.poll_scheduler.in_flight() == Some(device_id) {
            if let Some(transaction_id) = self.exception_status_transactions.iter()
                .find_map(|(transaction_id, owner)| (*owner == device_id).then_some(*transaction_id))
            {
                self.session.cancel_transaction(transaction_id);
                self.exception_status_transactions.remove(&transaction_id);
            }
            self.completed_exception_status_responses.retain(|(owner, _)| *owner != device_id);
            let _ = self.poll_scheduler.retry_poll(device_id);
        }
        self.poll_scheduler.unsubscribe(device_id)
            .map_err(TcpClientStationError::Scheduler)?;
        Ok(())
    }

    /// Register a Niagara Device Poll Config row as a scheduler pollable.
    /// Its item is the canonical row snapshot built by PollConfigTable.
    pub fn register_scheduled_device_poll_group(
        &mut self, scheduler_id: u64, span_index: usize,
        item: crate::poll_group::PollGroupItem,
        wire_mode: crate::runtime::ClientWireMode, unit_id: u8,
        rate: crate::poll_scheduler::PollRate, now_ms: u64,
    ) -> Result<(), TcpClientStationError> {
        if span_index >= self.device.poll_spans.len() {
            return Err(TcpClientStationError::InvalidSpan(span_index));
        }
        if self.scheduled_proxy_unit_ids.contains_key(&scheduler_id)
            || self.scheduled_device_groups.contains_key(&scheduler_id) {
            return Err(TcpClientStationError::Scheduler(
                crate::poll_scheduler::PollSchedulerError::DuplicatePollable(scheduler_id),
            ));
        }
        self.poll_scheduler.subscribe(scheduler_id, rate, now_ms)
            .map_err(TcpClientStationError::Scheduler)?;
        self.scheduled_device_groups.insert(scheduler_id, ScheduledDevicePollGroup {
            span_index, item, wire_mode, unit_id, rate,
        });
        Ok(())
    }

    /// Materialize the complete Niagara Poll Config table as scheduled
    /// Device PollGroups. Per-row rates are derived from subscribed ProxyExts:
    /// fastest member wins; an empty group follows Niagara's Slow default.
    pub fn register_scheduled_poll_config_table(
        &mut self, table: &crate::config::PollConfigTable, device_attached: bool,
        wire_mode: crate::runtime::ClientWireMode, unit_id: u8,
        scheduler_ids: &[u64], proxy_rates_by_group: &[Vec<crate::poll_scheduler::PollRate>],
        now_ms: u64,
    ) -> Result<(), TcpClientStationError> {
        let items = table.to_poll_group_items(device_attached)
            .map_err(TcpClientStationError::Config)?;
        if scheduler_ids.len() != items.len() || proxy_rates_by_group.len() != items.len() {
            return Err(TcpClientStationError::Config(crate::config::PollConfigError::InvalidStartAddress));
        }
        let mut registered = Vec::new();
        for (span_index, item) in items.into_iter().enumerate() {
            let scheduler_id = scheduler_ids[span_index];
            let rate = crate::poll_scheduler::effective_group_poll_frequency(
                &proxy_rates_by_group[span_index],
            );
            if let Err(error) = self.register_scheduled_device_poll_group(
                scheduler_id, span_index, item, wire_mode, unit_id, rate, now_ms,
            ) {
                for id in registered {
                    let _ = self.unregister_scheduled_device_poll_group(id);
                }
                return Err(error);
            }
            registered.push(scheduler_id);
        }
        Ok(())
    }

    pub fn unregister_scheduled_device_poll_group(
        &mut self, scheduler_id: u64,
    ) -> Result<(), TcpClientStationError> {
        // Niagara unregister/changed retires both normal grouped reads and
        // detached per-ProxyExt fallback reads before removing the scheduler
        // identity. Cancel MBAP correlation so late frames cannot publish.
        if let Some(group) = self.scheduled_device_groups.get(&scheduler_id).cloned() {
            if let Some(poll_id) = self.span_to_poll.remove(&group.span_index) {
                if let Some(batch) = self.pending_polls.remove(&poll_id) {
                    for transaction_id in batch.transaction_ids {
                        self.transaction_to_poll.remove(&transaction_id);
                        self.session.cancel_transaction(transaction_id);
                    }
                    let _ = self.bridge.complete_client_device_poll(
                        &mut self.device,
                        batch.span_index,
                        Err("Device PollGroup unregistered; pending read retired".to_owned()),
                    );
                }
            }
        }
        if let Some(proxy_ids) = self.scheduled_fallback_proxy_ids.get(&scheduler_id).cloned() {
            self.rollback_detached_proxy_polls(
                &proxy_ids,
                "detached PollGroup unregistered; pending ProxyExt read retired",
            );
            self.scheduled_fallback_proxy_ids.remove(&scheduler_id);
        }
        self.poll_scheduler.unsubscribe(scheduler_id)
            .map_err(TcpClientStationError::Scheduler)?;
        self.scheduled_device_groups.remove(&scheduler_id);
        Ok(())
    }

    pub fn unregister_scheduled_proxy_poll(
        &mut self, proxy_id: u64,
    ) -> Result<(), TcpClientStationError> {
        // Retire the entire MBAP read batch before removing the scheduler
        // subscription; sibling chunks must not publish after ProxyExt removal.
        let poll_ids: Vec<u64> = self.pending_point_polls.iter()
            .filter_map(|(poll_id, batch)| (batch.proxy_id == proxy_id).then_some(*poll_id))
            .collect();
        for poll_id in poll_ids {
            if let Some(batch) = self.pending_point_polls.remove(&poll_id) {
                for transaction_id in batch.transaction_ids {
                    self.transaction_to_point_poll.remove(&transaction_id);
                    self.session.cancel_transaction(transaction_id);
                }
                let _ = self.bridge.complete_client_point_poll(
                    proxy_id, Err("ProxyExt poll unregistered; pending MBAP batch retired".to_owned()),
                );
            }
        }
        self.poll_scheduler.unsubscribe(proxy_id)
            .map_err(TcpClientStationError::Scheduler)?;
        self.scheduled_proxy_unit_ids.remove(&proxy_id);
        Ok(())
    }

    pub fn poll_scheduler_mut(&mut self) -> &mut crate::poll_scheduler::StationPollScheduler {
        &mut self.poll_scheduler
    }

    /// Atomically restore all persisted ProxyExt poll subscriptions after a
    /// Station load/restart. Duplicate IDs or stale ProxyExt bindings leave
    /// the currently active scheduler untouched.
    pub fn restore_scheduled_proxy_polls(
        &mut self, registrations: &[(u64, u8, crate::poll_scheduler::PollRate)],
        now_ms: u64,
    ) -> Result<(), TcpClientStationError> {
        let mut next = crate::poll_scheduler::StationPollScheduler::new(
            self.poll_scheduler.config(),
        ).map_err(TcpClientStationError::Scheduler)?;
        let mut unit_ids = BTreeMap::new();
        for (proxy_id, unit_id, rate) in registrations {
            self.bridge.client_proxy_poll_config(*proxy_id)?;
            next.subscribe(*proxy_id, *rate, now_ms)
                .map_err(TcpClientStationError::Scheduler)?;
            unit_ids.insert(*proxy_id, *unit_id);
        }
        for (scheduler_id, group) in &self.scheduled_device_groups {
            next.subscribe(*scheduler_id, group.rate, now_ms)
                .map_err(TcpClientStationError::Scheduler)?;
        }
        self.poll_scheduler = next;
        self.scheduled_proxy_unit_ids = unit_ids;
        Ok(())
    }

    /// Host pump calls this on each scheduler tick. The selected ProxyExt is
    /// queued through the same Station MBAP transaction manager as manual polls.
    pub fn schedule_due_proxy_poll(
        &mut self, now_ms: u64,
    ) -> Result<Option<Vec<(u16, Vec<u8>)>>, TcpClientStationError> {
        if !self.pending_point_polls.is_empty() || !self.pending_polls.is_empty()
            || !self.exception_status_transactions.is_empty()
        {
            return Ok(None);
        }
        let Some(pollable_id) = self.poll_scheduler.next_due(now_ms) else { return Ok(None); };
        if let Some(unit_id) = self.scheduled_exception_status_units.get(&pollable_id).copied() {
            return match self.queue_exception_status(pollable_id, unit_id, now_ms) {
                Ok((transaction_id, frame)) => Ok(Some(vec![(transaction_id, frame)])),
                Err(error) => {
                    let _ = self.poll_scheduler.retry_poll(pollable_id);
                    Err(error)
                }
            };
        }
        if let Some(group) = self.scheduled_device_groups.get(&pollable_id).cloned() {
            if let crate::poll_group::PollGroupItem::Device(work) = &group.item {
                if work.enabled && !work.device_attached {
                    let proxy_ids = self.bridge.client_proxy_ids_for_poll_span(group.span_index);
                    if proxy_ids.is_empty() {
                        self.poll_scheduler.complete_poll(pollable_id, now_ms)
                            .map_err(TcpClientStationError::Scheduler)?;
                        return Ok(None);
                    }
                    let mut queued = Vec::new();
                    let mut registered = BTreeSet::new();
                    for proxy_id in proxy_ids {
                        let config = match self.bridge.client_proxy_unsubscribed_poll_config(
                            proxy_id, group.span_index,
                        ) {
                            Ok(config) => config,
                            Err(error) => {
                                self.rollback_detached_proxy_polls(&registered, "detached PollGroup validation failed");
                                let _ = self.poll_scheduler.complete_poll(pollable_id, now_ms);
                                return Err(TcpClientStationError::Bridge(error));
                            }
                        };
                        match self.queue_proxy_poll_with_config(
                            proxy_id, &config, group.wire_mode, group.unit_id, now_ms,
                        ) {
                            Ok(frames) => {
                                queued.extend(frames);
                                registered.insert(proxy_id);
                            }
                            Err(error) => {
                                self.rollback_detached_proxy_polls(&registered, "detached PollGroup queue rollback");
                                let _ = self.poll_scheduler.complete_poll(pollable_id, now_ms);
                                return Err(error);
                            }
                        }
                    }
                    self.scheduled_fallback_proxy_ids.insert(pollable_id, registered);
                    return Ok(Some(queued));
                }
            }
            match self.queue_poll_group(
                group.span_index, &group.item, group.wire_mode, group.unit_id, now_ms,
            ) {
                Ok(requests) => {
                    if requests.is_empty() {
                        self.poll_scheduler.complete_poll(pollable_id, now_ms)
                            .map_err(TcpClientStationError::Scheduler)?;
                        return Ok(None);
                    }
                    return Ok(Some(requests));
                },
                Err(error) => {
                    let _ = self.poll_scheduler.complete_poll(pollable_id, now_ms);
                    return Err(error);
                }
            }
        }
        let proxy_id = pollable_id;
        let unit_id = match self.scheduled_proxy_unit_ids.get(&proxy_id).copied() {
            Some(unit_id) => unit_id,
            None => {
                let _ = self.poll_scheduler.complete_poll(proxy_id, now_ms);
                return Err(TcpClientStationError::Scheduler(
                    crate::poll_scheduler::PollSchedulerError::UnknownPollable(proxy_id),
                ));
            }
        };
        match self.queue_proxy_poll(
            proxy_id, crate::runtime::ClientWireMode::TcpOrRtu,
            unit_id, now_ms,
        ) {
            Ok(requests) => Ok(Some(requests)),
            Err(error) => {
                let _ = self.poll_scheduler.complete_poll(proxy_id, now_ms);
                Err(error)
            }
        }
    }

    /// Timestamped response entry point for Host pumps. A completed or failed
    /// individual ProxyExt transaction releases the scheduler's single-flight slot.
    pub fn receive_at(
        &mut self, bytes: &[u8], now_ms: u64,
    ) -> Result<usize, TcpClientStationError> {
        let result = self.receive(bytes);
        if result.is_err() {
            self.fail_pending_exception_status(
                "TCP receive failed or connection was reset", Some(now_ms),
            );
            return result;
        }
        self.drain_exception_status_responses(now_ms);
        if let Some(pollable_id) = self.poll_scheduler.in_flight() {
            let point_pending = if let Some(proxy_ids) = self.scheduled_fallback_proxy_ids.get(&pollable_id) {
                self.pending_point_polls.values().any(|poll| proxy_ids.contains(&poll.proxy_id))
            } else {
                self.pending_point_polls.values().any(|poll| poll.proxy_id == pollable_id)
            };
            let group_pending = self.scheduled_device_groups.get(&pollable_id)
                .map(|group| self.span_to_poll.contains_key(&group.span_index)).unwrap_or(false);
            let exception_status_pending = self.exception_status_transactions.values()
                .any(|device_id| *device_id == pollable_id);
            if !point_pending && !group_pending && !exception_status_pending {
                self.scheduled_fallback_proxy_ids.remove(&pollable_id);
                self.poll_scheduler.complete_poll(pollable_id, now_ms)
                    .map_err(TcpClientStationError::Scheduler)?;
            }
        }
        result
    }

    /// Queue one explicitly configured Discover probe through the same MBAP
    /// transaction allocator and response decoder as normal Station reads.
    pub fn queue_discovery_probe(
        &mut self,
        job: &mut crate::discovery::DiscoveryJob,
        strategy: &crate::discovery::DiscoveryProbeStrategy,
        now_ms: u64,
    ) -> Result<Option<(u16, Vec<u8>)>, TcpClientStationError> {
        let Some(request) = job.next_probe_request(strategy)? else { return Ok(None) };
        let unit_id = request.unit_id;
        match self.session.queue_read_at(request, now_ms) {
            Ok((transaction_id, frame)) => {
                self.pending_discovery_transactions.insert(transaction_id, (unit_id, strategy.clone()));
                self.device.record_request_count(1);
                Ok(Some((transaction_id, frame)))
            }
            Err(error) => {
                job.release_probe_for_retry(unit_id)?;
                Err(TcpClientStationError::Session(error))
            }
        }
    }

    /// Roll back a Discover request when Host TX admission fails before bytes
    /// leave the process. Removes both the MBAP transaction and Unit-ID lease.
    pub fn cancel_discovery_probe(
        &mut self,
        transaction_id: u16,
        unit_id: u8,
        job: &mut crate::discovery::DiscoveryJob,
    ) -> Result<bool, crate::discovery::DiscoveryError> {
        match self.pending_discovery_transactions.remove(&transaction_id) {
            Some((expected, _strategy)) if expected == unit_id => {
                self.session.cancel_transaction(transaction_id);
                job.release_probe_for_retry(unit_id)?;
                Ok(true)
            }
            Some((expected, strategy)) => {
                self.pending_discovery_transactions.insert(transaction_id, (expected, strategy));
                Err(crate::discovery::DiscoveryError::ProbeResultUnitMismatch {
                    expected, actual: unit_id,
                })
            }
            None => Ok(false),
        }
    }

    /// Apply completed MBAP replies and timeouts directly to the active Station
    /// Discover job. A valid Modbus exception is retained as positive evidence.
    pub fn apply_discovery_completions(
        &mut self,
        job: &mut crate::discovery::DiscoveryJob,
    ) -> Result<usize, crate::discovery::DiscoveryError> {
        let responses = std::mem::take(&mut self.completed_discovery_responses);
        let expired = std::mem::take(&mut self.expired_discovery_unit_ids);
        let mut applied = 0usize;
        let mut response_iter = responses.into_iter();
        while let Some(item) = response_iter.next() {
            let (unit_id, strategy, response) = &item;
            if let Err(error) = job.record_probe_response(*unit_id, strategy, response) {
                self.completed_discovery_responses.push(item);
                self.completed_discovery_responses.extend(response_iter);
                self.expired_discovery_unit_ids.extend(expired);
                return Err(error);
            }
            applied += 1;
        }
        let mut expired_iter = expired.into_iter();
        while let Some(unit_id) = expired_iter.next() {
            if let Err(error) = job.record_no_response(unit_id) {
                self.expired_discovery_unit_ids.push(unit_id);
                self.expired_discovery_unit_ids.extend(expired_iter);
                return Err(error);
            }
            applied += 1;
        }
        Ok(applied)
    }

    pub fn take_discovery_responses(&mut self) -> Vec<(u8, crate::discovery::DiscoveryProbeStrategy, DecodedResponse)> {
        std::mem::take(&mut self.completed_discovery_responses)
    }

    pub fn take_expired_discovery_unit_ids(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.expired_discovery_unit_ids)
    }

    /// Host calls connected() only after the OS socket connect succeeds.
    pub fn begin_connect(&mut self, enabled: bool) -> Result<(), TcpClientStationError> {
        self.session.begin_connect(enabled).map_err(|error| {
            TcpClientStationError::Session(TcpClientSessionError::Transport(error))
        })
    }
    pub fn connected(&mut self) {
        self.clear_pending("TCP connection established; previous poll batch retired");
        self.session.connected();
    }
    pub fn connect_failed(&mut self, error: impl Into<String>) {
        self.clear_pending("TCP connect failed");
        self.session.connect_failed(error);
    }
    pub fn disconnected(&mut self) {
        self.clear_pending("TCP connection closed");
        self.session.disconnected();
    }
    pub fn stop(&mut self) {
        self.clear_pending("TCP client stopped");
        self.session.stop();
        self.device.stop_polling();
    }

    /// Install/update one Niagara BModbusClientExceptionStatus component.
    pub fn set_exception_status_component(
        &mut self,
        device_id: u64,
        component: crate::exception_status::ExceptionStatusRuntime,
    ) {
        let enabled = component.enabled;
        let frequency = component.poll_frequency;
        self.exception_statuses.insert(device_id, component);
        if self.scheduled_exception_status_units.contains_key(&device_id) {
            let _ = self.poll_scheduler.set_pollable_enabled(device_id, enabled);
            let _ = self.poll_scheduler.set_frequency(device_id, frequency);
        }
    }

    /// Keep Niagara enabled/BIStatus changes synchronized with poll subscription.
    pub fn set_exception_status_enabled(
        &mut self,
        device_id: u64,
        enabled: bool,
    ) -> Result<(), TcpClientStationError> {
        self.exception_statuses.entry(device_id).or_default().set_enabled(enabled);
        if self.scheduled_exception_status_units.contains_key(&device_id) {
            self.poll_scheduler.set_pollable_enabled(device_id, enabled)
                .map_err(TcpClientStationError::Scheduler)?;
            if enabled {
                self.poll_scheduler.give_dibs(device_id)
                    .map_err(TcpClientStationError::Scheduler)?;
            }
        }
        Ok(())
    }

    /// Update Niagara BIPollable.pollFrequency and the active Station bucket.
    pub fn set_exception_status_poll_frequency(
        &mut self,
        device_id: u64,
        frequency: crate::poll_scheduler::PollRate,
    ) -> Result<(), TcpClientStationError> {
        self.exception_statuses.entry(device_id).or_default()
            .set_poll_frequency(frequency);
        if self.scheduled_exception_status_units.contains_key(&device_id) {
            self.poll_scheduler.set_frequency(device_id, frequency)
                .map_err(TcpClientStationError::Scheduler)?;
        }
        Ok(())
    }

    pub fn exception_status_component(
        &self,
        device_id: u64,
    ) -> Option<&crate::exception_status::ExceptionStatusRuntime> {
        self.exception_statuses.get(&device_id)
    }

    /// Read the coherent Niagara Out/Bit0..Bit15 child property image for UI bindings.
    pub fn exception_status_children(
        &self,
        device_id: u64,
    ) -> Option<crate::exception_status::ExceptionStatusChildrenSnapshot> {
        self.exception_statuses.get(&device_id).map(
            crate::exception_status::ExceptionStatusRuntime::children_snapshot,
        )
    }

    /// Queue FC07 for the configured Niagara Exception Status component.
    /// Completion is applied to that exact Station component on MBAP response.
    pub fn queue_exception_status(
        &mut self,
        device_id: u64,
        unit_id: u8,
        now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientStationError> {
        let request = self.exception_statuses.entry(device_id).or_default()
            .request(unit_id).map_err(TcpClientStationError::ExceptionStatus)?;
        let (transaction_id, frame) = self.session.queue_exception_status(request, now_ms)?;
        if self.exception_status_transactions.contains_key(&transaction_id) {
            self.session.cancel_transaction(transaction_id);
            return Err(TcpClientStationError::Session(
                TcpClientSessionError::TransactionIdCollision(transaction_id),
            ));
        }
        self.exception_status_transactions.insert(transaction_id, device_id);
        Ok((transaction_id, frame))
    }

    /// Apply queued FC07 responses using the Host receive timestamp.
    pub fn drain_exception_status_responses(&mut self, now_ms: u64) -> usize {
        let responses = std::mem::take(&mut self.completed_exception_status_responses);
        let count = responses.len();
        for (device_id, response) in responses {
            if let Some(component) = self.exception_statuses.get_mut(&device_id) {
                component.apply_response(&response, now_ms);
            }
        }
        count
    }

    /// Queue Niagara BModbusClientDevice.doPing() through the same MBAP
    /// transaction/session path as ordinary reads. The result is consumed by
    /// ClientDeviceRuntime's dedicated strict-threshold ping health state.
    pub fn queue_ping(
        &mut self,
        config: &crate::config::ClientDeviceConfig,
        now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientStationError> {
        if !self.pending_ping_transactions.is_empty() {
            return Err(TcpClientStationError::PingAlreadyPending);
        }
        let request = crate::config::build_ping_request(config)
            .map_err(TcpClientStationError::Ping)?;
        let (transaction_id, frame) = self.session.queue_read_at(request, now_ms)?;
        self.device.record_request_count(1);
        self.pending_ping_transactions.insert(transaction_id);
        Ok((transaction_id, frame))
    }

    /// Plan and atomically queue one Niagara device PollGroup. Returned frames
    /// are written by the Host in order; responses may arrive in any order.
    pub fn queue_poll_group(
        &mut self,
        span_index: usize,
        item: &crate::poll_group::PollGroupItem,
        wire_mode: crate::runtime::ClientWireMode,
        unit_id: u8,
        now_ms: u64,
    ) -> Result<Vec<(u16, Vec<u8>)>, TcpClientStationError> {
        if self.span_to_poll.contains_key(&span_index) {
            return Err(TcpClientStationError::PollAlreadyPending(span_index));
        }
        if span_index >= self.device.poll_spans.len() {
            return Err(TcpClientStationError::InvalidSpan(span_index));
        }
        let plan = crate::poll_group::plan_poll_group_transport(item, wire_mode, unit_id)?;
        if plan.wire_requests.is_empty() {
            if plan.actions.iter().any(|action| matches!(action, crate::poll_group::PollGroupAction::EmptyDevicePoll { .. })) {
                let buffer_bytes = plan.register_response_buffer_bytes.unwrap_or(0);
                self.bridge.complete_client_device_poll(
                    &mut self.device, span_index, Ok(vec![0; buffer_bytes]),
                )?;
            }
            return Ok(Vec::new());
        }

        let poll_id = self.next_poll_id;
        self.next_poll_id = self.next_poll_id.checked_add(1)
            .ok_or(TcpClientStationError::BatchIdExhausted)?;
        let queued = self.session.queue_read_batch_at(&plan.wire_requests, now_ms)?;
        if queued.len() != plan.requests.len() {
            for (transaction_id, _) in &queued {
                self.session.cancel_transaction(*transaction_id);
            }
            return Err(TcpClientStationError::Poll(
                crate::poll_group::PollGroupTransportError::Scheduler(
                    crate::poll_group::PollGroupError::InvalidQuantity,
                ),
            ));
        }
        self.device.record_request_count(queued.len());
        let transaction_ids: Vec<u16> = queued.iter().map(|(id, _)| *id).collect();
        let response_slots = vec![None; transaction_ids.len()];
        for transaction_id in &transaction_ids {
            self.transaction_to_poll.insert(*transaction_id, poll_id);
        }
        self.span_to_poll.insert(span_index, poll_id);
        let response_buffer_bytes = plan.register_response_buffer_bytes.unwrap_or_else(|| {
            plan.requests.iter().map(|chunk| {
                chunk.destination_byte_offset.saturating_add(chunk.expected_data_bytes)
            }).max().unwrap_or(0)
        });
        self.pending_polls.insert(poll_id, PendingStationPoll {
            span_index,
            chunks: plan.requests,
            response_buffer_bytes,
            transaction_ids,
            responses: response_slots,
        });
        Ok(queued)
    }

    /// Niagara BModbusProxyExt.poll()/readUnsubscribed(): queue one proxy
    /// read through the same Station-owned MBAP session as device PollGroups.
    pub fn queue_proxy_poll(
        &mut self,
        proxy_id: u64,
        wire_mode: crate::runtime::ClientWireMode,
        unit_id: u8,
        now_ms: u64,
    ) -> Result<Vec<(u16, Vec<u8>)>, TcpClientStationError> {
        if self.pending_point_polls.values().any(|poll| poll.proxy_id == proxy_id) {
            return Err(TcpClientStationError::PointPollAlreadyPending(proxy_id));
        }
        let config = self.bridge.client_proxy_poll_config(proxy_id)?;
        self.queue_proxy_poll_with_config(proxy_id, &config, wire_mode, unit_id, now_ms)
    }

    fn queue_proxy_poll_with_config(
        &mut self,
        proxy_id: u64,
        config: &crate::runtime::ClientProxyConfig,
        wire_mode: crate::runtime::ClientWireMode,
        unit_id: u8,
        now_ms: u64,
    ) -> Result<Vec<(u16, Vec<u8>)>, TcpClientStationError> {
        if self.pending_point_polls.values().any(|poll| poll.proxy_id == proxy_id) {
            return Err(TcpClientStationError::PointPollAlreadyPending(proxy_id));
        }
        let plan = crate::poll_group::plan_unsubscribed_proxy_read(
            proxy_id, config, wire_mode, unit_id,
        )?;
        let poll_id = self.next_poll_id;
        self.next_poll_id = self.next_poll_id.checked_add(1)
            .ok_or(TcpClientStationError::BatchIdExhausted)?;
        let queued = self.session.queue_read_batch_at(&plan.wire_requests, now_ms)?;
        if queued.len() != plan.requests.len() || queued.is_empty() {
            for (transaction_id, _) in &queued {
                self.session.cancel_transaction(*transaction_id);
            }
            return Err(TcpClientStationError::Poll(
                crate::poll_group::PollGroupTransportError::Scheduler(
                    crate::poll_group::PollGroupError::InvalidQuantity,
                ),
            ));
        }
        self.device.record_request_count(queued.len());
        let transaction_ids: Vec<u16> = queued.iter().map(|(id, _)| *id).collect();
        let response_buffer_bytes = plan.register_response_buffer_bytes.unwrap_or_else(|| {
            plan.requests.iter().map(|chunk| {
                chunk.destination_byte_offset.saturating_add(chunk.expected_data_bytes)
            }).max().unwrap_or(0)
        });
        for transaction_id in &transaction_ids {
            self.transaction_to_point_poll.insert(*transaction_id, poll_id);
        }
        self.pending_point_polls.insert(poll_id, PendingStationPointPoll {
            proxy_id, chunks: plan.requests, transaction_ids: transaction_ids.clone(),
            response_buffer_bytes, responses: vec![None; transaction_ids.len()],
        });
        Ok(queued)
    }

    /// Route decoded responses to their originating PollGroup. A group is
    /// published only after every chunk has arrived and the Niagara response
    /// buffer has been rebuilt in request order.
    pub fn receive(
        &mut self, bytes: &[u8],
    ) -> Result<usize, TcpClientStationError> {
        let decoded = match self.session.receive_routed(bytes) {
            Ok(items) => items,
            Err(error) => {
                self.clear_pending("TCP response framing/correlation failure");
                return Err(TcpClientStationError::Session(error));
            }
        };
        let mut completed_ids = Vec::new();
        let mut completed_point_ids = Vec::new();
        for (transaction_id, _unit_id, response) in decoded {
            if self.pending_ping_transactions.remove(&transaction_id) {
                self.device.record_ping_response(Some(&response));
                continue;
            }
            if let Some((unit_id, strategy)) = self.pending_discovery_transactions.remove(&transaction_id) {
                self.completed_discovery_responses.push((unit_id, strategy, response));
                continue;
            }
            if let Some(device_id) = self.exception_status_transactions.remove(&transaction_id) {
                self.completed_exception_status_responses.push((device_id, response));
                continue;
            }
            let Some(poll_id) = self.transaction_to_poll.remove(&transaction_id) else {
                if let Some(point_poll_id) = self.transaction_to_point_poll.remove(&transaction_id) {
                    if let Some(batch) = self.pending_point_polls.get_mut(&point_poll_id) {
                        if let Some(index) = batch.transaction_ids.iter().position(|id| *id == transaction_id) {
                            batch.responses[index] = Some(response);
                            if batch.responses.iter().all(Option::is_some) {
                                completed_point_ids.push(point_poll_id);
                            }
                        }
                    }
                    continue;
                }
                self.completed_write_responses.push((transaction_id, _unit_id, response));
                continue;
            };
            let Some(batch) = self.pending_polls.get_mut(&poll_id) else { continue };
            let Some(index) = batch.transaction_ids.iter().position(|id| *id == transaction_id) else { continue };
            batch.responses[index] = Some(response);
            if batch.responses.iter().all(Option::is_some) {
                completed_ids.push(poll_id);
            }
        }

        let mut delivered = 0usize;
        for poll_id in completed_ids {
            let Some(batch) = self.pending_polls.remove(&poll_id) else { continue };
            self.span_to_poll.remove(&batch.span_index);
            let responses = batch.responses.into_iter().collect::<Option<Vec<_>>>()
                .ok_or(TcpClientStationError::IncompleteResponseBatch)?;
            delivered += self.bridge.complete_client_device_poll_responses(
                &mut self.device, batch.span_index, &batch.chunks,
                &responses, batch.response_buffer_bytes,
            )?;
        }
        for poll_id in completed_point_ids {
            let Some(batch) = self.pending_point_polls.remove(&poll_id) else { continue };
            for transaction_id in &batch.transaction_ids {
                self.transaction_to_point_poll.remove(transaction_id);
            }
            let responses = batch.responses.into_iter().collect::<Option<Vec<_>>>()
                .ok_or(TcpClientStationError::IncompleteResponseBatch)?;
            let result = crate::runtime::assemble_poll_read_responses(
                &batch.chunks, &responses, batch.response_buffer_bytes,
            ).map_err(|error| error.to_string());
            self.bridge.complete_client_point_poll(batch.proxy_id, result)?;
            delivered = delivered.saturating_add(1);
        }
        Ok(delivered)
    }

    /// A timed-out chunk fails its entire logical poll batch, retires sibling
    /// transaction IDs, and leaves the connected TCP socket alive.
    pub fn expire_timeouts(&mut self, now_ms: u64, timeout_ms: u64) -> Result<Vec<usize>, TcpClientStationError> {
        let expired = self.session.expire_timeouts(now_ms, timeout_ms);
        let mut failed_poll_ids = Vec::new();
        for (transaction_id, unit_id) in expired {
            self.device.record_timeout();
            if self.pending_ping_transactions.remove(&transaction_id) {
                self.device.record_ping_response(None);
                continue;
            }
            if let Some((discovery_unit_id, _strategy)) = self.pending_discovery_transactions.remove(&transaction_id) {
                self.expired_discovery_unit_ids.push(discovery_unit_id);
                continue;
            }
            if let Some(device_id) = self.exception_status_transactions.remove(&transaction_id) {
                if let Some(component) = self.exception_statuses.get_mut(&device_id) {
                    component.fail_timeout(now_ms);
                }
                if self.poll_scheduler.in_flight() == Some(device_id) {
                    self.poll_scheduler.complete_poll(device_id, now_ms)
                        .map_err(TcpClientStationError::Scheduler)?;
                }
                continue;
            }
            if let Some(poll_id) = self.transaction_to_poll.remove(&transaction_id) {
                if !failed_poll_ids.contains(&poll_id) { failed_poll_ids.push(poll_id); }
            } else if let Some(point_poll_id) = self.transaction_to_point_poll.remove(&transaction_id) {
                if let Some(batch) = self.pending_point_polls.remove(&point_poll_id) {
                    if self.poll_scheduler.in_flight() == Some(batch.proxy_id) {
                        let _ = self.poll_scheduler.complete_poll(batch.proxy_id, now_ms);
                    }
                    for sibling in batch.transaction_ids {
                        self.transaction_to_point_poll.remove(&sibling);
                        self.session.cancel_transaction(sibling);
                    }
                    self.bridge.complete_client_point_poll(
                        batch.proxy_id, Err("TCP individual proxy poll timeout".to_owned()),
                    )?;
                }
            } else {
                self.expired_write_transactions.push((transaction_id, unit_id));
            }
        }
        let mut failed_spans = Vec::new();
        for poll_id in failed_poll_ids {
            if let Some(batch) = self.pending_polls.remove(&poll_id) {
                self.span_to_poll.remove(&batch.span_index);
                for transaction_id in batch.transaction_ids {
                    self.transaction_to_poll.remove(&transaction_id);
                    self.session.cancel_transaction(transaction_id);
                }
                self.bridge.complete_client_device_poll(
                    &mut self.device, batch.span_index, Err("TCP poll request timeout".to_owned()),
                )?;
                if let Some(scheduler_id) = self.scheduled_device_groups.iter()
                    .find(|(_, group)| group.span_index == batch.span_index)
                    .map(|(id, _)| *id) {
                    if self.poll_scheduler.in_flight() == Some(scheduler_id) {
                        let _ = self.poll_scheduler.complete_poll(scheduler_id, now_ms);
                    }
                }
                failed_spans.push(batch.span_index);
            }
        }
        if let Some(scheduler_id) = self.poll_scheduler.in_flight() {
            if let Some(proxy_ids) = self.scheduled_fallback_proxy_ids.get(&scheduler_id) {
                let pending = self.pending_point_polls.values()
                    .any(|poll| proxy_ids.contains(&poll.proxy_id));
                if !pending {
                    self.scheduled_fallback_proxy_ids.remove(&scheduler_id);
                    self.poll_scheduler.complete_poll(scheduler_id, now_ms)
                        .map_err(TcpClientStationError::Scheduler)?;
                }
            }
        }
        Ok(failed_spans)
    }

    fn rollback_detached_proxy_polls(&mut self, proxy_ids: &BTreeSet<u64>, reason: &str) {
        let poll_ids: Vec<u64> = self.pending_point_polls.iter()
            .filter_map(|(poll_id, poll)| proxy_ids.contains(&poll.proxy_id).then_some(*poll_id))
            .collect();
        for poll_id in poll_ids {
            if let Some(batch) = self.pending_point_polls.remove(&poll_id) {
                for transaction_id in batch.transaction_ids {
                    self.transaction_to_point_poll.remove(&transaction_id);
                    self.session.cancel_transaction(transaction_id);
                }
                let _ = self.bridge.complete_client_point_poll(batch.proxy_id, Err(reason.to_owned()));
            }
        }
    }

    fn fail_pending_exception_status(&mut self, reason: &str, now_ms: Option<u64>) {
        let pending = std::mem::take(&mut self.exception_status_transactions);
        self.completed_exception_status_responses.clear();
        for (_, device_id) in pending {
            if let Some(component) = self.exception_statuses.get_mut(&device_id) {
                if let Some(timestamp) = now_ms {
                    component.fail_transport_at(reason, timestamp);
                } else {
                    component.fail_transport(reason);
                }
            }
            if self.poll_scheduler.in_flight() == Some(device_id) {
                let _ = self.poll_scheduler.retry_poll(device_id);
            }
        }
    }

    fn clear_pending(&mut self, reason: &str) {
        if !self.pending_ping_transactions.is_empty() {
            self.device.record_ping_response(None);
        }
        self.pending_ping_transactions.clear();
        self.fail_pending_exception_status("TCP client stopped or transport generation changed", None);
        self.expired_discovery_unit_ids.extend(
            self.pending_discovery_transactions.values().map(|(unit_id, _)| *unit_id),
        );
        self.pending_discovery_transactions.clear();
        let batches = std::mem::take(&mut self.pending_polls);
        self.transaction_to_poll.clear();
        self.span_to_poll.clear();
        self.pending_ping_transactions.clear();
        self.transaction_to_point_poll.clear();
        let detached_groups = std::mem::take(&mut self.scheduled_fallback_proxy_ids);
        for scheduler_id in detached_groups.keys() {
            if self.poll_scheduler.in_flight() == Some(*scheduler_id) {
                let _ = self.poll_scheduler.retry_poll(*scheduler_id);
            }
        }
        let point_polls = std::mem::take(&mut self.pending_point_polls);
        for (_, batch) in point_polls {
            if self.poll_scheduler.in_flight() == Some(batch.proxy_id) {
                let _ = self.poll_scheduler.retry_poll(batch.proxy_id);
            }
            let _ = self.bridge.complete_client_point_poll(
                batch.proxy_id, Err(reason.to_owned()),
            );
        }
        for (_, batch) in batches {
            if let Some(scheduler_id) = self.scheduled_device_groups.iter()
                .find(|(_, group)| group.span_index == batch.span_index)
                .map(|(id, _)| *id) {
                if self.poll_scheduler.in_flight() == Some(scheduler_id) {
                    let _ = self.poll_scheduler.retry_poll(scheduler_id);
                }
            }
            let _ = self.bridge.complete_client_device_poll(
                &mut self.device, batch.span_index, Err(reason.to_owned()),
            );
        }
    }

    /// Niagara BModbusClientPresetCoils command path. Request splitting and
    /// FC05/FC15 selection follow the device/network flags; transaction IDs
    /// are allocated atomically for the whole preset operation.
    pub fn queue_preset_coils(
        &mut self,
        unit_id: u8,
        address_state: &crate::preset::PresetAddressState,
        values: &[bool],
        device: crate::config::ModbusClientConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
        now_ms: u64,
    ) -> Result<Vec<(u16, Vec<u8>)>, TcpClientStationError> {
        let start_address = address_state.checked_start_address()?;
        let requests = crate::preset::build_coil_preset_requests_for_device(
            unit_id, start_address, values, device, network,
        )?;
        let queued = self.session.queue_write_batch_at(&requests, now_ms)?;
        self.device.record_request_count(queued.len());
        Ok(queued)
    }

    /// Niagara ModbusWriteFloatRequest: serialize a typed numeric value
    /// using the configured Niagara byte order, then queue FC06/FC16 chunks.
    #[allow(clippy::too_many_arguments)]
    pub fn queue_preset_numeric(
        &mut self,
        unit_id: u8,
        address_state: &crate::preset::PresetAddressState,
        value: f64,
        data_type: crate::point_data::NiagaraDataType,
        float_3210_order: bool,
        long_3210_order: bool,
        device: crate::config::ModbusClientConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
        now_ms: u64,
    ) -> Result<Vec<(u16, Vec<u8>)>, TcpClientStationError> {
        let start_address = address_state.checked_start_address()?;
        let requests = crate::preset::build_float_preset_requests_for_device(
            unit_id, start_address, value, data_type, float_3210_order,
            long_3210_order, device, network,
        )?;
        let queued = self.session.queue_write_batch_at(&requests, now_ms)?;
        self.device.record_request_count(queued.len());
        Ok(queued)
    }

    /// Niagara BModbusClientPresetRegisters command path. Register payloads
    /// must be word-aligned and are chunked according to presetMultipleRegisters.
    pub fn queue_preset_registers(
        &mut self,
        unit_id: u8,
        address_state: &crate::preset::PresetAddressState,
        register_bytes: &[u8],
        device: crate::config::ModbusClientConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
        now_ms: u64,
    ) -> Result<Vec<(u16, Vec<u8>)>, TcpClientStationError> {
        let start_address = address_state.checked_start_address()?;
        let requests = crate::preset::build_register_preset_requests_for_device(
            unit_id, start_address, register_bytes, device, network,
        )?;
        let queued = self.session.queue_write_batch_at(&requests, now_ms)?;
        self.device.record_request_count(queued.len());
        Ok(queued)
    }

    /// Queue a Station-managed FC20 operation. The returned operation token
    /// is completed through ClientStringRecordManager::complete after receive().
    pub fn queue_managed_client_string_record_read(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        operation_id: u64,
        record_id: u64,
        now_ms: u64,
    ) -> Result<(u64, u16, Vec<u8>), TcpClientStationError> {
        let request = manager.begin_read(operation_id, record_id)
            .map_err(TcpClientStationError::ClientStringRecord)?;
        match self.queue_file_record_read(request, now_ms) {
            Ok((transaction_id, frame)) => {
                if self.managed_client_string_record_operations.contains_key(&transaction_id) {
                    self.session.cancel_transaction(transaction_id);
                    manager.cancel(operation_id);
                    return Err(TcpClientStationError::ClientStringRecord(
                        crate::client_string_record::ClientStringRecordManagerError::DuplicateOperation(operation_id),
                    ));
                }
                self.managed_client_string_record_operations.insert(transaction_id, operation_id);
                Ok((operation_id, transaction_id, frame))
            }
            Err(error) => {
                manager.cancel(operation_id);
                Err(error)
            }
        }
    }

    /// Queue a Station-managed FC21 operation. The operation token is kept
    /// distinct from the MBAP transaction ID and returned for exact completion.
    pub fn queue_managed_client_string_record_write(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        operation_id: u64,
        record_id: u64,
        intent: crate::client_string_record::ClientStringRecordWriteIntent,
        now_ms: u64,
    ) -> Result<(u64, u16, Vec<u8>), TcpClientStationError> {
        let request = manager.begin_write(operation_id, record_id, intent)
            .map_err(TcpClientStationError::ClientStringRecord)?;
        match self.queue_file_record_write(request, now_ms) {
            Ok((transaction_id, frame)) => {
                if self.managed_client_string_record_operations.contains_key(&transaction_id) {
                    self.session.cancel_transaction(transaction_id);
                    manager.cancel(operation_id);
                    return Err(TcpClientStationError::ClientStringRecord(
                        crate::client_string_record::ClientStringRecordManagerError::DuplicateOperation(operation_id),
                    ));
                }
                self.managed_client_string_record_operations.insert(transaction_id, operation_id);
                Ok((operation_id, transaction_id, frame))
            }
            Err(error) => {
                manager.cancel(operation_id);
                Err(error)
            }
        }
    }

    /// Niagara BModbusClientStringRecord read action: bind the Station-owned
    /// record model directly to the existing MBAP transaction lane.
    pub fn queue_client_string_record_read(
        &mut self,
        record: &crate::client_string_record::ClientStringRecordRuntime,
        now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientStationError> {
        self.queue_file_record_read(record.prepare_read(), now_ms)
    }

    /// Queue the exact revision-fenced FC21 intent produced by the Station
    /// String Record model. The response still settles through complete_write.
    pub fn queue_client_string_record_write(
        &mut self,
        intent: &crate::client_string_record::ClientStringRecordWriteIntent,
        now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientStationError> {
        self.queue_file_record_write(intent.request.clone(), now_ms)
    }

    /// Station File Manager FC20 read; completion is routed to the
    /// existing command/read completion queue after request-bound validation.
    pub fn queue_file_record_read(
        &mut self, request: FileRecordReadRequest, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientStationError> {
        let queued = self.session.queue_file_record_read_at(request, now_ms)?;
        self.device.record_request_count(1);
        Ok(queued)
    }

    /// Station String Record FC21 write; only a validated full echo is
    /// delivered to the Station command executor.
    pub fn queue_file_record_write(
        &mut self, request: FileRecordWriteRequest, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientStationError> {
        let queued = self.session.queue_file_record_write_at(request, now_ms)?;
        self.device.record_request_count(1);
        Ok(queued)
    }

    pub fn queue_write(
        &mut self, request: WriteRequest, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpClientStationError> {
        let queued = self.session.queue_write_at(request, now_ms)?;
        self.device.record_request_count(1);
        Ok(queued)
    }
    pub fn device(&self) -> &crate::runtime::ClientDeviceRuntime { &self.device }
    pub fn device_mut(&mut self) -> &mut crate::runtime::ClientDeviceRuntime { &mut self.device }
    pub fn bridge(&self) -> &crate::station_bridge::StationModbusBridge { &self.bridge }
    pub fn bridge_mut(&mut self) -> &mut crate::station_bridge::StationModbusBridge { &mut self.bridge }
    /// Dispatch decoded FC20/FC21 completions and expired transactions to the
    /// exact Station Client String Record. Other command completions remain in
    /// their original queues for the Station command executor.
    pub fn drain_managed_client_string_record_callbacks(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        now_ms: u64,
    ) -> Result<usize, TcpClientStationError> {
        let mut handled = 0usize;
        let mut unhandled_completions = Vec::new();
        for (transaction_id, unit_id, response) in std::mem::take(&mut self.completed_write_responses) {
            if let Some(operation_id) = self.managed_client_string_record_operations.remove(&transaction_id) {
                manager.complete(operation_id, &response, now_ms)
                    .map_err(TcpClientStationError::ClientStringRecord)?;
                handled = handled.saturating_add(1);
            } else {
                unhandled_completions.push((transaction_id, unit_id, response));
            }
        }
        self.completed_write_responses = unhandled_completions;

        let mut unhandled_expirations = Vec::new();
        for (transaction_id, unit_id) in std::mem::take(&mut self.expired_write_transactions) {
            if let Some(operation_id) = self.managed_client_string_record_operations.remove(&transaction_id) {
                manager.fail(
                    operation_id,
                    crate::comm_status::NiagaraCommStatus::from_error_code(9),
                    now_ms,
                ).map_err(TcpClientStationError::ClientStringRecord)?;
                handled = handled.saturating_add(1);
            } else {
                unhandled_expirations.push((transaction_id, unit_id));
            }
        }
        self.expired_write_transactions = unhandled_expirations;
        Ok(handled)
    }

    /// Host receive-loop entry point: decode/fan-out normal Station responses,
    /// then settle any managed String Record completion from the same frame.
    pub fn receive_with_managed_client_string_records(
        &mut self,
        bytes: &[u8],
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        now_ms: u64,
    ) -> Result<usize, TcpClientStationError> {
        let delivered = match self.receive(bytes) {
            Ok(delivered) => delivered,
            Err(error) => {
                self.fail_managed_client_string_record_operations(manager, now_ms)?;
                return Err(error);
            }
        };
        self.drain_managed_client_string_record_callbacks(manager, now_ms)?;
        self.drain_exception_status_responses(now_ms);
        Ok(delivered)
    }

    /// Cancel only this TCP session's managed String Record operations.
    /// Call from Host Stop/reconnect teardown before dropping the socket.
    pub fn cancel_managed_client_string_record_operations(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
    ) -> usize {
        let operation_ids: Vec<u64> = std::mem::take(&mut self.managed_client_string_record_operations)
            .into_values().collect();
        operation_ids.into_iter().filter(|operation_id| manager.cancel(*operation_id)).count()
    }

    fn fail_managed_client_string_record_operations(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        now_ms: u64,
    ) -> Result<usize, TcpClientStationError> {
        let operation_ids: Vec<u64> = std::mem::take(&mut self.managed_client_string_record_operations)
            .into_values().collect();
        let mut failed = 0usize;
        for operation_id in operation_ids {
            manager.fail(
                operation_id,
                crate::comm_status::NiagaraCommStatus::from_error_code(9),
                now_ms,
            ).map_err(TcpClientStationError::ClientStringRecord)?;
            failed = failed.saturating_add(1);
        }
        Ok(failed)
    }

    /// Host lifecycle wrappers preserve manager cleanup on disconnect and Stop.
    pub fn connect_failed_with_managed_client_string_records(
        &mut self,
        error: impl Into<String>,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
    ) {
        self.cancel_managed_client_string_record_operations(manager);
        self.connect_failed(error);
    }

    pub fn disconnected_with_managed_client_string_records(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
    ) {
        self.cancel_managed_client_string_record_operations(manager);
        self.disconnected();
    }

    pub fn stop_with_managed_client_string_records(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
    ) {
        self.cancel_managed_client_string_record_operations(manager);
        self.stop();
    }

    /// Host timeout-loop entry point. Expired FC20/FC21 transactions update
    /// their component's failure status instead of remaining pending forever.
    pub fn expire_timeouts_with_managed_client_string_records(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        now_ms: u64,
        timeout_ms: u64,
    ) -> Result<Vec<usize>, TcpClientStationError> {
        let failed_polls = self.expire_timeouts(now_ms, timeout_ms)?;
        self.drain_managed_client_string_record_callbacks(manager, now_ms)?;
        Ok(failed_polls)
    }


    /// Completed write echoes/exceptions are handed back to the Station
    /// command executor for value/quality/audit completion.
    pub fn take_write_completions(&mut self) -> Vec<(u16, u8, DecodedResponse)> {
        std::mem::take(&mut self.completed_write_responses)
    }
    pub fn take_expired_write_transactions(&mut self) -> Vec<(u16, u8)> {
        std::mem::take(&mut self.expired_write_transactions)
    }
}


#[cfg(test)]
mod tcp_client_config_change_tests {
    use super::*;
    use crate::profiles::{TcpClientDeviceConfig, TcpClientNetworkConfig};

    #[test]
    fn endpoint_change_retires_pending_transactions_and_requires_host_reconnect() {
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let network = TcpClientNetworkConfig::default();
        let mut session = TcpClientSessionManager::from_config(&config, 4096);
        session.begin_connect(true).unwrap();
        session.connected();
        session.queue_read(ReadRequest::new(1, 3, 0, 1)).unwrap();
        assert_eq!(session.pending_transactions(), 1);

        let mut changed = config.clone();
        changed.ip_address = "192.0.2.10".to_owned();
        assert_eq!(
            session.apply_device_config_change(&changed, &network),
            TcpClientConfigChange::ReconnectRequired {
                previous_endpoint: "127.0.0.1:502".to_owned(),
                next_endpoint: "192.0.2.10:502".to_owned(),
            }
        );
        assert_eq!(session.pending_transactions(), 0);
        assert_eq!(session.runtime.phase, TransportPhase::Stopped);
        assert_eq!(session.runtime.endpoint, "192.0.2.10");
        config = changed;
        assert_eq!(
            session.apply_device_config_change(&config, &network),
            TcpClientConfigChange::Unchanged
        );
    }

    #[test]
    fn invalid_endpoint_draft_preserves_open_socket_and_pending_transaction() {
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let network = TcpClientNetworkConfig::default();
        let mut session = TcpClientSessionManager::from_config(&config, 4096);
        session.begin_connect(true).unwrap();
        session.connected();
        session.queue_read(ReadRequest::new(1, 3, 0, 1)).unwrap();

        let mut invalid = config.clone();
        invalid.ip_address = " bad-host.example".to_owned();
        assert_eq!(
            session.apply_device_config_change(&invalid, &network),
            TcpClientConfigChange::RejectedInvalidEndpoint {
                address: " bad-host.example".to_owned(), port: 502,
            },
        );
        assert_eq!(session.pending_transactions(), 1);
        assert_eq!(session.runtime.phase, TransportPhase::Connected);
        assert_eq!(session.runtime.endpoint, "127.0.0.1");
    }

    #[test]
    fn tcp_client_endpoint_validation_accepts_ip_and_dns_but_rejects_bad_drafts() {
        for address in ["127.0.0.1", "2001:db8::1", "device.example.net"] {
            assert!(valid_tcp_client_endpoint(address, 502));
        }
        for address in ["", " host.example", "host.example ", "host .example", "-bad.example"] {
            assert!(!valid_tcp_client_endpoint(address, 502));
        }
        assert!(!valid_tcp_client_endpoint("host.example", 0));
    }

    #[test]
    fn socket_timeout_change_does_not_drop_healthy_tcp_session() {
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let mut network = TcpClientNetworkConfig::default();
        let mut session = TcpClientSessionManager::from_config(&config, 4096);
        session.begin_connect(true).unwrap();
        session.connected();
        session.queue_read(ReadRequest::new(1, 3, 0, 1)).unwrap();
        network.socket_option_timeout_ms += 1000;

        assert_eq!(
            session.apply_device_config_change(&config, &network),
            TcpClientConfigChange::SocketOptionsChanged
        );
        assert_eq!(session.pending_transactions(), 1);
        assert_eq!(session.runtime.phase, TransportPhase::Connected);
        assert_eq!(session.runtime.socket_option_timeout_ms, network.socket_option_timeout_ms);
    }
}


#[cfg(test)]
mod niagara_detached_poll_group_fallback_tests {
    use super::*;
    use crate::runtime::{ClientDeviceRuntime, ClientProxyConfig, PollRegisterKind, PollSpan};
    use crate::station_bridge::{PointQuality, StationModbusBridge};
    use crate::profiles::{TcpClientDeviceConfig, TcpClientNetworkConfig};

    #[test]
    fn unregister_detached_poll_group_retires_mbap_proxy_request() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(502).unwrap();
        bridge.register_client_proxy(52, 502, ClientProxyConfig {
            point_id: "ai-502".to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 3,
            register_count: 1,
            writable: false,
            valid_address: true,
        }).unwrap();
        let mut device = ClientDeviceRuntime::new(3);
        device.poll_spans.push(PollSpan {
            register_kind: PollRegisterKind::HoldingRegister,
            start_address: 0,
            consecutive_points: 4,
            read_group_size: 1,
            active: true,
            response_bytes: Vec::new(),
            last_error: None,
        });
        bridge.start_client_proxy(52, &mut device).unwrap();
        bridge.subscribe_client_proxy(52, &device).unwrap();

        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let network = TcpClientNetworkConfig::default();
        let mut station = TcpClientStationRuntime::from_config(&config, &network, 4096, 3, bridge);
        station.begin_connect(true).unwrap();
        station.connected();
        station.register_scheduled_device_poll_group(
            901, 0,
            crate::poll_group::PollGroupItem::Device(crate::poll_group::DevicePollWork {
                enabled: true,
                device_attached: false,
                register_kind: crate::enums::RegisterKind::HoldingRegister,
                start_address: 0,
                consecutive_points: 4,
                read_group_size: 1,
            }),
            crate::runtime::ClientWireMode::TcpOrRtu,
            config.device_address,
            crate::poll_scheduler::PollRate::Fast,
            0,
        ).unwrap();

        let queued = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        let transaction_id = u16::from_be_bytes([queued[0].1[0], queued[0].1[1]]);
        assert!(station.transaction_to_point_poll.contains_key(&transaction_id));
        station.unregister_scheduled_device_poll_group(901).unwrap();

        assert!(!station.transaction_to_point_poll.contains_key(&transaction_id));
        assert!(station.pending_point_polls.is_empty());
        assert_eq!(station.poll_scheduler.in_flight(), None);
        let image = station.bridge().point_image(502).unwrap();
        assert_eq!(image.quality, PointQuality::Fault);
    }

    #[test]
    fn detached_device_poll_reads_each_subscribed_proxy_and_updates_station_point() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(501).unwrap();
        bridge.register_client_proxy(51, 501, ClientProxyConfig {
            point_id: "ai-501".to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 2,
            register_count: 1,
            writable: false,
            valid_address: true,
        }).unwrap();

        let mut device = ClientDeviceRuntime::new(3);
        device.poll_spans.push(PollSpan {
            register_kind: PollRegisterKind::HoldingRegister,
            start_address: 0,
            consecutive_points: 4,
            read_group_size: 1,
            active: true,
            response_bytes: Vec::new(),
            last_error: None,
        });
        bridge.start_client_proxy(51, &mut device).unwrap();
        bridge.subscribe_client_proxy(51, &device).unwrap();

        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let network = TcpClientNetworkConfig::default();
        let mut station = TcpClientStationRuntime::from_config(&config, &network, 4096, 3, bridge);
        station.begin_connect(true).unwrap();
        station.connected();
        station.register_scheduled_device_poll_group(
            900, 0,
            crate::poll_group::PollGroupItem::Device(crate::poll_group::DevicePollWork {
                enabled: true,
                device_attached: false,
                register_kind: crate::enums::RegisterKind::HoldingRegister,
                start_address: 0,
                consecutive_points: 4,
                read_group_size: 1,
            }),
            crate::runtime::ClientWireMode::TcpOrRtu,
            config.device_address,
            crate::poll_scheduler::PollRate::Fast,
            0,
        ).unwrap();

        let queued = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(station.poll_scheduler.in_flight(), Some(900));
        let transaction_id = u16::from_be_bytes([queued[0].1[0], queued[0].1[1]]);
        let response = [
            (transaction_id >> 8) as u8, transaction_id as u8,
            0, 0, 0, 5, config.device_address, 3, 2, 0x12, 0x34,
        ];
        assert_eq!(station.receive_at(&response, 10).unwrap(), 1);
        let image = station.bridge().point_image(501).unwrap();
        assert_eq!(image.value, Some(vec![0x12, 0x34]));
        assert_eq!(image.quality, PointQuality::Good);
        assert_eq!(station.poll_scheduler.in_flight(), None);
    }
}

#[cfg(test)]
mod niagara_tcp_discovery_session_tests {
    use super::*;
    use crate::discovery::{DiscoveryJob, DiscoveryProbeStrategy, DiscoveryRequest};
    use crate::profiles::{TcpClientDeviceConfig, TcpClientNetworkConfig};
    use crate::station_bridge::StationModbusBridge;

    #[test]
    fn tcp_discovery_timeout_advances_scan_without_creating_device() {
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let network = TcpClientNetworkConfig::default();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &network, 4096, 3, StationModbusBridge::new(&[]).unwrap(),
        );
        station.begin_connect(true).unwrap();
        station.connected();
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 8, last_unit_id: 8, page_size: 1,
        }).unwrap();
        job.start().unwrap();
        let strategy = DiscoveryProbeStrategy {
            probe_id: "tcp-read-input-0".into(), function_code: 4,
            start_address: 0, quantity: 1,
        };
        station.queue_discovery_probe(&mut job, &strategy, 10).unwrap().unwrap();
        assert!(station.expire_timeouts(111, 100).unwrap().is_empty());
        assert_eq!(station.apply_discovery_completions(&mut job).unwrap(), 1);
        assert_eq!(job.attempted_count(), 1);
        assert_eq!(job.discovered_count(), 0);
        assert_eq!(job.in_flight_unit_id(), None);
        job.complete().unwrap();
    }

    #[test]
    fn tcp_discovery_response_is_applied_to_station_job_by_mbap_transaction() {
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let network = TcpClientNetworkConfig::default();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &network, 4096, 3, StationModbusBridge::new(&[]).unwrap(),
        );
        station.begin_connect(true).unwrap();
        station.connected();

        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 7, last_unit_id: 7, page_size: 1,
        }).unwrap();
        job.start().unwrap();
        let strategy = DiscoveryProbeStrategy {
            probe_id: "tcp-read-holding-0".into(),
            function_code: 3, start_address: 0, quantity: 1,
        };
        let (transaction_id, _frame) = station.queue_discovery_probe(&mut job, &strategy, 10)
            .unwrap().unwrap();
        let response = [
            (transaction_id >> 8) as u8, transaction_id as u8,
            0, 0, 0, 5, 7, 3, 2, 0x12, 0x34,
        ];
        assert_eq!(station.receive(&response).unwrap(), 1);
        assert_eq!(station.apply_discovery_completions(&mut job).unwrap(), 1);
        assert_eq!(job.attempted_count(), 1);
        assert_eq!(job.discovered_count(), 1);
        assert_eq!(job.page(0).items[0].observations[0].response, vec![0x12, 0x34]);
    }
}

#[cfg(test)]
mod niagara_individual_proxy_poll_station_tests {
    use super::*;
    use crate::runtime::{ClientDeviceRuntime, ClientProxyConfig, PollRegisterKind};
    use crate::station_bridge::{PointQuality, StationModbusBridge};
    use crate::profiles::{TcpClientDeviceConfig, TcpClientNetworkConfig};

    #[test]
    fn proxy_data_address_changed_releases_old_write_owner_and_revalidates_new_address() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(880).unwrap();
        bridge.register_station_client_point(881).unwrap();
        let proxy_config = |point_id: &str, address| ClientProxyConfig {
            point_id: point_id.to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: address,
            register_count: 1,
            writable: true,
            valid_address: true,
        };
        bridge.register_client_proxy(88, 880, proxy_config("ao-880", 12)).unwrap();
        bridge.register_client_proxy(89, 881, proxy_config("ao-881", 13)).unwrap();
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &TcpClientNetworkConfig::default(), 4096, 3, bridge,
        );
        station.start_client_proxy(88).unwrap();
        station.subscribe_client_proxy(88).unwrap();
        station.bridge_mut().complete_client_point_poll(88, Ok(vec![0x12, 0x34])).unwrap();
        station.start_client_proxy(89).unwrap();
        station.subscribe_client_proxy(89).unwrap();
        assert_eq!(
            station.device().writable_addresses.get(&(PollRegisterKind::HoldingRegister, 12)).map(String::as_str),
            Some("ao-880"),
        );

        station.update_client_proxy_config(88, proxy_config("ao-880", 13)).unwrap();
        assert!(!station.device().writable_addresses.contains_key(&(PollRegisterKind::HoldingRegister, 12)));
        let collided = station.bridge_mut().client_proxy_mut(88).unwrap();
        assert!(collided.config_fault);
        assert!(collided.writable_collision);
        let faulted_image = station.bridge().point_image(880).unwrap();
        assert_eq!(faulted_image.quality, PointQuality::Fault);
        assert_eq!(faulted_image.value, Some(vec![0x12, 0x34]));

        station.update_client_proxy_config(88, proxy_config("ao-880", 14)).unwrap();
        let recovered = station.bridge_mut().client_proxy_mut(88).unwrap();
        assert!(!recovered.config_fault);
        assert!(!recovered.writable_collision);
        assert_eq!(recovered.config.absolute_address, 14);
        assert_eq!(
            station.device().writable_addresses.get(&(PollRegisterKind::HoldingRegister, 14)).map(String::as_str),
            Some("ao-880"),
        );
    }

    #[test]
    fn device_poll_config_change_rebuilds_all_child_proxy_subscriptions() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(777).unwrap();
        bridge.register_client_proxy(77, 777, ClientProxyConfig {
            point_id: "ai-777".to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 12,
            register_count: 1,
            writable: false,
            valid_address: true,
        }).unwrap();
        let mut device = ClientDeviceRuntime::new(3);
        bridge.start_client_proxy(77, &mut device).unwrap();
        bridge.subscribe_client_proxy(77, &device).unwrap();
        assert_eq!(
            bridge.client_proxy_mut(77).unwrap().data_source,
            crate::runtime::ProxyDataSource::PointPoll,
        );

        let config = TcpClientDeviceConfig::default();
        let network = TcpClientNetworkConfig::default();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &network, 4096, 3, bridge,
        );
        let rebuilt = station.set_device_poll_spans_and_rebuild_proxy_subscriptions(vec![
            crate::runtime::PollSpan {
                start_address: 12,
                consecutive_points: 1,
                read_group_size: 1,
                register_kind: PollRegisterKind::HoldingRegister,
                active: true,
                response_bytes: Vec::new(),
                last_error: None,
            },
        ]).unwrap();
        assert_eq!(rebuilt, 1);
        let proxy = station.bridge_mut().client_proxy_mut(77).unwrap();
        assert_eq!(proxy.data_source, crate::runtime::ProxyDataSource::DevicePoll);
        assert_eq!(proxy.last_poll_span, Some(0));
    }

    #[test]
    fn individual_proxy_read_uses_mbap_session_and_publishes_station_point() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(100).unwrap();
        let proxy = ClientProxyConfig {
            point_id: "ai-100".to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 12,
            register_count: 1,
            writable: false,
            valid_address: true,
        };
        bridge.register_client_proxy(9, 100, proxy.clone()).unwrap();
        let mut device = ClientDeviceRuntime::new(3);
        bridge.start_client_proxy(9, &mut device).unwrap();
        bridge.subscribe_client_proxy(9, &device).unwrap();

        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let network = TcpClientNetworkConfig::default();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &network, 4096, 3, bridge,
        );
        station.begin_connect(true).unwrap();
        station.connected();
        let queued = station.queue_proxy_poll(
            9, crate::runtime::ClientWireMode::TcpOrRtu, config.device_address, 10,
        ).unwrap();
        assert_eq!(queued.len(), 1);
        let transaction_id = u16::from_be_bytes([queued[0].1[0], queued[0].1[1]]);
        let response = [
            (transaction_id >> 8) as u8, transaction_id as u8,
            0, 0, 0, 5, config.device_address, 3, 2, 0x12, 0x34,
        ];
        assert_eq!(station.receive(&response).unwrap(), 1);
        let image = station.bridge().point_image(100).unwrap();
        assert_eq!(image.value, Some(vec![0x12, 0x34]));
        assert_eq!(image.quality, PointQuality::Good);
        assert_eq!(image.error, None);
    }

    #[test]
    fn individual_proxy_timeout_marks_station_point_fault() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(101).unwrap();
        let proxy = ClientProxyConfig {
            point_id: "ai-101".to_owned(),
            register_kind: PollRegisterKind::InputRegister,
            absolute_address: 3,
            register_count: 1,
            writable: false,
            valid_address: true,
        };
        bridge.register_client_proxy(10, 101, proxy.clone()).unwrap();
        let mut device = ClientDeviceRuntime::new(3);
        bridge.start_client_proxy(10, &mut device).unwrap();
        bridge.subscribe_client_proxy(10, &device).unwrap();
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let network = TcpClientNetworkConfig::default();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &network, 4096, 3, bridge,
        );
        station.begin_connect(true).unwrap();
        station.connected();
        station.queue_proxy_poll(
            10, crate::runtime::ClientWireMode::TcpOrRtu, config.device_address, 10,
        ).unwrap();
        assert!(station.expire_timeouts(111, 100).is_err());
        let image = station.bridge().point_image(101).unwrap();
        assert_eq!(image.quality, PointQuality::Fault);
        assert!(image.error.as_deref().unwrap_or_default().contains("timeout"));
    }
    #[test]
    fn station_scheduler_dispatches_tcp_proxy_poll_and_releases_on_response() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(120).unwrap();
        let proxy = ClientProxyConfig {
            point_id: "ai-120".to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 12,
            register_count: 1,
            writable: false,
            valid_address: true,
        };
        bridge.register_client_proxy(20, 120, proxy).unwrap();
        let mut device = ClientDeviceRuntime::new(3);
        bridge.start_client_proxy(20, &mut device).unwrap();
        bridge.subscribe_client_proxy(20, &device).unwrap();

        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let network = TcpClientNetworkConfig::default();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &network, 4096, 3, bridge,
        );
        station.begin_connect(true).unwrap();
        station.connected();
        station.register_scheduled_proxy_poll(
            20, config.device_address, crate::poll_scheduler::PollRate::Fast, 0,
        ).unwrap();

        let queued = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(station.poll_scheduler.in_flight(), Some(20));
        let transaction_id = u16::from_be_bytes([queued[0].1[0], queued[0].1[1]]);
        let response = [
            (transaction_id >> 8) as u8, transaction_id as u8,
            0, 0, 0, 5, config.device_address, 3, 2, 0x56, 0x78,
        ];
        assert_eq!(station.receive_at(&response, 20).unwrap(), 1);
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.bridge().point_image(120).unwrap().value, Some(vec![0x56, 0x78]));
        assert!(station.schedule_due_proxy_poll(1_000).unwrap().is_none());
        assert!(station.schedule_due_proxy_poll(2_000).unwrap().is_some());
    }

    #[test]
    fn restore_tcp_poll_subscriptions_is_atomic_on_duplicate_proxy_ids() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(122).unwrap();
        let proxy = ClientProxyConfig {
            point_id: "ai-122".to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 2,
            register_count: 1,
            writable: false,
            valid_address: true,
        };
        bridge.register_client_proxy(22, 122, proxy).unwrap();
        let mut device = ClientDeviceRuntime::new(3);
        bridge.start_client_proxy(22, &mut device).unwrap();
        bridge.subscribe_client_proxy(22, &device).unwrap();
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &TcpClientNetworkConfig::default(), 4096, 3, bridge,
        );
        station.register_scheduled_proxy_poll(
            22, config.device_address, crate::poll_scheduler::PollRate::Slow, 0,
        ).unwrap();
        let result = station.restore_scheduled_proxy_polls(
            &[
                (22, config.device_address, crate::poll_scheduler::PollRate::Fast),
                (22, config.device_address, crate::poll_scheduler::PollRate::Normal),
            ], 100,
        );
        assert!(result.is_err());
        assert_eq!(station.poll_scheduler.pollable_count(), 1);
        assert_eq!(station.poll_scheduler.dibs_count(), 1);
    }

    #[test]
    fn scheduled_tcp_device_poll_group_updates_all_subscribed_station_points() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(130).unwrap();
        let proxy = ClientProxyConfig {
            point_id: "ai-130".to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 12,
            register_count: 1,
            writable: false,
            valid_address: true,
        };
        bridge.register_client_proxy(30, 130, proxy).unwrap();
        let mut device = ClientDeviceRuntime::new(3);
        bridge.start_client_proxy(30, &mut device).unwrap();
        bridge.subscribe_client_proxy(30, &device).unwrap();
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &TcpClientNetworkConfig::default(), 4096, 3, bridge,
        );
        station.begin_connect(true).unwrap();
        station.connected();
        station.device_mut().set_poll_spans(vec![crate::runtime::PollSpan {
            register_kind: PollRegisterKind::HoldingRegister,
            start_address: 12, consecutive_points: 1, read_group_size: 1,
            active: true, response_bytes: Vec::new(), last_error: None,
        }]);
        let device_snapshot = station.device().clone();
        station.bridge_mut().rebuild_client_proxy_subscription(30, &device_snapshot).unwrap();
        let item = crate::poll_group::PollGroupItem::Device(crate::poll_group::DevicePollWork {
            enabled: true, device_attached: true,
            register_kind: crate::enums::RegisterKind::HoldingRegister,
            start_address: 12, consecutive_points: 1, read_group_size: 1,
        });
        station.register_scheduled_device_poll_group(
            9_000, 0, item, crate::runtime::ClientWireMode::TcpOrRtu,
            config.device_address, crate::poll_scheduler::PollRate::Fast, 0,
        ).unwrap();
        let queued = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(station.poll_scheduler.in_flight(), Some(9_000));
        let transaction_id = u16::from_be_bytes([queued[0].1[0], queued[0].1[1]]);
        let response = [
            (transaction_id >> 8) as u8, transaction_id as u8,
            0, 0, 0, 5, config.device_address, 3, 2, 0xAB, 0xCD,
        ];
        assert_eq!(station.receive_at(&response, 25).unwrap(), 1);
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.bridge().point_image(130).unwrap().value, Some(vec![0xAB, 0xCD]));
        assert_eq!(station.bridge().point_image(130).unwrap().quality, PointQuality::Good);
    }

    #[test]
    fn unregister_tcp_proxy_poll_cancels_all_mbap_correlations() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(199).unwrap();
        let proxy = ClientProxyConfig {
            point_id: "ai-199".to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 12,
            register_count: 1,
            writable: false,
            valid_address: true,
        };
        bridge.register_client_proxy(99, 199, proxy).unwrap();
        let mut device = ClientDeviceRuntime::new(3);
        bridge.start_client_proxy(99, &mut device).unwrap();
        bridge.subscribe_client_proxy(99, &device).unwrap();
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &TcpClientNetworkConfig::default(), 4096, 3, bridge,
        );
        station.begin_connect(true).unwrap();
        station.connected();
        station.register_scheduled_proxy_poll(
            99, config.device_address, crate::poll_scheduler::PollRate::Fast, 0,
        ).unwrap();
        let queued = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        let transaction_id = u16::from_be_bytes([queued[0].1[0], queued[0].1[1]]);
        assert!(station.transaction_to_point_poll.contains_key(&transaction_id));
        station.unregister_scheduled_proxy_poll(99).unwrap();
        assert!(station.pending_point_polls.is_empty());
        assert!(!station.transaction_to_point_poll.contains_key(&transaction_id));
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.bridge().point_image(199).unwrap().quality, PointQuality::Fault);
    }

}


#[cfg(test)]
mod niagara_tcp_file_record_session_tests {
    use super::*;
    use crate::profiles::TcpClientDeviceConfig;

    fn connected_session() -> TcpClientSessionManager {
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        let mut session = TcpClientSessionManager::from_config(&config, 4096);
        session.begin_connect(true).unwrap();
        session.connected();
        session
    }

    #[test]
    fn fc20_file_read_uses_mbap_lane_and_correlates_exact_response() {
        let mut session = connected_session();
        let request = FileRecordReadRequest {
            unit_id: 1, file_number: 4, start_record: 12, record_length: 2,
        };
        let (transaction_id, frame) = session.queue_file_record_read_at(request.clone(), 50).unwrap();
        assert_eq!(u16::from_be_bytes([frame[0], frame[1]]), transaction_id);
        assert_eq!(session.pending_transactions(), 1);
        let mut response = vec![1, 20, 6, 6, 4, 0x12, 0x34, 0x56, 0x78];
        let mut adu = vec![];
        adu.extend_from_slice(&transaction_id.to_be_bytes());
        adu.extend_from_slice(&[0, 0, 0, response.len() as u8]);
        adu.append(&mut response);
        assert_eq!(session.receive(&adu).unwrap(), vec![(
            transaction_id,
            DecodedResponse::FileRecord { function_code: 20, data: vec![0x12, 0x34, 0x56, 0x78] },
        )]);
        assert_eq!(session.pending_transactions(), 0);
    }

    #[test]
    fn fc21_file_write_requires_full_echo_before_retiring_transaction() {
        let mut session = connected_session();
        let request = FileRecordWriteRequest {
            unit_id: 1, file_number: 4, start_record: 12, record_length: 2,
            data: vec![0x11, 0x22, 0x33, 0x44],
        };
        let (transaction_id, frame) = session.queue_file_record_write_at(request.clone(), 60).unwrap();
        let mut response = frame[6..].to_vec();
        let mut adu = vec![];
        adu.extend_from_slice(&transaction_id.to_be_bytes());
        adu.extend_from_slice(&[0, 0]);
        adu.extend_from_slice(&(response.len() as u16).to_be_bytes());
        adu.append(&mut response);
        assert_eq!(session.receive(&adu).unwrap()[0].1,
            DecodedResponse::FileRecord { function_code: 21, data: request.encode_payload().unwrap()[3..].to_vec() });
        assert_eq!(session.pending_transactions(), 0);
    }

    #[test]
    fn file_record_request_rejects_unit_id_outside_tcp_client_identity() {
        let mut session = connected_session();
        let request = FileRecordReadRequest {
            unit_id: 2, file_number: 1, start_record: 0, record_length: 1,
        };
        assert!(session.queue_file_record_read_at(request, 0).is_err());
        assert_eq!(session.pending_transactions(), 0);
    }

    #[test]
    fn file_record_response_obeys_disabled_transaction_id_check_policy() {
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        config.disable_transaction_id_check = true;
        let mut session = TcpClientSessionManager::from_config(&config, 4096);
        session.begin_connect(true).unwrap();
        session.connected();
        let request = FileRecordReadRequest {
            unit_id: 1, file_number: 4, start_record: 12, record_length: 1,
        };
        let (transaction_id, _) = session.queue_file_record_read_at(request, 0).unwrap();
        let response_transaction = transaction_id.wrapping_add(1);
        let payload = [1, 20, 4, 6, 2, 0x12, 0x34];
        let mut adu = vec![];
        adu.extend_from_slice(&response_transaction.to_be_bytes());
        adu.extend_from_slice(&[0, 0, 0, payload.len() as u8]);
        adu.extend_from_slice(&payload);
        assert!(matches!(session.receive(&adu).unwrap()[0].1,
            DecodedResponse::FileRecord { function_code: 20, .. }));
        assert_eq!(session.pending_transactions(), 0);
    }

    #[test]
    fn invalid_file_record_request_does_not_leak_mbap_transaction() {
        let mut session = connected_session();
        let request = FileRecordReadRequest {
            unit_id: 1, file_number: 1, start_record: 0, record_length: 0,
        };
        assert!(session.queue_file_record_read_at(request, 0).is_err());
        assert_eq!(session.pending_transactions(), 0);
    }
}

#[cfg(test)]
mod managed_client_string_record_tcp_dispatch_tests {
    use super::*;
    use crate::client_string_record::{ClientStringRecordManager, ClientStringRecordRuntime};
    use crate::profiles::{TcpClientDeviceConfig, TcpClientNetworkConfig};

    fn station_and_manager() -> (TcpClientStationRuntime, ClientStringRecordManager) {
        let config = TcpClientDeviceConfig::default();
        let network = TcpClientNetworkConfig::default();
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let mut station = TcpClientStationRuntime::from_config(&config, &network, 4096, 3, bridge);
        station.begin_connect(true).unwrap();
        station.connected();
        let mut manager = ClientStringRecordManager::default();
        manager.insert(
            9001,
            ClientStringRecordRuntime::new(1, 4, 12, 3, None, true).unwrap(),
        ).unwrap();
        (station, manager)
    }

    fn file_record_read_response(transaction_id: u16, text: [u8; 3]) -> Vec<u8> {
        let payload = [1, 20, 8, 8, 4, text[0], text[1], text[2], 0, 0, 0];
        let mut adu = Vec::with_capacity(6 + payload.len());
        adu.extend_from_slice(&transaction_id.to_be_bytes());
        adu.extend_from_slice(&[0, 0]);
        adu.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        adu.extend_from_slice(&payload);
        adu
    }

    #[test]
    fn managed_fc20_tcp_receive_updates_exact_station_record_automatically() {
        let (mut station, mut manager) = station_and_manager();
        let (_, transaction_id, _frame) = station.queue_managed_client_string_record_read(
            &mut manager, 101, 9001, 10,
        ).unwrap();
        assert_eq!(manager.pending_operations(), 1);
        let delivered = station.receive_with_managed_client_string_records(
            &file_record_read_response(transaction_id, *b"ABC"), &mut manager, 25,
        ).unwrap();
        assert_eq!(delivered, 0);
        assert_eq!(manager.pending_operations(), 0);
        let record = manager.get(9001).unwrap();
        assert_eq!(record.output, "ABC");
        assert_eq!(record.last_successful_read_ms, Some(25));
    }

    #[test]
    fn identical_mbap_ids_on_two_tcp_sessions_route_to_distinct_records() {
        let (mut first_station, mut manager) = station_and_manager();
        manager.insert(
            9004,
            ClientStringRecordRuntime::new(1, 5, 20, 3, None, false).unwrap(),
        ).unwrap();
        let config = TcpClientDeviceConfig::default();
        let network = TcpClientNetworkConfig::default();
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let mut second_station = TcpClientStationRuntime::from_config(&config, &network, 4096, 3, bridge);
        second_station.begin_connect(true).unwrap();
        second_station.connected();

        let (_, first_id, _) = first_station.queue_managed_client_string_record_read(
            &mut manager, 301, 9001, 10,
        ).unwrap();
        let (_, second_id, _) = second_station.queue_managed_client_string_record_read(
            &mut manager, 302, 9004, 10,
        ).unwrap();
        assert_eq!(first_id, second_id, "separate sockets may allocate the same MBAP ID");

        first_station.receive_with_managed_client_string_records(
            &file_record_read_response(first_id, *b"ONE"), &mut manager, 20,
        ).unwrap();
        second_station.receive_with_managed_client_string_records(
            &file_record_read_response(second_id, *b"TWO"), &mut manager, 21,
        ).unwrap();
        assert_eq!(manager.get(9001).unwrap().output, "ONE");
        assert_eq!(manager.get(9004).unwrap().output, "TWO");
        assert_eq!(manager.pending_operations(), 0);
    }

    #[test]
    fn managed_fc21_tcp_echo_updates_exact_station_record_automatically() {
        let (mut station, mut manager) = station_and_manager();
        let intent = manager.set_input(9001, "WRITE").unwrap().unwrap();
        let (_, transaction_id, frame) = station.queue_managed_client_string_record_write(
            &mut manager, 103, 9001, intent, 40,
        ).unwrap();
        let mut adu = Vec::with_capacity(frame.len());
        adu.extend_from_slice(&transaction_id.to_be_bytes());
        adu.extend_from_slice(&[0, 0]);
        adu.extend_from_slice(&((frame.len() - 6) as u16).to_be_bytes());
        adu.extend_from_slice(&frame[6..]);
        station.receive_with_managed_client_string_records(
            &adu, &mut manager, 55,
        ).unwrap();
        let record = manager.get(9001).unwrap();
        assert_eq!(record.output, "WRITE");
        assert_eq!(record.last_successful_write_ms, Some(55));
        assert_eq!(manager.pending_operations(), 0);
    }

    #[test]
    fn managed_fc20_tcp_timeout_updates_failure_and_retires_station_operation() {
        let (mut station, mut manager) = station_and_manager();
        station.queue_managed_client_string_record_read(
            &mut manager, 102, 9001, 100,
        ).unwrap();
        let failed_polls = station.expire_timeouts_with_managed_client_string_records(
            &mut manager, 150, 50,
        ).unwrap();
        assert!(failed_polls.is_empty());
        assert_eq!(manager.pending_operations(), 0);
        let record = manager.get(9001).unwrap();
        assert_eq!(record.last_failed_read_ms, Some(150));
        assert_eq!(
            record.read_status.description,
            crate::comm_status::CommStatusKind::DeviceTimeout,
        );
    }
    #[test]
    fn managed_string_record_operation_is_cancelled_on_tcp_stop() {
        let (mut station, mut manager) = station_and_manager();
        station.queue_managed_client_string_record_read(
            &mut manager, 401, 9001, 0,
        ).unwrap();
        assert_eq!(manager.pending_operations(), 1);
        station.stop_with_managed_client_string_records(&mut manager);
        assert_eq!(manager.pending_operations(), 0);
        assert!(station.managed_client_string_record_operations.is_empty());
    }

}

#[cfg(test)]
mod niagara_exception_status_station_tests {
    use super::*;
    use crate::profiles::{TcpClientDeviceConfig, TcpClientNetworkConfig};

    fn station() -> TcpClientStationRuntime {
        let config = TcpClientDeviceConfig::default();
        let network = TcpClientNetworkConfig::default();
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &network, 4096, 3, bridge,
        );
        station.begin_connect(true).unwrap();
        station.connected();
        station
    }

    fn fc07_response(transaction_id: u16, unit_id: u8, data: u8) -> Vec<u8> {
        let id = transaction_id.to_be_bytes();
        vec![id[0], id[1], 0, 0, 0, 3, unit_id, 7, data]
    }

    #[test]
    fn tcp_fc07_response_updates_exact_niagara_exception_status_component() {
        let mut station = station();
        station.set_exception_status_component(7001, crate::exception_status::ExceptionStatusRuntime::default());
        let (transaction_id, _request) = station.queue_exception_status(7001, 1, 10).unwrap();
        assert_eq!(station.exception_status_component(7001).unwrap().value, None);
        station.receive_at(&fc07_response(transaction_id, 1, 0b0101_0010), 25).unwrap();
        let component = station.exception_status_component(7001).unwrap();
        assert_eq!(component.value.unwrap().data, 0b0101_0010);
        assert_eq!(component.status.error_code, 0);
        assert_eq!(component.last_success_ms, Some(25));
        assert_eq!(component.status_bits()[1], true);
        assert_eq!(component.status_bits()[4], true);
    }

    #[test]
    fn tcp_exception_status_poll_frequency_property_rebuilds_fast_bucket() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7009, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        let requests = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        station.receive_at(&fc07_response(requests[0].0, 1, 0x0001), 10).unwrap();
        station.set_exception_status_poll_frequency(
            7009, crate::poll_scheduler::PollRate::Fast,
        ).unwrap();
        assert_eq!(
            station.exception_status_component(7009).unwrap().poll_frequency,
            crate::poll_scheduler::PollRate::Fast,
        );
        assert_eq!(station.schedule_due_proxy_poll(10).unwrap(), None);
        assert_eq!(station.schedule_due_proxy_poll(1009).unwrap(), None);
        assert!(station.schedule_due_proxy_poll(1010).unwrap().is_some());
    }

    #[test]
    fn tcp_exception_status_enabled_change_disables_and_resumes_poll_scheduler() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7008, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        station.set_exception_status_enabled(7008, false).unwrap();
        assert_eq!(station.schedule_due_proxy_poll(0).unwrap(), None);
        assert!(station.exception_status_component(7008).unwrap().child_status_flags().disabled);
        station.set_exception_status_enabled(7008, true).unwrap();
        assert!(station.schedule_due_proxy_poll(1).unwrap().is_some());
        assert_eq!(station.poll_scheduler.in_flight(), Some(7008));
    }

    #[test]
    fn tcp_station_exposes_exception_status_child_property_snapshot() {
        let mut station = station();
        let mut component = crate::exception_status::ExceptionStatusRuntime::default();
        component.apply_response(
            &DecodedResponse::ExceptionStatus { data: 0x8001, bytes_returned: 2 }, 42,
        );
        component.set_component_status_flags(true, false, false);
        station.set_exception_status_component(7010, component);
        let snapshot = station.exception_status_children(7010).unwrap();
        assert_eq!(snapshot.out, Some(32769.0));
        assert_eq!(snapshot.bits.unwrap()[0], true);
        assert_eq!(snapshot.bits.unwrap()[15], true);
        assert_eq!(snapshot.flags, crate::exception_status::ExceptionStatusChildFlags {
            down: true, fault: false, disabled: false,
        });
    }

    #[test]
    fn tcp_exception_status_poll_frequency_uses_station_scheduler_and_releases_on_response() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7003, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        let requests = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(requests.len(), 1);
        let transaction_id = requests[0].0;
        assert_eq!(requests[0].1[7], 7);
        assert_eq!(station.poll_scheduler.in_flight(), Some(7003));
        station.receive_at(&fc07_response(transaction_id, 1, 0x0022), 10).unwrap();
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.exception_status_component(7003).unwrap().value.unwrap().data, 0x0022);
    }

    #[test]
    fn tcp_stop_marks_pending_exception_status_failed_and_releases_poll_lease() {
        let mut station = station();
        let mut component = crate::exception_status::ExceptionStatusRuntime::default();
        component.apply_response(
            &DecodedResponse::ExceptionStatus { data: 0x0041, bytes_returned: 1 }, 5,
        );
        station.set_exception_status_component(7007, component);
        station.register_scheduled_exception_status_poll(
            7007, 1, crate::poll_scheduler::PollRate::Fast, 0,
        ).unwrap();
        station.schedule_due_proxy_poll(0).unwrap().unwrap();
        station.stop();
        let component = station.exception_status_component(7007).unwrap();
        assert_eq!(component.status.error_code, -4);
        assert_eq!(component.value.unwrap().data, 0x0041);
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.poll_scheduler.dibs_count(), 1);
    }

    #[test]
    fn tcp_exception_status_unsubscribe_cancels_only_its_transaction() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7005, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(station.session.pending_transactions(), 1);
        station.unregister_scheduled_exception_status_poll(7005).unwrap();
        assert_eq!(station.session.pending_transactions(), 0);
        assert_eq!(station.poll_scheduler.pollable_count(), 0);
        assert_eq!(station.session.runtime.phase, TransportPhase::Connected);
    }

    #[test]
    fn tcp_partial_fc07_frame_keeps_poll_scheduler_lease_until_full_response() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7006, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        let requests = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        let transaction_id = requests[0].0;
        let response = fc07_response(transaction_id, 1, 0x0033);
        station.receive_at(&response[..5], 5).unwrap();
        assert_eq!(station.poll_scheduler.in_flight(), Some(7006));
        station.receive_at(&response[5..], 10).unwrap();
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.exception_status_component(7006).unwrap().value.unwrap().data, 0x0033);
        assert_eq!(station.schedule_due_proxy_poll(10).unwrap(), None);
        assert_eq!(station.schedule_due_proxy_poll(5009).unwrap(), None);
        assert!(station.schedule_due_proxy_poll(5010).unwrap().is_some());
    }

    #[test]
    fn tcp_exception_status_poll_timeout_releases_scheduler_for_next_cycle() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7004, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(station.poll_scheduler.in_flight(), Some(7004));
        station.expire_timeouts(25, 20).unwrap();
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.exception_status_component(7004).unwrap().status.error_code, 9);
    }

    #[test]
    fn tcp_fc07_timeout_updates_failure_without_erasing_last_good_bits() {
        let mut station = station();
        let mut component = crate::exception_status::ExceptionStatusRuntime::default();
        component.apply_response(
            &DecodedResponse::ExceptionStatus { data: 0x0081, bytes_returned: 1 }, 5,
        );
        station.set_exception_status_component(7002, component);
        station.queue_exception_status(7002, 1, 10).unwrap();
        station.expire_timeouts(30, 20).unwrap();
        let component = station.exception_status_component(7002).unwrap();
        assert_eq!(component.status.error_code, 9);
        assert_eq!(component.last_failed_ms, Some(30));
        assert_eq!(component.value.unwrap().data, 0x0081);
        assert_eq!(component.status_bits()[0], true);
        assert_eq!(component.status_bits()[7], true);
    }
}


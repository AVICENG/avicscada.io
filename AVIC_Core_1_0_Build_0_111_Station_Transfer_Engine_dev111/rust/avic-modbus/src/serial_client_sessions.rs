//! Niagara ModbusAsyncSerialComm request/response session.
//! The host owns the COM handle and byte pump; this layer owns RTU/ASCII
//! request framing, expected response length, quiet-window timing and decode.

use crate::exception_status::ExceptionStatusRequest;
use crate::profiles::{AsyncSerialNetworkConfig, ModbusDataMode};
use crate::protocol::{
    decode_ascii_response, decode_ascii_write_response, decode_rtu_response,
    decode_rtu_write_response, DecodedResponse, FileRecordReadRequest, FileRecordWriteRequest, ReadRequest, WireError, WriteRequest,
};
use crate::serial_rx::{SerialRx, SerialRxError};
use crate::transport_runtime::{SerialBusRuntime, TransportPhase};

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingSerialRequest {
    Read { request: ReadRequest, sent_at_ms: u64 },
    Write { request: WriteRequest, sent_at_ms: u64 },
    ExceptionStatus { request: ExceptionStatusRequest, sent_at_ms: u64 },
    FileRecordRead { request: FileRecordReadRequest, sent_at_ms: u64 },
    FileRecordWrite { request: FileRecordWriteRequest, sent_at_ms: u64 },
}

impl PendingSerialRequest {
    fn unit_id(&self) -> u8 {
        match self {
            Self::Read { request, .. } => request.unit_id,
            Self::Write { request, .. } => request.unit_id,
            Self::ExceptionStatus { request, .. } => request.unit_id,
            Self::FileRecordRead { request, .. } => request.unit_id,
            Self::FileRecordWrite { request, .. } => request.unit_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialClientSessionError {
    RequestAlreadyPending,
    Stopped,
    /// Niagara BModbusAsyncNetwork.sendSync() returns no response while
    /// snifferMode is active; the Station must not emit active requests.
    SnifferModeActive,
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
/// Niagara BModbusAsyncNetwork.changed() result. A physical port change is
/// handed to the Host lifecycle; receiver changes rebuild framing in Station.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsyncSerialNetworkChange {
    pub receiver_reset: bool,
    pub port_reopen_required: bool,
    pub dropped_partial_bytes: usize,
    pub cancelled_unit_id: Option<u8>,
    pub previous_mode: ModbusDataMode,
    pub new_mode: ModbusDataMode,
}

pub struct AsyncSerialClientSession {
    pub config: AsyncSerialNetworkConfig,
    pub receiver: SerialRx,
    pub bus: SerialBusRuntime,
    frame_start: u8,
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
        Self { config, receiver, bus, frame_start, pending: None }
    }

    /// Apply Niagara network changed() semantics without replacing the
    /// Station runtime. Only receiver/framing settings rebuild the RX state;
    /// data-order-only edits leave an in-progress response untouched.
    pub fn apply_network_config(
        &mut self,
        next: AsyncSerialNetworkConfig,
    ) -> AsyncSerialNetworkChange {
        let previous_mode = self.config.data_mode;
        let receiver_reset = self.config.data_mode != next.data_mode
            || self.config.max_rx_inter_character_delay_ms != next.max_rx_inter_character_delay_ms
            || self.config.min_rx_frame_end_ms != next.min_rx_frame_end_ms
            || self.config.sniffer_mode != next.sniffer_mode
            || self.config.rtu_sniffer_mode_buffer_size != next.rtu_sniffer_mode_buffer_size
            || self.config.serial_port_config != next.serial_port_config;
        let port_reopen_required = self.config.serial_port_config != next.serial_port_config;
        let dropped_partial_bytes = if receiver_reset { self.receiver.buffered_len() } else { 0 };
        let cancelled_unit_id = if receiver_reset { self.pending.as_ref().map(PendingSerialRequest::unit_id) } else { None };

        if receiver_reset {
            self.pending = None;
            self.receiver = SerialRx::new(next.receiver_config(self.frame_start));
        }
        if receiver_reset {
            let previous_phase = self.bus.phase;
            self.bus = SerialBusRuntime::start_with_timing(
                next.data_mode,
                next.inter_message_delay_ms,
                next.min_rx_frame_end_ms,
                next.rx_priority,
                self.bus.generation,
            );
            self.bus.phase = previous_phase;
        } else {
            // Timing-only edits take effect immediately without erasing the
            // last RX/receive timestamps or reopening the physical bus.
            self.bus.inter_message_delay_ms = next.inter_message_delay_ms;
            self.bus.min_rx_frame_end_ms = next.min_rx_frame_end_ms;
            self.bus.rx_priority = next.rx_priority;
        }
        self.config = next.clone();
        AsyncSerialNetworkChange {
            receiver_reset,
            port_reopen_required,
            dropped_partial_bytes,
            cancelled_unit_id,
            previous_mode,
            new_mode: next.data_mode,
        }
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
            ModbusDataMode::Rtu => request.encode_rtu()?,
            ModbusDataMode::Ascii => request.encode_ascii()?,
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

    /// Queue a Niagara FC20 read on the single in-flight RTU/ASCII bus lane.
    pub fn queue_file_record_read(
        &mut self, request: FileRecordReadRequest, now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientSessionError> {
        self.ensure_transmit_ready(now_ms)?;
        self.receiver.prepare_request(request.unit_id, request.rtu_response_size()?, now_ms)?;
        let frame = match self.config.data_mode {
            ModbusDataMode::Rtu => request.encode_rtu()?,
            ModbusDataMode::Ascii => request.encode_ascii()?,
        };
        self.pending = Some(PendingSerialRequest::FileRecordRead { request, sent_at_ms: now_ms });
        Ok(frame)
    }

    /// Queue a Niagara FC21 write; response echo is checked against the exact
    /// File Number, record range and bytes before Station completion is reported.
    pub fn queue_file_record_write(
        &mut self, request: FileRecordWriteRequest, now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientSessionError> {
        self.ensure_transmit_ready(now_ms)?;
        self.receiver.prepare_request(request.unit_id, request.rtu_response_size()?, now_ms)?;
        let frame = match self.config.data_mode {
            ModbusDataMode::Rtu => request.encode_rtu()?,
            ModbusDataMode::Ascii => request.encode_ascii()?,
        };
        self.pending = Some(PendingSerialRequest::FileRecordWrite { request, sent_at_ms: now_ms });
        Ok(frame)
    }

    fn ensure_transmit_ready(&self, now_ms: u64) -> Result<(), SerialClientSessionError> {
        // Match BModbusAsyncNetwork.sendSync(): sniffer mode is receive-only.
        // Keep this guard in the shared session gate so every function code,
        // PollGroup, Discover and File/String Record path fails closed.
        if self.config.sniffer_mode {
            return Err(SerialClientSessionError::SnifferModeActive);
        }
        if self.bus.phase != TransportPhase::Connected { return Err(SerialClientSessionError::Stopped); }
        if self.pending.is_some() { return Err(SerialClientSessionError::RequestAlreadyPending); }
        if !self.bus.transmit_allowed_at(now_ms) {
            let quiet_remaining = self.bus.last_rx_character_ms
                .map(|last| u64::from(self.bus.min_rx_frame_end_ms).saturating_sub(now_ms.saturating_sub(last)))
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
        let frame = self.receiver.feed_byte(byte, now_ms)?;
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
            (ModbusDataMode::Rtu, PendingSerialRequest::FileRecordRead { request, .. }) =>
                request.decode_rtu_response(&frame),
            (ModbusDataMode::Ascii, PendingSerialRequest::FileRecordRead { request, .. }) =>
                request.decode_ascii_response(&frame),
            (ModbusDataMode::Rtu, PendingSerialRequest::FileRecordWrite { request, .. }) =>
                request.decode_rtu_response(&frame),
            (ModbusDataMode::Ascii, PendingSerialRequest::FileRecordWrite { request, .. }) =>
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
            | PendingSerialRequest::ExceptionStatus { sent_at_ms, .. }
            | PendingSerialRequest::FileRecordRead { sent_at_ms, .. }
            | PendingSerialRequest::FileRecordWrite { sent_at_ms, .. } => *sent_at_ms,
        };
        if now_ms.saturating_sub(sent_at_ms) < timeout_ms { return None; }
        let unit_id = pending.unit_id();
        self.pending = None;
        Some(unit_id)
    }

    pub fn receiver_thread_priority(&self) -> u8 { self.bus.receiver_thread_priority() }
    pub fn pending_unit_id(&self) -> Option<u8> { self.pending.as_ref().map(PendingSerialRequest::unit_id) }
    /// Cancel only the active request while keeping the physical serial bus online.
    /// Used when a single Niagara component is unsubscribed or removed.
    pub fn cancel_pending_request(&mut self) -> Option<u8> {
        let unit_id = self.pending.take().map(|pending| pending.unit_id());
        if unit_id.is_some() {
            self.receiver = SerialRx::new(self.config.receiver_config(self.frame_start));
        }
        unit_id
    }

    pub fn stop(&mut self) {
        self.pending = None;
        self.bus.stop();
    }
}


/// Niagara preset operation cursor for a half-duplex RTU/ASCII bus.
///
/// A batch is deliberately not expanded into simultaneous wire frames. The
/// caller queues exactly one request, waits for its decoded response, then
/// asks for the next frame. The cursor advances only after queue_write succeeds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialPresetBatch {
    unit_id: u8,
    requests: Vec<WriteRequest>,
    next_index: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerialPresetBatchError {
    Empty,
    MixedUnitIds,
}

impl SerialPresetBatch {
    pub fn new(requests: Vec<WriteRequest>) -> Result<Self, SerialPresetBatchError> {
        let Some(first) = requests.first() else {
            return Err(SerialPresetBatchError::Empty);
        };
        let unit_id = first.unit_id;
        if requests.iter().any(|request| request.unit_id != unit_id) {
            return Err(SerialPresetBatchError::MixedUnitIds);
        }
        Ok(Self { unit_id, requests, next_index: 0 })
    }

    pub fn from_coils(
        unit_id: u8,
        address_state: &crate::preset::PresetAddressState,
        values: &[bool],
        device: crate::config::ModbusClientConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
    ) -> Result<Self, crate::preset::PresetPlanError> {
        let start = address_state.checked_start_address()?;
        let requests = crate::preset::build_coil_preset_requests_for_device(
            unit_id, start, values, device, network,
        )?;
        Self::new(requests).map_err(|error| match error {
            SerialPresetBatchError::Empty => crate::preset::PresetPlanError::Empty,
            SerialPresetBatchError::MixedUnitIds => crate::preset::PresetPlanError::AddressNotWritable,
        })
    }

    pub fn from_registers(
        unit_id: u8,
        address_state: &crate::preset::PresetAddressState,
        register_bytes: &[u8],
        device: crate::config::ModbusClientConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
    ) -> Result<Self, crate::preset::PresetPlanError> {
        let start = address_state.checked_start_address()?;
        let requests = crate::preset::build_register_preset_requests_for_device(
            unit_id, start, register_bytes, device, network,
        )?;
        Self::new(requests).map_err(|error| match error {
            SerialPresetBatchError::Empty => crate::preset::PresetPlanError::Empty,
            SerialPresetBatchError::MixedUnitIds => crate::preset::PresetPlanError::AddressNotWritable,
        })
    }

    pub fn from_numeric(
        unit_id: u8,
        address_state: &crate::preset::PresetAddressState,
        value: f64,
        data_type: crate::point_data::NiagaraDataType,
        float_3210_order: bool,
        long_3210_order: bool,
        device: crate::config::ModbusClientConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
    ) -> Result<Self, crate::preset::PresetPlanError> {
        let start = address_state.checked_start_address()?;
        let requests = crate::preset::build_float_preset_requests_for_device(
            unit_id, start, value, data_type, float_3210_order, long_3210_order,
            device, network,
        )?;
        Self::new(requests).map_err(|error| match error {
            SerialPresetBatchError::Empty => crate::preset::PresetPlanError::Empty,
            SerialPresetBatchError::MixedUnitIds => crate::preset::PresetPlanError::AddressNotWritable,
        })
    }

    /// Queue one frame only. Call again after the prior response is received;
    /// AsyncSerialClientSession rejects attempts while another frame is pending.
    pub fn queue_next(
        &mut self,
        session: &mut AsyncSerialClientSession,
        now_ms: u64,
    ) -> Result<Option<Vec<u8>>, SerialClientSessionError> {
        let Some(request) = self.requests.get(self.next_index).cloned() else {
            return Ok(None);
        };
        let frame = session.queue_write(request, now_ms)?;
        self.next_index = self.next_index.saturating_add(1);
        Ok(Some(frame))
    }

    pub fn unit_id(&self) -> u8 { self.unit_id }
    pub fn total_requests(&self) -> usize { self.requests.len() }
    pub fn completed_or_queued_requests(&self) -> usize { self.next_index }
    pub fn remaining_requests(&self) -> usize { self.requests.len().saturating_sub(self.next_index) }
    pub fn is_finished(&self) -> bool { self.next_index == self.requests.len() }
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialClientStationError {
    Session(SerialClientSessionError),
    Poll(crate::poll_group::PollGroupTransportError),
    Bridge(crate::station_bridge::BridgeError),
    InvalidSpan(usize),
    PollAlreadyPending(usize),
    PointPollAlreadyPending(u64),
    WireModeMismatch,
    IncompleteResponseBatch,
    Ping(crate::config::PingRequestError),
    Scheduler(crate::poll_scheduler::PollSchedulerError),
    Config(crate::config::PollConfigError),
    Discovery(crate::discovery::DiscoveryError),
    ClientStringRecord(crate::client_string_record::ClientStringRecordManagerError),
    ExceptionStatus(crate::exception_status::ExceptionStatusError),
}
impl From<crate::discovery::DiscoveryError> for SerialClientStationError {
    fn from(value: crate::discovery::DiscoveryError) -> Self { Self::Discovery(value) }
}
impl From<SerialClientSessionError> for SerialClientStationError {
    fn from(value: SerialClientSessionError) -> Self { Self::Session(value) }
}
impl From<crate::poll_group::PollGroupTransportError> for SerialClientStationError {
    fn from(value: crate::poll_group::PollGroupTransportError) -> Self { Self::Poll(value) }
}
impl From<crate::station_bridge::BridgeError> for SerialClientStationError {
    fn from(value: crate::station_bridge::BridgeError) -> Self { Self::Bridge(value) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingSerialStationPoll {
    span_index: usize,
    unit_id: u8,
    chunks: Vec<crate::runtime::ReadChunk>,
    response_buffer_bytes: usize,
    responses: Vec<DecodedResponse>,
    next_chunk: usize,
    retired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScheduledSerialDevicePollGroup {
    span_index: usize,
    item: crate::poll_group::PollGroupItem,
    wire_mode: crate::runtime::ClientWireMode,
    unit_id: u8,
    rate: crate::poll_scheduler::PollRate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingSerialPointPoll {
    proxy_id: u64,
    unit_id: u8,
    chunks: Vec<crate::runtime::ReadChunk>,
    response_buffer_bytes: usize,
    responses: Vec<DecodedResponse>,
    next_chunk: usize,
    retired: bool,
}

/// Station-owned Niagara asynchronous serial client. It deliberately keeps
/// exactly one RTU/ASCII request in flight per physical bus and advances the
/// PollGroup only after the matching response has been decoded.
pub struct AsyncSerialClientStationRuntime {
    session: AsyncSerialClientSession,
    device: crate::runtime::ClientDeviceRuntime,
    bridge: crate::station_bridge::StationModbusBridge,
    pending_poll: Option<PendingSerialStationPoll>,
    pending_point_poll: Option<PendingSerialPointPoll>,
    expired_write_units: Vec<u8>,
    completed_write_responses: Vec<SerialClientResponse>,
    /// One in-flight operation token scoped to this physical serial session.
    managed_client_string_record_operation: Option<u64>,
    /// Niagara BModbusClientExceptionStatus components owned by this Station device.
    exception_statuses: std::collections::BTreeMap<u64, crate::exception_status::ExceptionStatusRuntime>,
    pending_exception_status: Option<u64>,
    /// Exception Status component ID -> Modbus Unit ID, scheduled on this physical bus.
    scheduled_exception_status_units: std::collections::BTreeMap<u64, u8>,
    pending_discovery_unit_id: Option<u8>,
    pending_discovery_strategy: Option<crate::discovery::DiscoveryProbeStrategy>,
    completed_discovery_responses: Vec<(u8, crate::discovery::DiscoveryProbeStrategy, SerialClientResponse)>,
    expired_discovery_unit_ids: Vec<u8>,
    pending_ping: bool,
    poll_chunk_waiting: bool,
    network_diagnostics: crate::diagnostics::NetworkCommunicationCounters,
    poll_scheduler: crate::poll_scheduler::StationPollScheduler,
    scheduled_proxy_unit_ids: std::collections::BTreeMap<u64, u8>,
    scheduled_device_groups: std::collections::BTreeMap<u64, ScheduledSerialDevicePollGroup>,
    /// Device PollGroup scheduler ID -> remaining detached ProxyExt reads.
    detached_fallback_proxy_ids: std::collections::BTreeMap<u64, std::collections::VecDeque<u64>>,
}
impl AsyncSerialClientStationRuntime {
    fn retire_exception_status_on_transport_change(&mut self, reason: &str, now_ms: Option<u64>) {
        if let Some(device_id) = self.pending_exception_status.take() {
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

    pub fn new(
        config: AsyncSerialNetworkConfig,
        frame_start: u8,
        generation: u64,
        max_fails_until_down: u32,
        bridge: crate::station_bridge::StationModbusBridge,
    ) -> Self {
        Self {
            session: AsyncSerialClientSession::new(config, frame_start, generation),
            device: crate::runtime::ClientDeviceRuntime::new(max_fails_until_down),
            bridge,
            pending_poll: None,
            pending_point_poll: None,
            expired_write_units: Vec::new(),
            completed_write_responses: Vec::new(),
            managed_client_string_record_operation: None,
            exception_statuses: std::collections::BTreeMap::new(),
            pending_exception_status: None,
            scheduled_exception_status_units: std::collections::BTreeMap::new(),
            pending_discovery_unit_id: None,
            pending_discovery_strategy: None,
            completed_discovery_responses: Vec::new(),
            expired_discovery_unit_ids: Vec::new(),
            pending_ping: false,
            poll_chunk_waiting: false,
            network_diagnostics: crate::diagnostics::NetworkCommunicationCounters::default(),
            poll_scheduler: crate::poll_scheduler::StationPollScheduler::new(
                crate::poll_scheduler::PollSchedulerConfig::default(),
            ).expect("default Modbus poll scheduler config is valid"),
            scheduled_proxy_unit_ids: std::collections::BTreeMap::new(),
            scheduled_device_groups: std::collections::BTreeMap::new(),
            detached_fallback_proxy_ids: std::collections::BTreeMap::new(),
        }
    }

    /// Register a Station ProxyExt in Niagara's periodic poll scheduler.
    pub fn register_scheduled_proxy_poll(
        &mut self, proxy_id: u64, unit_id: u8, rate: crate::poll_scheduler::PollRate, now_ms: u64,
    ) -> Result<(), SerialClientStationError> {
        self.bridge.client_proxy_poll_config(proxy_id)?;
        self.poll_scheduler.subscribe(proxy_id, rate, now_ms)
            .map_err(SerialClientStationError::Scheduler)?;
        self.scheduled_proxy_unit_ids.insert(proxy_id, unit_id);
        Ok(())
    }

    /// Register Niagara BModbusClientExceptionStatus.poll() in the shared
    /// scheduler; FC07 still occupies the single physical serial request lane.
    pub fn register_scheduled_exception_status_poll(
        &mut self,
        device_id: u64,
        unit_id: u8,
        rate: crate::poll_scheduler::PollRate,
        now_ms: u64,
    ) -> Result<(), SerialClientStationError> {
        if self.scheduled_proxy_unit_ids.contains_key(&device_id)
            || self.scheduled_device_groups.contains_key(&device_id)
            || self.scheduled_exception_status_units.contains_key(&device_id)
        {
            return Err(SerialClientStationError::Scheduler(
                crate::poll_scheduler::PollSchedulerError::DuplicatePollable(device_id),
            ));
        }
        self.poll_scheduler.subscribe(device_id, rate, now_ms)
            .map_err(SerialClientStationError::Scheduler)?;
        let component = self.exception_statuses.entry(device_id).or_default();
        component.set_poll_frequency(rate);
        let enabled = component.enabled;
        self.scheduled_exception_status_units.insert(device_id, unit_id);
        if !enabled {
            self.poll_scheduler.set_pollable_enabled(device_id, false)
                .map_err(SerialClientStationError::Scheduler)?;
        }
        Ok(())
    }

    pub fn unregister_scheduled_exception_status_poll(
        &mut self,
        device_id: u64,
    ) -> Result<(), SerialClientStationError> {
        self.scheduled_exception_status_units.remove(&device_id)
            .ok_or(SerialClientStationError::Scheduler(
                crate::poll_scheduler::PollSchedulerError::UnknownPollable(device_id),
            ))?;
        if self.pending_exception_status == Some(device_id) {
            self.pending_exception_status = None;
            self.session.cancel_pending_request();
            let _ = self.poll_scheduler.retry_poll(device_id);
        }
        self.poll_scheduler.unsubscribe(device_id)
            .map_err(SerialClientStationError::Scheduler)?;
        Ok(())
    }

    /// Register a Niagara Device Poll Config row in the same scheduler as
    /// standalone ProxyExt polls; the physical serial lane remains single-flight.
    pub fn register_scheduled_device_poll_group(
        &mut self, scheduler_id: u64, span_index: usize,
        item: crate::poll_group::PollGroupItem,
        wire_mode: crate::runtime::ClientWireMode, unit_id: u8,
        rate: crate::poll_scheduler::PollRate, now_ms: u64,
    ) -> Result<(), SerialClientStationError> {
        if span_index >= self.device.poll_spans.len() {
            return Err(SerialClientStationError::InvalidSpan(span_index));
        }
        if self.scheduled_proxy_unit_ids.contains_key(&scheduler_id)
            || self.scheduled_device_groups.contains_key(&scheduler_id) {
            return Err(SerialClientStationError::Scheduler(
                crate::poll_scheduler::PollSchedulerError::DuplicatePollable(scheduler_id),
            ));
        }
        self.poll_scheduler.subscribe(scheduler_id, rate, now_ms)
            .map_err(SerialClientStationError::Scheduler)?;
        self.scheduled_device_groups.insert(scheduler_id, ScheduledSerialDevicePollGroup {
            span_index, item, wire_mode, unit_id, rate,
        });
        Ok(())
    }

    /// Materialize Niagara's Poll Config table into scheduled serial groups.
    /// Each row rate is the fastest subscribed ProxyExt rate; empty groups use Slow.
    pub fn register_scheduled_poll_config_table(
        &mut self, table: &crate::config::PollConfigTable, device_attached: bool,
        wire_mode: crate::runtime::ClientWireMode, unit_id: u8,
        scheduler_ids: &[u64], proxy_rates_by_group: &[Vec<crate::poll_scheduler::PollRate>],
        now_ms: u64,
    ) -> Result<(), SerialClientStationError> {
        let items = table.to_poll_group_items(device_attached)
            .map_err(SerialClientStationError::Config)?;
        if scheduler_ids.len() != items.len() || proxy_rates_by_group.len() != items.len() {
            return Err(SerialClientStationError::Config(crate::config::PollConfigError::InvalidStartAddress));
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
    ) -> Result<(), SerialClientStationError> {
        let was_in_flight = self.poll_scheduler.in_flight() == Some(scheduler_id);
        let was_detached_fallback = self.detached_fallback_proxy_ids.remove(&scheduler_id).is_some();
        if let Some(group) = self.scheduled_device_groups.get(&scheduler_id) {
            if let Some(pending) = self.pending_poll.as_mut() {
                if pending.span_index == group.span_index {
                    // RS-485 is half-duplex: don't discard bytes from a request
                    // already on the wire. Retire the logical batch and drain
                    // only its current frame; no later chunk or Station update.
                    pending.retired = true;
                    let _ = self.bridge.complete_client_device_poll(
                        &mut self.device, pending.span_index,
                        Err("Device PollGroup unregistered; serial response retired".to_owned()),
                    );
                }
            }
        }
        self.poll_scheduler.unsubscribe(scheduler_id)
            .map_err(SerialClientStationError::Scheduler)?;
        self.scheduled_device_groups.remove(&scheduler_id);
        if was_in_flight && was_detached_fallback {
            // The serial request already on the wire must drain to preserve
            // framing, but its late response is fenced from Station Point state.
            if let Some(pending) = self.pending_point_poll.as_mut() {
                pending.retired = true;
                let _ = self.bridge.complete_client_point_poll(
                    pending.proxy_id, Err("detached PollGroup was unregistered".to_owned()),
                );
            }
        }
        Ok(())
    }

    pub fn unregister_scheduled_proxy_poll(
        &mut self, proxy_id: u64,
    ) -> Result<(), SerialClientStationError> {
        if let Some(pending) = self.pending_point_poll.as_mut() {
            if pending.proxy_id == proxy_id {
                // Keep the current RTU/ASCII frame on the half-duplex lane
                // until it drains, but fence all late data from Station state.
                pending.retired = true;
                let _ = self.bridge.complete_client_point_poll(
                    proxy_id, Err("ProxyExt poll unregistered; serial response retired".to_owned()),
                );
            }
        }
        self.poll_scheduler.unsubscribe(proxy_id)
            .map_err(SerialClientStationError::Scheduler)?;
        self.scheduled_proxy_unit_ids.remove(&proxy_id);
        Ok(())
    }

    pub fn poll_scheduler_mut(&mut self) -> &mut crate::poll_scheduler::StationPollScheduler {
        &mut self.poll_scheduler
    }

    /// Atomically restore persisted ProxyExt poll subscriptions after a
    /// Station load/restart; stale bindings and duplicate IDs are rejected.
    pub fn restore_scheduled_proxy_polls(
        &mut self, registrations: &[(u64, u8, crate::poll_scheduler::PollRate)],
        now_ms: u64,
    ) -> Result<(), SerialClientStationError> {
        let mut next = crate::poll_scheduler::StationPollScheduler::new(
            self.poll_scheduler.config(),
        ).map_err(SerialClientStationError::Scheduler)?;
        let mut unit_ids = std::collections::BTreeMap::new();
        for (proxy_id, unit_id, rate) in registrations {
            self.bridge.client_proxy_poll_config(*proxy_id)?;
            next.subscribe(*proxy_id, *rate, now_ms)
                .map_err(SerialClientStationError::Scheduler)?;
            unit_ids.insert(*proxy_id, *unit_id);
        }
        for (scheduler_id, group) in &self.scheduled_device_groups {
            next.subscribe(*scheduler_id, group.rate, now_ms)
                .map_err(SerialClientStationError::Scheduler)?;
        }
        self.poll_scheduler = next;
        self.scheduled_proxy_unit_ids = unit_ids;
        Ok(())
    }

    /// Host pump calls this on each scheduler tick. RTU/ASCII mode and Unit ID
    /// are resolved from Station-owned network and ProxyExt configuration.
    pub fn schedule_due_proxy_poll(
        &mut self, now_ms: u64,
    ) -> Result<Option<Vec<u8>>, SerialClientStationError> {
        if self.pending_poll.is_some() || self.pending_point_poll.is_some()
            || self.pending_ping || self.pending_exception_status.is_some()
        {
            return Ok(None);
        }

        // A detached PollGroup retains its one scheduler lease while each
        // ProxyExt is sent serially, never in parallel on the physical bus.
        if let Some(scheduler_id) = self.poll_scheduler.in_flight() {
            if let Some(queue) = self.detached_fallback_proxy_ids.get(&scheduler_id) {
                if queue.is_empty() {
                    self.detached_fallback_proxy_ids.remove(&scheduler_id);
                    self.poll_scheduler.complete_poll(scheduler_id, now_ms)
                        .map_err(SerialClientStationError::Scheduler)?;
                    return Ok(None);
                }
                if !self.session.bus.transmit_allowed_at(now_ms) {
                    return Ok(None);
                }
                let proxy_id = *queue.front().ok_or(SerialClientStationError::IncompleteResponseBatch)?;
                let group = self.scheduled_device_groups.get(&scheduler_id)
                    .cloned().ok_or(SerialClientStationError::Scheduler(
                        crate::poll_scheduler::PollSchedulerError::UnknownPollable(scheduler_id),
                    ))?;
                let config = match self.bridge.client_proxy_unsubscribed_poll_config(
                    proxy_id, group.span_index,
                ) {
                    Ok(config) => config,
                    Err(error) => {
                        if let Some(queue) = self.detached_fallback_proxy_ids.get_mut(&scheduler_id) {
                            queue.pop_front();
                        }
                        let _ = self.bridge.complete_client_point_poll(
                            proxy_id, Err("ProxyExt is no longer an eligible detached PollGroup member".to_owned()),
                        );
                        return Err(SerialClientStationError::Bridge(error));
                    }
                };
                match self.queue_proxy_poll_with_config(
                    proxy_id, &config, group.wire_mode, group.unit_id, now_ms,
                ) {
                    Ok(Some(frame)) => {
                        if let Some(queue) = self.detached_fallback_proxy_ids.get_mut(&scheduler_id) {
                            queue.pop_front();
                        }
                        return Ok(Some(frame));
                    }
                    Ok(None) => {
                        if let Some(queue) = self.detached_fallback_proxy_ids.get_mut(&scheduler_id) {
                            queue.pop_front();
                        }
                        return Ok(None);
                    }
                    Err(error) => {
                        if let Some(queue) = self.detached_fallback_proxy_ids.get_mut(&scheduler_id) {
                            queue.pop_front();
                        }
                        let _ = self.bridge.complete_client_point_poll(
                            proxy_id, Err("detached serial ProxyExt could not be queued".to_owned()),
                        );
                        return Err(error);
                    }
                }
            }
        }

        let Some(pollable_id) = self.poll_scheduler.next_due(now_ms) else { return Ok(None); };
        if let Some(unit_id) = self.scheduled_exception_status_units.get(&pollable_id).copied() {
            return match self.queue_exception_status(pollable_id, unit_id, now_ms) {
                Ok(frame) => Ok(Some(frame)),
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
                            .map_err(SerialClientStationError::Scheduler)?;
                        return Ok(None);
                    }
                    self.detached_fallback_proxy_ids.insert(
                        pollable_id, proxy_ids.into_iter().collect(),
                    );
                    return self.schedule_due_proxy_poll(now_ms);
                }
            }
            match self.queue_poll_group(
                group.span_index, &group.item, group.wire_mode, group.unit_id, now_ms,
            ) {
                Ok(Some(frame)) => return Ok(Some(frame)),
                Ok(None) => {
                    self.poll_scheduler.complete_poll(pollable_id, now_ms)
                        .map_err(SerialClientStationError::Scheduler)?;
                    return Ok(None);
                }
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
                return Err(SerialClientStationError::Scheduler(
                    crate::poll_scheduler::PollSchedulerError::UnknownPollable(proxy_id),
                ));
            }
        };
        let wire_mode = match self.session.config.data_mode {
            ModbusDataMode::Rtu => crate::runtime::ClientWireMode::TcpOrRtu,
            ModbusDataMode::Ascii => crate::runtime::ClientWireMode::Ascii,
        };
        match self.queue_proxy_poll(proxy_id, wire_mode, unit_id, now_ms) {
            Ok(frame) => Ok(frame),
            Err(error) => {
                let _ = self.poll_scheduler.complete_poll(proxy_id, now_ms);
                Err(error)
            }
        }
    }

    /// Apply Niagara Async Network property changes to the Station-owned
    /// client. Cancel only the affected in-flight transaction and report when
    /// the Host must reopen the physical serial port.
    pub fn apply_network_config(
        &mut self,
        next: AsyncSerialNetworkConfig,
    ) -> AsyncSerialNetworkChange {
        let change = self.session.apply_network_config(next);
        if change.receiver_reset {
            if let Some(scheduler_id) = self.poll_scheduler.in_flight() {
                if self.detached_fallback_proxy_ids.remove(&scheduler_id).is_some() {
                    let _ = self.poll_scheduler.retry_poll(scheduler_id);
                }
            }
            if self.pending_ping {
                self.pending_ping = false;
                self.device.record_ping_response(None);
            } else if let Some(discovery_unit_id) = self.pending_discovery_unit_id.take() {
                self.pending_discovery_strategy = None;
                self.expired_discovery_unit_ids.push(discovery_unit_id);
            } else if self.pending_poll.is_some() || self.pending_point_poll.is_some() {
                self.fail_pending("serial network receiver configuration changed");
            } else if self.pending_exception_status.is_some() {
                self.retire_exception_status_on_transport_change(
                    "serial network receiver configuration changed", None,
                );
            } else if let Some(unit_id) = change.cancelled_unit_id {
                self.expired_write_units.push(unit_id);
            }
            self.poll_chunk_waiting = false;
        }
        change
    }

    /// Host calls this after acquiring and opening the configured physical port.
    pub fn start(&mut self) { self.device.start_polling(); }
    pub fn stop(&mut self) {
        self.fail_pending("serial client stopped");
        self.retire_exception_status_on_transport_change("serial client stopped", None);
        self.pending_ping = false;
        self.poll_chunk_waiting = false;
        if let Some(unit_id) = self.pending_discovery_unit_id.take() {
            self.pending_discovery_strategy = None;
            self.expired_discovery_unit_ids.push(unit_id);
        }
        self.session.stop();
        self.device.stop_polling();
    }

    /// Queue the Niagara status-monitor request on the same half-duplex
    /// serial transaction lane as polls and writes.
    pub fn queue_ping(
        &mut self,
        config: &crate::config::ClientDeviceConfig,
        now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientStationError> {
        if self.pending_ping {
            return Err(SerialClientStationError::Session(
                SerialClientSessionError::RequestAlreadyPending,
            ));
        }
        let request = crate::config::build_ping_request(config)
            .map_err(SerialClientStationError::Ping)?;
        let frame = self.session.queue_read(request, now_ms)?;
        self.device.record_request_count(1);
        self.pending_ping = true;
        Ok(frame)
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
    ) -> Result<(), SerialClientStationError> {
        self.exception_statuses.entry(device_id).or_default().set_enabled(enabled);
        if self.scheduled_exception_status_units.contains_key(&device_id) {
            self.poll_scheduler.set_pollable_enabled(device_id, enabled)
                .map_err(SerialClientStationError::Scheduler)?;
            if enabled {
                self.poll_scheduler.give_dibs(device_id)
                    .map_err(SerialClientStationError::Scheduler)?;
            }
        }
        Ok(())
    }

    /// Update Niagara BIPollable.pollFrequency and the active Station bucket.
    pub fn set_exception_status_poll_frequency(
        &mut self,
        device_id: u64,
        frequency: crate::poll_scheduler::PollRate,
    ) -> Result<(), SerialClientStationError> {
        self.exception_statuses.entry(device_id).or_default()
            .set_poll_frequency(frequency);
        if self.scheduled_exception_status_units.contains_key(&device_id) {
            self.poll_scheduler.set_frequency(device_id, frequency)
                .map_err(SerialClientStationError::Scheduler)?;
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

    /// Queue FC07 through the same single-request RTU/ASCII bus lane as points.
    pub fn queue_exception_status(
        &mut self,
        device_id: u64,
        unit_id: u8,
        now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientStationError> {
        if self.pending_exception_status.is_some() {
            return Err(SerialClientStationError::Session(SerialClientSessionError::RequestAlreadyPending));
        }
        let request = self.exception_statuses.entry(device_id).or_default()
            .request(unit_id).map_err(SerialClientStationError::ExceptionStatus)?;
        let frame = self.session.queue_exception_status(request, now_ms)?;
        self.pending_exception_status = Some(device_id);
        Ok(frame)
    }

    /// Queue a Station-managed FC20 operation on the one-request serial
    /// lane. The caller retains operation_id for receive/timeout completion.
    pub fn queue_managed_client_string_record_read(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        operation_id: u64,
        record_id: u64,
        now_ms: u64,
    ) -> Result<(u64, Vec<u8>), SerialClientStationError> {
        let request = manager.begin_read(operation_id, record_id)
            .map_err(SerialClientStationError::ClientStringRecord)?;
        if self.managed_client_string_record_operation.is_some() {
            manager.cancel(operation_id);
            return Err(SerialClientStationError::Session(SerialClientSessionError::RequestAlreadyPending));
        }
        match self.queue_file_record_read(request, now_ms) {
            Ok(frame) => {
                self.managed_client_string_record_operation = Some(operation_id);
                Ok((operation_id, frame))
            },
            Err(error) => {
                manager.cancel(operation_id);
                Err(error)
            }
        }
    }

    /// Queue a Station-managed FC21 operation; the String Record manager
    /// retains the revision-fenced intent until exact echo or timeout.
    pub fn queue_managed_client_string_record_write(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        operation_id: u64,
        record_id: u64,
        intent: crate::client_string_record::ClientStringRecordWriteIntent,
        now_ms: u64,
    ) -> Result<(u64, Vec<u8>), SerialClientStationError> {
        let request = manager.begin_write(operation_id, record_id, intent)
            .map_err(SerialClientStationError::ClientStringRecord)?;
        if self.managed_client_string_record_operation.is_some() {
            manager.cancel(operation_id);
            return Err(SerialClientStationError::Session(SerialClientSessionError::RequestAlreadyPending));
        }
        match self.queue_file_record_write(request, now_ms) {
            Ok(frame) => {
                self.managed_client_string_record_operation = Some(operation_id);
                Ok((operation_id, frame))
            },
            Err(error) => {
                manager.cancel(operation_id);
                Err(error)
            }
        }
    }

    /// Niagara BModbusClientStringRecord read action on the single
    /// half-duplex RTU/ASCII transaction lane.
    pub fn queue_client_string_record_read(
        &mut self,
        record: &crate::client_string_record::ClientStringRecordRuntime,
        now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientStationError> {
        self.queue_file_record_read(record.prepare_read(), now_ms)
    }

    /// Queue the exact revision-fenced FC21 intent produced by the Station
    /// String Record model; completion remains explicit and ACK-validated.
    pub fn queue_client_string_record_write(
        &mut self,
        intent: &crate::client_string_record::ClientStringRecordWriteIntent,
        now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientStationError> {
        self.queue_file_record_write(intent.request.clone(), now_ms)
    }

    /// Station entry point for Niagara File Manager FC20 reads. The result
    /// returns through the same serial response completion queue as writes.
    pub fn queue_file_record_read(
        &mut self,
        request: FileRecordReadRequest,
        now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientStationError> {
        let frame = self.session.queue_file_record_read(request, now_ms)?;
        self.device.record_request_count(1);
        Ok(frame)
    }

    /// Station entry point for Niagara String Record FC21 writes. A successful
    /// response is surfaced only after the request-specific echo is validated.
    pub fn queue_file_record_write(
        &mut self,
        request: FileRecordWriteRequest,
        now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientStationError> {
        let frame = self.session.queue_file_record_write(request, now_ms)?;
        self.device.record_request_count(1);
        Ok(frame)
    }

    /// Queue the first request of a Niagara PollGroup. Subsequent requests are
    /// emitted by receive_byte() after each preceding response completes.
    pub fn queue_poll_group(
        &mut self,
        span_index: usize,
        item: &crate::poll_group::PollGroupItem,
        wire_mode: crate::runtime::ClientWireMode,
        unit_id: u8,
        now_ms: u64,
    ) -> Result<Option<Vec<u8>>, SerialClientStationError> {
        if self.pending_poll.is_some() {
            return Err(SerialClientStationError::PollAlreadyPending(
                self.pending_poll.as_ref().map(|p| p.span_index).unwrap_or(span_index),
            ));
        }
        if span_index >= self.device.poll_spans.len() {
            return Err(SerialClientStationError::InvalidSpan(span_index));
        }
        let mode_matches = matches!(
            (self.session.config.data_mode, wire_mode),
            (ModbusDataMode::Rtu, crate::runtime::ClientWireMode::TcpOrRtu)
                | (ModbusDataMode::Ascii, crate::runtime::ClientWireMode::Ascii)
        );
        if !mode_matches { return Err(SerialClientStationError::WireModeMismatch); }
        let plan = crate::poll_group::plan_poll_group_transport(item, wire_mode, unit_id)?;
        if plan.wire_requests.is_empty() {
            if plan.actions.iter().any(|action| matches!(action, crate::poll_group::PollGroupAction::EmptyDevicePoll { .. })) {
                let buffer_bytes = plan.register_response_buffer_bytes.unwrap_or(0);
                self.bridge.complete_client_device_poll(
                    &mut self.device, span_index, Ok(vec![0; buffer_bytes]),
                )?;
            }
            return Ok(None);
        }

        let response_buffer_bytes = plan.register_response_buffer_bytes.unwrap_or_else(|| {
            plan.requests.iter().map(|chunk| {
                chunk.destination_byte_offset.saturating_add(chunk.expected_data_bytes)
            }).max().unwrap_or(0)
        });
        let first = self.session.queue_read(plan.wire_requests[0], now_ms)?;
        self.device.record_request_count(1);
        self.poll_chunk_waiting = false;
        self.pending_poll = Some(PendingSerialStationPoll {
            span_index,
            unit_id,
            chunks: plan.requests,
            response_buffer_bytes,
            responses: Vec::with_capacity(plan.wire_requests.len()),
            next_chunk: 1,
            retired: false,
        });
        Ok(Some(first))
    }

    /// Niagara BModbusProxyExt.poll()/readUnsubscribed() over the single
    /// RTU/ASCII half-duplex lane. The next chunk is emitted only after the
    /// preceding response and the configured bus quiet window.
    pub fn queue_proxy_poll(
        &mut self,
        proxy_id: u64,
        wire_mode: crate::runtime::ClientWireMode,
        unit_id: u8,
        now_ms: u64,
    ) -> Result<Option<Vec<u8>>, SerialClientStationError> {
        if let Some(pending) = self.pending_point_poll.as_ref() {
            return Err(SerialClientStationError::PointPollAlreadyPending(pending.proxy_id));
        }
        if let Some(pending) = self.pending_poll.as_ref() {
            return Err(SerialClientStationError::PollAlreadyPending(pending.span_index));
        }
        if self.pending_ping {
            return Err(SerialClientStationError::PollAlreadyPending(usize::MAX));
        }
        let mode_matches = matches!(
            (self.session.config.data_mode, wire_mode),
            (ModbusDataMode::Rtu, crate::runtime::ClientWireMode::TcpOrRtu)
                | (ModbusDataMode::Ascii, crate::runtime::ClientWireMode::Ascii)
        );
        if !mode_matches { return Err(SerialClientStationError::WireModeMismatch); }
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
    ) -> Result<Option<Vec<u8>>, SerialClientStationError> {
        if self.pending_point_poll.is_some() || self.pending_poll.is_some() || self.pending_ping {
            return Ok(None);
        }
        let mode_matches = matches!(
            (self.session.config.data_mode, wire_mode),
            (ModbusDataMode::Rtu, crate::runtime::ClientWireMode::TcpOrRtu)
                | (ModbusDataMode::Ascii, crate::runtime::ClientWireMode::Ascii)
        );
        if !mode_matches { return Err(SerialClientStationError::WireModeMismatch); }
        let plan = crate::poll_group::plan_unsubscribed_proxy_read(
            proxy_id, config, wire_mode, unit_id,
        )?;
        let Some(first_request) = plan.wire_requests.first().copied() else {
            return Ok(None);
        };
        let response_buffer_bytes = plan.register_response_buffer_bytes.unwrap_or_else(|| {
            plan.requests.iter().map(|chunk| {
                chunk.destination_byte_offset.saturating_add(chunk.expected_data_bytes)
            }).max().unwrap_or(0)
        });
        let frame = self.session.queue_read(first_request, now_ms)?;
        self.device.record_request_count(1);
        self.poll_chunk_waiting = false;
        self.pending_point_poll = Some(PendingSerialPointPoll {
            proxy_id, unit_id, chunks: plan.requests,
            response_buffer_bytes, responses: Vec::new(), next_chunk: 1, retired: false,
        });
        Ok(Some(frame))
    }

    /// Feed one byte from the Host COM pump. On each completed response this
    /// either returns the next request frame or completes the Station poll.
    pub fn receive_byte(
        &mut self,
        byte: u8,
        now_ms: u64,
    ) -> Result<Option<Vec<u8>>, SerialClientStationError> {
        let Some(result) = self.session.feed_byte(byte, now_ms) else { return Ok(None); };
        let response = match result {
            Ok(response) => response,
            Err(error) => {
                if let Some(device_id) = self.pending_exception_status.take() {
                    if let Some(component) = self.exception_statuses.get_mut(&device_id) {
                        match &error {
                            SerialClientSessionError::Wire(wire) => component.fail_wire_error_at(wire, now_ms),
                            _ => component.fail_transport_at(
                                "serial response decode or transport failure", now_ms,
                            ),
                        }
                    }
                    if self.poll_scheduler.in_flight() == Some(device_id) {
                        let _ = self.poll_scheduler.complete_poll(device_id, now_ms);
                    }
                }
                match &error {
                    SerialClientSessionError::Wire(crate::protocol::WireError::InvalidCrc) => {
                        self.network_diagnostics.record_crc_error();
                        self.device.record_crc_error();
                    }
                    SerialClientSessionError::Wire(crate::protocol::WireError::InvalidLrc) => {
                        self.network_diagnostics.record_lrc_error();
                        self.device.record_lrc_error();
                    }
                    _ => {}
                }
                if self.pending_ping {
                    self.pending_ping = false;
                    self.device.record_ping_response(None);
                }
                if let Some(unit_id) = self.pending_discovery_unit_id.take() {
                    self.pending_discovery_strategy = None;
                    self.expired_discovery_unit_ids.push(unit_id);
                }
                self.fail_pending("serial response decode failed");
                return Err(SerialClientStationError::Session(error));
            }
        };
        if self.pending_ping {
            self.pending_ping = false;
            self.device.record_ping_response(Some(&response.response));
            return Ok(None);
        }
        if let Some(device_id) = self.pending_exception_status.take() {
            if let Some(component) = self.exception_statuses.get_mut(&device_id) {
                component.apply_response(&response.response, now_ms);
            }
            if self.poll_scheduler.in_flight() == Some(device_id) {
                self.poll_scheduler.complete_poll(device_id, now_ms)
                    .map_err(SerialClientStationError::Scheduler)?;
            }
            return Ok(None);
        }
        if let Some(unit_id) = self.pending_discovery_unit_id.take() {
            if let Some(strategy) = self.pending_discovery_strategy.take() {
                self.completed_discovery_responses.push((unit_id, strategy, response));
                return Ok(None);
            }
            return Err(SerialClientStationError::IncompleteResponseBatch);
        }
        if self.pending_poll.is_none() {
            if let Some(pending) = self.pending_point_poll.as_mut() {
                pending.responses.push(response.response);
                if pending.next_chunk < pending.chunks.len() {
                    self.poll_chunk_waiting = true;
                    return self.schedule_next_poll_chunk(now_ms);
                }
                let completed = self.pending_point_poll.take().ok_or(
                    SerialClientStationError::IncompleteResponseBatch,
                )?;
                let completed_proxy_id = completed.proxy_id;
                if completed.responses.len() != completed.chunks.len() {
                    return Err(SerialClientStationError::IncompleteResponseBatch);
                }
                self.poll_chunk_waiting = false;
                if !completed.retired {
                    let result = crate::runtime::assemble_poll_read_responses(
                        &completed.chunks, &completed.responses, completed.response_buffer_bytes,
                    ).map_err(|error| error.to_string());
                    self.bridge.complete_client_point_poll(completed.proxy_id, result)?;
                }
                if self.poll_scheduler.in_flight() == Some(completed_proxy_id) {
                    self.poll_scheduler.complete_poll(completed_proxy_id, now_ms)
                        .map_err(SerialClientStationError::Scheduler)?;
                }
                return Ok(None);
            }
            self.completed_write_responses.push(SerialClientResponse {
                unit_id: response.unit_id,
                response: response.response,
            });
            return Ok(None);
        }
        let Some(pending) = self.pending_poll.as_mut() else {
            return Err(SerialClientStationError::IncompleteResponseBatch);
        };
        pending.responses.push(response.response);
        if pending.retired {
            // The request which was already on the wire has drained. Do not
            // issue another chunk and never publish this retired batch.
            self.pending_poll = None;
            self.poll_chunk_waiting = false;
            return Ok(None);
        }
        let plan_count = pending.chunks.len();
        if pending.next_chunk < plan_count {
            self.poll_chunk_waiting = true;
            return self.schedule_next_poll_chunk(now_ms);
        }

        let completed = self.pending_poll.take().ok_or(
            SerialClientStationError::IncompleteResponseBatch,
        )?;
        if completed.responses.len() != completed.chunks.len() {
            return Err(SerialClientStationError::IncompleteResponseBatch);
        }
        self.poll_chunk_waiting = false;
        self.bridge.complete_client_device_poll_responses(
            &mut self.device,
            completed.span_index,
            &completed.chunks,
            &completed.responses,
            completed.response_buffer_bytes,
        )?;
        if let Some(scheduler_id) = self.scheduled_device_groups.iter()
            .find(|(_, group)| group.span_index == completed.span_index)
            .map(|(id, _)| *id) {
            if self.poll_scheduler.in_flight() == Some(scheduler_id) {
                self.poll_scheduler.complete_poll(scheduler_id, now_ms)
                    .map_err(SerialClientStationError::Scheduler)?;
            }
        }
        Ok(None)
    }

    /// Host calls on each idle tick to let the Niagara receiver discard an
    /// incomplete frame without confusing it with the request-level timeout.
    pub fn on_idle(&mut self, now_ms: u64) -> bool {
        let discarded = self.session.on_idle(now_ms);
        if discarded {
            self.network_diagnostics.record_partial_rx_message();
        }
        discarded
    }

    /// Niagara BModbusClientProxyExt.started(): register writable ownership in Station.
    pub fn start_client_proxy(&mut self, proxy_id: u64) -> Result<(), SerialClientStationError> {
        self.bridge.start_client_proxy(proxy_id, &mut self.device)
            .map_err(SerialClientStationError::Bridge)
    }

    /// Niagara BModbusClientProxyExt.subscribed(): assign the current Device PollGroup.
    pub fn subscribe_client_proxy(&mut self, proxy_id: u64) -> Result<(), SerialClientStationError> {
        self.bridge.subscribe_client_proxy(proxy_id, &self.device)
            .map_err(SerialClientStationError::Bridge)
    }

    /// Niagara BModbusClientProxyExt.stopped()/unsubscribed(): release writable ownership.
    pub fn stop_client_proxy(&mut self, proxy_id: u64) -> Result<(), SerialClientStationError> {
        self.bridge.stop_client_proxy(proxy_id, &mut self.device)
            .map_err(SerialClientStationError::Bridge)
    }

    /// Niagara ProxyExt changed(dataAddress) update through the canonical Station bridge.
    pub fn update_client_proxy_config(
        &mut self,
        proxy_id: u64,
        config: crate::runtime::ClientProxyConfig,
    ) -> Result<(), SerialClientStationError> {
        if let Some(batch) = self.pending_poll.as_ref() {
            return Err(SerialClientStationError::PollAlreadyPending(batch.span_index));
        }
        if let Some(batch) = self.pending_point_poll.as_ref() {
            return Err(SerialClientStationError::PointPollAlreadyPending(batch.proxy_id));
        }
        self.bridge.update_client_proxy_config(proxy_id, config, &mut self.device)
            .map_err(SerialClientStationError::Bridge)
    }

    /// Station equivalent of BModbusClientDevice.changed(baseAddress/devicePollConfig):
    /// update poll spans and rebuild every subscribed ProxyExt assignment while
    /// preserving the single-flight serial lane.
    pub fn set_device_poll_spans_and_rebuild_proxy_subscriptions(
        &mut self,
        spans: Vec<crate::runtime::PollSpan>,
    ) -> Result<usize, SerialClientStationError> {
        if let Some(batch) = self.pending_poll.as_ref() {
            return Err(SerialClientStationError::PollAlreadyPending(batch.span_index));
        }
        if let Some(batch) = self.pending_point_poll.as_ref() {
            return Err(SerialClientStationError::PointPollAlreadyPending(batch.proxy_id));
        }
        self.device.set_poll_spans(spans);
        let snapshot = self.device.clone();
        self.bridge.rebuild_all_client_proxy_subscriptions(&snapshot)
            .map_err(SerialClientStationError::Bridge)
    }

    pub fn network_diagnostics(&self) -> crate::diagnostics::NetworkCommunicationCounters {
        self.network_diagnostics
    }

    pub fn network_spy_snapshot(&self) -> crate::diagnostics::NetworkSpySnapshot {
        self.network_diagnostics.spy_snapshot()
    }

    pub fn device_spy_snapshot(&self) -> crate::diagnostics::DeviceSpySnapshot {
        self.device.spy_snapshot()
    }

    /// Advance a split Niagara PollGroup only after the physical bus quiet
    /// window has elapsed. A response never causes an immediate back-to-back
    /// RTU/ASCII request while the receiver is still in its RX quiet period.
    pub fn schedule_next_poll_chunk(
        &mut self,
        now_ms: u64,
    ) -> Result<Option<Vec<u8>>, SerialClientStationError> {
        if !self.poll_chunk_waiting {
            return Ok(None);
        }
        let (unit_id, chunk) = if let Some(pending) = self.pending_poll.as_ref() {
            let chunk = *pending.chunks.get(pending.next_chunk).ok_or(
                SerialClientStationError::IncompleteResponseBatch,
            )?;
            (pending.unit_id, chunk)
        } else if let Some(pending) = self.pending_point_poll.as_ref() {
            let chunk = *pending.chunks.get(pending.next_chunk).ok_or(
                SerialClientStationError::IncompleteResponseBatch,
            )?;
            (pending.unit_id, chunk)
        } else {
            return Err(SerialClientStationError::IncompleteResponseBatch);
        };
        let start_address = u16::try_from(chunk.start_address).map_err(|_| {
            SerialClientStationError::Poll(
                crate::poll_group::PollGroupTransportError::Protocol(
                    crate::runtime::ClientReadError::AddressOverflow,
                ),
            )
        })?;
        let request = ReadRequest::new(
            unit_id, chunk.function_code, start_address, chunk.quantity,
        );
        let frame = match self.session.queue_read(request, now_ms) {
            Ok(frame) => frame,
            Err(SerialClientSessionError::WaitForQuietPeriod { .. }) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if let Some(pending) = self.pending_poll.as_mut() {
            pending.next_chunk += 1;
        } else if let Some(pending) = self.pending_point_poll.as_mut() {
            pending.next_chunk += 1;
        } else {
            return Err(SerialClientStationError::IncompleteResponseBatch);
        }
        self.device.record_request_count(1);
        self.poll_chunk_waiting = false;
        Ok(Some(frame))
    }

    /// Expire the one in-flight request. The entire logical PollGroup is failed,
    /// while the serial port remains open for later scheduling.
    pub fn expire_timeout(
        &mut self,
        now_ms: u64,
        timeout_ms: u64,
    ) -> Result<bool, SerialClientStationError> {
        let Some(unit_id) = self.session.expire_timeout(now_ms, timeout_ms) else {
            return Ok(false);
        };
        if self.pending_ping {
            self.pending_ping = false;
            self.device.record_ping_response(None);
        } else if let Some(discovery_unit_id) = self.pending_discovery_unit_id.take() {
            self.pending_discovery_strategy = None;
            self.expired_discovery_unit_ids.push(discovery_unit_id);
        } else if let Some(device_id) = self.pending_exception_status.take() {
            if let Some(component) = self.exception_statuses.get_mut(&device_id) {
                component.fail_timeout(now_ms);
            }
            if self.poll_scheduler.in_flight() == Some(device_id) {
                self.poll_scheduler.complete_poll(device_id, now_ms)
                    .map_err(SerialClientStationError::Scheduler)?;
            }
        } else if self.pending_poll.is_some() || self.pending_point_poll.is_some() {
            if let Some(proxy_id) = self.pending_point_poll.as_ref().map(|pending| pending.proxy_id) {
                if self.poll_scheduler.in_flight() == Some(proxy_id) {
                    let _ = self.poll_scheduler.complete_poll(proxy_id, now_ms);
                }
            }
            self.fail_pending("serial poll request timeout");
        } else {
            self.expired_write_units.push(unit_id);
        }
        Ok(true)
    }

    fn fail_pending(&mut self, reason: &str) {
        self.poll_chunk_waiting = false;
        if let Some(pending) = self.pending_poll.take() {
            if let Some(scheduler_id) = self.scheduled_device_groups.iter()
                .find(|(_, group)| group.span_index == pending.span_index)
                .map(|(id, _)| *id) {
                if self.poll_scheduler.in_flight() == Some(scheduler_id) {
                    let _ = self.poll_scheduler.retry_poll(scheduler_id);
                }
            }
            if !pending.retired {
                let _ = self.bridge.complete_client_device_poll(
                    &mut self.device, pending.span_index, Err(reason.to_owned()),
                );
            }
        }
        if let Some(pending) = self.pending_point_poll.take() {
            if self.poll_scheduler.in_flight() == Some(pending.proxy_id) {
                let _ = self.poll_scheduler.retry_poll(pending.proxy_id);
            }
            if !pending.retired {
                let _ = self.bridge.complete_client_point_poll(
                    pending.proxy_id, Err(reason.to_owned()),
                );
            }
        }
    }

    /// Queue one configured Discover probe on the single-flight RTU/ASCII
    /// lane. The Host adapter will transmit the returned frame and deliver its
    /// decoded completion through receive_byte().
    pub fn queue_discovery_probe(
        &mut self,
        job: &mut crate::discovery::DiscoveryJob,
        strategy: &crate::discovery::DiscoveryProbeStrategy,
        now_ms: u64,
    ) -> Result<Option<Vec<u8>>, SerialClientStationError> {
        let Some(request) = job.next_probe_request(strategy)? else { return Ok(None) };
        let unit_id = request.unit_id;
        match self.session.queue_read(request, now_ms) {
            Ok(frame) => {
                self.pending_discovery_unit_id = Some(unit_id);
                self.pending_discovery_strategy = Some(strategy.clone());
                self.device.record_request_count(1);
                Ok(Some(frame))
            }
            Err(error) => {
                job.release_probe_for_retry(unit_id)?;
                Err(SerialClientStationError::Session(error))
            }
        }
    }

    /// Apply completed RTU/ASCII replies and timeout outcomes to the active
    /// Station Discover job. The serial lane remains strictly single-flight.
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
            if let Err(error) = job.record_probe_response(*unit_id, strategy, &response.response) {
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

    pub fn take_discovery_responses(&mut self) -> Vec<(u8, crate::discovery::DiscoveryProbeStrategy, SerialClientResponse)> {
        std::mem::take(&mut self.completed_discovery_responses)
    }

    pub fn take_expired_discovery_unit_ids(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.expired_discovery_unit_ids)
    }

    pub fn queue_write(
        &mut self,
        request: WriteRequest,
        now_ms: u64,
    ) -> Result<Vec<u8>, SerialClientStationError> {
        let frame = self.session.queue_write(request, now_ms)?;
        self.device.record_request_count(1);
        Ok(frame)
    }

    /// Queue the next Niagara preset frame through the Station-owned serial
    /// session. The caller must wait for the matching response before calling
    /// again; the batch cursor and session both enforce one in-flight frame.
    pub fn queue_preset_batch(
        &mut self,
        batch: &mut SerialPresetBatch,
        now_ms: u64,
    ) -> Result<Option<Vec<u8>>, SerialClientStationError> {
        let frame = batch.queue_next(&mut self.session, now_ms)?;
        if frame.is_some() {
            self.device.record_request_count(1);
        }
        Ok(frame)
    }

    pub fn device_diagnostics(&self) -> crate::diagnostics::DeviceCommunicationCounters { self.device.diagnostics() }
    pub fn device(&self) -> &crate::runtime::ClientDeviceRuntime { &self.device }
    pub fn device_mut(&mut self) -> &mut crate::runtime::ClientDeviceRuntime { &mut self.device }
    pub fn bridge(&self) -> &crate::station_bridge::StationModbusBridge { &self.bridge }
    pub fn bridge_mut(&mut self) -> &mut crate::station_bridge::StationModbusBridge { &mut self.bridge }
    pub fn session(&self) -> &AsyncSerialClientSession { &self.session }
    pub fn session_mut(&mut self) -> &mut AsyncSerialClientSession { &mut self.session }
    /// Receiver/port reconfiguration retires the in-flight serial operation;
    /// cancel its matching Station token at the same lifecycle boundary.
    pub fn apply_network_config_with_managed_client_string_records(
        &mut self,
        next: AsyncSerialNetworkConfig,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
    ) -> AsyncSerialNetworkChange {
        let change = self.apply_network_config(next);
        if change.receiver_reset {
            self.cancel_managed_client_string_record_operation(manager);
            self.pending_exception_status = None;
        }
        change
    }

    /// Stop the serial Station session and cancel its managed component token.
    pub fn stop_with_managed_client_string_records(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
    ) {
        self.cancel_managed_client_string_record_operation(manager);
        self.stop();
    }

    /// Dispatch managed FC20/FC21 responses and timeout notifications to
    /// their exact Station Client String Record. Unmanaged write callbacks
    /// remain available to the existing command executor.
    pub fn drain_managed_client_string_record_callbacks(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        now_ms: u64,
    ) -> Result<usize, SerialClientStationError> {
        let mut handled = 0usize;
        let mut unhandled = Vec::new();
        for completion in std::mem::take(&mut self.completed_write_responses) {
            if let Some(operation_id) = self.managed_client_string_record_operation.take() {
                manager.complete(operation_id, &completion.response, now_ms)
                    .map_err(SerialClientStationError::ClientStringRecord)?;
                handled = handled.saturating_add(1);
            } else {
                unhandled.push(completion);
            }
        }
        self.completed_write_responses = unhandled;

        let mut unhandled_expirations = Vec::new();
        for unit_id in std::mem::take(&mut self.expired_write_units) {
            if let Some(operation_id) = self.managed_client_string_record_operation.take() {
                manager.fail(
                    operation_id,
                    crate::comm_status::NiagaraCommStatus::from_error_code(9),
                    now_ms,
                ).map_err(SerialClientStationError::ClientStringRecord)?;
                handled = handled.saturating_add(1);
            } else {
                unhandled_expirations.push(unit_id);
            }
        }
        self.expired_write_units = unhandled_expirations;
        Ok(handled)
    }

    /// Host RX-loop entry point for one byte. Normal poll/discovery processing
    /// runs first; any FC20/FC21 completion is then delivered to Station state.
    pub fn receive_byte_with_managed_client_string_records(
        &mut self,
        byte: u8,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        now_ms: u64,
    ) -> Result<Option<Vec<u8>>, SerialClientStationError> {
        let next_frame = match self.receive_byte(byte, now_ms) {
            Ok(next_frame) => next_frame,
            Err(error) => {
                if let Some(operation_id) = self.managed_client_string_record_operation.take() {
                    manager.fail(
                        operation_id,
                        crate::comm_status::NiagaraCommStatus::from_error_code(9),
                        now_ms,
                    ).map_err(SerialClientStationError::ClientStringRecord)?;
                }
                return Err(error);
            }
        };
        self.drain_managed_client_string_record_callbacks(manager, now_ms)?;
        Ok(next_frame)
    }

    /// Host timer entry point that also settles a managed FC20/FC21 timeout.
    pub fn expire_timeout_with_managed_client_string_records(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
        now_ms: u64,
        timeout_ms: u64,
    ) -> Result<bool, SerialClientStationError> {
        let expired = self.expire_timeout(now_ms, timeout_ms)?;
        if expired {
            if let Some(device_id) = self.pending_exception_status.take() {
                if let Some(component) = self.exception_statuses.get_mut(&device_id) {
                    component.fail_timeout(now_ms);
                }
            }
            self.drain_managed_client_string_record_callbacks(manager, now_ms)?;
        }
        Ok(expired)
    }

    /// Cancel this physical serial session's managed String Record operation
    /// on Host Stop, port replacement or generation change.
    pub fn cancel_managed_client_string_record_operation(
        &mut self,
        manager: &mut crate::client_string_record::ClientStringRecordManager,
    ) -> bool {
        self.managed_client_string_record_operation.take()
            .map(|operation_id| manager.cancel(operation_id))
            .unwrap_or(false)
    }

    pub fn take_expired_write_units(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.expired_write_units)
    }
    pub fn take_write_completions(&mut self) -> Vec<SerialClientResponse> {
        std::mem::take(&mut self.completed_write_responses)
    }
}

#[cfg(test)]
mod niagara_network_changed_tests {
    use super::*;

    #[test]
    fn niagara_sniffer_mode_blocks_all_active_serial_request_lanes() {
        let mut config = AsyncSerialNetworkConfig::default();
        config.sniffer_mode = true;
        let mut session = AsyncSerialClientSession::new(config, 1, 41);

        let read = ReadRequest::new(1, 3, 0, 1);
        assert_eq!(
            session.queue_read(read, 0),
            Err(SerialClientSessionError::SnifferModeActive)
        );

        let write = WriteRequest::new(1, 6, 0, 1, vec![0, 1]);
        assert_eq!(
            session.queue_write(write, 0),
            Err(SerialClientSessionError::SnifferModeActive)
        );

        let file_read = FileRecordReadRequest {
            unit_id: 1, file_number: 1, start_record: 0, record_length: 1,
        };
        assert_eq!(
            session.queue_file_record_read(file_read, 0),
            Err(SerialClientSessionError::SnifferModeActive)
        );
        assert_eq!(session.pending_unit_id(), None);
        assert_eq!(session.bus.pending_tx_bytes, 0);
    }

    #[test]
    fn disabling_niagara_sniffer_mode_restores_normal_serial_request_admission() {
        let mut config = AsyncSerialNetworkConfig::default();
        config.sniffer_mode = true;
        let mut session = AsyncSerialClientSession::new(config, 1, 42);
        assert_eq!(
            session.queue_read(ReadRequest::new(1, 3, 0, 1), 0),
            Err(SerialClientSessionError::SnifferModeActive)
        );

        let mut normal = session.config.clone();
        normal.sniffer_mode = false;
        let change = session.apply_network_config(normal);
        assert!(change.receiver_reset);
        assert!(session.queue_read(ReadRequest::new(1, 3, 0, 1), 100).is_ok());
    }

    #[test]
    fn async_network_changed_rebuilds_receiver_and_cancels_inflight_request() {
        let mut session = AsyncSerialClientSession::new(
            AsyncSerialNetworkConfig::default(), 1, 7,
        );
        session.receiver.feed_byte(1, 10);
        session.receiver.feed_byte(3, 11);
        assert_eq!(session.receiver.buffered_len(), 2);
        let mut next = session.config.clone();
        next.max_rx_inter_character_delay_ms = 75;
        let change = session.apply_network_config(next);
        assert!(change.receiver_reset);
        assert!(!change.port_reopen_required);
        assert_eq!(change.dropped_partial_bytes, 2);
        assert_eq!(session.receiver.buffered_len(), 0);
        assert_eq!(session.bus.generation, 7);
    }

    #[test]
    fn async_network_data_order_only_change_preserves_partial_response() {
        let mut session = AsyncSerialClientSession::new(
            AsyncSerialNetworkConfig::default(), 1, 9,
        );
        session.receiver.feed_byte(1, 10);
        let mut next = session.config.clone();
        next.data_order.float_byte_order = crate::enums::DataByteOrder::Order1032;
        let change = session.apply_network_config(next);
        assert!(!change.receiver_reset);
        assert!(!change.port_reopen_required);
        assert_eq!(session.receiver.buffered_len(), 1);
    }

    #[test]
    fn async_network_serial_port_change_is_delegated_to_host() {
        let mut session = AsyncSerialClientSession::new(
            AsyncSerialNetworkConfig::default(), 1, 11,
        );
        let mut next = session.config.clone();
        next.serial_port_config.properties.insert("baudRate".to_owned(), "19200".to_owned());
        let change = session.apply_network_config(next);
        assert!(change.receiver_reset);
        assert!(change.port_reopen_required);
    }
}


#[cfg(test)]
mod niagara_individual_proxy_serial_poll_tests {
    use super::*;
    use crate::runtime::{ClientDeviceRuntime, ClientProxyConfig, PollRegisterKind};
    use crate::station_bridge::{PointQuality, StationModbusBridge};

    fn station_with_proxy(proxy_id: u64, point_id: u64) -> (AsyncSerialClientStationRuntime, ClientProxyConfig) {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(point_id).unwrap();
        let proxy = ClientProxyConfig {
            point_id: format!("ai-{point_id}"),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 5,
            register_count: 1,
            writable: false,
            valid_address: true,
        };
        bridge.register_client_proxy(proxy_id, point_id, proxy.clone()).unwrap();
        let mut device = ClientDeviceRuntime::new(3);
        bridge.start_client_proxy(proxy_id, &mut device).unwrap();
        bridge.subscribe_client_proxy(proxy_id, &device).unwrap();
        let station = AsyncSerialClientStationRuntime::new(
            AsyncSerialNetworkConfig::default(), 1, 1, 3, bridge,
        );
        (station, proxy)
    }

    #[test]
    fn proxy_data_address_changed_releases_old_write_owner_and_revalidates_new_address() {
        let mut bridge = StationModbusBridge::new(&[]).unwrap();
        bridge.register_station_client_point(882).unwrap();
        bridge.register_station_client_point(883).unwrap();
        let proxy_config = |point_id: &str, address| ClientProxyConfig {
            point_id: point_id.to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: address,
            register_count: 1,
            writable: true,
            valid_address: true,
        };
        bridge.register_client_proxy(90, 882, proxy_config("ao-882", 12)).unwrap();
        bridge.register_client_proxy(91, 883, proxy_config("ao-883", 13)).unwrap();
        let mut station = AsyncSerialClientStationRuntime::new(
            AsyncSerialNetworkConfig::default(), 1, 1, 3, bridge,
        );
        station.start_client_proxy(90).unwrap();
        station.subscribe_client_proxy(90).unwrap();
        station.bridge_mut().complete_client_point_poll(90, Ok(vec![0x12, 0x34])).unwrap();
        station.start_client_proxy(91).unwrap();
        station.subscribe_client_proxy(91).unwrap();
        assert_eq!(
            station.device().writable_addresses.get(&(PollRegisterKind::HoldingRegister, 12)).map(String::as_str),
            Some("ao-882"),
        );

        station.update_client_proxy_config(90, proxy_config("ao-882", 13)).unwrap();
        assert!(!station.device().writable_addresses.contains_key(&(PollRegisterKind::HoldingRegister, 12)));
        let collided = station.bridge_mut().client_proxy_mut(90).unwrap();
        assert!(collided.config_fault);
        assert!(collided.writable_collision);
        let faulted_image = station.bridge().point_image(882).unwrap();
        assert_eq!(faulted_image.quality, PointQuality::Fault);
        assert_eq!(faulted_image.value, Some(vec![0x12, 0x34]));

        station.update_client_proxy_config(90, proxy_config("ao-882", 14)).unwrap();
        let recovered = station.bridge_mut().client_proxy_mut(90).unwrap();
        assert!(!recovered.config_fault);
        assert!(!recovered.writable_collision);
        assert_eq!(recovered.config.absolute_address, 14);
        assert_eq!(
            station.device().writable_addresses.get(&(PollRegisterKind::HoldingRegister, 14)).map(String::as_str),
            Some("ao-882"),
        );
    }

    #[test]
    fn device_poll_config_change_rebuilds_all_child_proxy_subscriptions() {
        let (mut station, _) = station_with_proxy(79, 779);
        assert_eq!(
            station.bridge_mut().client_proxy_mut(79).unwrap().data_source,
            crate::runtime::ProxyDataSource::PointPoll,
        );
        let rebuilt = station.set_device_poll_spans_and_rebuild_proxy_subscriptions(vec![
            crate::runtime::PollSpan {
                start_address: 5,
                consecutive_points: 1,
                read_group_size: 1,
                register_kind: PollRegisterKind::HoldingRegister,
                active: true,
                response_bytes: Vec::new(),
                last_error: None,
            },
        ]).unwrap();
        assert_eq!(rebuilt, 1);
        let proxy = station.bridge_mut().client_proxy_mut(79).unwrap();
        assert_eq!(proxy.data_source, crate::runtime::ProxyDataSource::DevicePoll);
        assert_eq!(proxy.last_poll_span, Some(0));
    }

    #[test]
    fn serial_discovery_timeout_advances_scan_without_creating_device() {
        use crate::discovery::{DiscoveryJob, DiscoveryProbeStrategy, DiscoveryRequest};
        let (mut station, _) = station_with_proxy(32, 132);
        station.start();
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 8, last_unit_id: 8, page_size: 1,
        }).unwrap();
        job.start().unwrap();
        let strategy = DiscoveryProbeStrategy {
            probe_id: "serial-read-holding-0".into(),
            function_code: 3, start_address: 0, quantity: 1,
        };
        station.queue_discovery_probe(&mut job, &strategy, 10).unwrap().unwrap();
        assert!(station.expire_timeout(111, 100).unwrap());
        assert_eq!(station.apply_discovery_completions(&mut job).unwrap(), 1);
        assert_eq!(job.attempted_count(), 1);
        assert_eq!(job.discovered_count(), 0);
        assert_eq!(job.in_flight_unit_id(), None);
        job.complete().unwrap();
    }

    #[test]
    fn serial_discovery_rtu_response_is_applied_to_station_job() {
        use crate::discovery::{DiscoveryJob, DiscoveryProbeStrategy, DiscoveryRequest};
        let (mut station, _) = station_with_proxy(31, 131);
        station.start();
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 7, last_unit_id: 7, page_size: 1,
        }).unwrap();
        job.start().unwrap();
        let strategy = DiscoveryProbeStrategy {
            probe_id: "serial-read-input-4".into(),
            function_code: 4, start_address: 4, quantity: 1,
        };
        let request = station.queue_discovery_probe(&mut job, &strategy, 10)
            .unwrap().unwrap();
        assert_eq!(request[0], 7);
        assert_eq!(request[1], 4);

        let mut response = vec![7, 4, 2, 0x56, 0x78];
        let mut crc = 0xffffu16;
        for byte in &response {
            crc ^= u16::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
            }
        }
        let crc = crc.swap_bytes();
        response.push((crc >> 8) as u8);
        response.push(crc as u8);
        for (index, byte) in response.into_iter().enumerate() {
            station.receive_byte(byte, 20 + index as u64).unwrap();
        }
        assert_eq!(station.apply_discovery_completions(&mut job).unwrap(), 1);
        assert_eq!(job.attempted_count(), 1);
        assert_eq!(job.discovered_count(), 1);
        assert_eq!(job.page(0).items[0].observations[0].response, vec![0x56, 0x78]);
    }

    #[test]
    fn individual_proxy_poll_uses_serial_request_lane_and_timeout_quality() {
        let (mut station, _) = station_with_proxy(17, 117);
        station.start();
        let frame = station.queue_proxy_poll(
            17, crate::runtime::ClientWireMode::TcpOrRtu, 1, 10,
        ).unwrap().unwrap();
        assert_eq!(frame[0], 1);
        assert_eq!(frame[1], 3);
        assert_eq!(station.session().pending_unit_id(), Some(1));
        assert!(station.expire_timeout(111, 100).unwrap());
        assert_eq!(station.bridge().point_image(117).unwrap().quality, PointQuality::Fault);
    }

    #[test]
    fn individual_proxy_read_decodes_rtu_response_into_station_point() {
        let (mut station, _) = station_with_proxy(19, 119);
        station.start();
        station.queue_proxy_poll(
            19, crate::runtime::ClientWireMode::TcpOrRtu, 1, 10,
        ).unwrap();

        let mut response = vec![1, 3, 2, 0x12, 0x34];
        let mut crc = 0xffffu16;
        for byte in &response {
            crc ^= u16::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
            }
        }
        let crc = crc.swap_bytes();
        response.push((crc >> 8) as u8);
        response.push(crc as u8);
        for (index, byte) in response.into_iter().enumerate() {
            station.receive_byte(byte, 20 + index as u64).unwrap();
        }
        let image = station.bridge().point_image(119).unwrap();
        assert_eq!(image.value, Some(vec![0x12, 0x34]));
        assert_eq!(image.quality, PointQuality::Good);
        assert_eq!(image.error, None);
    }

    #[test]
    fn serial_individual_poll_rejects_a_second_inflight_proxy() {
        let (mut station, _) = station_with_proxy(18, 118);
        station.start();
        station.queue_proxy_poll(
            18, crate::runtime::ClientWireMode::TcpOrRtu, 1, 10,
        ).unwrap();
        assert_eq!(
            station.queue_proxy_poll(
                18, crate::runtime::ClientWireMode::TcpOrRtu, 1, 11,
            ).unwrap_err(),
            SerialClientStationError::PointPollAlreadyPending(18),
        );
    }
    #[test]
    fn station_scheduler_dispatches_serial_proxy_poll_and_releases_on_response() {
        let (mut station, _) = station_with_proxy(21, 121);
        station.start();
        station.register_scheduled_proxy_poll(
            21, 1, crate::poll_scheduler::PollRate::Fast, 0,
        ).unwrap();
        let frame = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(frame[0], 1);
        assert_eq!(frame[1], 3);
        assert_eq!(station.poll_scheduler.in_flight(), Some(21));

        let mut response = vec![1, 3, 2, 0x56, 0x78];
        let mut crc = 0xffffu16;
        for byte in &response {
            crc ^= u16::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
            }
        }
        let crc = crc.swap_bytes();
        response.push((crc >> 8) as u8);
        response.push(crc as u8);
        for (index, byte) in response.into_iter().enumerate() {
            station.receive_byte(byte, 20 + index as u64).unwrap();
        }
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.bridge().point_image(121).unwrap().value, Some(vec![0x56, 0x78]));
        assert!(station.schedule_due_proxy_poll(1_000).unwrap().is_none());
        assert!(station.schedule_due_proxy_poll(2_000).unwrap().is_some());
    }

    #[test]
    fn detached_serial_poll_group_reads_proxy_exts_sequentially_on_one_bus_lane() {
        let (mut station, _) = station_with_proxy(41, 141);
        station.start();
        let second_proxy = ClientProxyConfig {
            point_id: "ai-142".to_owned(),
            register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 6,
            register_count: 1,
            writable: false,
            valid_address: true,
        };
        station.bridge_mut().register_station_client_point(142).unwrap();
        station.bridge_mut().register_client_proxy(42, 142, second_proxy).unwrap();
        let mut device_for_second_proxy = station.device().clone();
        station.bridge_mut().start_client_proxy(42, &mut device_for_second_proxy).unwrap();
        *station.device_mut() = device_for_second_proxy;
        let spans = vec![crate::runtime::PollSpan {
            register_kind: PollRegisterKind::HoldingRegister,
            start_address: 5, consecutive_points: 2, read_group_size: 2,
            active: true, response_bytes: Vec::new(), last_error: None,
        }];
        station.device_mut().set_poll_spans(spans);
        let snapshot = station.device().clone();
        station.bridge_mut().rebuild_client_proxy_subscription(41, &snapshot).unwrap();
        station.bridge_mut().rebuild_client_proxy_subscription(42, &snapshot).unwrap();
        station.bridge_mut().subscribe_client_proxy(42, &snapshot).unwrap();

        let item = crate::poll_group::PollGroupItem::Device(crate::poll_group::DevicePollWork {
            enabled: true, device_attached: false,
            register_kind: crate::enums::RegisterKind::HoldingRegister,
            start_address: 5, consecutive_points: 2, read_group_size: 2,
        });
        station.register_scheduled_device_poll_group(
            9_041, 0, item, crate::runtime::ClientWireMode::TcpOrRtu,
            1, crate::poll_scheduler::PollRate::Fast, 0,
        ).unwrap();

        let first = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(first[0], 1);
        assert_eq!(first[1], 3);
        assert_eq!(station.poll_scheduler.in_flight(), Some(9_041));
        assert!(station.schedule_due_proxy_poll(1).unwrap().is_none());

        let mut response = vec![1, 3, 2, 0x11, 0x22];
        let mut crc = 0xffffu16;
        for byte in &response {
            crc ^= u16::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
            }
        }
        let crc = crc.swap_bytes();
        response.push((crc >> 8) as u8);
        response.push(crc as u8);
        for (index, byte) in response.into_iter().enumerate() {
            station.receive_byte(byte, 20 + index as u64).unwrap();
        }
        assert_eq!(station.bridge().point_image(141).unwrap().value, Some(vec![0x11, 0x22]));
        assert_eq!(station.bridge().point_image(141).unwrap().quality, PointQuality::Good);
        assert_eq!(station.poll_scheduler.in_flight(), Some(9_041));

        let second = station.schedule_due_proxy_poll(100).unwrap().unwrap();
        assert_eq!(second[0], 1);
        assert_eq!(second[1], 3);
        assert_eq!(station.session().pending_unit_id(), Some(1));
        let mut response = vec![1, 3, 2, 0x33, 0x44];
        let mut crc = 0xffffu16;
        for byte in &response {
            crc ^= u16::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
            }
        }
        let crc = crc.swap_bytes();
        response.push((crc >> 8) as u8);
        response.push(crc as u8);
        for (index, byte) in response.into_iter().enumerate() {
            station.receive_byte(byte, 120 + index as u64).unwrap();
        }
        assert_eq!(station.bridge().point_image(142).unwrap().value, Some(vec![0x33, 0x44]));
        assert_eq!(station.bridge().point_image(142).unwrap().quality, PointQuality::Good);
        assert!(station.schedule_due_proxy_poll(200).unwrap().is_none());
        assert_eq!(station.poll_scheduler.in_flight(), None);
    }

    #[test]
    fn restore_serial_poll_subscriptions_is_atomic_on_duplicate_proxy_ids() {
        let (mut station, _) = station_with_proxy(23, 123);
        station.register_scheduled_proxy_poll(
            23, 1, crate::poll_scheduler::PollRate::Slow, 0,
        ).unwrap();
        let result = station.restore_scheduled_proxy_polls(
            &[
                (23, 1, crate::poll_scheduler::PollRate::Fast),
                (23, 1, crate::poll_scheduler::PollRate::Normal),
            ], 100,
        );
        assert!(result.is_err());
        assert_eq!(station.poll_scheduler.pollable_count(), 1);
        assert_eq!(station.poll_scheduler.dibs_count(), 1);
    }

    #[test]
    fn scheduled_serial_device_poll_group_updates_subscribed_station_points() {
        let (mut station, _) = station_with_proxy(31, 131);
        station.start();
        station.device_mut().set_poll_spans(vec![crate::runtime::PollSpan {
            register_kind: PollRegisterKind::HoldingRegister,
            start_address: 5, consecutive_points: 1, read_group_size: 1,
            active: true, response_bytes: Vec::new(), last_error: None,
        }]);
        let device_snapshot = station.device().clone();
        station.bridge_mut().rebuild_client_proxy_subscription(31, &device_snapshot).unwrap();
        let item = crate::poll_group::PollGroupItem::Device(crate::poll_group::DevicePollWork {
            enabled: true, device_attached: true,
            register_kind: crate::enums::RegisterKind::HoldingRegister,
            start_address: 5, consecutive_points: 1, read_group_size: 1,
        });
        station.register_scheduled_device_poll_group(
            9_001, 0, item, crate::runtime::ClientWireMode::TcpOrRtu,
            1, crate::poll_scheduler::PollRate::Fast, 0,
        ).unwrap();
        let frame = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(frame[0], 1);
        assert_eq!(frame[1], 3);
        assert_eq!(station.poll_scheduler.in_flight(), Some(9_001));

        let mut response = vec![1, 3, 2, 0xAB, 0xCD];
        let mut crc = 0xffffu16;
        for byte in &response {
            crc ^= u16::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
            }
        }
        let crc = crc.swap_bytes();
        response.push((crc >> 8) as u8);
        response.push(crc as u8);
        for (index, byte) in response.into_iter().enumerate() {
            station.receive_byte(byte, 25 + index as u64).unwrap();
        }
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.bridge().point_image(131).unwrap().value, Some(vec![0xAB, 0xCD]));
        assert_eq!(station.bridge().point_image(131).unwrap().quality, PointQuality::Good);
    }

    #[test]
    fn unregister_serial_device_poll_group_drains_current_frame_without_station_update() {
        let (mut station, _) = station_with_proxy(51, 151);
        station.start();
        station.device_mut().set_poll_spans(vec![crate::runtime::PollSpan {
            register_kind: PollRegisterKind::HoldingRegister,
            start_address: 5, consecutive_points: 1, read_group_size: 1,
            active: true, response_bytes: Vec::new(), last_error: None,
        }]);
        let snapshot = station.device().clone();
        station.bridge_mut().rebuild_client_proxy_subscription(51, &snapshot).unwrap();
        let item = crate::poll_group::PollGroupItem::Device(crate::poll_group::DevicePollWork {
            enabled: true, device_attached: true,
            register_kind: crate::enums::RegisterKind::HoldingRegister,
            start_address: 5, consecutive_points: 1, read_group_size: 1,
        });
        station.register_scheduled_device_poll_group(
            9_051, 0, item, crate::runtime::ClientWireMode::TcpOrRtu,
            1, crate::poll_scheduler::PollRate::Fast, 0,
        ).unwrap();
        let frame = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(frame[0], 1);
        assert_eq!(station.poll_scheduler.in_flight(), Some(9_051));
        station.unregister_scheduled_device_poll_group(9_051).unwrap();
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert!(station.session().pending_unit_id().is_some());
        assert_eq!(station.bridge().point_image(151).unwrap().quality, PointQuality::Fault);

        let mut response = vec![1, 3, 2, 0xCA, 0xFE];
        let mut crc = 0xffffu16;
        for byte in &response {
            crc ^= u16::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
            }
        }
        let crc = crc.swap_bytes();
        response.push((crc >> 8) as u8);
        response.push(crc as u8);
        for (index, byte) in response.into_iter().enumerate() {
            station.receive_byte(byte, 20 + index as u64).unwrap();
        }
        let image = station.bridge().point_image(151).unwrap();
        assert_eq!(image.value, None);
        assert_eq!(image.quality, PointQuality::Fault);
        assert_eq!(station.session().pending_unit_id(), None);
    }

    #[test]
    fn unregister_serial_proxy_poll_drains_current_frame_without_late_point_update() {
        let (mut station, _) = station_with_proxy(61, 161);
        station.start();
        station.register_scheduled_proxy_poll(
            61, 1, crate::poll_scheduler::PollRate::Fast, 0,
        ).unwrap();
        let frame = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(frame[0], 1);
        assert_eq!(frame[1], 3);
        assert_eq!(station.poll_scheduler.in_flight(), Some(61));
        station.unregister_scheduled_proxy_poll(61).unwrap();
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.bridge().point_image(161).unwrap().quality, PointQuality::Fault);
        assert!(station.session().pending_unit_id().is_some());

        let mut response = vec![1, 3, 2, 0xDE, 0xAD];
        let mut crc = 0xffffu16;
        for byte in &response {
            crc ^= u16::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
            }
        }
        let crc = crc.swap_bytes();
        response.push((crc >> 8) as u8);
        response.push(crc as u8);
        for (index, byte) in response.into_iter().enumerate() {
            station.receive_byte(byte, 20 + index as u64).unwrap();
        }
        let image = station.bridge().point_image(161).unwrap();
        assert_eq!(image.value, None);
        assert_eq!(image.quality, PointQuality::Fault);
        assert_eq!(station.session().pending_unit_id(), None);
    }

}

 
#[cfg(test)]
mod niagara_serial_file_record_session_tests {
    use super::*;

    fn ascii_frame(payload: &[u8]) -> Vec<u8> {
        let mut bytes = payload.to_vec();
        bytes.push(crate::protocol::calc_lrc(&bytes));
        let mut frame = vec![b':'];
        for byte in bytes {
            frame.extend_from_slice(format!("{byte:02X}").as_bytes());
        }
        frame.extend_from_slice(b"\r\n");
        frame
    }

    fn feed_frame(
        session: &mut AsyncSerialClientSession,
        frame: &[u8],
        start_ms: u64,
    ) -> Option<Result<SerialClientResponse, SerialClientSessionError>> {
        let mut result = None;
        for (index, byte) in frame.iter().copied().enumerate() {
            if let Some(decoded) = session.feed_byte(byte, start_ms + index as u64) {
                result = Some(decoded);
            }
        }
        result
    }

    #[test]
    fn fc20_file_read_uses_serial_rtu_receiver_and_crc_decoder() {
        let mut session = AsyncSerialClientSession::new(
            AsyncSerialNetworkConfig::default(), 1, 21,
        );
        let request = FileRecordReadRequest {
            unit_id: 1, file_number: 4, start_record: 12, record_length: 2,
        };
        let request_frame = session.queue_file_record_read(request, 0).unwrap();
        assert_eq!(request_frame[1], 20);
        let mut response = vec![1, 20, 6, 6, 4, 0x12, 0x34, 0x56, 0x78];
        let crc = crate::protocol::niagara_crc_value(&response);
        response.extend_from_slice(&[(crc >> 8) as u8, crc as u8]);
        let decoded = feed_frame(&mut session, &response, 10).unwrap().unwrap();
        assert_eq!(decoded.response,
            DecodedResponse::FileRecord { function_code: 20, data: vec![0x12, 0x34, 0x56, 0x78] });
        assert_eq!(session.pending_unit_id(), None);
    }

    #[test]
    fn fc21_file_write_uses_serial_ascii_and_requires_full_echo() {
        let mut config = AsyncSerialNetworkConfig::default();
        config.data_mode = ModbusDataMode::Ascii;
        let mut session = AsyncSerialClientSession::new(config, 1, 22);
        let request = FileRecordWriteRequest {
            unit_id: 1, file_number: 4, start_record: 12, record_length: 2,
            data: vec![0x11, 0x22, 0x33, 0x44],
        };
        let request_frame = session.queue_file_record_write(request.clone(), 0).unwrap();
        assert_eq!(request_frame[0], b':');
        let response = ascii_frame(&request.encode_payload().unwrap());
        let decoded = feed_frame(&mut session, &response, 10).unwrap().unwrap();
        assert_eq!(decoded.response,
            DecodedResponse::FileRecord { function_code: 21, data: request.encode_payload().unwrap()[3..].to_vec() });
        assert_eq!(session.pending_unit_id(), None);
    }

    #[test]
    fn serial_fc20_crc_failure_is_reported_and_pending_request_is_retired() {
        let mut session = AsyncSerialClientSession::new(
            AsyncSerialNetworkConfig::default(), 1, 23,
        );
        let request = FileRecordReadRequest {
            unit_id: 1, file_number: 1, start_record: 0, record_length: 1,
        };
        session.queue_file_record_read(request, 0).unwrap();
        let mut response = vec![1, 20, 4, 6, 2, 0xaa, 0xbb];
        let crc = crate::protocol::niagara_crc_value(&response);
        response.extend_from_slice(&[(crc >> 8) as u8, crc as u8]);
        *response.last_mut().unwrap() ^= 1;
        let decoded = feed_frame(&mut session, &response, 10).unwrap();
        assert_eq!(decoded, Err(SerialClientSessionError::Wire(WireError::InvalidCrc)));
        assert_eq!(session.pending_unit_id(), None);
    }
}


#[cfg(test)]
mod managed_client_string_record_serial_dispatch_tests {
    use super::*;
    use crate::client_string_record::{ClientStringRecordManager, ClientStringRecordRuntime};

    #[test]
    fn identical_unit_ids_on_two_serial_buses_route_to_distinct_records() {
        let bridge_a = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let bridge_b = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let mut first_station = AsyncSerialClientStationRuntime::new(
            AsyncSerialNetworkConfig::default(), 1, 11, 3, bridge_a,
        );
        let mut second_station = AsyncSerialClientStationRuntime::new(
            AsyncSerialNetworkConfig::default(), 1, 12, 3, bridge_b,
        );
        let mut manager = ClientStringRecordManager::default();
        manager.insert(
            9011,
            ClientStringRecordRuntime::new(1, 4, 12, 3, None, true).unwrap(),
        ).unwrap();
        manager.insert(
            9012,
            ClientStringRecordRuntime::new(1, 5, 20, 3, None, false).unwrap(),
        ).unwrap();
        first_station.queue_managed_client_string_record_read(
            &mut manager, 211, 9011, 0,
        ).unwrap();
        second_station.queue_managed_client_string_record_read(
            &mut manager, 212, 9012, 0,
        ).unwrap();

        for (station, text, completion_ms) in [
            (&mut first_station, *b"ONE", 30u64),
            (&mut second_station, *b"TWO", 31u64),
        ] {
            let mut response = vec![1, 20, 8, 8, 4, text[0], text[1], text[2], 0, 0, 0];
            let crc = crate::protocol::niagara_crc_value(&response);
            response.extend_from_slice(&[(crc >> 8) as u8, crc as u8]);
            for (index, byte) in response.into_iter().enumerate() {
                station.receive_byte_with_managed_client_string_records(
                    byte, &mut manager, completion_ms + index as u64,
                ).unwrap();
            }
        }
        assert_eq!(manager.get(9011).unwrap().output, "ONE");
        assert_eq!(manager.get(9012).unwrap().output, "TWO");
        assert_eq!(manager.pending_operations(), 0);
    }

    #[test]
    fn managed_fc21_serial_echo_updates_exact_station_record_automatically() {
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let mut station = AsyncSerialClientStationRuntime::new(
            AsyncSerialNetworkConfig::default(), 1, 1, 3, bridge,
        );
        let mut manager = ClientStringRecordManager::default();
        manager.insert(
            9003,
            ClientStringRecordRuntime::new(1, 4, 12, 3, None, true).unwrap(),
        ).unwrap();
        let intent = manager.set_input(9003, "OK").unwrap().unwrap();
        let (_, frame) = station.queue_managed_client_string_record_write(
            &mut manager, 202, 9003, intent, 0,
        ).unwrap();
        let completion_ms = 40 + frame.len() as u64 - 1;
        for (index, byte) in frame.into_iter().enumerate() {
            station.receive_byte_with_managed_client_string_records(
                byte, &mut manager, 40 + index as u64,
            ).unwrap();
        }
        let record = manager.get(9003).unwrap();
        assert_eq!(record.output, "OK");
        assert_eq!(record.last_successful_write_ms, Some(completion_ms));
        assert_eq!(manager.pending_operations(), 0);
    }

    #[test]
    fn managed_fc20_serial_receive_updates_exact_station_record_automatically() {
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let mut station = AsyncSerialClientStationRuntime::new(
            AsyncSerialNetworkConfig::default(), 1, 1, 3, bridge,
        );
        let mut manager = ClientStringRecordManager::default();
        manager.insert(
            9002,
            ClientStringRecordRuntime::new(1, 4, 12, 3, None, false).unwrap(),
        ).unwrap();
        station.queue_managed_client_string_record_read(
            &mut manager, 201, 9002, 0,
        ).unwrap();

        let mut response = vec![1, 20, 8, 8, 4, b'A', b'B', b'C', 0, 0, 0];
        let crc = crate::protocol::niagara_crc_value(&response);
        response.extend_from_slice(&[(crc >> 8) as u8, crc as u8]);
        for (index, byte) in response.into_iter().enumerate() {
            station.receive_byte_with_managed_client_string_records(
                byte, &mut manager, 20 + index as u64,
            ).unwrap();
        }

        assert_eq!(manager.pending_operations(), 0);
        let record = manager.get(9002).unwrap();
        assert_eq!(record.output, "ABC");
        assert_eq!(record.last_successful_read_ms, Some(32));
    }
    #[test]
    fn managed_string_record_operation_is_cancelled_on_serial_stop() {
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let mut station = AsyncSerialClientStationRuntime::new(
            AsyncSerialNetworkConfig::default(), 1, 1, 3, bridge,
        );
        let mut manager = ClientStringRecordManager::default();
        manager.insert(
            9013,
            ClientStringRecordRuntime::new(1, 4, 12, 3, None, false).unwrap(),
        ).unwrap();
        station.queue_managed_client_string_record_read(
            &mut manager, 213, 9013, 0,
        ).unwrap();
        assert_eq!(manager.pending_operations(), 1);
        station.stop_with_managed_client_string_records(&mut manager);
        assert_eq!(manager.pending_operations(), 0);
        assert_eq!(station.session().pending_unit_id(), None);
    }

}

#[cfg(test)]
mod niagara_exception_status_serial_station_tests {
    use super::*;

    fn station() -> AsyncSerialClientStationRuntime {
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        AsyncSerialClientStationRuntime::new(
            AsyncSerialNetworkConfig::default(), 1, 1, 3, bridge,
        )
    }

    fn fc07_rtu_response(unit_id: u8, data: u8) -> Vec<u8> {
        let mut frame = vec![unit_id, 7, data];
        let crc = crate::protocol::niagara_crc_value(&frame);
        frame.extend_from_slice(&[(crc >> 8) as u8, crc as u8]);
        frame
    }

    #[test]
    fn serial_fc07_response_updates_exact_niagara_exception_status_component() {
        let mut station = station();
        station.set_exception_status_component(7101, crate::exception_status::ExceptionStatusRuntime::default());
        let _request = station.queue_exception_status(7101, 1, 10).unwrap();
        for (index, byte) in fc07_rtu_response(1, 0b0101_0010).into_iter().enumerate() {
            station.receive_byte(byte, 20 + index as u64).unwrap();
        }
        let component = station.exception_status_component(7101).unwrap();
        assert_eq!(component.value.unwrap().data, 0b0101_0010);
        assert_eq!(component.status.error_code, 0);
        assert_eq!(component.last_success_ms, Some(24));
        assert_eq!(component.status_bits()[1], true);
        assert_eq!(component.status_bits()[4], true);
    }

    #[test]
    fn serial_exception_status_poll_frequency_property_rebuilds_fast_bucket() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7109, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        let request = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        for (index, byte) in fc07_rtu_response(1, 0x0001).into_iter().enumerate() {
            station.receive_byte(byte, 20 + index as u64).unwrap();
        }
        station.set_exception_status_poll_frequency(
            7109, crate::poll_scheduler::PollRate::Fast,
        ).unwrap();
        assert_eq!(
            station.exception_status_component(7109).unwrap().poll_frequency,
            crate::poll_scheduler::PollRate::Fast,
        );
        assert_eq!(station.schedule_due_proxy_poll(24).unwrap(), None);
        assert_eq!(station.schedule_due_proxy_poll(1023).unwrap(), None);
        assert!(station.schedule_due_proxy_poll(1024).unwrap().is_some());
        assert_eq!(request[1], 7);
    }

    #[test]
    fn serial_exception_status_enabled_change_disables_and_resumes_poll_scheduler() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7108, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        station.set_exception_status_enabled(7108, false).unwrap();
        assert_eq!(station.schedule_due_proxy_poll(0).unwrap(), None);
        assert!(station.exception_status_component(7108).unwrap().child_status_flags().disabled);
        station.set_exception_status_enabled(7108, true).unwrap();
        assert!(station.schedule_due_proxy_poll(1).unwrap().is_some());
        assert_eq!(station.poll_scheduler.in_flight(), Some(7108));
    }

    #[test]
    fn serial_station_exposes_exception_status_child_property_snapshot() {
        let mut station = station();
        let mut component = crate::exception_status::ExceptionStatusRuntime::default();
        component.apply_response(
            &DecodedResponse::ExceptionStatus { data: 0x4002, bytes_returned: 2 }, 42,
        );
        component.set_component_status_flags(false, true, true);
        station.set_exception_status_component(7110, component);
        let snapshot = station.exception_status_children(7110).unwrap();
        assert_eq!(snapshot.out, Some(16386.0));
        assert_eq!(snapshot.bits.unwrap()[1], true);
        assert_eq!(snapshot.bits.unwrap()[14], true);
        assert_eq!(snapshot.flags, crate::exception_status::ExceptionStatusChildFlags {
            down: false, fault: true, disabled: true,
        });
    }

    #[test]
    fn serial_exception_status_poll_frequency_uses_station_scheduler_and_releases_on_response() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7103, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        let request = station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(request[1], 7);
        assert_eq!(station.poll_scheduler.in_flight(), Some(7103));
        for (index, byte) in fc07_rtu_response(1, 0x0022).into_iter().enumerate() {
            station.receive_byte(byte, 20 + index as u64).unwrap();
        }
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.exception_status_component(7103).unwrap().value.unwrap().data, 0x0022);
        assert_eq!(station.schedule_due_proxy_poll(24).unwrap(), None);
        assert_eq!(station.schedule_due_proxy_poll(5023).unwrap(), None);
        assert!(station.schedule_due_proxy_poll(5024).unwrap().is_some());
    }

    #[test]
    fn serial_stop_marks_pending_exception_status_failed_and_releases_poll_lease() {
        let mut station = station();
        let mut component = crate::exception_status::ExceptionStatusRuntime::default();
        component.apply_response(
            &DecodedResponse::ExceptionStatus { data: 0x0041, bytes_returned: 1 }, 5,
        );
        station.set_exception_status_component(7106, component);
        station.register_scheduled_exception_status_poll(
            7106, 1, crate::poll_scheduler::PollRate::Fast, 0,
        ).unwrap();
        station.schedule_due_proxy_poll(0).unwrap().unwrap();
        station.stop();
        let component = station.exception_status_component(7106).unwrap();
        assert_eq!(component.status.error_code, -4);
        assert_eq!(component.value.unwrap().data, 0x0041);
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.poll_scheduler.dibs_count(), 1);
    }

    #[test]
    fn serial_exception_status_unsubscribe_keeps_physical_bus_online() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7105, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(station.pending_exception_status, Some(7105));
        station.unregister_scheduled_exception_status_poll(7105).unwrap();
        assert_eq!(station.pending_exception_status, None);
        assert_eq!(station.poll_scheduler.pollable_count(), 0);
        assert_eq!(station.session.bus.phase, TransportPhase::Connected);
    }

    #[test]
    fn serial_exception_status_poll_timeout_releases_scheduler_for_next_cycle() {
        let mut station = station();
        station.register_scheduled_exception_status_poll(
            7104, 1, crate::poll_scheduler::PollRate::Normal, 0,
        ).unwrap();
        station.schedule_due_proxy_poll(0).unwrap().unwrap();
        assert_eq!(station.poll_scheduler.in_flight(), Some(7104));
        station.expire_timeout(25, 20).unwrap();
        assert_eq!(station.poll_scheduler.in_flight(), None);
        assert_eq!(station.exception_status_component(7104).unwrap().status.error_code, 9);
    }

    #[test]
    fn serial_fc07_timeout_preserves_last_good_status_bits() {
        let mut station = station();
        let mut component = crate::exception_status::ExceptionStatusRuntime::default();
        component.apply_response(
            &DecodedResponse::ExceptionStatus { data: 0x0081, bytes_returned: 1 }, 5,
        );
        station.set_exception_status_component(7102, component);
        station.queue_exception_status(7102, 1, 10).unwrap();
        assert_eq!(station.expire_timeout(30, 20).unwrap(), true);
        let component = station.exception_status_component(7102).unwrap();
        assert_eq!(component.status.error_code, 9);
        assert_eq!(component.last_failed_ms, Some(30));
        assert_eq!(component.value.unwrap().data, 0x0081);
        assert_eq!(component.status_bits()[0], true);
        assert_eq!(component.status_bits()[7], true);
    }
}



#[cfg(test)]
mod serial_preset_batch_tests {
    use super::*;
    use crate::protocol::constants;

    #[test]
    fn serial_preset_batch_advances_one_request_at_a_time() {
        let requests = vec![
            WriteRequest::new(7, constants::PRESET_SINGLE_REGISTER, 10, 1, vec![0x00, 0x11]),
            WriteRequest::new(7, constants::PRESET_SINGLE_REGISTER, 11, 1, vec![0x00, 0x22]),
        ];
        let mut batch = SerialPresetBatch::new(requests).unwrap();
        let mut session = AsyncSerialClientSession::new(
            AsyncSerialNetworkConfig::default(), 1, 3,
        );

        assert_eq!(batch.remaining_requests(), 2);
        let first = batch.queue_next(&mut session, 10).unwrap().unwrap();
        assert!(!first.is_empty());
        assert_eq!(batch.completed_or_queued_requests(), 1);
        assert_eq!(batch.remaining_requests(), 1);

        // A second frame cannot be queued until the first response has retired
        // the session's single in-flight request.
        assert_eq!(
            batch.queue_next(&mut session, 11),
            Err(SerialClientSessionError::RequestAlreadyPending),
        );
        assert_eq!(batch.completed_or_queued_requests(), 1);

        assert_eq!(session.cancel_pending_request(), Some(7));
        let second = batch.queue_next(&mut session, 20).unwrap().unwrap();
        assert!(!second.is_empty());
        assert!(batch.is_finished());
        assert_eq!(batch.remaining_requests(), 0);
        assert_eq!(batch.queue_next(&mut session, 30).unwrap(), None);
    }

    #[test]
    fn serial_preset_batch_rejects_empty_or_mixed_unit_requests() {
        assert_eq!(SerialPresetBatch::new(Vec::new()), Err(SerialPresetBatchError::Empty));
        let requests = vec![
            WriteRequest::new(1, constants::PRESET_SINGLE_REGISTER, 0, 1, vec![0, 1]),
            WriteRequest::new(2, constants::PRESET_SINGLE_REGISTER, 1, 1, vec![0, 2]),
        ];
        assert_eq!(
            SerialPresetBatch::new(requests),
            Err(SerialPresetBatchError::MixedUnitIds),
        );
    }
}

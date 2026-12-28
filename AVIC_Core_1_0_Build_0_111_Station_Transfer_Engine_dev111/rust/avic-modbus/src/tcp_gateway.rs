//! Niagara BModbusTcpGateway shared-connection runtime.
//! One TCP socket serves multiple BModbusTcpGatewayDevice Unit IDs. The
//! Station host owns the socket; this layer routes requests/responses and
//! keeps the gateway's device-address registry.

use std::collections::{BTreeMap, BTreeSet};

use crate::profiles::{TcpGatewayConfig, TcpSocketStatus};
use crate::exception_status::{ExceptionStatusError, ExceptionStatusRequest};
use crate::protocol::{DecodedResponse, ReadRequest, WriteRequest};
use crate::tcp_client_sessions::{TcpClientSessionError, TcpClientSessionManager};
use crate::transport_runtime::TransportError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpGatewayEndpointError {
    EmptyAddress,
    InvalidAddress(String),
    InvalidPort,
}

impl std::fmt::Display for TcpGatewayEndpointError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyAddress => write!(f, "TCP gateway IP address is empty"),
            Self::InvalidAddress(address) => write!(f, "invalid TCP gateway IP address or host name: {address}"),
            Self::InvalidPort => write!(f, "TCP gateway port must be in 1..=65535"),
        }
    }
}

impl std::error::Error for TcpGatewayEndpointError {}

fn validate_gateway_endpoint(address: &str, port: u16) -> Result<(), TcpGatewayEndpointError> {
    if port == 0 { return Err(TcpGatewayEndpointError::InvalidPort); }
    if address.is_empty() { return Err(TcpGatewayEndpointError::EmptyAddress); }
    // Do not silently normalize a property draft: Niagara persists exactly the
    // configured endpoint, so whitespace must fail before touching live state.
    if address != address.trim() || address.chars().any(char::is_whitespace) {
        return Err(TcpGatewayEndpointError::InvalidAddress(address.to_owned()));
    }
    if address.parse::<std::net::IpAddr>().is_ok() { return Ok(()); }
    let valid_hostname = address.len() <= 253
        && address.split('.').all(|label| {
            !label.is_empty() && label.len() <= 63
                && !label.starts_with('-') && !label.ends_with('-')
                && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
    if valid_hostname { Ok(()) }
    else { Err(TcpGatewayEndpointError::InvalidAddress(address.to_owned())) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpGatewayError {
    DuplicateDeviceAddress(u8),
    UnknownDeviceAddress(u8),
    Session(TcpClientSessionError),
    ExceptionStatus(ExceptionStatusError),
}

impl From<TcpClientSessionError> for TcpGatewayError {
    fn from(value: TcpClientSessionError) -> Self { Self::Session(value) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpGatewayDeviceHealth {
    pub requests: u64,
    pub timeouts: u64,
    pub ping_failures: u32,
    pub down: bool,
    pub last_comm_status: Option<crate::comm_status::NiagaraCommStatus>,
}

impl Default for TcpGatewayDeviceHealth {
    fn default() -> Self {
        Self {
            requests: 0,
            timeouts: 0,
            ping_failures: 0,
            down: false,
            last_comm_status: Some(crate::comm_status::NiagaraCommStatus::from_error_code(-2)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpGatewayRuntime {
    pub config: TcpGatewayConfig,
    pub session: TcpClientSessionManager,
    device_addresses: BTreeSet<u8>,
    device_health: BTreeMap<u8, TcpGatewayDeviceHealth>,
    max_fails_until_device_down: u32,
}

impl TcpGatewayRuntime {
    pub fn new(config: TcpGatewayConfig, max_transaction_id: u16, maximum_buffer_bytes: usize) -> Self {
        let session = TcpClientSessionManager::from_gateway_config(
            &config, max_transaction_id, maximum_buffer_bytes,
        );
        Self { config, session, device_addresses: BTreeSet::new(), device_health: BTreeMap::new(), max_fails_until_device_down: 2 }
    }

    pub fn new_with_network_config(
        config: TcpGatewayConfig,
        network: &crate::profiles::TcpClientNetworkConfig,
        max_transaction_id: u16,
        maximum_buffer_bytes: usize,
    ) -> Self {
        let mut config = config;
        config.data_order = network.data_order;
        let session = TcpClientSessionManager::from_gateway_config_with_network(
            &config, network, max_transaction_id, maximum_buffer_bytes,
        );
        Self { config, session, device_addresses: BTreeSet::new(), device_health: BTreeMap::new(), max_fails_until_device_down: network.max_fails_until_device_down }
    }

    pub fn begin_connect(&mut self, enabled: bool) -> Result<(), TransportError> {
        let result = self.session.begin_connect(enabled);
        self.config.socket_status = self.session.runtime.socket_status;
        result
    }

    /// Called by the Station host after the one shared gateway socket connects.
    pub fn connected(&mut self) {
        self.session.connected();
        self.config.socket_status = TcpSocketStatus::Opened;
    }

    pub fn connect_failed(&mut self, error: impl Into<String>) {
        self.session.connect_failed(error);
        self.config.socket_status = TcpSocketStatus::OpenFailed;
    }

    pub fn disconnected(&mut self) {
        self.session.disconnected();
        self.config.socket_status = TcpSocketStatus::Closed;
    }

    pub fn stop(&mut self) {
        self.session.stop();
        self.config.socket_status = TcpSocketStatus::Closed;
    }

    /// Niagara changed(ipAddress/port) restarts the shared gateway socket.
    /// The host observes the returned flag and performs a fresh connect.
    pub fn try_update_endpoint(
        &mut self, ip_address: impl Into<String>, port: u16,
    ) -> Result<bool, TcpGatewayEndpointError> {
        let ip_address = ip_address.into();
        validate_gateway_endpoint(&ip_address, port)?;
        if self.config.ip_address == ip_address && self.config.port == port { return Ok(false); }
        self.session.disconnected();
        self.config.ip_address = ip_address.clone();
        self.config.port = port;
        self.config.socket_status = TcpSocketStatus::Closed;
        self.session.runtime.endpoint = ip_address;
        self.session.runtime.port = port;
        Ok(true)
    }

    /// Compatibility wrapper; invalid Niagara property drafts never mutate the live endpoint.
    pub fn update_endpoint(&mut self, ip_address: impl Into<String>, port: u16) -> bool {
        self.try_update_endpoint(ip_address, port).unwrap_or(false)
    }

    pub fn register_device(&mut self, unit_id: u8) -> Result<(), TcpGatewayError> {
        if !self.device_addresses.insert(unit_id) {
            return Err(TcpGatewayError::DuplicateDeviceAddress(unit_id));
        }
        self.device_health.insert(unit_id, TcpGatewayDeviceHealth::default());
        Ok(())
    }

    pub fn remove_device(&mut self, unit_id: u8) -> bool {
        self.device_health.remove(&unit_id);
        self.device_addresses.remove(&unit_id)
    }

    pub fn device_addresses(&self) -> impl Iterator<Item = u8> + '_ {
        self.device_addresses.iter().copied()
    }

    pub fn is_comm_active(&self, base_active: bool, disabled: bool, down: bool, faulted: bool) -> bool {
        self.session.runtime.phase == crate::transport_runtime::TransportPhase::Connected
            && base_active && !disabled && !down && !faulted
    }

    pub fn is_device_comm_active(
        &self, unit_id: u8, base_active: bool, disabled: bool, faulted: bool,
    ) -> bool {
        self.is_comm_active(base_active, disabled, false, faulted)
            && self.device_health.get(&unit_id).is_some_and(|health| !health.down)
    }

    pub fn socket_status(&self) -> TcpSocketStatus { self.session.runtime.socket_status }

    pub fn queue_read(
        &mut self, unit_id: u8, function_code: u8, start_address: u16, quantity: u16,
    ) -> Result<(u16, Vec<u8>), TcpGatewayError> {
        self.queue_read_at(unit_id, function_code, start_address, quantity, 0)
    }

    pub fn queue_read_at(
        &mut self, unit_id: u8, function_code: u8, start_address: u16,
        quantity: u16, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpGatewayError> {
        if !self.device_addresses.contains(&unit_id) {
            return Err(TcpGatewayError::UnknownDeviceAddress(unit_id));
        }
        if let Some(health) = self.device_health.get_mut(&unit_id) {
            health.requests = health.requests.saturating_add(1);
        }
        match self.session.queue_read_at(ReadRequest::new(unit_id, function_code, start_address, quantity), now_ms) {
            Ok(request) => Ok(request),
            Err(error) => {
                if matches!(error, TcpClientSessionError::NotConnected) { self.record_timeout(unit_id); }
                Err(TcpGatewayError::from(error))
            }
        }
    }

    pub fn queue_exception_status(
        &mut self, unit_id: u8, bytes_returned: u8, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpGatewayError> {
        if !self.device_addresses.contains(&unit_id) {
            return Err(TcpGatewayError::UnknownDeviceAddress(unit_id));
        }
        let request = ExceptionStatusRequest::new(unit_id, bytes_returned)
            .map_err(TcpGatewayError::ExceptionStatus)?;
        if let Some(health) = self.device_health.get_mut(&unit_id) {
            health.requests = health.requests.saturating_add(1);
        }
        match self.session.queue_exception_status(request, now_ms) {
            Ok(request) => Ok(request),
            Err(error) => {
                if matches!(error, TcpClientSessionError::NotConnected) { self.record_timeout(unit_id); }
                Err(TcpGatewayError::from(error))
            }
        }
    }

    pub fn queue_write(
        &mut self, unit_id: u8, function_code: u8, start_address: u16,
        quantity: u16, data: Vec<u8>,
    ) -> Result<(u16, Vec<u8>), TcpGatewayError> {
        self.queue_write_at(unit_id, function_code, start_address, quantity, data, 0)
    }

    pub fn queue_write_at(
        &mut self, unit_id: u8, function_code: u8, start_address: u16,
        quantity: u16, data: Vec<u8>, now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpGatewayError> {
        if !self.device_addresses.contains(&unit_id) {
            return Err(TcpGatewayError::UnknownDeviceAddress(unit_id));
        }
        if let Some(health) = self.device_health.get_mut(&unit_id) {
            health.requests = health.requests.saturating_add(1);
        }
        match self.session.queue_write_at(WriteRequest::new(unit_id, function_code, start_address, quantity, data), now_ms) {
            Ok(request) => Ok(request),
            Err(error) => {
                if matches!(error, TcpClientSessionError::NotConnected) { self.record_timeout(unit_id); }
                Err(TcpGatewayError::from(error))
            }
        }
    }

    /// Returns (transaction ID, Unit ID, decoded response) so the Station can
    /// update the matching gateway child device's health and point values.
    pub fn receive(
        &mut self, bytes: &[u8],
    ) -> Result<Vec<(u16, u8, DecodedResponse)>, TcpGatewayError> {
        let result = self.session.receive_routed(bytes);
        self.config.socket_status = self.session.runtime.socket_status;
        let responses = result.map_err(TcpGatewayError::from)?;
        for (_, unit_id, response) in &responses {
            self.record_response(*unit_id, response);
        }
        Ok(responses)
    }

    pub fn expire_timeouts(&mut self, now_ms: u64, timeout_ms: u64) -> Vec<(u16, u8)> {
        let expired = self.session.expire_timeouts(now_ms, timeout_ms);
        for (_, unit_id) in &expired { self.record_timeout(*unit_id); }
        expired
    }

    pub fn record_requests(&mut self, unit_id: u8, count: u64) {
        if let Some(health) = self.device_health.get_mut(&unit_id) {
            health.requests = health.requests.saturating_add(count);
        }
    }

    pub fn record_timeout(&mut self, unit_id: u8) {
        if let Some(health) = self.device_health.get_mut(&unit_id) {
            health.timeouts = health.timeouts.saturating_add(1);
            health.ping_failures = health.ping_failures.saturating_add(1);
            health.last_comm_status = Some(crate::comm_status::NiagaraCommStatus::from_error_code(9));
            if health.ping_failures > self.max_fails_until_device_down { health.down = true; }
        }
    }

    pub fn record_response(&mut self, unit_id: u8, response: &DecodedResponse) {
        if let Some(health) = self.device_health.get_mut(&unit_id) {
            match response {
                DecodedResponse::Exception { exception_code, .. } => {
                    health.last_comm_status = Some(crate::comm_status::NiagaraCommStatus::from_error_code(i32::from(*exception_code)));
                    if matches!(*exception_code, 10 | 11) {
                        health.ping_failures = health.ping_failures.saturating_add(1);
                        if health.ping_failures > self.max_fails_until_device_down { health.down = true; }
                    } else {
                        health.ping_failures = 0;
                        health.down = false;
                    }
                }
                _ => {
                    health.last_comm_status = Some(crate::comm_status::NiagaraCommStatus::from_error_code(0));
                    health.ping_failures = 0;
                    health.down = false;
                }
            }
        }
    }

    pub fn device_health(&self, unit_id: u8) -> Option<&TcpGatewayDeviceHealth> {
        self.device_health.get(&unit_id)
    }

    pub fn set_max_fails_until_device_down(&mut self, maximum: u32) {
        self.max_fails_until_device_down = maximum;
    }

    pub fn pending_transactions(&self) -> usize { self.session.pending_transactions() }
    pub fn diagnostics(&self) -> crate::diagnostics::NetworkCommunicationCounters { self.session.diagnostics() }
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpGatewayStationError {
    Gateway(TcpGatewayError),
    Endpoint(TcpGatewayEndpointError),
    Session(TcpClientSessionError),
    Poll(crate::poll_group::PollGroupTransportError),
    Bridge(crate::station_bridge::BridgeError),
    UnknownStationDevice(u8),
    PollAlreadyPending { unit_id: u8, span_index: usize },
    InvalidSpan { unit_id: u8, span_index: usize },
    BatchIdExhausted,
    IncompleteResponseBatch,
    InvalidWireMode,
}
impl From<TcpGatewayError> for TcpGatewayStationError {
    fn from(value: TcpGatewayError) -> Self { Self::Gateway(value) }
}
impl From<TcpGatewayEndpointError> for TcpGatewayStationError {
    fn from(value: TcpGatewayEndpointError) -> Self { Self::Endpoint(value) }
}
impl From<TcpClientSessionError> for TcpGatewayStationError {
    fn from(value: TcpClientSessionError) -> Self { Self::Session(value) }
}
impl From<crate::poll_group::PollGroupTransportError> for TcpGatewayStationError {
    fn from(value: crate::poll_group::PollGroupTransportError) -> Self { Self::Poll(value) }
}
impl From<crate::station_bridge::BridgeError> for TcpGatewayStationError {
    fn from(value: crate::station_bridge::BridgeError) -> Self { Self::Bridge(value) }
}

struct GatewayStationDevice {
    runtime: crate::runtime::ClientDeviceRuntime,
    bridge: crate::station_bridge::StationModbusBridge,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct GatewayPendingPoll {
    unit_id: u8,
    span_index: usize,
    chunks: Vec<crate::runtime::ReadChunk>,
    response_buffer_bytes: usize,
    transaction_ids: Vec<u16>,
    responses: Vec<Option<DecodedResponse>>,
}

/// Station layer for Niagara BModbusTcpGateway. A single shared socket and
/// MBAP transaction allocator serve multiple child Unit IDs, while each child
/// retains its own poll spans, proxy bridge, communication health and values.
pub struct TcpGatewayStationRuntime {
    gateway: TcpGatewayRuntime,
    devices: BTreeMap<u8, GatewayStationDevice>,
    pending_polls: BTreeMap<u64, GatewayPendingPoll>,
    transaction_to_poll: BTreeMap<u16, u64>,
    span_to_poll: BTreeMap<(u8, usize), u64>,
    next_poll_id: u64,
    completed_write_responses: Vec<(u16, u8, DecodedResponse)>,
    expired_write_transactions: Vec<(u16, u8)>,
}
impl TcpGatewayStationRuntime {
    pub fn new(gateway: TcpGatewayRuntime) -> Self {
        Self {
            gateway,
            devices: BTreeMap::new(),
            pending_polls: BTreeMap::new(),
            transaction_to_poll: BTreeMap::new(),
            span_to_poll: BTreeMap::new(),
            next_poll_id: 1,
            completed_write_responses: Vec::new(),
            expired_write_transactions: Vec::new(),
        }
    }

    pub fn gateway(&self) -> &TcpGatewayRuntime { &self.gateway }
    pub fn diagnostics(&self) -> crate::diagnostics::NetworkCommunicationCounters { self.gateway.diagnostics() }
    pub fn gateway_mut(&mut self) -> &mut TcpGatewayRuntime { &mut self.gateway }

    pub fn begin_connect(&mut self, enabled: bool) -> Result<(), TransportError> {
        let result = self.gateway.begin_connect(enabled);
        if result.is_err() { self.fail_all_pending("TCP gateway connect failed"); }
        result
    }
    pub fn connected(&mut self) {
        self.fail_all_pending("TCP gateway connection renewed");
        self.gateway.connected();
    }
    pub fn connect_failed(&mut self, error: impl Into<String>) {
        self.fail_all_pending("TCP gateway connect failed");
        self.gateway.connect_failed(error);
    }
    pub fn disconnected(&mut self) {
        self.fail_all_pending("TCP gateway disconnected");
        self.gateway.disconnected();
    }
    pub fn stop(&mut self) {
        self.fail_all_pending("TCP gateway stopped");
        self.gateway.stop();
    }
    pub fn try_update_endpoint(
        &mut self, ip_address: impl Into<String>, port: u16,
    ) -> Result<bool, TcpGatewayStationError> {
        let changed = self.gateway.try_update_endpoint(ip_address, port)?;
        if changed { self.fail_all_pending("TCP gateway endpoint changed"); }
        Ok(changed)
    }

    /// Compatibility wrapper for callers that only need a changed/not-changed result.
    pub fn update_endpoint(&mut self, ip_address: impl Into<String>, port: u16) -> bool {
        self.try_update_endpoint(ip_address, port).unwrap_or(false)
    }

    fn fail_all_pending(&mut self, reason: &str) {
        let poll_ids: Vec<u64> = self.pending_polls.keys().copied().collect();
        for poll_id in poll_ids { self.retire_poll(poll_id, reason); }
        self.transaction_to_poll.clear();
        self.span_to_poll.clear();
    }

    pub fn register_device(
        &mut self,
        unit_id: u8,
        runtime: crate::runtime::ClientDeviceRuntime,
        bridge: crate::station_bridge::StationModbusBridge,
    ) -> Result<(), TcpGatewayStationError> {
        self.gateway.register_device(unit_id)?;
        self.devices.insert(unit_id, GatewayStationDevice { runtime, bridge });
        Ok(())
    }

    pub fn remove_device(&mut self, unit_id: u8) -> bool {
        let pending: Vec<u64> = self.pending_polls.iter()
            .filter_map(|(id, batch)| (batch.unit_id == unit_id).then_some(*id))
            .collect();
        for poll_id in pending { self.retire_poll(poll_id, "gateway child device removed"); }
        self.devices.remove(&unit_id);
        self.gateway.remove_device(unit_id)
    }

    pub fn queue_poll_group(
        &mut self,
        unit_id: u8,
        span_index: usize,
        item: &crate::poll_group::PollGroupItem,
        wire_mode: crate::runtime::ClientWireMode,
        now_ms: u64,
    ) -> Result<Vec<(u16, Vec<u8>)>, TcpGatewayStationError> {
        let child = self.devices.get(&unit_id)
            .ok_or(TcpGatewayStationError::UnknownStationDevice(unit_id))?;
        if self.span_to_poll.contains_key(&(unit_id, span_index)) {
            return Err(TcpGatewayStationError::PollAlreadyPending { unit_id, span_index });
        }
        if span_index >= child.runtime.poll_spans.len() {
            return Err(TcpGatewayStationError::InvalidSpan { unit_id, span_index });
        }
        if wire_mode != crate::runtime::ClientWireMode::TcpOrRtu {
            return Err(TcpGatewayStationError::InvalidWireMode);
        }
        let plan = crate::poll_group::plan_poll_group_transport(item, wire_mode, unit_id)?;
        if plan.wire_requests.is_empty() {
            if plan.actions.iter().any(|action| matches!(action, crate::poll_group::PollGroupAction::EmptyDevicePoll { .. })) {
                let child = self.devices.get_mut(&unit_id).ok_or(
                    TcpGatewayStationError::UnknownStationDevice(unit_id),
                )?;
                let buffer_bytes = plan.register_response_buffer_bytes.unwrap_or(0);
                child.bridge.complete_client_device_poll(
                    &mut child.runtime, span_index, Ok(vec![0; buffer_bytes]),
                )?;
            }
            return Ok(Vec::new());
        }

        let poll_id = self.next_poll_id;
        self.next_poll_id = self.next_poll_id.checked_add(1)
            .ok_or(TcpGatewayStationError::BatchIdExhausted)?;
        let queued = self.gateway.session.queue_read_batch_at(&plan.wire_requests, now_ms)?;
        if queued.len() != plan.requests.len() {
            for (transaction_id, _) in &queued {
                self.gateway.session.cancel_transaction(*transaction_id);
            }
            return Err(TcpGatewayStationError::IncompleteResponseBatch);
        }
        let transaction_ids: Vec<u16> = queued.iter().map(|(id, _)| *id).collect();
        for transaction_id in &transaction_ids {
            self.transaction_to_poll.insert(*transaction_id, poll_id);
        }
        let response_buffer_bytes = plan.register_response_buffer_bytes.unwrap_or_else(|| {
            plan.requests.iter().map(|chunk| {
                chunk.destination_byte_offset.saturating_add(chunk.expected_data_bytes)
            }).max().unwrap_or(0)
        });
        self.span_to_poll.insert((unit_id, span_index), poll_id);
        self.pending_polls.insert(poll_id, GatewayPendingPoll {
            unit_id,
            span_index,
            chunks: plan.requests,
            response_buffer_bytes,
            responses: vec![None; transaction_ids.len()],
            transaction_ids,
        });
        self.gateway.record_requests(unit_id, queued.len() as u64);
        Ok(queued)
    }

    pub fn receive(
        &mut self,
        bytes: &[u8],
    ) -> Result<usize, TcpGatewayStationError> {
        let decoded = self.gateway.receive(bytes)?;
        let mut completed = Vec::new();
        for (transaction_id, unit_id, response) in decoded {
            let Some(poll_id) = self.transaction_to_poll.remove(&transaction_id) else {
                self.completed_write_responses.push((transaction_id, unit_id, response));
                continue;
            };
            let Some(batch) = self.pending_polls.get_mut(&poll_id) else { continue };
            if batch.unit_id != unit_id { continue; }
            let Some(index) = batch.transaction_ids.iter().position(|id| *id == transaction_id) else { continue };
            batch.responses[index] = Some(response);
            if batch.responses.iter().all(Option::is_some) { completed.push(poll_id); }
        }

        let mut delivered = 0usize;
        for poll_id in completed {
            let batch = self.pending_polls.remove(&poll_id).ok_or(
                TcpGatewayStationError::IncompleteResponseBatch,
            )?;
            self.span_to_poll.remove(&(batch.unit_id, batch.span_index));
            let responses = batch.responses.into_iter().collect::<Option<Vec<_>>>()
                .ok_or(TcpGatewayStationError::IncompleteResponseBatch)?;
            let child = self.devices.get_mut(&batch.unit_id)
                .ok_or(TcpGatewayStationError::UnknownStationDevice(batch.unit_id))?;
            delivered += child.bridge.complete_client_device_poll_responses(
                &mut child.runtime, batch.span_index, &batch.chunks,
                &responses, batch.response_buffer_bytes,
            )?;
        }
        Ok(delivered)
    }

    pub fn expire_timeouts(
        &mut self,
        now_ms: u64,
        timeout_ms: u64,
    ) -> Result<Vec<(u8, usize)>, TcpGatewayStationError> {
        let expired = self.gateway.expire_timeouts(now_ms, timeout_ms);
        let mut failed = Vec::new();
        let mut poll_ids = Vec::new();
        for (transaction_id, unit_id) in expired {
            if let Some(poll_id) = self.transaction_to_poll.remove(&transaction_id) {
                if !poll_ids.contains(&poll_id) { poll_ids.push(poll_id); }
            } else {
                self.expired_write_transactions.push((transaction_id, unit_id));
            }
        }
        for poll_id in poll_ids {
            if let Some(batch) = self.pending_polls.remove(&poll_id) {
                self.span_to_poll.remove(&(batch.unit_id, batch.span_index));
                for transaction_id in batch.transaction_ids {
                    self.transaction_to_poll.remove(&transaction_id);
                    self.gateway.session.cancel_transaction(transaction_id);
                }
                if let Some(child) = self.devices.get_mut(&batch.unit_id) {
                    child.bridge.complete_client_device_poll(
                        &mut child.runtime, batch.span_index, Err("TCP gateway poll request timeout".to_owned()),
                    )?;
                }
                failed.push((batch.unit_id, batch.span_index));
            }
        }
        Ok(failed)
    }

    fn retire_poll(&mut self, poll_id: u64, reason: &str) {
        if let Some(batch) = self.pending_polls.remove(&poll_id) {
            self.span_to_poll.remove(&(batch.unit_id, batch.span_index));
            for transaction_id in batch.transaction_ids {
                self.transaction_to_poll.remove(&transaction_id);
                self.gateway.session.cancel_transaction(transaction_id);
            }
            if let Some(child) = self.devices.get_mut(&batch.unit_id) {
                let _ = child.bridge.complete_client_device_poll(
                    &mut child.runtime, batch.span_index, Err(reason.to_owned()),
                );
            }
        }
    }

    pub fn queue_write(
        &mut self,
        unit_id: u8,
        function_code: u8,
        start_address: u16,
        quantity: u16,
        data: Vec<u8>,
        now_ms: u64,
    ) -> Result<(u16, Vec<u8>), TcpGatewayStationError> {
        if !self.devices.contains_key(&unit_id) {
            return Err(TcpGatewayStationError::UnknownStationDevice(unit_id));
        }
        self.gateway.queue_write_at(unit_id, function_code, start_address, quantity, data, now_ms)
            .map_err(Into::into)
    }

    pub fn take_write_completions(&mut self) -> Vec<(u16, u8, DecodedResponse)> {
        std::mem::take(&mut self.completed_write_responses)
    }
    pub fn take_expired_write_transactions(&mut self) -> Vec<(u16, u8)> {
        std::mem::take(&mut self.expired_write_transactions)
    }
    pub fn device(&self, unit_id: u8) -> Option<&crate::runtime::ClientDeviceRuntime> {
        self.devices.get(&unit_id).map(|child| &child.runtime)
    }
    pub fn device_mut(&mut self, unit_id: u8) -> Option<&mut crate::runtime::ClientDeviceRuntime> {
        self.devices.get_mut(&unit_id).map(|child| &mut child.runtime)
    }
    pub fn bridge(&self, unit_id: u8) -> Option<&crate::station_bridge::StationModbusBridge> {
        self.devices.get(&unit_id).map(|child| &child.bridge)
    }
}


#[cfg(test)]
mod tcp_gateway_lifecycle_tests {
    use super::*;

    #[test]
    fn endpoint_change_restarts_one_shared_socket_and_preserves_child_registry() {
        let mut gateway = TcpGatewayRuntime::new(TcpGatewayConfig::default(), 0xffff, 4096);
        gateway.register_device(1).unwrap();
        gateway.register_device(17).unwrap();
        assert!(gateway.update_endpoint("192.0.2.20", 1502));
        assert_eq!(gateway.config.ip_address, "192.0.2.20");
        assert_eq!(gateway.config.port, 1502);
        assert_eq!(gateway.socket_status(), TcpSocketStatus::Closed);
        assert_eq!(gateway.device_addresses().collect::<Vec<_>>(), vec![1, 17]);
        assert!(!gateway.update_endpoint("192.0.2.20", 1502));
    }

    #[test]
    fn invalid_gateway_endpoint_is_rejected_without_mutating_live_config() {
        let mut gateway = TcpGatewayRuntime::new(TcpGatewayConfig {
            ip_address: "192.0.2.10".to_owned(), port: 502, ..TcpGatewayConfig::default()
        }, 0xffff, 4096);
        assert_eq!(gateway.try_update_endpoint("not a host", 1502), Err(TcpGatewayEndpointError::InvalidAddress("not a host".to_owned())));
        assert_eq!(gateway.try_update_endpoint("192.0.2.20", 0), Err(TcpGatewayEndpointError::InvalidPort));
        assert_eq!(gateway.try_update_endpoint("", 502), Err(TcpGatewayEndpointError::EmptyAddress));
        assert_eq!(gateway.config.ip_address, "192.0.2.10");
        assert_eq!(gateway.config.port, 502);
    }

    #[test]
    fn gateway_endpoint_rejects_leading_trailing_and_embedded_whitespace() {
        for address in [" gateway.example.net", "gateway.example.net ", "gateway .example.net"] {
            assert!(matches!(
                validate_gateway_endpoint(address, 502),
                Err(TcpGatewayEndpointError::InvalidAddress(_)),
            ));
        }
    }

    #[test]
    fn invalid_whitespace_draft_does_not_close_or_replace_open_gateway_session() {
        let mut gateway = TcpGatewayRuntime::new(TcpGatewayConfig {
            ip_address: "192.0.2.10".to_owned(), port: 502,
            ..TcpGatewayConfig::default()
        }, 0xffff, 4096);
        gateway.begin_connect(true).unwrap();
        gateway.connected();
        assert_eq!(
            gateway.try_update_endpoint(" gateway.example.net", 1502),
            Err(TcpGatewayEndpointError::InvalidAddress(" gateway.example.net".to_owned())),
        );
        assert_eq!(gateway.config.ip_address, "192.0.2.10");
        assert_eq!(gateway.config.port, 502);
        assert_eq!(gateway.socket_status(), TcpSocketStatus::Opened);
    }

    #[test]
    fn gateway_endpoint_accepts_ipv4_ipv6_and_dns_hostnames() {
        assert!(validate_gateway_endpoint("192.0.2.1", 502).is_ok());
        assert!(validate_gateway_endpoint("2001:db8::1", 502).is_ok());
        assert!(validate_gateway_endpoint("gateway.example.net", 502).is_ok());
        assert!(validate_gateway_endpoint("-bad.example", 502).is_err());
    }

    #[test]
    fn duplicate_gateway_unit_id_is_rejected_without_replacing_health_state() {
        let mut gateway = TcpGatewayRuntime::new(TcpGatewayConfig::default(), 0xffff, 4096);
        gateway.register_device(7).unwrap();
        gateway.record_timeout(7);
        let before = gateway.device_health(7).cloned().unwrap();
        assert_eq!(gateway.register_device(7), Err(TcpGatewayError::DuplicateDeviceAddress(7)));
        assert_eq!(gateway.device_health(7), Some(&before));
    }
}

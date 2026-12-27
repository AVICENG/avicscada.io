//! Niagara BModbusTcpGateway shared-connection runtime.
//! One TCP socket serves multiple BModbusTcpGatewayDevice Unit IDs. The
//! Station host owns the socket; this layer routes requests/responses and
//! keeps the gateway's device-address registry.

use std::collections::{BTreeMap, BTreeSet};

use crate::profiles::TcpGatewayConfig;
use crate::exception_status::{ExceptionStatusError, ExceptionStatusRequest};
use crate::protocol::{DecodedResponse, ReadRequest, WriteRequest};
use crate::tcp_client_sessions::{TcpClientSessionError, TcpClientSessionManager};
use crate::transport_runtime::{TcpSocketStatus, TransportError};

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
    pub fn update_endpoint(&mut self, ip_address: impl Into<String>, port: u16) -> bool {
        let ip_address = ip_address.into();
        if self.config.ip_address == ip_address && self.config.port == port { return false; }
        self.session.disconnected();
        self.config.ip_address = ip_address.clone();
        self.config.port = port;
        self.config.socket_status = TcpSocketStatus::Closed;
        self.session.runtime.endpoint = ip_address;
        self.session.runtime.port = port;
        true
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
}

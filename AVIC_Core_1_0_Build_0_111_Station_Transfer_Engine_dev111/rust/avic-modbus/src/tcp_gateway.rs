//! Niagara BModbusTcpGateway shared-connection runtime.
//! One TCP socket serves multiple BModbusTcpGatewayDevice Unit IDs. The
//! Station host owns the socket; this layer routes requests/responses and
//! keeps the gateway's device-address registry.

use std::collections::BTreeSet;

use crate::profiles::TcpGatewayConfig;
use crate::protocol::{DecodedResponse, ReadRequest, WriteRequest};
use crate::tcp_client_sessions::{TcpClientSessionError, TcpClientSessionManager};
use crate::transport_runtime::{TcpClientResponseError, TcpSocketStatus, TransportError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpGatewayError {
    DuplicateDeviceAddress(u8),
    UnknownDeviceAddress(u8),
    Session(TcpClientSessionError),
}

impl From<TcpClientSessionError> for TcpGatewayError {
    fn from(value: TcpClientSessionError) -> Self { Self::Session(value) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpGatewayRuntime {
    pub config: TcpGatewayConfig,
    pub session: TcpClientSessionManager,
    device_addresses: BTreeSet<u8>,
}

impl TcpGatewayRuntime {
    pub fn new(config: TcpGatewayConfig, max_transaction_id: u16, maximum_buffer_bytes: usize) -> Self {
        let session = TcpClientSessionManager::from_gateway_config(
            &config, max_transaction_id, maximum_buffer_bytes,
        );
        Self { config, session, device_addresses: BTreeSet::new() }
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

    pub fn register_device(&mut self, unit_id: u8) -> Result<(), TcpGatewayError> {
        if !self.device_addresses.insert(unit_id) {
            return Err(TcpGatewayError::DuplicateDeviceAddress(unit_id));
        }
        Ok(())
    }

    pub fn remove_device(&mut self, unit_id: u8) -> bool {
        self.device_addresses.remove(&unit_id)
    }

    pub fn device_addresses(&self) -> impl Iterator<Item = u8> + '_ {
        self.device_addresses.iter().copied()
    }

    pub fn socket_status(&self) -> TcpSocketStatus { self.session.runtime.socket_status }

    pub fn queue_read(
        &mut self, unit_id: u8, function_code: u8, start_address: u16, quantity: u16,
    ) -> Result<(u16, Vec<u8>), TcpGatewayError> {
        if !self.device_addresses.contains(&unit_id) {
            return Err(TcpGatewayError::UnknownDeviceAddress(unit_id));
        }
        self.session.queue_read(ReadRequest::new(unit_id, function_code, start_address, quantity))
            .map_err(Into::into)
    }

    pub fn queue_write(
        &mut self, unit_id: u8, function_code: u8, start_address: u16,
        quantity: u16, data: Vec<u8>,
    ) -> Result<(u16, Vec<u8>), TcpGatewayError> {
        if !self.device_addresses.contains(&unit_id) {
            return Err(TcpGatewayError::UnknownDeviceAddress(unit_id));
        }
        self.session.queue_write(WriteRequest::new(unit_id, function_code, start_address, quantity, data))
            .map_err(Into::into)
    }

    /// Returns (transaction ID, Unit ID, decoded response) so the Station can
    /// update the matching gateway child device's health and point values.
    pub fn receive(
        &mut self, bytes: &[u8],
    ) -> Result<Vec<(u16, u8, DecodedResponse)>, TcpGatewayError> {
        self.session.receive_routed(bytes).map_err(Into::into)
    }

    pub fn pending_transactions(&self) -> usize { self.session.pending_transactions() }
}

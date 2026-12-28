//! Per-socket Modbus TCP server sessions.
//! The Station host supplies accepted socket IDs and byte chunks. Each socket
//! gets an independent MBAP decoder; close/shutdown discards its partial ADU.
use std::collections::BTreeMap;
use crate::station_bridge::{StationCommandAdmission, StationModbusBridge};
use crate::server::ServerDeviceMemory;
use crate::tcp_server_runtime::{dispatch_tcp_server_chunk, dispatch_tcp_server_chunk_for_units, TcpServerFrameDecoder, TcpServerFrameError};
use crate::server_units::ServerUnitRegistry;
use crate::tcp_server_runtime::{TcpServerRuntime, TcpServerRuntimeError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpSessionError {
    UnknownConnection(u64),
    DuplicateConnection(u64),
    ConnectionLimit { maximum: u16 },
    Frame(TcpServerFrameError),
    Runtime(TcpServerRuntimeError),
}
impl From<TcpServerRuntimeError> for TcpSessionError {
    fn from(value: TcpServerRuntimeError) -> Self { Self::Runtime(value) }
}
impl From<TcpServerFrameError> for TcpSessionError {
    fn from(value: TcpServerFrameError) -> Self { Self::Frame(value) }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpServerSessionConfig {
    pub maximum_connections: u16,
    pub maximum_buffer_per_connection: usize,
}
impl Default for TcpServerSessionConfig {
    fn default() -> Self { Self { maximum_connections: 5, maximum_buffer_per_connection: 64 * 1024 } }
}
impl TcpServerSessionConfig {
    pub fn from_network_config(config: &crate::profiles::TcpSlaveNetworkConfig) -> Self {
        Self { maximum_connections: config.maximum_connections, maximum_buffer_per_connection: 64 * 1024 }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Session {
    peer: String,
    decoder: TcpServerFrameDecoder,
    last_activity_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpServerSessionManager {
    config: TcpServerSessionConfig,
    sessions: BTreeMap<u64, Session>,
    diagnostics: crate::diagnostics::NetworkCommunicationCounters,
}
impl TcpServerSessionManager {
    pub fn new(config: TcpServerSessionConfig) -> Self { Self { config, sessions: BTreeMap::new(), diagnostics: crate::diagnostics::NetworkCommunicationCounters::default() } }
    pub fn active_count(&self) -> usize { self.sessions.len() }
    pub fn diagnostics(&self) -> crate::diagnostics::NetworkCommunicationCounters { self.diagnostics }
    pub fn spy_snapshot(&self) -> crate::diagnostics::NetworkSpySnapshot { self.diagnostics.spy_snapshot() }
    pub fn peers(&self) -> impl Iterator<Item = (u64, &str)> {
        self.sessions.iter().map(|(id, session)| (*id, session.peer.as_str()))
    }
    pub fn accept(&mut self, connection_id: u64, peer: impl Into<String>, now_ms: u64) -> Result<(), TcpSessionError> {
        if self.sessions.contains_key(&connection_id) { return Err(TcpSessionError::DuplicateConnection(connection_id)); }
        if self.config.maximum_connections == 0 || self.sessions.len() >= usize::from(self.config.maximum_connections) {
            return Err(TcpSessionError::ConnectionLimit { maximum: self.config.maximum_connections });
        }
        self.sessions.insert(connection_id, Session {
            peer: peer.into(), decoder: TcpServerFrameDecoder::new(self.config.maximum_buffer_per_connection),
            last_activity_ms: now_ms,
        });
        Ok(())
    }
    /// Keep the Niagara network's currentConnections counter synchronized
    /// with the per-socket session table after the listener has opened.
    pub fn accept_with_runtime(
        &mut self, runtime: &mut TcpServerRuntime, connection_id: u64,
        peer: impl Into<String>, now_ms: u64,
    ) -> Result<(), TcpSessionError> {
        runtime.accept_connection()?;
        if let Err(error) = self.accept(connection_id, peer, now_ms) {
            runtime.close_connection();
            return Err(error);
        }
        Ok(())
    }

    pub fn close(&mut self, connection_id: u64) -> Result<String, TcpSessionError> {
        self.sessions.remove(&connection_id).map(|session| session.peer)
            .ok_or(TcpSessionError::UnknownConnection(connection_id))
    }
    pub fn close_with_runtime(
        &mut self, runtime: &mut TcpServerRuntime, connection_id: u64,
    ) -> Result<String, TcpSessionError> {
        let peer = self.close(connection_id)?;
        runtime.close_connection();
        Ok(peer)
    }

    /// Feed one accepted socket's arbitrary read chunk through its own decoder
    /// and the shared Station authorization/dispatch path.
    pub fn receive(
        &mut self, connection_id: u64, now_ms: u64, bytes: &[u8],
        memory: &mut ServerDeviceMemory, bridge: &StationModbusBridge,
        admission: &mut impl StationCommandAdmission,
    ) -> Result<Vec<Vec<u8>>, TcpSessionError> {
        let session = self.sessions.get_mut(&connection_id)
            .ok_or(TcpSessionError::UnknownConnection(connection_id))?;
        session.last_activity_ms = now_ms;
        let result = dispatch_tcp_server_chunk(&mut session.decoder, bytes, memory, bridge, admission);
        if session.decoder.buffered_len() > 0 {
            self.diagnostics.record_partial_rx_message();
        }
        result.map_err(Into::into)
    }
    /// Multi-device receive path: each ADU is routed by Unit ID to the
    /// corresponding Station-owned device memory and proxy bindings.
    pub fn receive_units(
        &mut self, connection_id: u64, now_ms: u64, bytes: &[u8],
        registry: &mut ServerUnitRegistry,
        admission: &mut impl StationCommandAdmission,
    ) -> Result<Vec<Vec<u8>>, TcpSessionError> {
        let session = self.sessions.get_mut(&connection_id)
            .ok_or(TcpSessionError::UnknownConnection(connection_id))?;
        session.last_activity_ms = now_ms;
        let result = dispatch_tcp_server_chunk_for_units(&mut session.decoder, bytes, registry, admission);
        if session.decoder.buffered_len() > 0 {
            self.diagnostics.record_partial_rx_message();
        }
        result.map_err(Into::into)
    }

    /// Expire idle peers using Niagara TCP slave socket timeout semantics.
    /// Returns IDs for the host to close at the operating-system layer.
    pub fn expire_idle(&mut self, now_ms: u64, timeout_ms: u64) -> Vec<u64> {
        // Niagara's zero socket-timeout means "never expire idle peers".
        // Keep this invariant in the manager itself, not only its Station wrapper.
        if timeout_ms == 0 { return Vec::new(); }
        let expired: Vec<u64> = self.sessions.iter()
            .filter(|(_, session)| now_ms.saturating_sub(session.last_activity_ms) >= timeout_ms)
            .map(|(id, _)| *id).collect();
        for id in &expired { self.sessions.remove(id); }
        expired
    }
    pub fn expire_idle_with_runtime(
        &mut self, runtime: &mut TcpServerRuntime, now_ms: u64, timeout_ms: u64,
    ) -> Vec<u64> {
        let expired = self.expire_idle(now_ms, timeout_ms);
        for _ in &expired { runtime.close_connection(); }
        expired
    }

    pub fn shutdown_with_runtime(&mut self, runtime: &mut TcpServerRuntime) -> Vec<u64> {
        let ids = self.shutdown();
        runtime.stop();
        ids
    }

    pub fn shutdown(&mut self) -> Vec<u64> {
        let ids = self.sessions.keys().copied().collect();
        self.sessions.clear();
        ids
    }
}


/// Result of Niagara BModbusTcpSlaveNetwork.changed() processing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpServerNetworkChange {
    /// A property change did not affect listener/session transport settings.
    Unchanged,
    /// Listener-affecting properties changed. Host must close these socket IDs
    /// before binding the new configured port.
    RestartListener {
        closed_connections: Vec<u64>,
        previous_port: u16,
        new_port: u16,
    },
}

/// Station-owned Niagara TCP Slave aggregate. It joins the network lifecycle,
/// accepted-socket table, per-socket MBAP decoders and the shared Unit ID
/// registry. The Host still owns the OS listener and socket handles; it calls
/// these methods as those resources are opened, accepted, read and closed.
pub struct TcpServerStationRuntime {
    runtime: TcpServerRuntime,
    sessions: TcpServerSessionManager,
    devices: ServerUnitRegistry,
}
impl TcpServerStationRuntime {
    pub fn from_config(config: &crate::profiles::TcpSlaveNetworkConfig) -> Self {
        Self {
            runtime: TcpServerRuntime::from_config(config),
            sessions: TcpServerSessionManager::new(TcpServerSessionConfig::from_network_config(config)),
            devices: ServerUnitRegistry::default(),
        }
    }

    /// Begin Niagara network startup. The Host must bind the configured
    /// address/port and call listener_opened only after bind succeeds.
    pub fn begin_start(
        &mut self, enabled: bool, base_down: bool, base_fault: bool,
    ) -> Result<(), TcpServerRuntimeError> {
        self.runtime.begin_start(enabled, base_down, base_fault)
    }
    pub fn listener_opened(&mut self) -> Result<(), TcpServerRuntimeError> {
        self.runtime.listener_opened()
    }
    /// Return all active socket IDs so the Host can close the OS handles
    /// after a bind/listener failure invalidates the Station network.
    pub fn listener_failed(&mut self, error: impl Into<String>) -> Vec<u64> {
        self.runtime.listener_failed(error);
        self.sessions.shutdown()
    }

    pub fn register_device(
        &mut self, device: crate::server_units::ServerUnitDevice,
    ) -> Result<(), crate::server_units::ServerUnitRegistryError> {
        self.devices.register(device)
    }
    pub fn remove_device(
        &mut self, unit_id: u8,
    ) -> Option<crate::server_units::ServerUnitDevice> {
        self.devices.remove(unit_id)
    }
    /// Niagara BModbusDevice spy snapshot, keyed by configured Unit ID.
    pub fn device_spy_snapshot(&self, unit_id: u8) -> Option<crate::diagnostics::DeviceSpySnapshot> {
        self.devices.device_spy_snapshot(unit_id)
    }

    pub fn all_device_spy_snapshots(&self) -> Vec<(u8, crate::diagnostics::DeviceSpySnapshot)> {
        self.devices.all_device_spy_snapshots()
    }

    pub fn device_registry(&self) -> &ServerUnitRegistry { &self.devices }
    pub fn device_registry_mut(&mut self) -> &mut ServerUnitRegistry { &mut self.devices }

    /// Called only after the Host accepts a real TCP socket.
    pub fn accept(
        &mut self, connection_id: u64, peer: impl Into<String>, now_ms: u64,
    ) -> Result<(), TcpSessionError> {
        self.sessions.accept_with_runtime(
            &mut self.runtime, connection_id, peer, now_ms,
        )
    }

    /// Decode arbitrary chunks independently per socket, route every complete
    /// MBAP ADU by Unit ID, and pass writes through Station admission.
    pub fn receive(
        &mut self, connection_id: u64, now_ms: u64, bytes: &[u8],
        admission: &mut impl StationCommandAdmission,
    ) -> Result<Vec<Vec<u8>>, TcpSessionError> {
        self.sessions.receive_units(
            connection_id, now_ms, bytes, &mut self.devices, admission,
        )
    }

    /// Host must close the returned socket ID at the OS layer.
    pub fn close(&mut self, connection_id: u64) -> Result<String, TcpSessionError> {
        self.sessions.close_with_runtime(&mut self.runtime, connection_id)
    }

    /// A zero timeout disables idle expiry; otherwise return expired socket
    /// IDs for the Host to close and keep currentConnections synchronized.
    pub fn expire_idle(&mut self, now_ms: u64) -> Vec<u64> {
        let timeout = u64::from(self.runtime.socket_timeout_ms);
        if timeout == 0 { return Vec::new(); }
        self.sessions.expire_idle_with_runtime(&mut self.runtime, now_ms, timeout)
    }

    /// Stop the Station network and return all socket IDs the Host must close.
    pub fn stop(&mut self) -> Vec<u64> {
        self.sessions.shutdown_with_runtime(&mut self.runtime)
    }

    /// Port Niagara's property-change behavior without needlessly dropping
    /// healthy TCP peers. Listener-affecting properties trigger an explicit
    /// restart; data-order-only edits preserve the existing socket sessions.
    pub fn apply_network_property_change(
        &mut self,
        config: &crate::profiles::TcpSlaveNetworkConfig,
    ) -> TcpServerNetworkChange {
        let listener_changed =
            self.runtime.port != config.port
            || self.runtime.socket_timeout_ms != config.socket_timeout_ms
            || self.runtime.maximum_connections != config.maximum_connections;
        if !listener_changed {
            return TcpServerNetworkChange::Unchanged;
        }
        let previous_port = self.runtime.port;
        let closed_connections = self.reconfigure_network(config);
        TcpServerNetworkChange::RestartListener {
            closed_connections,
            previous_port,
            new_port: config.port,
        }
    }

    /// Apply a Niagara network property change as a lifecycle boundary.
    /// The caller must close every returned OS socket before starting the
    /// replacement listener. Device objects and their Station point images
    /// remain registered; only transport/session state is discarded.
    pub fn reconfigure_network(
        &mut self,
        config: &crate::profiles::TcpSlaveNetworkConfig,
    ) -> Vec<u64> {
        let connection_ids = self.sessions.shutdown();
        self.runtime.stop();
        self.runtime = TcpServerRuntime::from_config(config);
        self.sessions = TcpServerSessionManager::new(
            TcpServerSessionConfig::from_network_config(config),
        );
        connection_ids
    }

    /// Snapshot accepted peers for Station diagnostics and Host reconciliation.
    pub fn connection_peers(&self) -> Vec<(u64, String)> {
        self.sessions.peers()
            .map(|(id, peer)| (id, peer.to_owned()))
            .collect()
    }

    /// Expose the configured bind port without giving callers mutable access
    /// to the lifecycle state machine.
    pub fn port(&self) -> u16 { self.runtime.port }

    pub fn phase(&self) -> crate::tcp_server_runtime::TcpServerPhase {
        self.runtime.phase
    }
    pub fn current_connections(&self) -> u16 { self.runtime.current_connections }
    pub fn active_sessions(&self) -> usize { self.sessions.active_count() }
    pub fn diagnostics(&self) -> crate::diagnostics::NetworkCommunicationCounters { self.sessions.diagnostics() }
    pub fn network_spy_snapshot(&self) -> crate::diagnostics::NetworkSpySnapshot { self.sessions.spy_snapshot() }
    pub fn is_comm_active(
        &self, base_active: bool, disabled: bool, down: bool, faulted: bool,
    ) -> bool {
        self.runtime.is_comm_active(base_active, disabled, down, faulted)
    }
}


#[cfg(test)]
mod network_lifecycle_tests {
    use super::*;

    #[test]
    fn data_order_property_change_keeps_tcp_slave_sessions_alive() {
        let config = crate::profiles::TcpSlaveNetworkConfig::default();
        let mut station = TcpServerStationRuntime::from_config(&config);
        station.begin_start(true, false, false).unwrap();
        station.listener_opened().unwrap();
        station.accept(7, "127.0.0.1:50000", 1).unwrap();

        let mut data_order_only = config.clone();
        data_order_only.data_order.long_byte_order = crate::DataByteOrder::Order1032;
        assert_eq!(
            station.apply_network_property_change(&data_order_only),
            TcpServerNetworkChange::Unchanged
        );
        assert_eq!(station.active_sessions(), 1);
        assert_eq!(station.current_connections(), 1);
        assert_eq!(station.phase(), crate::tcp_server_runtime::TcpServerPhase::Listening);
    }

    #[test]
    fn zero_socket_timeout_property_change_restarts_listener_and_disables_idle_expiry() {
        let config = crate::profiles::TcpSlaveNetworkConfig {
            socket_timeout_ms: 10_000,
            ..crate::profiles::TcpSlaveNetworkConfig::default()
        };
        let mut station = TcpServerStationRuntime::from_config(&config);
        station.begin_start(true, false, false).unwrap();
        station.listener_opened().unwrap();
        station.accept(21, "127.0.0.1:50021", 1).unwrap();

        let mut changed = config.clone();
        changed.socket_timeout_ms = 0;
        assert_eq!(
            station.apply_network_property_change(&changed),
            TcpServerNetworkChange::RestartListener {
                closed_connections: vec![21],
                previous_port: 502,
                new_port: 502,
            },
        );
        assert_eq!(station.active_sessions(), 0);
        assert_eq!(station.current_connections(), 0);
        station.begin_start(true, false, false).unwrap();
        station.listener_opened().unwrap();
        station.accept(22, "127.0.0.1:50022", 2).unwrap();
        assert!(station.expire_idle(u64::MAX).is_empty());
        assert_eq!(station.active_sessions(), 1);
        assert_eq!(station.current_connections(), 1);
    }

    #[test]
    fn listener_property_change_returns_socket_ids_for_host_cleanup() {
        let config = crate::profiles::TcpSlaveNetworkConfig::default();
        let mut station = TcpServerStationRuntime::from_config(&config);
        station.begin_start(true, false, false).unwrap();
        station.listener_opened().unwrap();
        station.accept(11, "127.0.0.1:50001", 1).unwrap();
        station.accept(12, "127.0.0.1:50002", 2).unwrap();

        let mut changed = config.clone();
        changed.port = 1502;
        assert_eq!(
            station.apply_network_property_change(&changed),
            TcpServerNetworkChange::RestartListener {
                closed_connections: vec![11, 12],
                previous_port: 502,
                new_port: 1502,
            }
        );
        assert_eq!(station.active_sessions(), 0);
        assert_eq!(station.current_connections(), 0);
        assert_eq!(station.port(), 1502);
        assert_eq!(station.phase(), crate::tcp_server_runtime::TcpServerPhase::Stopped);
    }
}


#[cfg(test)]
mod session_manager_tests {
    use super::*;

    #[test]
    fn zero_socket_timeout_disables_idle_expiry_at_manager_level() {
        let mut manager = TcpServerSessionManager::new(TcpServerSessionConfig::default());
        manager.accept(1, "peer-a", 10).unwrap();
        assert!(manager.expire_idle(u64::MAX, 0).is_empty());
        assert_eq!(manager.active_count(), 1);
    }

    #[test]
    fn nonzero_socket_timeout_expires_only_sessions_past_idle_deadline() {
        let mut manager = TcpServerSessionManager::new(TcpServerSessionConfig::default());
        manager.accept(1, "peer-a", 10).unwrap();
        manager.accept(2, "peer-b", 20).unwrap();
        assert_eq!(manager.expire_idle(29, 10), Vec::<u64>::new());
        assert_eq!(manager.expire_idle(30, 10), vec![1]);
        assert_eq!(manager.active_count(), 1);
        assert_eq!(manager.peers().map(|(id, _)| id).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn zero_socket_timeout_keeps_runtime_connection_counter_consistent() {
        let config = crate::profiles::TcpSlaveNetworkConfig {
            socket_timeout_ms: 0,
            ..crate::profiles::TcpSlaveNetworkConfig::default()
        };
        let mut station = TcpServerStationRuntime::from_config(&config);
        station.begin_start(true, false, false).unwrap();
        station.listener_opened().unwrap();
        station.accept(9, "peer-a", 1).unwrap();
        assert!(station.expire_idle(u64::MAX).is_empty());
        assert_eq!(station.active_sessions(), 1);
        assert_eq!(station.current_connections(), 1);
    }
}

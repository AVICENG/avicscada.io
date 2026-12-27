//! Per-socket Modbus TCP server sessions.
//! The Station host supplies accepted socket IDs and byte chunks. Each socket
//! gets an independent MBAP decoder; close/shutdown discards its partial ADU.
use std::collections::BTreeMap;
use crate::station_bridge::{StationCommandAdmission, StationModbusBridge};
use crate::server::ServerDeviceMemory;
use crate::tcp_server_runtime::{dispatch_tcp_server_chunk, dispatch_tcp_server_chunk_for_units, TcpServerFrameDecoder, TcpServerFrameError};
use crate::server_units::ServerUnitRegistry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpSessionError {
    UnknownConnection(u64),
    DuplicateConnection(u64),
    ConnectionLimit { maximum: u16 },
    Frame(TcpServerFrameError),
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
}
impl TcpServerSessionManager {
    pub fn new(config: TcpServerSessionConfig) -> Self { Self { config, sessions: BTreeMap::new() } }
    pub fn active_count(&self) -> usize { self.sessions.len() }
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
    pub fn close(&mut self, connection_id: u64) -> Result<String, TcpSessionError> {
        self.sessions.remove(&connection_id).map(|session| session.peer)
            .ok_or(TcpSessionError::UnknownConnection(connection_id))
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
        dispatch_tcp_server_chunk(&mut session.decoder, bytes, memory, bridge, admission).map_err(Into::into)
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
        dispatch_tcp_server_chunk_for_units(&mut session.decoder, bytes, registry, admission)
            .map_err(Into::into)
    }

    /// Expire idle peers using Niagara TCP slave socket timeout semantics.
    /// Returns IDs for the host to close at the operating-system layer.
    pub fn expire_idle(&mut self, now_ms: u64, timeout_ms: u64) -> Vec<u64> {
        let expired: Vec<u64> = self.sessions.iter()
            .filter(|(_, session)| now_ms.saturating_sub(session.last_activity_ms) >= timeout_ms)
            .map(|(id, _)| *id).collect();
        for id in &expired { self.sessions.remove(id); }
        expired
    }
    pub fn shutdown(&mut self) -> Vec<u64> {
        let ids = self.sessions.keys().copied().collect();
        self.sessions.clear();
        ids
    }
}

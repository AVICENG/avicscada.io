//! Host-owned nonblocking Modbus TCP slave socket adapter.
//!
//! This is the Rust replacement for Niagara's TCP listener/accept/read/write
//! transport boundary. Station protocol state remains in TcpServerStationRuntime;
//! this adapter owns only OS sockets and bounded outbound buffers.
use std::{
    collections::{BTreeMap, VecDeque},
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
};

pub const DEFAULT_READ_CHUNK_BYTES: usize = 4096;
pub const DEFAULT_MAX_QUEUED_WRITE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpServerHostIoError {
    ResolveFailed,
    NoResolvedAddress,
    Bind(String),
    SetNonblocking(String),
    Accept(String),
    UnknownConnection(u64),
    ConnectionLimit { maximum: usize },
    ConnectionIdExhausted,
    WriteQueueLimit { maximum: usize, attempted: usize },
    Io { connection_id: u64, message: String },
}
impl From<io::Error> for TcpServerHostIoError {
    fn from(error: io::Error) -> Self {
        Self::Bind(error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedTcpPeer {
    pub connection_id: u64,
    pub peer: SocketAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpPeerRead {
    Data { connection_id: u64, bytes: Vec<u8> },
    WouldBlock { connection_id: u64 },
    Closed { connection_id: u64 },
}

#[derive(Debug)]
struct PeerSocket {
    stream: TcpStream,
    queued: VecDeque<u8>,
    queued_bytes: usize,
}

/// Nonblocking TCP listener and accepted sockets. The caller forwards accepted
/// IDs and received chunks into TcpServerStationRuntime, then queues its MBAP
/// responses here. Partial OS writes are retained until the next writable poll.
#[derive(Debug)]
pub struct TcpServerHostAdapter {
    listener: TcpListener,
    peers: BTreeMap<u64, PeerSocket>,
    next_connection_id: u64,
    maximum_connections: usize,
    maximum_queued_write_bytes: usize,
    read_chunk_bytes: usize,
}

impl TcpServerHostAdapter {
    pub fn bind<A: ToSocketAddrs>(
        address: A,
        maximum_connections: usize,
    ) -> Result<Self, TcpServerHostIoError> {
        let listener = TcpListener::bind(address)
            .map_err(|error| TcpServerHostIoError::Bind(error.to_string()))?;
        listener.set_nonblocking(true)
            .map_err(|error| TcpServerHostIoError::SetNonblocking(error.to_string()))?;
        Ok(Self {
            listener,
            peers: BTreeMap::new(),
            next_connection_id: 1,
            maximum_connections,
            maximum_queued_write_bytes: DEFAULT_MAX_QUEUED_WRITE_BYTES,
            read_chunk_bytes: DEFAULT_READ_CHUNK_BYTES,
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, TcpServerHostIoError> {
        self.listener.local_addr()
            .map_err(|error| TcpServerHostIoError::Bind(error.to_string()))
    }

    pub fn active_connections(&self) -> usize { self.peers.len() }

    pub fn connection_peers(&self) -> Vec<(u64, SocketAddr)> {
        self.peers.iter().filter_map(|(id, peer)| {
            peer.stream.peer_addr().ok().map(|address| (*id, address))
        }).collect()
    }

    /// Accept until the nonblocking listener is drained or the configured
    /// Station connection limit is reached. Excess peers are closed immediately.
    pub fn accept_ready(&mut self) -> Result<Vec<AcceptedTcpPeer>, TcpServerHostIoError> {
        let mut accepted = Vec::new();
        loop {
            match self.listener.accept() {
                Ok((stream, peer)) => {
                    if self.peers.len() >= self.maximum_connections {
                        drop(stream);
                        continue;
                    }
                    stream.set_nonblocking(true).map_err(|error| {
                        TcpServerHostIoError::SetNonblocking(error.to_string())
                    })?;
                    let id = self.next_connection_id;
                    self.next_connection_id = self.next_connection_id.checked_add(1)
                        .ok_or(TcpServerHostIoError::ConnectionIdExhausted)?;
                    self.peers.insert(id, PeerSocket {
                        stream, queued: VecDeque::new(), queued_bytes: 0,
                    });
                    accepted.push(AcceptedTcpPeer { connection_id: id, peer });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(TcpServerHostIoError::Accept(error.to_string())),
            }
        }
        Ok(accepted)
    }

    /// Read one bounded chunk per connection. A Closed event means the caller
    /// must also retire the corresponding Station session.
    pub fn read_ready(&mut self, connection_id: u64) -> Result<TcpPeerRead, TcpServerHostIoError> {
        let peer = self.peers.get_mut(&connection_id)
            .ok_or(TcpServerHostIoError::UnknownConnection(connection_id))?;
        let mut bytes = vec![0; self.read_chunk_bytes.max(1)];
        match peer.stream.read(&mut bytes) {
            Ok(0) => {
                self.peers.remove(&connection_id);
                Ok(TcpPeerRead::Closed { connection_id })
            }
            Ok(count) => {
                bytes.truncate(count);
                Ok(TcpPeerRead::Data { connection_id, bytes })
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock =>
                Ok(TcpPeerRead::WouldBlock { connection_id }),
            Err(error) if error.kind() == io::ErrorKind::Interrupted =>
                Ok(TcpPeerRead::WouldBlock { connection_id }),
            Err(error) => {
                self.peers.remove(&connection_id);
                Err(TcpServerHostIoError::Io {
                    connection_id, message: error.to_string(),
                })
            }
        }
    }

    /// Queue a complete MBAP response without assuming the socket can accept
    /// all bytes in one write. Queue growth is bounded per peer.
    pub fn queue_write(
        &mut self,
        connection_id: u64,
        bytes: &[u8],
    ) -> Result<(), TcpServerHostIoError> {
        let peer = self.peers.get_mut(&connection_id)
            .ok_or(TcpServerHostIoError::UnknownConnection(connection_id))?;
        let attempted = peer.queued_bytes.saturating_add(bytes.len());
        if attempted > self.maximum_queued_write_bytes {
            return Err(TcpServerHostIoError::WriteQueueLimit {
                maximum: self.maximum_queued_write_bytes, attempted,
            });
        }
        peer.queued.extend(bytes.iter().copied());
        peer.queued_bytes = attempted;
        Ok(())
    }

    /// Flush queued response bytes. WouldBlock is not an error: the remaining
    /// suffix stays queued and is retried on the next writable poll.
    pub fn flush_writable(&mut self, connection_id: u64) -> Result<usize, TcpServerHostIoError> {
        let peer = self.peers.get_mut(&connection_id)
            .ok_or(TcpServerHostIoError::UnknownConnection(connection_id))?;
        let (first, second) = peer.queued.as_slices();
        if first.is_empty() && second.is_empty() { return Ok(0); }
        let written = match peer.stream.write(if first.is_empty() { second } else { first }) {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(0),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Ok(0),
            Err(error) => {
                self.peers.remove(&connection_id);
                return Err(TcpServerHostIoError::Io {
                    connection_id, message: error.to_string(),
                });
            }
        };
        peer.queued.drain(..written);
        peer.queued_bytes = peer.queued_bytes.saturating_sub(written);
        Ok(written)
    }

    pub fn close(&mut self, connection_id: u64) -> bool {
        self.peers.remove(&connection_id).is_some()
    }

    pub fn shutdown(&mut self) -> Vec<u64> {
        let ids = self.peers.keys().copied().collect();
        self.peers.clear();
        ids
    }

    #[cfg(test)]
    pub fn set_queue_limit_for_test(&mut self, maximum: usize) {
        self.maximum_queued_write_bytes = maximum;
    }
}


/// Errors produced while pumping real OS sockets through the Station-owned
/// TCP slave session/Unit-ID/command-admission path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpServerHostPumpError {
    Io(TcpServerHostIoError),
    Station(crate::tcp_server_sessions::TcpSessionError),
}
impl From<TcpServerHostIoError> for TcpServerHostPumpError {
    fn from(value: TcpServerHostIoError) -> Self { Self::Io(value) }
}
impl From<crate::tcp_server_sessions::TcpSessionError> for TcpServerHostPumpError {
    fn from(value: crate::tcp_server_sessions::TcpSessionError) -> Self { Self::Station(value) }
}

/// One bounded Host-loop result. Counts are useful for Station diagnostics;
/// the Host decides when to call pump_station again (no hidden thread/timer).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TcpServerHostPumpReport {
    pub accepted_connections: usize,
    pub received_bytes: usize,
    pub response_frames: usize,
    pub queued_response_bytes: usize,
    pub written_bytes: usize,
    pub closed_connections: usize,
}

/// Drive the Niagara TCP Slave listener and all accepted peers through the
/// single Station runtime. This closes the former integration gap between
/// TcpServerHostAdapter and TcpServerStationRuntime: accept -> Station session,
/// socket read -> per-peer MBAP decoder -> Unit ID registry -> Station write
/// admission -> MBAP response -> bounded socket queue -> partial write flush.
/// Idle expiry is reconciled in both layers during the same Host pump.
impl TcpServerHostAdapter {
    pub fn pump_station(
        &mut self,
        station: &mut crate::tcp_server_sessions::TcpServerStationRuntime,
        admission: &mut impl crate::station_bridge::StationCommandAdmission,
        now_ms: u64,
    ) -> Result<TcpServerHostPumpReport, TcpServerHostPumpError> {
        let mut report = TcpServerHostPumpReport::default();

        let accepted = self.accept_ready()?;
        for peer in accepted {
            if let Err(error) = station.accept(peer.connection_id, peer.peer.to_string(), now_ms) {
                self.close(peer.connection_id);
                return Err(error.into());
            }
            report.accepted_connections += 1;
        }

        let connection_ids: Vec<u64> = self.peers.keys().copied().collect();
        for connection_id in connection_ids {
            let read = match self.read_ready(connection_id) {
                Ok(read) => read,
                Err(error) => {
                    let _ = station.close(connection_id);
                    return Err(error.into());
                }
            };
            match read {
                TcpPeerRead::Data { bytes, .. } => {
                    report.received_bytes = report.received_bytes.saturating_add(bytes.len());
                    let responses = match station.receive(connection_id, now_ms, &bytes, admission) {
                        Ok(responses) => responses,
                        Err(error) => {
                            self.close(connection_id);
                            let _ = station.close(connection_id);
                            return Err(error.into());
                        }
                    };
                    for response in responses {
                        if let Err(error) = self.queue_write(connection_id, &response) {
                            self.close(connection_id);
                            let _ = station.close(connection_id);
                            return Err(error.into());
                        }
                        report.response_frames = report.response_frames.saturating_add(1);
                        report.queued_response_bytes =
                            report.queued_response_bytes.saturating_add(response.len());
                    }
                    match self.flush_writable(connection_id) {
                        Ok(written) => report.written_bytes =
                            report.written_bytes.saturating_add(written),
                        Err(error) => {
                            let _ = station.close(connection_id);
                            return Err(error.into());
                        }
                    }
                }
                TcpPeerRead::Closed { .. } => {
                    let _ = station.close(connection_id);
                    report.closed_connections += 1;
                }
                TcpPeerRead::WouldBlock { .. } => {
                    match self.flush_writable(connection_id) {
                        Ok(written) => report.written_bytes =
                            report.written_bytes.saturating_add(written),
                        Err(error) => {
                            let _ = station.close(connection_id);
                            return Err(error.into());
                        }
                    }
                }
            }
        }

        // Station socket-timeout semantics are authoritative. Close exactly
        // the corresponding OS peers when the Station retires idle sessions.
        for connection_id in station.expire_idle(now_ms) {
            if self.close(connection_id) {
                report.closed_connections += 1;
            }
        }
        Ok(report)
    }

    /// Stop both layers without leaving stale Station currentConnections or
    /// orphaned OS sockets. Returned IDs are the peers closed by the Host.
    pub fn stop_station(
        &mut self,
        station: &mut crate::tcp_server_sessions::TcpServerStationRuntime,
    ) -> Vec<u64> {
        let station_ids = station.stop();
        let host_ids = self.shutdown();
        let mut closed = station_ids;
        for id in host_ids {
            if !closed.contains(&id) { closed.push(id); }
        }
        closed
    }
}

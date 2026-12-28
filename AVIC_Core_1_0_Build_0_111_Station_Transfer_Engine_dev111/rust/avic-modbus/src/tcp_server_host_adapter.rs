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
        let Some((first, second)) = peer.queued.as_slices().into() else {
            return Ok(0);
        };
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

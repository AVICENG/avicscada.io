//! Host-owned nonblocking Modbus TCP client socket adapter.
//!
//! The Station owns protocol/session state. This adapter owns exactly one
//! connected OS socket and bounded partial-write queue; it has no scheduler,
//! protocol decoder, or independent retry thread.
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    time::Duration,
};

pub const DEFAULT_READ_CHUNK_BYTES: usize = 4096;
pub const DEFAULT_MAX_QUEUED_WRITE_BYTES: usize = 256 * 1024;
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpClientHostIoError {
    ResolveFailed,
    NoResolvedAddress,
    Connect(String),
    SetNonblocking(String),
    UnknownSocket,
    WriteQueueLimit { maximum: usize, attempted: usize },
    Io(String),
}
impl From<io::Error> for TcpClientHostIoError {
    fn from(error: io::Error) -> Self { Self::Io(error.to_string()) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpClientSocketRead {
    Data(Vec<u8>),
    WouldBlock,
    Closed,
}

#[derive(Debug)]
pub struct TcpClientHostAdapter {
    stream: TcpStream,
    peer: SocketAddr,
    queued: VecDeque<u8>,
    queued_bytes: usize,
    maximum_queued_write_bytes: usize,
    read_chunk_bytes: usize,
}
impl TcpClientHostAdapter {
    pub fn connect<A: ToSocketAddrs>(address: A) -> Result<Self, TcpClientHostIoError> {
        Self::connect_timeout(address, DEFAULT_CONNECT_TIMEOUT)
    }

    pub fn connect_timeout<A: ToSocketAddrs>(
        address: A,
        timeout: Duration,
    ) -> Result<Self, TcpClientHostIoError> {
        let mut addresses = address.to_socket_addrs()
            .map_err(|_| TcpClientHostIoError::ResolveFailed)?;
        let mut last_error = None;
        let mut connected = None;
        for address in addresses.by_ref() {
            match TcpStream::connect_timeout(&address, timeout) {
                Ok(stream) => { connected = Some((stream, address)); break; }
                Err(error) => last_error = Some(error.to_string()),
            }
        }
        let (stream, peer) = connected.ok_or_else(|| {
            if last_error.is_none() { TcpClientHostIoError::NoResolvedAddress }
            else { TcpClientHostIoError::Connect(last_error.unwrap_or_default()) }
        })?;
        stream.set_nonblocking(true)
            .map_err(|error| TcpClientHostIoError::SetNonblocking(error.to_string()))?;
        Ok(Self {
            stream, peer, queued: VecDeque::new(), queued_bytes: 0,
            maximum_queued_write_bytes: DEFAULT_MAX_QUEUED_WRITE_BYTES,
            read_chunk_bytes: DEFAULT_READ_CHUNK_BYTES,
        })
    }

    pub fn peer_addr(&self) -> SocketAddr { self.peer }
    pub fn queued_write_bytes(&self) -> usize { self.queued_bytes }

    /// Read one bounded chunk. A Closed result tells the lifecycle owner to
    /// retire the Station session and schedule reconnect.
    pub fn read_ready(&mut self) -> Result<TcpClientSocketRead, TcpClientHostIoError> {
        let mut bytes = vec![0; self.read_chunk_bytes.max(1)];
        match self.stream.read(&mut bytes) {
            Ok(0) => Ok(TcpClientSocketRead::Closed),
            Ok(count) => { bytes.truncate(count); Ok(TcpClientSocketRead::Data(bytes)) }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock
                || error.kind() == io::ErrorKind::Interrupted =>
                Ok(TcpClientSocketRead::WouldBlock),
            Err(error) => Err(TcpClientHostIoError::Io(error.to_string())),
        }
    }

    pub fn queue_write(&mut self, bytes: &[u8]) -> Result<(), TcpClientHostIoError> {
        let attempted = self.queued_bytes.saturating_add(bytes.len());
        if attempted > self.maximum_queued_write_bytes {
            return Err(TcpClientHostIoError::WriteQueueLimit {
                maximum: self.maximum_queued_write_bytes, attempted,
            });
        }
        self.queued.extend(bytes.iter().copied());
        self.queued_bytes = attempted;
        Ok(())
    }

    /// Flush a single bounded OS write. Partial suffix remains queued.
    pub fn flush_writable(&mut self) -> Result<usize, TcpClientHostIoError> {
        if self.queued.is_empty() { return Ok(0); }
        let (first, second) = self.queued.as_slices();
        let bytes = if first.is_empty() { second } else { first };
        let written = match self.stream.write(bytes) {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock
                || error.kind() == io::ErrorKind::Interrupted => return Ok(0),
            Err(error) => return Err(TcpClientHostIoError::Io(error.to_string())),
        };
        self.queued.drain(..written);
        self.queued_bytes = self.queued_bytes.saturating_sub(written);
        Ok(written)
    }

    pub fn set_write_queue_limit(&mut self, maximum: usize) {
        self.maximum_queued_write_bytes = maximum;
    }
}

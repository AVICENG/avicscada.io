//! Host-owned bounded socket adapter for Niagara Modbus TCP clients.
//!
//! The Host supplies an already-connected nonblocking TCP stream. This adapter
//! owns bounded RX/TX pumping and partial writes; TcpClientStationRuntime owns
//! MBAP framing, transaction correlation, poll assembly, point fan-out and
//! Station command completion. Connect/reconnect policy remains Host-owned.
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
};

pub const DEFAULT_TCP_CLIENT_READ_CHUNK_BYTES: usize = 4096;
pub const DEFAULT_TCP_CLIENT_TX_QUEUE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpClientHostIoError {
    Io(String),
    WriteQueueLimit { maximum: usize, attempted: usize },
    Station(crate::tcp_client_sessions::TcpClientStationError),
}
impl From<crate::tcp_client_sessions::TcpClientStationError> for TcpClientHostIoError {
    fn from(value: crate::tcp_client_sessions::TcpClientStationError) -> Self {
        Self::Station(value)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TcpClientHostPumpReport {
    pub received_bytes: usize,
    pub completed_responses: usize,
    pub timed_out_spans: usize,
    pub written_bytes: usize,
    pub pending_transmit_bytes: usize,
    pub disconnected: bool,
}

/// One connected client socket and one bounded outbound queue.
#[derive(Debug)]
pub struct TcpClientHostAdapter<S> {
    stream: S,
    transmit: VecDeque<u8>,
    maximum_queued_bytes: usize,
    read_chunk_bytes: usize,
}

impl TcpClientHostAdapter<TcpStream> {
    /// Wrap a socket after the Host has connected it and set nonblocking mode.
    pub fn from_connected_stream(stream: TcpStream) -> Result<Self, TcpClientHostIoError> {
        stream.set_nonblocking(true)
            .map_err(|error| TcpClientHostIoError::Io(error.to_string()))?;
        Ok(Self::new(stream))
    }

    pub fn peer_addr(&self) -> Result<SocketAddr, TcpClientHostIoError> {
        self.stream.peer_addr().map_err(|error| TcpClientHostIoError::Io(error.to_string()))
    }
}

impl<S: Read + Write> TcpClientHostAdapter<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            transmit: VecDeque::new(),
            maximum_queued_bytes: DEFAULT_TCP_CLIENT_TX_QUEUE_BYTES,
            read_chunk_bytes: DEFAULT_TCP_CLIENT_READ_CHUNK_BYTES,
        }
    }

    pub fn with_limits(stream: S, read_chunk_bytes: usize, maximum_queued_bytes: usize) -> Self {
        Self {
            stream,
            transmit: VecDeque::new(),
            maximum_queued_bytes,
            read_chunk_bytes: read_chunk_bytes.max(1),
        }
    }

    pub fn stream(&self) -> &S { &self.stream }
    pub fn stream_mut(&mut self) -> &mut S { &mut self.stream }
    pub fn into_inner(self) -> S { self.stream }
    pub fn pending_transmit_bytes(&self) -> usize { self.transmit.len() }

    /// Queue one or more complete MBAP ADUs in Station order.
    pub fn enqueue_frame(&mut self, frame: &[u8]) -> Result<(), TcpClientHostIoError> {
        let attempted = self.transmit.len().saturating_add(frame.len());
        if attempted > self.maximum_queued_bytes {
            return Err(TcpClientHostIoError::WriteQueueLimit {
                maximum: self.maximum_queued_bytes,
                attempted,
            });
        }
        self.transmit.extend(frame.iter().copied());
        Ok(())
    }

    fn read_ready(&mut self) -> Result<Option<Vec<u8>>, TcpClientHostIoError> {
        let mut bytes = vec![0; self.read_chunk_bytes];
        match self.stream.read(&mut bytes) {
            Ok(0) => Ok(None),
            Ok(count) => {
                bytes.truncate(count);
                Ok(Some(bytes))
            }
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {
                Ok(Some(Vec::new()))
            }
            Err(error) => Err(TcpClientHostIoError::Io(error.to_string())),
        }
    }

    /// Flush at most one bounded OS write. A partial write retains its suffix.
    pub fn flush_writable(&mut self) -> Result<usize, TcpClientHostIoError> {
        let (first, second) = self.transmit.as_slices();
        let bytes = if first.is_empty() { second } else { first };
        if bytes.is_empty() { return Ok(0); }
        let written = match self.stream.write(bytes) {
            Ok(count) => count,
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => return Ok(0),
            Err(error) => return Err(TcpClientHostIoError::Io(error.to_string())),
        };
        self.transmit.drain(..written);
        Ok(written)
    }

    /// Pump one read, timeout pass and one write through the Station runtime.
    /// EOF/error retires the Station connection and discards stale queued ADUs.
    pub fn pump_station(
        &mut self,
        station: &mut crate::tcp_client_sessions::TcpClientStationRuntime,
        now_ms: u64,
        request_timeout_ms: u64,
    ) -> Result<TcpClientHostPumpReport, TcpClientHostIoError> {
        let mut report = TcpClientHostPumpReport::default();
        let incoming = match self.read_ready() {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                station.disconnected();
                self.transmit.clear();
                report.disconnected = true;
                report.pending_transmit_bytes = 0;
                return Ok(report);
            }
            Err(error) => {
                station.disconnected();
                self.transmit.clear();
                return Err(error);
            }
        };
        report.received_bytes = incoming.len();
        if !incoming.is_empty() {
            match station.receive(&incoming) {
                Ok(count) => report.completed_responses = count,
                Err(error) => {
                    self.transmit.clear();
                    return Err(TcpClientHostIoError::Station(error));
                }
            }
        }
        report.timed_out_spans = station.expire_timeouts(now_ms, request_timeout_ms)?.len();
        match self.flush_writable() {
            Ok(count) => report.written_bytes = count,
            Err(error) => {
                station.disconnected();
                self.transmit.clear();
                return Err(error);
            }
        }
        report.pending_transmit_bytes = self.transmit.len();
        Ok(report)
    }

    /// Explicit Host teardown; it does not attempt to reconnect or reopen.
    pub fn disconnect(&mut self, station: &mut crate::tcp_client_sessions::TcpClientStationRuntime) {
        self.transmit.clear();
        station.disconnected();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Debug, Default)]
    struct FakeTcpStream {
        incoming: VecDeque<u8>,
        outgoing: Vec<u8>,
        maximum_write: usize,
        eof: bool,
    }
    impl Read for FakeTcpStream {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.incoming.is_empty() {
                return if self.eof { Ok(0) } else { Err(io::ErrorKind::WouldBlock.into()) };
            }
            let count = buffer.len().min(self.incoming.len());
            for slot in buffer.iter_mut().take(count) {
                *slot = self.incoming.pop_front().expect("bounded by available bytes");
            }
            Ok(count)
        }
    }
    impl Write for FakeTcpStream {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let count = if self.maximum_write == 0 { bytes.len() } else { bytes.len().min(self.maximum_write) };
            self.outgoing.extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }

    #[test]
    fn partial_tcp_writes_keep_mbap_adu_order() {
        let stream = FakeTcpStream { maximum_write: 3, ..FakeTcpStream::default() };
        let mut host = TcpClientHostAdapter::with_limits(stream, 32, 32);
        host.enqueue_frame(&[0, 1, 0, 0, 0, 2, 1, 3]).unwrap();
        assert_eq!(host.flush_writable().unwrap(), 3);
        assert_eq!(host.pending_transmit_bytes(), 5);
        assert_eq!(host.flush_writable().unwrap(), 3);
        assert_eq!(host.flush_writable().unwrap(), 2);
        assert_eq!(host.stream().outgoing, vec![0, 1, 0, 0, 0, 2, 1, 3]);
    }

    #[test]
    fn queue_limit_rejects_whole_adu_without_mutating_queue() {
        let mut host = TcpClientHostAdapter::with_limits(FakeTcpStream::default(), 16, 4);
        host.enqueue_frame(&[0, 1, 2]).unwrap();
        assert_eq!(
            host.enqueue_frame(&[3, 4, 5]),
            Err(TcpClientHostIoError::WriteQueueLimit { maximum: 4, attempted: 6 })
        );
        assert_eq!(host.pending_transmit_bytes(), 3);
    }

    #[test]
    fn read_is_bounded_to_configured_chunk_size() {
        let stream = FakeTcpStream {
            incoming: VecDeque::from(vec![1, 2, 3, 4, 5]),
            ..FakeTcpStream::default()
        };
        let mut host = TcpClientHostAdapter::with_limits(stream, 3, 16);
        assert_eq!(host.read_ready().unwrap(), Some(vec![1, 2, 3]));
        assert_eq!(host.read_ready().unwrap(), Some(vec![4, 5]));
    }

    #[test]
    fn eof_is_reported_as_disconnect_and_clears_queued_bytes() {
        let stream = FakeTcpStream { eof: true, ..FakeTcpStream::default() };
        let mut host = TcpClientHostAdapter::new(stream);
        host.enqueue_frame(&[1, 2, 3]).unwrap();
        assert_eq!(host.read_ready().unwrap(), None);
        assert_eq!(host.pending_transmit_bytes(), 3);
    }
}

//! Host-owned bounded UART adapter for Niagara Modbus RTU/ASCII.
//!
//! The adapter owns the opened serial handle and byte queues. Station remains
//! authoritative for RTU/ASCII framing, half-duplex timing, PollGroup state,
//! Unit-ID routing and command admission. A platform serial handle only needs
//! to implement std::io::Read + std::io::Write (for example, a configured
//! Windows COM or POSIX tty handle); this crate owns no parallel serial stack.
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
};

pub const DEFAULT_SERIAL_READ_CHUNK_BYTES: usize = 512;
pub const DEFAULT_SERIAL_TX_QUEUE_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialHostAdapterError {
    Io(String),
    WriteQueueLimit { maximum: usize, attempted: usize },
    Client(crate::serial_client_sessions::SerialClientStationError),
    Server(crate::serial_server_runtime::SerialServerStationError),
}
impl From<crate::serial_client_sessions::SerialClientStationError> for SerialHostAdapterError {
    fn from(value: crate::serial_client_sessions::SerialClientStationError) -> Self {
        Self::Client(value)
    }
}
impl From<crate::serial_server_runtime::SerialServerStationError> for SerialHostAdapterError {
    fn from(value: crate::serial_server_runtime::SerialServerStationError) -> Self {
        Self::Server(value)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SerialHostPumpReport {
    pub received_bytes: usize,
    pub queued_frames: usize,
    pub queued_bytes: usize,
    pub written_bytes: usize,
    pub timed_out_requests: usize,
    pub pending_transmit_bytes: usize,
}

/// One physical serial port, one bounded transmit queue, and one Station pump.
/// Do not share an instance between protocols or between two physical ports.
#[derive(Debug)]
pub struct SerialHostAdapter<P> {
    port: P,
    transmit: VecDeque<u8>,
    maximum_queued_bytes: usize,
    read_chunk_bytes: usize,
}

impl<P: Read + Write> SerialHostAdapter<P> {
    pub fn new(port: P) -> Self {
        Self {
            port,
            transmit: VecDeque::new(),
            maximum_queued_bytes: DEFAULT_SERIAL_TX_QUEUE_BYTES,
            read_chunk_bytes: DEFAULT_SERIAL_READ_CHUNK_BYTES,
        }
    }

    pub fn with_limits(
        port: P,
        read_chunk_bytes: usize,
        maximum_queued_bytes: usize,
    ) -> Self {
        Self {
            port,
            transmit: VecDeque::new(),
            maximum_queued_bytes,
            read_chunk_bytes: read_chunk_bytes.max(1),
        }
    }

    pub fn port(&self) -> &P { &self.port }
    pub fn port_mut(&mut self) -> &mut P { &mut self.port }
    pub fn into_inner(self) -> P { self.port }
    pub fn pending_transmit_bytes(&self) -> usize { self.transmit.len() }

    /// Install a newly opened physical UART handle after Station reports
    /// PortReopenRequired. Bytes queued for the previous COM/TTY are discarded
    /// so they can never leak onto the newly configured physical bus.
    /// The caller owns opening/configuring the replacement handle.
    pub fn replace_port(&mut self, port: P) -> usize {
        let dropped_transmit_bytes = self.transmit.len();
        self.transmit.clear();
        self.port = port;
        dropped_transmit_bytes
    }

    /// Queue a complete RTU/ASCII frame. Partial OS writes are retained in
    /// order and retried by the next Host pump; queue growth is bounded.
    pub fn enqueue_frame(&mut self, frame: &[u8]) -> Result<(), SerialHostAdapterError> {
        let attempted = self.transmit.len().saturating_add(frame.len());
        if attempted > self.maximum_queued_bytes {
            return Err(SerialHostAdapterError::WriteQueueLimit {
                maximum: self.maximum_queued_bytes,
                attempted,
            });
        }
        self.transmit.extend(frame.iter().copied());
        Ok(())
    }

    fn read_ready(&mut self) -> Result<Vec<u8>, SerialHostAdapterError> {
        let mut bytes = vec![0; self.read_chunk_bytes];
        match self.port.read(&mut bytes) {
            Ok(0) => Ok(Vec::new()),
            Ok(count) => {
                bytes.truncate(count);
                Ok(bytes)
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(Vec::new())
            }
            Err(error) => Err(SerialHostAdapterError::Io(error.to_string())),
        }
    }

    /// Attempt one bounded OS write. WouldBlock/timeout is normal; the
    /// unwritten suffix remains at the head of the queue.
    pub fn flush_writable(&mut self) -> Result<usize, SerialHostAdapterError> {
        let (first, second) = self.transmit.as_slices();
        let chunk = if first.is_empty() { second } else { first };
        if chunk.is_empty() { return Ok(0); }
        let written = match self.port.write(chunk) {
            Ok(count) => count,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                ) =>
            {
                return Ok(0);
            }
            Err(error) => return Err(SerialHostAdapterError::Io(error.to_string())),
        };
        self.transmit.drain(..written);
        Ok(written)
    }

    /// Drive the Niagara async serial client. The first request is queued by
    /// Station (queue_poll_group/queue_write/queue_ping) and passed to
    /// enqueue_frame. Further split PollGroup chunks are released only after
    /// Station's minRxFrameEnd/interMessageDelay gates allow another TX.
    pub fn pump_client(
        &mut self,
        station: &mut crate::serial_client_sessions::AsyncSerialClientStationRuntime,
        now_ms: u64,
        request_timeout_ms: u64,
    ) -> Result<SerialHostPumpReport, SerialHostAdapterError> {
        let mut report = SerialHostPumpReport::default();
        let incoming = self.read_ready()?;
        report.received_bytes = incoming.len();
        for byte in incoming {
            if let Some(frame) = station.receive_byte(byte, now_ms)? {
                self.enqueue_frame(&frame)?;
                report.queued_frames = report.queued_frames.saturating_add(1);
                report.queued_bytes = report.queued_bytes.saturating_add(frame.len());
            }
        }

        station.on_idle(now_ms);
        if let Some(frame) = station.schedule_next_poll_chunk(now_ms)? {
            self.enqueue_frame(&frame)?;
            report.queued_frames = report.queued_frames.saturating_add(1);
            report.queued_bytes = report.queued_bytes.saturating_add(frame.len());
        }
        if let Some(frame) = station.schedule_due_proxy_poll(now_ms)? {
            self.enqueue_frame(&frame)?;
            report.queued_frames = report.queued_frames.saturating_add(1);
            report.queued_bytes = report.queued_bytes.saturating_add(frame.len());
        }

        if station.expire_timeout(now_ms, request_timeout_ms)? {
            report.timed_out_requests = 1;
        }

        if station.session().bus.transmit_allowed_at(now_ms) {
            report.written_bytes = self.flush_writable()?;
        }
        report.pending_transmit_bytes = self.transmit.len();
        Ok(report)
    }

    /// Apply Niagara Serial Slave properties and coordinate a physical
    /// UART reopen. The replacement handle is opened BEFORE Station commits
    /// the new settings; on open failure the old Station config, handle and
    /// queued TX bytes remain intact.
    pub fn apply_server_network_config<F>(
        &mut self,
        station: &mut crate::serial_server_runtime::SerialServerStationRuntime,
        next: crate::profiles::SerialSlaveNetworkConfig,
        open_port: F,
    ) -> Result<crate::serial_server_runtime::SerialServerNetworkChange, SerialHostAdapterError>
    where
        F: FnOnce(&crate::profiles::SerialPortConfig) -> io::Result<P>,
    {
        let port_changed = station.serial_port_config() != &next.serial_port_config;
        let replacement = if port_changed {
            Some(open_port(&next.serial_port_config)
                .map_err(|error| SerialHostAdapterError::Io(error.to_string()))?)
        } else {
            None
        };

        let change = station.apply_network_config(next)
            .map_err(|error| SerialHostAdapterError::Io(format!("serial Station config rejected: {error:?}")))?;
        if let Some(port) = replacement {
            match &change {
                crate::serial_server_runtime::SerialServerNetworkChange::PortReopenRequired { .. } => {
                    self.replace_port(port);
                }
                _ => {
                    return Err(SerialHostAdapterError::Io(
                        "Station did not report required UART reopen after port change".to_owned(),
                    ));
                }
            }
        }
        Ok(change)
    }

    /// Apply Niagara BModbusAsyncNetwork serial properties through the
    /// client Station and physical Host handle. Open the replacement UART
    /// before committing the new Station config; failed opens leave both the
    /// current config and old TX queue untouched.
    pub fn apply_client_network_config<F>(
        &mut self,
        station: &mut crate::serial_client_sessions::AsyncSerialClientStationRuntime,
        string_records: &mut crate::client_string_record::ClientStringRecordManager,
        next: crate::profiles::AsyncSerialNetworkConfig,
        open_port: F,
    ) -> Result<crate::serial_client_sessions::AsyncSerialNetworkChange, SerialHostAdapterError>
    where
        F: FnOnce(&crate::profiles::SerialPortConfig) -> io::Result<P>,
    {
        let port_changed = station.session().config.serial_port_config != next.serial_port_config;
        let replacement = if port_changed {
            Some(open_port(&next.serial_port_config)
                .map_err(|error| SerialHostAdapterError::Io(error.to_string()))?)
        } else {
            None
        };

        let change = station.apply_network_config_with_managed_client_string_records(next, string_records);
        if let Some(port) = replacement {
            if !change.port_reopen_required {
                return Err(SerialHostAdapterError::Io(
                    "Async Serial Station did not report required UART reopen after port change".to_owned(),
                ));
            }
            self.replace_port(port);
        }
        Ok(change)
    }

    /// Drive the Niagara serial slave. Completed RTU/ASCII requests enter the
    /// Station Unit-ID registry and write-admission path; replies wait for the
    /// Station quiet-window gate and are flushed without losing partial writes.
    pub fn pump_server(
        &mut self,
        station: &mut crate::serial_server_runtime::SerialServerStationRuntime,
        admission: &mut impl crate::station_bridge::StationCommandAdmission,
        now_ms: u64,
    ) -> Result<SerialHostPumpReport, SerialHostAdapterError> {
        let mut report = SerialHostPumpReport::default();
        let incoming = self.read_ready()?;
        report.received_bytes = incoming.len();
        for byte in incoming {
            if let Some(response) = station.feed_byte(byte, now_ms, admission)? {
                self.enqueue_frame(&response.frame)?;
                report.queued_frames = report.queued_frames.saturating_add(1);
                report.queued_bytes = report.queued_bytes.saturating_add(response.frame.len());
            }
        }
        if let Some(response) = station.on_idle(now_ms, admission)? {
            self.enqueue_frame(&response.frame)?;
            report.queued_frames = report.queued_frames.saturating_add(1);
            report.queued_bytes = report.queued_bytes.saturating_add(response.frame.len());
        }

        if station.can_transmit(now_ms) {
            report.written_bytes = self.flush_writable()?;
        }
        report.pending_transmit_bytes = self.transmit.len();
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Debug, Default)]
    struct FakeSerialPort {
        incoming: VecDeque<u8>,
        outgoing: Vec<u8>,
        maximum_write: usize,
    }
    impl Read for FakeSerialPort {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.incoming.is_empty() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let count = buffer.len().min(self.incoming.len());
            for slot in buffer.iter_mut().take(count) {
                *slot = self.incoming.pop_front().expect("count was bounded");
            }
            Ok(count)
        }
    }
    impl Write for FakeSerialPort {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let count = if self.maximum_write == 0 {
                bytes.len()
            } else {
                bytes.len().min(self.maximum_write)
            };
            self.outgoing.extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }

    #[test]
    fn partial_uart_writes_preserve_frame_order() {
        let port = FakeSerialPort { maximum_write: 2, ..FakeSerialPort::default() };
        let mut host = SerialHostAdapter::new(port);
        host.enqueue_frame(&[1, 2, 3, 4, 5]).unwrap();

        assert_eq!(host.flush_writable().unwrap(), 2);
        assert_eq!(host.pending_transmit_bytes(), 3);
        assert_eq!(host.flush_writable().unwrap(), 2);
        assert_eq!(host.flush_writable().unwrap(), 1);
        assert_eq!(host.pending_transmit_bytes(), 0);
        assert_eq!(host.port().outgoing, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn transmit_queue_is_bounded_before_mutation() {
        let port = FakeSerialPort::default();
        let mut host = SerialHostAdapter::with_limits(port, 16, 4);
        host.enqueue_frame(&[1, 2, 3]).unwrap();
        assert_eq!(
            host.enqueue_frame(&[4, 5]),
            Err(SerialHostAdapterError::WriteQueueLimit { maximum: 4, attempted: 5 })
        );
        assert_eq!(host.pending_transmit_bytes(), 3);
    }

    #[test]
    fn replacing_uart_handle_discards_old_port_transmit_queue() {
        let old_port = FakeSerialPort::default();
        let new_port = FakeSerialPort::default();
        let mut host = SerialHostAdapter::new(old_port);
        host.enqueue_frame(&[1, 2, 3, 4]).unwrap();

        assert_eq!(host.replace_port(new_port), 4);
        assert_eq!(host.pending_transmit_bytes(), 0);
        assert_eq!(host.flush_writable().unwrap(), 0);
        assert!(host.port().outgoing.is_empty());
    }

    #[test]
    fn reads_are_bounded_by_host_chunk_size() {
        let port = FakeSerialPort {
            incoming: VecDeque::from(vec![1, 2, 3, 4, 5]),
            ..FakeSerialPort::default()
        };
        let mut host = SerialHostAdapter::with_limits(port, 3, 16);
        assert_eq!(host.read_ready().unwrap(), vec![1, 2, 3]);
        assert_eq!(host.read_ready().unwrap(), vec![4, 5]);
    }

    struct AllowStationCommands;
    impl crate::station_bridge::StationCommandAdmission for AllowStationCommands {
        fn admit_and_execute(&mut self, _station_point_id: u64, _value: &[u8]) -> Result<(), String> {
            Ok(())
        }
    }

    fn empty_serial_slave_station() -> crate::serial_server_runtime::SerialServerStationRuntime {
        crate::serial_server_runtime::SerialServerStationRuntime::new(
            crate::profiles::SerialSlaveNetworkConfig::default(),
            crate::server_units::ServerUnitRegistry::default(),
        ).unwrap()
    }

    fn empty_async_serial_client_station() -> crate::serial_client_sessions::AsyncSerialClientStationRuntime {
        crate::serial_client_sessions::AsyncSerialClientStationRuntime::new(
            crate::profiles::AsyncSerialNetworkConfig::default(),
            1,
            1,
            3,
            crate::station_bridge::StationModbusBridge::new(&[]).unwrap(),
        )
    }

    #[test]
    fn host_reopens_async_client_uart_before_committing_niagara_network_properties() {
        let mut station = empty_async_serial_client_station();
        let mut host = SerialHostAdapter::new(FakeSerialPort::default());
        host.enqueue_frame(&[1, 2, 3]).unwrap();
        let mut string_records = crate::client_string_record::ClientStringRecordManager::default();
        let mut next = crate::profiles::AsyncSerialNetworkConfig::default();
        next.serial_port_config.properties.insert("port".to_owned(), "COM9".to_owned());
        let mut opened_with = None;

        let change = host.apply_client_network_config(
            &mut station,
            &mut string_records,
            next.clone(),
            |config| {
                opened_with = Some(config.clone());
                Ok(FakeSerialPort::default())
            },
        ).unwrap();

        assert_eq!(opened_with, Some(next.serial_port_config.clone()));
        assert!(change.port_reopen_required);
        assert!(change.receiver_reset);
        assert_eq!(station.session().config.serial_port_config, next.serial_port_config);
        assert_eq!(host.pending_transmit_bytes(), 0);
        assert!(host.port().outgoing.is_empty());
    }

    #[test]
    fn failed_async_client_uart_reopen_preserves_station_and_old_tx_queue() {
        let mut station = empty_async_serial_client_station();
        let original = station.session().config.serial_port_config.clone();
        let mut host = SerialHostAdapter::new(FakeSerialPort::default());
        host.enqueue_frame(&[9, 8, 7]).unwrap();
        let mut string_records = crate::client_string_record::ClientStringRecordManager::default();
        let mut next = crate::profiles::AsyncSerialNetworkConfig::default();
        next.serial_port_config.properties.insert("port".to_owned(), "COM10".to_owned());

        let result = host.apply_client_network_config(
            &mut station,
            &mut string_records,
            next,
            |_config| Err(io::Error::new(io::ErrorKind::NotFound, "COM port unavailable")),
        );

        assert!(matches!(result, Err(SerialHostAdapterError::Io(_))));
        assert_eq!(station.session().config.serial_port_config, original);
        assert_eq!(host.pending_transmit_bytes(), 3);
    }

    #[test]
    fn host_reopens_uart_before_committing_niagara_port_properties() {
        let mut station = empty_serial_slave_station();
        let old_port = FakeSerialPort::default();
        let mut host = SerialHostAdapter::new(old_port);
        host.enqueue_frame(&[1, 2, 3]).unwrap();

        let mut next = crate::profiles::SerialSlaveNetworkConfig::default();
        next.serial_port_config.properties.insert("port".to_owned(), "COM7".to_owned());
        let mut opened_with = None;
        let change = host.apply_server_network_config(
            &mut station,
            next.clone(),
            |config| {
                opened_with = Some(config.clone());
                Ok(FakeSerialPort::default())
            },
        ).unwrap();

        assert_eq!(opened_with, Some(next.serial_port_config.clone()));
        assert!(matches!(
            change,
            crate::serial_server_runtime::SerialServerNetworkChange::PortReopenRequired { .. }
        ));
        assert_eq!(station.serial_port_config(), &next.serial_port_config);
        assert_eq!(host.pending_transmit_bytes(), 0);
        assert!(host.port().outgoing.is_empty());
    }

    #[test]
    fn failed_uart_reopen_keeps_old_station_config_and_transmit_queue() {
        let mut station = empty_serial_slave_station();
        let original = station.serial_port_config().clone();
        let mut host = SerialHostAdapter::new(FakeSerialPort::default());
        host.enqueue_frame(&[9, 8, 7]).unwrap();

        let mut next = crate::profiles::SerialSlaveNetworkConfig::default();
        next.serial_port_config.properties.insert("port".to_owned(), "COM8".to_owned());
        let result = host.apply_server_network_config(
            &mut station,
            next,
            |_config| Err(io::Error::new(io::ErrorKind::NotFound, "COM port unavailable")),
        );

        assert!(matches!(result, Err(SerialHostAdapterError::Io(_))));
        assert_eq!(station.serial_port_config(), &original);
        assert_eq!(host.pending_transmit_bytes(), 3);
    }

    #[test]
    fn rtu_server_host_pump_dispatches_through_station_unit_registry() {
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let device = crate::server_units::ServerUnitDevice::from_config(
            crate::profiles::ServerDeviceConfig::default(),
            bridge,
            true,
            None,
        ).unwrap();
        let mut registry = crate::server_units::ServerUnitRegistry::default();
        registry.register(device).unwrap();
        let mut station = crate::serial_server_runtime::SerialServerStationRuntime::new(
            crate::profiles::SerialSlaveNetworkConfig::default(),
            registry,
        ).unwrap();

        let request = crate::protocol::ReadRequest::new(1, 3, 0, 1).encode_rtu();
        let port = FakeSerialPort {
            incoming: VecDeque::from(request),
            ..FakeSerialPort::default()
        };
        let mut host = SerialHostAdapter::new(port);
        let mut admission = AllowStationCommands;

        let receive = host.pump_server(&mut station, &mut admission, 100).unwrap();
        assert_eq!(receive.received_bytes, 8);
        assert_eq!(receive.queued_frames, 0);

        let response = host.pump_server(&mut station, &mut admission, 151).unwrap();
        assert_eq!(response.queued_frames, 1);
        assert_eq!(response.written_bytes, 7);
        assert_eq!(host.port().outgoing.len(), 7);
        assert_eq!(host.port().outgoing[0], 1);
        assert_eq!(host.port().outgoing[1], 3);
        assert_eq!(host.port().outgoing[2], 2);
        assert!(crate::protocol::verify_crc(&host.port().outgoing));
    }
}

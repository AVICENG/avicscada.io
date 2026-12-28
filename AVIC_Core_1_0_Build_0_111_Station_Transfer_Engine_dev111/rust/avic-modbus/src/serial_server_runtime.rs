//! Niagara Modbus serial server request/response path.
//! Physical UART ownership stays in the Station serial-port adapter; this
//! module owns RTU/ASCII framing, integrity checks and shared dispatch.
use crate::protocol::{calc_lrc, decode_ascii_frame, niagara_crc_value, verify_crc, TransportMode};
use crate::server::ServerDeviceMemory;
use crate::server_dispatch::{dispatch_server_request, ServerDispatchResult};
use crate::station_bridge::{StationCommandAdmission, StationModbusBridge};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialServerError {
    UnsupportedMode,
    InvalidFrame,
    ResponseTooLarge(usize),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialServerResponse {
    pub unit_id: u8,
    pub function_code: u8,
    pub result: ServerDispatchResult,
    pub frame: Vec<u8>,
}

fn encode_ascii(payload: &[u8]) -> Vec<u8> {
    let mut bytes = payload.to_vec();
    bytes.push(calc_lrc(&bytes));
    let mut frame = Vec::with_capacity(1 + bytes.len() * 2 + 2);
    frame.push(b':');
    for byte in bytes {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        frame.push(HEX[(byte >> 4) as usize]);
        frame.push(HEX[(byte & 0x0f) as usize]);
    }
    frame.extend_from_slice(b"\r\n");
    frame
}

/// Multi-device serial slave path. Unit ID selects a single configured
/// Niagara slave device; unknown or disabled addresses produce no response.
pub fn dispatch_serial_server_frame_for_units(
    mode: TransportMode,
    frame: &[u8],
    registry: &mut crate::server_units::ServerUnitRegistry,
    admission: &mut impl StationCommandAdmission,
) -> Result<Option<SerialServerResponse>, SerialServerError> {
    let payload = match mode {
        TransportMode::Rtu => {
            if frame.len() < 4 || !verify_crc(frame) { return Err(SerialServerError::InvalidFrame); }
            frame[..frame.len()-2].to_vec()
        }
        TransportMode::Ascii => decode_ascii_frame(frame).map_err(|_| SerialServerError::InvalidFrame)?,
        TransportMode::Tcp => return Err(SerialServerError::UnsupportedMode),
    };
    if payload.len() < 2 { return Err(SerialServerError::InvalidFrame); }
    let unit_id = payload[0];
    let function_code = payload[1];
    let Some(device) = registry.get_mut(unit_id) else { return Ok(None); };
    let Some(result) = crate::server_dispatch::dispatch_server_request_for_unit(
        &payload, device, admission,
    ) else { return Ok(None); };
    let response_payload = result.encode_payload(unit_id);
    let response_frame = match mode {
        TransportMode::Rtu => {
            let crc = niagara_crc_value(&response_payload);
            let mut out = response_payload;
            out.push((crc >> 8) as u8);
            out.push(crc as u8);
            out
        }
        TransportMode::Ascii => encode_ascii(&response_payload),
        TransportMode::Tcp => unreachable!(),
    };
    if response_frame.len() > 1024 { return Err(SerialServerError::ResponseTooLarge(response_frame.len())); }
    registry.record_request(unit_id);
    Ok(Some(SerialServerResponse { unit_id, function_code, result, frame: response_frame }))
}

/// Process exactly one complete RTU or ASCII frame. RTU CRC / ASCII LRC are
/// validated before Station dispatch; replies preserve the request Unit ID.
pub fn dispatch_serial_server_frame(
    mode: TransportMode,
    frame: &[u8],
    memory: &mut ServerDeviceMemory,
    bridge: &StationModbusBridge,
    admission: &mut impl StationCommandAdmission,
) -> Result<SerialServerResponse, SerialServerError> {
    let payload = match mode {
        TransportMode::Rtu => {
            if frame.len() < 4 || !verify_crc(frame) { return Err(SerialServerError::InvalidFrame); }
            frame[..frame.len()-2].to_vec()
        }
        TransportMode::Ascii => decode_ascii_frame(frame).map_err(|_| SerialServerError::InvalidFrame)?,
        TransportMode::Tcp => return Err(SerialServerError::UnsupportedMode),
    };
    if payload.len() < 2 { return Err(SerialServerError::InvalidFrame); }
    let unit_id = payload[0];
    let function_code = payload[1];
    let result = dispatch_server_request(&payload, memory, bridge, admission);
    let response_payload = result.encode_payload(unit_id);
    let response_frame = match mode {
        TransportMode::Rtu => {
            let crc = niagara_crc_value(&response_payload);
            let mut out = response_payload;
            out.push((crc >> 8) as u8);
            out.push(crc as u8);
            out
        }
        TransportMode::Ascii => encode_ascii(&response_payload),
        TransportMode::Tcp => unreachable!(),
    };
    if response_frame.len() > 1024 { return Err(SerialServerError::ResponseTooLarge(response_frame.len())); }
    Ok(SerialServerResponse { unit_id, function_code, result, frame: response_frame })
}


/// Station facade joining Niagara's existing serial stream/framer with
/// the shared multi-Unit-ID server dispatcher. There is one receive/framing
/// implementation (SerialServerStream) for both standalone and Station use.
/// Result of Niagara BModbusAsyncNetwork/BModbusSerialSlaveNetwork
/// changed() handling for the Station-owned serial server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialServerNetworkChange {
    Unchanged,
    ReceiverReset {
        dropped_partial_bytes: usize,
        previous_mode: crate::profiles::ModbusDataMode,
        new_mode: crate::profiles::ModbusDataMode,
    },
    /// The Station config is updated, but the Host must reopen the physical
    /// UART with the requested port properties before pumping more bytes.
    PortReopenRequired {
        previous: crate::profiles::SerialPortConfig,
        requested: crate::profiles::SerialPortConfig,
        receiver_reset: bool,
        dropped_partial_bytes: usize,
        previous_mode: crate::profiles::ModbusDataMode,
        new_mode: crate::profiles::ModbusDataMode,
    },
}

pub struct SerialServerStationRuntime {
    config: crate::profiles::SerialSlaveNetworkConfig,
    devices: crate::server_units::ServerUnitRegistry,
    stream: crate::serial_server_stream::SerialServerStream,
    diagnostics: crate::diagnostics::NetworkCommunicationCounters,
}
impl SerialServerStationRuntime {
    pub fn new(
        config: crate::profiles::SerialSlaveNetworkConfig,
        devices: crate::server_units::ServerUnitRegistry,
    ) -> Result<Self, crate::serial_server_stream::SerialStreamError> {
        let mode = match config.data_mode {
            crate::profiles::ModbusDataMode::Rtu => TransportMode::Rtu,
            crate::profiles::ModbusDataMode::Ascii => TransportMode::Ascii,
        };
        let stream = crate::serial_server_stream::SerialServerStream::new(
            crate::serial_server_stream::SerialServerStreamConfig {
                mode,
                max_inter_character_delay_ms: u64::from(config.max_rx_inter_character_delay_ms),
                inter_message_delay_ms: u64::from(config.inter_message_delay_ms),
                maximum_frame_bytes: 260,
                rx_priority: config.rx_priority,
            },
        )?;
        Ok(Self { config, devices, stream, diagnostics: crate::diagnostics::NetworkCommunicationCounters::default() })
    }

    /// Apply an edited Niagara network property set without replacing child
    /// devices or their Station register images. A framing/timing change
    /// retires only the in-progress receive frame; data-order changes are
    /// propagated to every child proxy bridge immediately.
    pub fn apply_network_config(
        &mut self,
        next: crate::profiles::SerialSlaveNetworkConfig,
    ) -> Result<SerialServerNetworkChange, crate::serial_server_stream::SerialStreamError> {
        let previous_mode = self.config.data_mode;
        let previous_port_config = self.config.serial_port_config.clone();
        let port_config_changed = previous_port_config != next.serial_port_config;
        let framing_changed = previous_mode != next.data_mode
            || self.config.inter_message_delay_ms != next.inter_message_delay_ms
            || self.config.max_rx_inter_character_delay_ms != next.max_rx_inter_character_delay_ms
            || self.config.sniffer_mode != next.sniffer_mode;
        let dropped_partial_bytes = if framing_changed { self.stream.buffered_len() } else { 0 };

        if self.config.data_order != next.data_order {
            self.devices.apply_network_data_order(&next.data_order);
        }

        if framing_changed {
            let mode = match next.data_mode {
                crate::profiles::ModbusDataMode::Rtu => TransportMode::Rtu,
                crate::profiles::ModbusDataMode::Ascii => TransportMode::Ascii,
            };
            self.stream = crate::serial_server_stream::SerialServerStream::new(
                crate::serial_server_stream::SerialServerStreamConfig {
                    mode,
                    max_inter_character_delay_ms: u64::from(next.max_rx_inter_character_delay_ms),
                    inter_message_delay_ms: u64::from(next.inter_message_delay_ms),
                    maximum_frame_bytes: 260,
                    rx_priority: next.rx_priority,
                },
            )?;
        }
        if !framing_changed && self.config.rx_priority != next.rx_priority {
            self.stream.set_rx_priority(next.rx_priority);
        }
        self.config = next.clone();
        if port_config_changed {
            Ok(SerialServerNetworkChange::PortReopenRequired {
                previous: previous_port_config,
                requested: next.serial_port_config.clone(),
                receiver_reset: framing_changed,
                dropped_partial_bytes,
                previous_mode,
                new_mode: next.data_mode,
            })
        } else if framing_changed {
            Ok(SerialServerNetworkChange::ReceiverReset {
                dropped_partial_bytes,
                previous_mode,
                new_mode: next.data_mode,
            })
        } else {
            Ok(SerialServerNetworkChange::Unchanged)
        }
    }

    /// Niagara BModbusDevice spy snapshot, keyed by configured Unit ID.
    pub fn device_spy_snapshot(&self, unit_id: u8) -> Option<crate::diagnostics::DeviceSpySnapshot> {
        self.devices.device_spy_snapshot(unit_id)
    }

    pub fn all_device_spy_snapshots(&self) -> Vec<(u8, crate::diagnostics::DeviceSpySnapshot)> {
        self.devices.all_device_spy_snapshots()
    }

    pub fn device_registry(&self) -> &crate::server_units::ServerUnitRegistry {
        &self.devices
    }
    pub fn device_registry_mut(&mut self) -> &mut crate::server_units::ServerUnitRegistry {
        &mut self.devices
    }
    pub fn data_mode(&self) -> crate::profiles::ModbusDataMode { self.config.data_mode }
    /// Current physical UART settings used by the Host adapter when deciding
    /// whether a replacement handle must be opened.
    pub fn serial_port_config(&self) -> &crate::profiles::SerialPortConfig {
        &self.config.serial_port_config
    }
    pub fn buffered_bytes(&self) -> usize { self.stream.buffered_len() }
    pub fn can_transmit(&self, now_ms: u64) -> bool { self.stream.can_transmit(now_ms) }
    pub fn receiver_thread_priority(&self) -> u8 { self.stream.receiver_thread_priority() }
    pub fn diagnostics(&self) -> crate::diagnostics::NetworkCommunicationCounters { self.diagnostics }
    pub fn spy_snapshot(&self) -> crate::diagnostics::NetworkSpySnapshot { self.diagnostics.spy_snapshot() }

    pub fn feed_byte(
        &mut self,
        byte: u8,
        now_ms: u64,
        admission: &mut impl StationCommandAdmission,
    ) -> Result<Option<SerialServerResponse>, SerialServerStationError> {
        let frame = self.stream.feed_byte(byte, now_ms)?.or_else(|| self.stream.pop_ready());
        match frame {
            Some(frame) => self.dispatch_frame(&frame, admission),
            None => Ok(None),
        }
    }

    pub fn on_idle(
        &mut self,
        now_ms: u64,
        admission: &mut impl StationCommandAdmission,
    ) -> Result<Option<SerialServerResponse>, SerialServerStationError> {
        let frame = self.stream.on_idle(now_ms)?.or_else(|| self.stream.pop_ready());
        match frame {
            Some(frame) => self.dispatch_frame(&frame, admission),
            None => Ok(None),
        }
    }

    fn dispatch_frame(
        &mut self,
        frame: &[u8],
        admission: &mut impl StationCommandAdmission,
    ) -> Result<Option<SerialServerResponse>, SerialServerStationError> {
        let mode = match self.config.data_mode {
            crate::profiles::ModbusDataMode::Rtu => TransportMode::Rtu,
            crate::profiles::ModbusDataMode::Ascii => TransportMode::Ascii,
        };

        // Niagara ModbusSlaveRxDriver always validates complete frames, but
        // BModbusSlaveNetwork.snifferMode suppresses the unsolicited dispatch
        // path. It is a passive wire monitor, not a second server endpoint.
        if self.config.sniffer_mode {
            match mode {
                TransportMode::Rtu if !crate::protocol::verify_crc(frame) => {
                    self.diagnostics.record_crc_error();
                }
                TransportMode::Ascii if crate::protocol::decode_ascii_frame(frame).is_err() => {
                    self.diagnostics.record_lrc_error();
                }
                TransportMode::Rtu | TransportMode::Ascii | TransportMode::Tcp => {}
            }
            return Ok(None);
        }

        match dispatch_serial_server_frame_for_units(mode, frame, &mut self.devices, admission) {
            Ok(response) => Ok(response),
            Err(error) => {
                if matches!(error, SerialServerError::InvalidFrame) {
                    match mode {
                        TransportMode::Rtu => self.diagnostics.record_crc_error(),
                        TransportMode::Ascii => self.diagnostics.record_lrc_error(),
                        TransportMode::Tcp => {}
                    }
                }
                Err(SerialServerStationError::Server(error))
            }
        }
    }

    pub fn reset_receiver(&mut self) {
        self.stream.reset();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialServerStationError {
    Server(SerialServerError),
    Stream(crate::serial_server_stream::SerialStreamError),
}
impl From<crate::serial_server_stream::SerialStreamError> for SerialServerStationError {
    fn from(value: crate::serial_server_stream::SerialStreamError) -> Self {
        Self::Stream(value)
    }
}

#[cfg(test)]
mod network_change_tests {
    use super::*;

    struct AllowStationCommands;
    impl StationCommandAdmission for AllowStationCommands {
        fn admit_and_execute(&mut self, _station_point_id: u64, _value: &[u8]) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn niagara_serial_server_changed_resets_partial_frame_but_keeps_registry() {
        let config = crate::profiles::SerialSlaveNetworkConfig::default();
        let mut runtime = SerialServerStationRuntime::new(
            config.clone(),
            crate::server_units::ServerUnitRegistry::default(),
        ).unwrap();
        runtime.stream.feed_byte(1, 10).unwrap();
        assert_eq!(runtime.buffered_bytes(), 1);

        let mut next = config.clone();
        next.inter_message_delay_ms = 25;
        let change = runtime.apply_network_config(next.clone()).unwrap();
        assert_eq!(change, SerialServerNetworkChange::ReceiverReset {
            dropped_partial_bytes: 1,
            previous_mode: crate::profiles::ModbusDataMode::Rtu,
            new_mode: crate::profiles::ModbusDataMode::Rtu,
        });
        assert_eq!(runtime.buffered_bytes(), 0);
        assert_eq!(runtime.device_registry().all_device_spy_snapshots().len(), 0);

        assert_eq!(runtime.apply_network_config(next).unwrap(), SerialServerNetworkChange::Unchanged);
    }

    #[test]
    fn niagara_serial_server_rx_timing_and_priority_properties_are_applied() {
        let mut config = crate::profiles::SerialSlaveNetworkConfig::default();
        config.max_rx_inter_character_delay_ms = 25;
        let mut runtime = SerialServerStationRuntime::new(
            config.clone(),
            crate::server_units::ServerUnitRegistry::default(),
        ).unwrap();
        runtime.stream.feed_byte(1, 10).unwrap();

        let mut priority_only = config.clone();
        priority_only.rx_priority = true;
        assert_eq!(
            runtime.apply_network_config(priority_only.clone()).unwrap(),
            SerialServerNetworkChange::Unchanged
        );
        assert_eq!(runtime.buffered_bytes(), 1);
        assert_eq!(runtime.receiver_thread_priority(), 7);

        priority_only.max_rx_inter_character_delay_ms = 5;
        let change = runtime.apply_network_config(priority_only).unwrap();
        assert_eq!(change, SerialServerNetworkChange::ReceiverReset {
            dropped_partial_bytes: 1,
            previous_mode: crate::profiles::ModbusDataMode::Rtu,
            new_mode: crate::profiles::ModbusDataMode::Rtu,
        });
        assert_eq!(runtime.buffered_bytes(), 0);
        assert_eq!(runtime.receiver_thread_priority(), 7);
    }

    #[test]
    fn niagara_serial_server_port_property_change_requests_host_reopen() {
        let config = crate::profiles::SerialSlaveNetworkConfig::default();
        let mut runtime = SerialServerStationRuntime::new(
            config.clone(),
            crate::server_units::ServerUnitRegistry::default(),
        ).unwrap();
        runtime.stream.feed_byte(1, 10).unwrap();

        let mut next = config;
        next.serial_port_config.properties.insert("port".to_owned(), "COM4".to_owned());
        let change = runtime.apply_network_config(next.clone()).unwrap();
        assert_eq!(change, SerialServerNetworkChange::PortReopenRequired {
            previous: crate::profiles::SerialPortConfig::default(),
            requested: next.serial_port_config,
            receiver_reset: false,
            dropped_partial_bytes: 0,
            previous_mode: crate::profiles::ModbusDataMode::Rtu,
            new_mode: crate::profiles::ModbusDataMode::Rtu,
        });
        assert_eq!(runtime.buffered_bytes(), 1);
    }

    #[test]
    fn niagara_serial_slave_sniffer_validates_frames_without_dispatching_requests() {
        let mut config = crate::profiles::SerialSlaveNetworkConfig::default();
        config.sniffer_mode = true;
        let mut runtime = SerialServerStationRuntime::new(
            config,
            crate::server_units::ServerUnitRegistry::default(),
        ).unwrap();
        let mut admission = AllowStationCommands;
        let frame = crate::protocol::ReadRequest::new(1, 3, 0, 1).encode_rtu();
        for (index, byte) in frame.iter().copied().enumerate() {
            assert!(runtime.feed_byte(byte, 10 + index as u64, &mut admission).unwrap().is_none());
        }
        assert!(runtime.on_idle(100, &mut admission).unwrap().is_none());
        assert_eq!(runtime.spy_snapshot().total_crc_errors, 0);

        let mut damaged = frame;
        let last = damaged.len() - 1;
        damaged[last] ^= 0x01;
        for (index, byte) in damaged.iter().copied().enumerate() {
            assert!(runtime.feed_byte(byte, 200 + index as u64, &mut admission).unwrap().is_none());
        }
        assert!(runtime.on_idle(300, &mut admission).unwrap().is_none());
        assert_eq!(runtime.spy_snapshot().total_crc_errors, 1);
    }

    #[test]
    fn niagara_serial_slave_ascii_sniffer_validates_lrc_without_dispatching() {
        let mut config = crate::profiles::SerialSlaveNetworkConfig::default();
        config.data_mode = crate::profiles::ModbusDataMode::Ascii;
        config.sniffer_mode = true;
        let mut runtime = SerialServerStationRuntime::new(
            config,
            crate::server_units::ServerUnitRegistry::default(),
        ).unwrap();
        let mut admission = AllowStationCommands;
        let frame = crate::protocol::ReadRequest::new(1, 3, 0, 1).encode_ascii();
        for (index, byte) in frame.iter().copied().enumerate() {
            assert!(runtime.feed_byte(byte, 10 + index as u64, &mut admission).unwrap().is_none());
        }
        assert_eq!(runtime.spy_snapshot().total_lrc_errors, 0);

        let mut damaged = frame;
        let lrc_high_nibble = damaged.len() - 4;
        damaged[lrc_high_nibble] ^= 0x01;
        for (index, byte) in damaged.iter().copied().enumerate() {
            assert!(runtime.feed_byte(byte, 100 + index as u64, &mut admission).unwrap().is_none());
        }
        assert_eq!(runtime.spy_snapshot().total_lrc_errors, 1);
    }

    #[test]
    fn toggling_niagara_sniffer_mode_retires_partial_frame_before_mode_switch() {
        let mut config = crate::profiles::SerialSlaveNetworkConfig::default();
        let mut runtime = SerialServerStationRuntime::new(
            config.clone(),
            crate::server_units::ServerUnitRegistry::default(),
        ).unwrap();
        runtime.stream.feed_byte(1, 10).unwrap();
        config.sniffer_mode = true;
        assert_eq!(
            runtime.apply_network_config(config).unwrap(),
            SerialServerNetworkChange::ReceiverReset {
                dropped_partial_bytes: 1,
                previous_mode: crate::profiles::ModbusDataMode::Rtu,
                new_mode: crate::profiles::ModbusDataMode::Rtu,
            }
        );
        assert_eq!(runtime.buffered_bytes(), 0);
    }

    #[test]
    fn niagara_serial_server_data_order_only_change_does_not_reset_receiver() {
        let config = crate::profiles::SerialSlaveNetworkConfig::default();
        let mut runtime = SerialServerStationRuntime::new(
            config.clone(),
            crate::server_units::ServerUnitRegistry::default(),
        ).unwrap();
        runtime.stream.feed_byte(1, 10).unwrap();
        let mut next = config;
        next.data_order.float_byte_order = crate::profiles::DataByteOrder::Order1032;
        let change = runtime.apply_network_config(next).unwrap();
        assert_eq!(change, SerialServerNetworkChange::Unchanged);
        assert_eq!(runtime.buffered_bytes(), 1);
    }
}

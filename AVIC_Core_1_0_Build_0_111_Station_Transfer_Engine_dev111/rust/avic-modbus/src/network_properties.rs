//! Niagara Modbus network property-sheet lifecycle translated to Rust.
//!
//! The drafts model BModbusNetwork, BModbusAsyncNetwork,
//! BModbusTcpClientNetwork and BModbusTcpSlaveNetwork editable properties.
//! Runtime counters and active connection counts are preserved from the live
//! config and cannot be overwritten by an engineering property save.

use crate::profiles::{
    AsyncSerialNetworkConfig, ModbusDataOrderConfig, ModbusDataMode,
    SerialPortConfig, SerialSlaveNetworkConfig, TcpClientNetworkConfig,
    TcpSlaveNetworkConfig,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkPropertyConfig {
    AsyncSerial(AsyncSerialNetworkConfig),
    SerialSlave(SerialSlaveNetworkConfig),
    TcpClient(TcpClientNetworkConfig),
    TcpSlave(TcpSlaveNetworkConfig),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkPropertyDraft {
    AsyncSerial {
        inter_message_delay_ms: u32,
        max_rx_inter_character_delay_ms: u32,
        min_rx_frame_end_ms: u32,
        rx_priority: bool,
        serial_port_config: SerialPortConfig,
        data_mode: ModbusDataMode,
        sniffer_mode: bool,
        rtu_sniffer_mode_buffer_size: u32,
        data_order: ModbusDataOrderConfig,
    },
    SerialSlave {
        inter_message_delay_ms: u32,
        max_rx_inter_character_delay_ms: u32,
        rx_priority: bool,
        serial_port_config: SerialPortConfig,
        data_mode: ModbusDataMode,
        sniffer_mode: bool,
        data_order: ModbusDataOrderConfig,
    },
    TcpClient {
        socket_option_timeout_ms: u64,
        max_fails_until_device_down: u32,
        use_preset_multiple_register: bool,
        use_force_multiple_coil: bool,
        data_order: ModbusDataOrderConfig,
    },
    TcpSlave {
        port: u16,
        socket_timeout_ms: u32,
        maximum_connections: u16,
        data_order: ModbusDataOrderConfig,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkPropertyError {
    WrongDraftForConfig,
    InvalidTcpPort(u16),
    ZeroSocketTimeout,
    ZeroMaximumConnections,
    ZeroSnifferBuffer,
    ZeroDeviceDownThreshold,
}

impl NetworkPropertyDraft {
    /// Niagara getProperty()/editor load path.
    pub fn load(config: &NetworkPropertyConfig) -> Self {
        match config {
            NetworkPropertyConfig::AsyncSerial(c) => Self::AsyncSerial {
                inter_message_delay_ms: c.inter_message_delay_ms,
                max_rx_inter_character_delay_ms: c.max_rx_inter_character_delay_ms,
                min_rx_frame_end_ms: c.min_rx_frame_end_ms,
                rx_priority: c.rx_priority,
                serial_port_config: c.serial_port_config.clone(),
                data_mode: c.data_mode,
                sniffer_mode: c.sniffer_mode,
                rtu_sniffer_mode_buffer_size: c.rtu_sniffer_mode_buffer_size,
                data_order: c.data_order,
            },
            NetworkPropertyConfig::SerialSlave(c) => Self::SerialSlave {
                inter_message_delay_ms: c.inter_message_delay_ms,
                max_rx_inter_character_delay_ms: c.max_rx_inter_character_delay_ms,
                rx_priority: c.rx_priority,
                serial_port_config: c.serial_port_config.clone(),
                data_mode: c.data_mode,
                sniffer_mode: c.sniffer_mode,
                data_order: c.data_order,
            },
            NetworkPropertyConfig::TcpClient(c) => Self::TcpClient {
                socket_option_timeout_ms: c.socket_option_timeout_ms,
                max_fails_until_device_down: c.max_fails_until_device_down,
                use_preset_multiple_register: c.use_preset_multiple_register,
                use_force_multiple_coil: c.use_force_multiple_coil,
                data_order: c.data_order,
            },
            NetworkPropertyConfig::TcpSlave(c) => Self::TcpSlave {
                port: c.port,
                socket_timeout_ms: c.socket_timeout_ms,
                maximum_connections: c.maximum_connections,
                data_order: c.data_order,
            },
        }
    }

    /// Niagara setProperty()/save path. Produces a complete replacement
    /// config; caller persists it transactionally through Station.
    pub fn save(&self, current: &NetworkPropertyConfig) -> Result<NetworkPropertyConfig, NetworkPropertyError> {
        match (self, current) {
            (Self::AsyncSerial {
                inter_message_delay_ms, max_rx_inter_character_delay_ms,
                min_rx_frame_end_ms, rx_priority, serial_port_config,
                data_mode, sniffer_mode, rtu_sniffer_mode_buffer_size, data_order,
            }, NetworkPropertyConfig::AsyncSerial(_)) => {
                if *rtu_sniffer_mode_buffer_size == 0 {
                    return Err(NetworkPropertyError::ZeroSnifferBuffer);
                }
                Ok(NetworkPropertyConfig::AsyncSerial(AsyncSerialNetworkConfig {
                    inter_message_delay_ms: *inter_message_delay_ms,
                    max_rx_inter_character_delay_ms: *max_rx_inter_character_delay_ms,
                    min_rx_frame_end_ms: *min_rx_frame_end_ms,
                    rx_priority: *rx_priority,
                    serial_port_config: serial_port_config.clone(),
                    data_mode: *data_mode,
                    sniffer_mode: *sniffer_mode,
                    rtu_sniffer_mode_buffer_size: *rtu_sniffer_mode_buffer_size,
                    data_order: *data_order,
                }))
            }
            (Self::SerialSlave {
                inter_message_delay_ms, max_rx_inter_character_delay_ms, rx_priority,
                serial_port_config, data_mode, sniffer_mode, data_order,
            }, NetworkPropertyConfig::SerialSlave(_)) => {
                Ok(NetworkPropertyConfig::SerialSlave(SerialSlaveNetworkConfig {
                    inter_message_delay_ms: *inter_message_delay_ms,
                    max_rx_inter_character_delay_ms: *max_rx_inter_character_delay_ms,
                    rx_priority: *rx_priority,
                    serial_port_config: serial_port_config.clone(),
                    data_mode: *data_mode,
                    sniffer_mode: *sniffer_mode,
                    data_order: *data_order,
                }))
            }
            (Self::TcpClient {
                socket_option_timeout_ms, max_fails_until_device_down,
                use_preset_multiple_register, use_force_multiple_coil, data_order,
            }, NetworkPropertyConfig::TcpClient(_)) => {
                if *socket_option_timeout_ms == 0 {
                    return Err(NetworkPropertyError::ZeroSocketTimeout);
                }
                if *max_fails_until_device_down == 0 {
                    return Err(NetworkPropertyError::ZeroDeviceDownThreshold);
                }
                Ok(NetworkPropertyConfig::TcpClient(TcpClientNetworkConfig {
                    socket_option_timeout_ms: *socket_option_timeout_ms,
                    max_fails_until_device_down: *max_fails_until_device_down,
                    use_preset_multiple_register: *use_preset_multiple_register,
                    use_force_multiple_coil: *use_force_multiple_coil,
                    data_order: *data_order,
                }))
            }
            (Self::TcpSlave { port, socket_timeout_ms, maximum_connections, data_order },
             NetworkPropertyConfig::TcpSlave(old)) => {
                if *port == 0 { return Err(NetworkPropertyError::InvalidTcpPort(*port)); }
                // Niagara TCP Slave uses zero to disable idle socket expiry.
                if *maximum_connections == 0 { return Err(NetworkPropertyError::ZeroMaximumConnections); }
                Ok(NetworkPropertyConfig::TcpSlave(TcpSlaveNetworkConfig {
                    port: *port,
                    socket_timeout_ms: *socket_timeout_ms,
                    maximum_connections: *maximum_connections,
                    // Connection count is runtime telemetry, not an editor field.
                    current_connections: old.current_connections,
                    data_order: *data_order,
                }))
            }
            _ => Err(NetworkPropertyError::WrongDraftForConfig),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn async_serial_editor_roundtrip_covers_niagara_timing_and_sniffer_properties() {
        let original = AsyncSerialNetworkConfig::default();
        let config = NetworkPropertyConfig::AsyncSerial(original.clone());
        let mut draft = NetworkPropertyDraft::load(&config);
        if let NetworkPropertyDraft::AsyncSerial {
            inter_message_delay_ms, max_rx_inter_character_delay_ms,
            min_rx_frame_end_ms, rx_priority, sniffer_mode,
            rtu_sniffer_mode_buffer_size, ..
        } = &mut draft {
            *inter_message_delay_ms = 15;
            *max_rx_inter_character_delay_ms = 40;
            *min_rx_frame_end_ms = 12;
            *rx_priority = true;
            *sniffer_mode = true;
            *rtu_sniffer_mode_buffer_size = 256;
        } else { panic!("wrong network editor"); }
        let NetworkPropertyConfig::AsyncSerial(saved) = draft.save(&config).unwrap() else {
            panic!("wrong saved config");
        };
        assert_eq!(saved.inter_message_delay_ms, 15);
        assert_eq!(saved.max_rx_inter_character_delay_ms, 40);
        assert_eq!(saved.min_rx_frame_end_ms, 12);
        assert!(saved.rx_priority && saved.sniffer_mode);
        assert_eq!(saved.rtu_sniffer_mode_buffer_size, 256);
        assert_eq!(saved.serial_port_config, original.serial_port_config);
    }

    #[test]
    fn serial_slave_editor_roundtrip_persists_rx_timing_and_priority() {
        let original = SerialSlaveNetworkConfig::default();
        let config = NetworkPropertyConfig::SerialSlave(original.clone());
        let mut draft = NetworkPropertyDraft::load(&config);
        if let NetworkPropertyDraft::SerialSlave {
            inter_message_delay_ms, max_rx_inter_character_delay_ms, rx_priority, ..
        } = &mut draft {
            *inter_message_delay_ms = 9;
            *max_rx_inter_character_delay_ms = 27;
            *rx_priority = true;
        } else { panic!("wrong network editor"); }
        let NetworkPropertyConfig::SerialSlave(saved) = draft.save(&config).unwrap() else {
            panic!("wrong saved config");
        };
        assert_eq!(saved.inter_message_delay_ms, 9);
        assert_eq!(saved.max_rx_inter_character_delay_ms, 27);
        assert!(saved.rx_priority);
        assert_eq!(saved.data_mode, original.data_mode);
        assert_eq!(saved.serial_port_config, original.serial_port_config);
    }

    #[test]
    fn tcp_client_editor_roundtrip_preserves_network_data_order() {
        let config = NetworkPropertyConfig::TcpClient(TcpClientNetworkConfig::default());
        let mut draft = NetworkPropertyDraft::load(&config);
        if let NetworkPropertyDraft::TcpClient {
            socket_option_timeout_ms, max_fails_until_device_down,
            use_preset_multiple_register, use_force_multiple_coil, ..
        } = &mut draft {
            *socket_option_timeout_ms = 12_000;
            *max_fails_until_device_down = 4;
            *use_preset_multiple_register = true;
            *use_force_multiple_coil = true;
        } else { panic!("wrong network editor"); }
        let NetworkPropertyConfig::TcpClient(saved) = draft.save(&config).unwrap() else {
            panic!("wrong saved config");
        };
        assert_eq!(saved.socket_option_timeout_ms, 12_000);
        assert_eq!(saved.max_fails_until_device_down, 4);
        assert!(saved.use_preset_multiple_register && saved.use_force_multiple_coil);
    }

    #[test]
    fn tcp_slave_editor_preserves_live_connection_count() {
        let original = TcpSlaveNetworkConfig { current_connections: 3, ..TcpSlaveNetworkConfig::default() };
        let config = NetworkPropertyConfig::TcpSlave(original);
        let draft = NetworkPropertyDraft::TcpSlave {
            port: 1502, socket_timeout_ms: 10_000,
            maximum_connections: 12, data_order: ModbusDataOrderConfig::default(),
        };
        let NetworkPropertyConfig::TcpSlave(saved) = draft.save(&config).unwrap() else {
            panic!("wrong saved config");
        };
        assert_eq!(saved.port, 1502);
        assert_eq!(saved.maximum_connections, 12);
        assert_eq!(saved.current_connections, 3);
    }

    #[test]
    fn tcp_slave_validation_rejects_invalid_listener_settings() {
        let config = NetworkPropertyConfig::TcpSlave(TcpSlaveNetworkConfig::default());
        let zero_port = NetworkPropertyDraft::TcpSlave {
            port: 0, socket_timeout_ms: 1000, maximum_connections: 2,
            data_order: ModbusDataOrderConfig::default(),
        };
        assert_eq!(zero_port.save(&config), Err(NetworkPropertyError::InvalidTcpPort(0)));
        let no_connections = NetworkPropertyDraft::TcpSlave {
            port: 502, socket_timeout_ms: 1000, maximum_connections: 0,
            data_order: ModbusDataOrderConfig::default(),
        };
        assert_eq!(no_connections.save(&config), Err(NetworkPropertyError::ZeroMaximumConnections));
    }

    #[test]
    fn tcp_slave_editor_preserves_zero_socket_timeout_as_never_expire() {
        let original = TcpSlaveNetworkConfig {
            socket_timeout_ms: 0,
            current_connections: 2,
            ..TcpSlaveNetworkConfig::default()
        };
        let config = NetworkPropertyConfig::TcpSlave(original);
        let draft = NetworkPropertyDraft::TcpSlave {
            port: 502,
            socket_timeout_ms: 0,
            maximum_connections: 8,
            data_order: ModbusDataOrderConfig::default(),
        };
        let NetworkPropertyConfig::TcpSlave(saved) = draft.save(&config).unwrap() else {
            panic!("wrong saved config");
        };
        assert_eq!(saved.socket_timeout_ms, 0);
        assert_eq!(saved.current_connections, 2);
    }

    #[test]
    fn mismatched_network_editor_cannot_replace_another_network_type() {
        let config = NetworkPropertyConfig::TcpClient(TcpClientNetworkConfig::default());
        let draft = NetworkPropertyDraft::TcpSlave {
            port: 502, socket_timeout_ms: 10_000, maximum_connections: 5,
            data_order: ModbusDataOrderConfig::default(),
        };
        assert_eq!(draft.save(&config), Err(NetworkPropertyError::WrongDraftForConfig));
    }
}

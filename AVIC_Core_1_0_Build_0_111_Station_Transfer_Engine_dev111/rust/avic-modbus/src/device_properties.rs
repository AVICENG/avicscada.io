//! Niagara Modbus device property load/editor/save lifecycle.
//!
//! The HTML5 property sheet binds to these typed drafts. Runtime status fields
//! are intentionally read-only; saving an editor can only update engineering
//! configuration and never mutates a live socket or Station point value.

use crate::profiles::{
    AsyncSerialDeviceConfig, DeviceDataMode, SerialSlaveDeviceConfig,
    ServerDeviceConfig, TcpClientDeviceConfig, TcpGatewayConfig,
    TcpSlaveDeviceConfig, TcpSocketStatus,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevicePropertyConfig {
    AsyncSerial(AsyncSerialDeviceConfig),
    SerialSlave(SerialSlaveDeviceConfig),
    TcpClient(TcpClientDeviceConfig),
    TcpGateway(TcpGatewayConfig),
    TcpSlave(TcpSlaveDeviceConfig),
    Server(ServerDeviceConfig),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevicePropertyDraft {
    AsyncSerial {
        unit_id: u8,
        data_mode: DeviceDataMode,
    },
    SerialSlave {
        unit_id: u8,
    },
    TcpClient {
        unit_id: u8,
        host: String,
        port: u16,
        disable_transaction_id_check: bool,
        max_transaction_id: u16,
    },
    TcpGateway {
        host: String,
        port: u16,
    },
    TcpSlave {
        unit_id: u8,
    },
    Server {
        unit_id: u8,
        config: ServerDeviceConfig,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevicePropertyError {
    WrongDraftForConfig,
    EmptyHost,
    InvalidTcpPort(u16),
    InvalidTransactionIdLimit,
}

impl DevicePropertyDraft {
    /// Niagara property-sheet load: map the persisted component properties to
    /// an editable, transport-specific draft. Socket status is not editable.
    pub fn load(config: &DevicePropertyConfig) -> Self {
        match config {
            DevicePropertyConfig::AsyncSerial(value) => Self::AsyncSerial {
                unit_id: value.device_address,
                data_mode: value.data_mode,
            },
            DevicePropertyConfig::SerialSlave(value) => Self::SerialSlave {
                unit_id: value.device_address,
            },
            DevicePropertyConfig::TcpClient(value) => Self::TcpClient {
                unit_id: value.device_address,
                host: value.ip_address.clone(),
                port: value.port,
                disable_transaction_id_check: value.disable_transaction_id_check,
                max_transaction_id: value.max_transaction_id,
            },
            DevicePropertyConfig::TcpGateway(value) => Self::TcpGateway {
                host: value.ip_address.clone(),
                port: value.port,
            },
            DevicePropertyConfig::TcpSlave(value) => Self::TcpSlave {
                unit_id: value.device_address,
            },
            DevicePropertyConfig::Server(value) => Self::Server {
                unit_id: value.device_address,
                config: value.clone(),
            },
        }
    }

    /// Niagara property-sheet save: validate the whole draft first, then
    /// produce a replacement config. The caller commits it with Station's
    /// configuration transaction and Generation fencing.
    pub fn save(&self, current: &DevicePropertyConfig) -> Result<DevicePropertyConfig, DevicePropertyError> {
        match (self, current) {
            (Self::AsyncSerial { unit_id, data_mode }, DevicePropertyConfig::AsyncSerial(_)) =>
                Ok(DevicePropertyConfig::AsyncSerial(AsyncSerialDeviceConfig {
                    device_address: *unit_id,
                    data_mode: *data_mode,
                })),
            (Self::SerialSlave { unit_id }, DevicePropertyConfig::SerialSlave(_)) =>
                Ok(DevicePropertyConfig::SerialSlave(SerialSlaveDeviceConfig {
                    device_address: *unit_id,
                })),
            (Self::TcpClient { unit_id, host, port, disable_transaction_id_check, max_transaction_id },
             DevicePropertyConfig::TcpClient(old)) => {
                validate_endpoint(host, *port)?;
                if *max_transaction_id == 0 {
                    return Err(DevicePropertyError::InvalidTransactionIdLimit);
                }
                Ok(DevicePropertyConfig::TcpClient(TcpClientDeviceConfig {
                    device_address: *unit_id,
                    ip_address: host.trim().to_owned(),
                    port: *port,
                    // Preserve live telemetry; it is owned by the runtime.
                    socket_status: old.socket_status,
                    disable_transaction_id_check: *disable_transaction_id_check,
                    max_transaction_id: *max_transaction_id,
                }))
            }
            (Self::TcpGateway { host, port }, DevicePropertyConfig::TcpGateway(old)) => {
                validate_endpoint(host, *port)?;
                Ok(DevicePropertyConfig::TcpGateway(TcpGatewayConfig {
                    ip_address: host.trim().to_owned(),
                    port: *port,
                    socket_status: old.socket_status,
                    data_order: old.data_order,
                }))
            }
            (Self::TcpSlave { unit_id }, DevicePropertyConfig::TcpSlave(_)) =>
                Ok(DevicePropertyConfig::TcpSlave(TcpSlaveDeviceConfig {
                    device_address: *unit_id,
                })),
            (Self::Server { unit_id, config }, DevicePropertyConfig::Server(_)) => {
                let mut updated = config.clone();
                updated.device_address = *unit_id;
                Ok(DevicePropertyConfig::Server(updated))
            }
            _ => Err(DevicePropertyError::WrongDraftForConfig),
        }
    }
}

fn validate_endpoint(host: &str, port: u16) -> Result<(), DevicePropertyError> {
    if host.trim().is_empty() {
        return Err(DevicePropertyError::EmptyHost);
    }
    if port == 0 {
        return Err(DevicePropertyError::InvalidTcpPort(port));
    }
    Ok(())
}

impl From<AsyncSerialDeviceConfig> for DevicePropertyConfig {
    fn from(value: AsyncSerialDeviceConfig) -> Self { Self::AsyncSerial(value) }
}
impl From<SerialSlaveDeviceConfig> for DevicePropertyConfig {
    fn from(value: SerialSlaveDeviceConfig) -> Self { Self::SerialSlave(value) }
}
impl From<TcpClientDeviceConfig> for DevicePropertyConfig {
    fn from(value: TcpClientDeviceConfig) -> Self { Self::TcpClient(value) }
}
impl From<TcpGatewayConfig> for DevicePropertyConfig {
    fn from(value: TcpGatewayConfig) -> Self { Self::TcpGateway(value) }
}
impl From<TcpSlaveDeviceConfig> for DevicePropertyConfig {
    fn from(value: TcpSlaveDeviceConfig) -> Self { Self::TcpSlave(value) }
}
impl From<ServerDeviceConfig> for DevicePropertyConfig {
    fn from(value: ServerDeviceConfig) -> Self { Self::Server(value) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcp_client_property_roundtrip_preserves_runtime_status() {
        let original = TcpClientDeviceConfig { socket_status: TcpSocketStatus::Opened, ..TcpClientDeviceConfig::default() };
        let config = DevicePropertyConfig::TcpClient(original);
        let mut draft = DevicePropertyDraft::load(&config);
        if let DevicePropertyDraft::TcpClient { host, port, unit_id, .. } = &mut draft {
            *host = "10.10.1.20".into();
            *port = 1502;
            *unit_id = 7;
        } else { panic!("wrong editor kind"); }
        let saved = draft.save(&config).unwrap();
        let DevicePropertyConfig::TcpClient(saved) = saved else { panic!("wrong config kind"); };
        assert_eq!(saved.ip_address, "10.10.1.20");
        assert_eq!(saved.port, 1502);
        assert_eq!(saved.device_address, 7);
        assert_eq!(saved.socket_status, TcpSocketStatus::Opened);
    }

    #[test]
    fn gateway_editor_preserves_network_byte_order_and_status() {
        let original = TcpGatewayConfig { socket_status: TcpSocketStatus::OpenFailed, ..TcpGatewayConfig::default() };
        let config = DevicePropertyConfig::TcpGateway(original.clone());
        let draft = DevicePropertyDraft::TcpGateway { host: "gateway.local".into(), port: 502 };
        let DevicePropertyConfig::TcpGateway(saved) = draft.save(&config).unwrap() else { panic!("wrong config kind"); };
        assert_eq!(saved.socket_status, TcpSocketStatus::OpenFailed);
        assert_eq!(saved.data_order, original.data_order);
        assert_eq!(saved.ip_address, "gateway.local");
    }

    #[test]
    fn tcp_editor_rejects_empty_host_and_zero_port_without_mutating_config() {
        let config = DevicePropertyConfig::TcpClient(TcpClientDeviceConfig::default());
        let empty = DevicePropertyDraft::TcpClient {
            unit_id: 1, host: "  ".into(), port: 502,
            disable_transaction_id_check: false, max_transaction_id: 65535,
        };
        assert_eq!(empty.save(&config), Err(DevicePropertyError::EmptyHost));
        let zero_port = DevicePropertyDraft::TcpGateway { host: "127.0.0.1".into(), port: 0 };
        assert_eq!(zero_port.save(&DevicePropertyConfig::TcpGateway(TcpGatewayConfig::default())),
            Err(DevicePropertyError::InvalidTcpPort(0)));
    }

    #[test]
    fn wrong_editor_cannot_overwrite_another_transport_profile() {
        let config = DevicePropertyConfig::TcpSlave(TcpSlaveDeviceConfig::default());
        let draft = DevicePropertyDraft::TcpClient {
            unit_id: 1, host: "127.0.0.1".into(), port: 502,
            disable_transaction_id_check: false, max_transaction_id: 65535,
        };
        assert_eq!(draft.save(&config), Err(DevicePropertyError::WrongDraftForConfig));
    }

    #[test]
    fn server_editor_preserves_register_ranges() {
        let original = ServerDeviceConfig::default();
        let config = DevicePropertyConfig::Server(original.clone());
        let draft = DevicePropertyDraft::Server { unit_id: 9, config: original.clone() };
        let DevicePropertyConfig::Server(saved) = draft.save(&config).unwrap() else { panic!("wrong config kind"); };
        assert_eq!(saved.device_address, 9);
        assert_eq!(saved.coils, original.coils);
        assert_eq!(saved.holding_registers, original.holding_registers);
    }
}

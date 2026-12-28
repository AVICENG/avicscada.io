//! Distinct Niagara transport and network profiles.

use std::collections::BTreeMap;

use crate::{DataByteOrder, DataType, RegisterRangeTable};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModbusDataMode {
    Ascii,
    #[default]
    Rtu,
}

impl ModbusDataMode {
    pub const fn niagara_ordinal(self) -> i32 {
        match self {
            Self::Ascii => 0,
            Self::Rtu => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeviceDataMode {
    #[default]
    UseNetworkDataMode,
    Ascii,
    Rtu,
}

impl DeviceDataMode {
    pub const fn niagara_ordinal(self) -> i32 {
        match self {
            Self::UseNetworkDataMode => 0,
            Self::Ascii => 1,
            Self::Rtu => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TcpSocketStatus {
    #[default]
    Closed,
    OpenPending,
    OpenFailed,
    Opened,
}

impl TcpSocketStatus {
    pub const fn niagara_ordinal(self) -> i32 {
        match self {
            Self::Closed => 0,
            Self::OpenPending => 1,
            Self::OpenFailed => 2,
            Self::Opened => 3,
        }
    }
}

/// Opaque carrier for the Niagara serial-port helper's properties. The supplied
/// archive references the helper but does not include its defining serial module.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SerialPortConfig {
    pub properties: BTreeMap<String, String>,
}

/// BModbusNetwork's two independent multi-register byte-order properties.
/// Niagara defaults both to order3210 (enum ordinal 1), despite the enum's
/// own declared default being order1032.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModbusDataOrderConfig {
    pub long_byte_order: DataByteOrder,
    pub float_byte_order: DataByteOrder,
}

impl Default for ModbusDataOrderConfig {
    fn default() -> Self {
        Self { long_byte_order: DataByteOrder::Order3210, float_byte_order: DataByteOrder::Order3210 }
    }
}

impl ModbusDataOrderConfig {
    pub const fn for_data_type(self, data_type: crate::point_data::NiagaraDataType) -> DataByteOrder {
        match data_type {
            crate::point_data::NiagaraDataType::Long | crate::point_data::NiagaraDataType::UnsignedLong => self.long_byte_order,
            crate::point_data::NiagaraDataType::Float => self.float_byte_order,
            crate::point_data::NiagaraDataType::Integer | crate::point_data::NiagaraDataType::SignedInteger => DataByteOrder::Order1032,
        }
    }

    pub const fn for_config_data_type(self, data_type: DataType) -> DataByteOrder {
        match data_type {
            DataType::Long | DataType::UnsignedLong => self.long_byte_order,
            DataType::Float => self.float_byte_order,
            DataType::Integer | DataType::SignedInteger => DataByteOrder::Order1032,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpClientNetworkConfig {
    pub socket_option_timeout_ms: u64,
    pub max_fails_until_device_down: u32,
    pub use_preset_multiple_register: bool,
    pub use_force_multiple_coil: bool,
    pub data_order: ModbusDataOrderConfig,
}

impl Default for TcpClientNetworkConfig {
    fn default() -> Self {
        Self {
            socket_option_timeout_ms: 60_000,
            max_fails_until_device_down: 2,
            use_preset_multiple_register: false,
            use_force_multiple_coil: false,
            data_order: ModbusDataOrderConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpClientDeviceConfig {
    pub device_address: u8,
    pub ip_address: String,
    pub port: u16,
    pub socket_status: TcpSocketStatus,
    pub disable_transaction_id_check: bool,
    pub max_transaction_id: u16,
}

impl Default for TcpClientDeviceConfig {
    fn default() -> Self {
        Self {
            device_address: 1,
            ip_address: "###.###.###.###".to_owned(),
            port: 502,
            socket_status: TcpSocketStatus::Closed,
            disable_transaction_id_check: false,
            max_transaction_id: u16::MAX,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpGatewayConfig {
    pub ip_address: String,
    pub port: u16,
    pub socket_status: TcpSocketStatus,
    pub data_order: ModbusDataOrderConfig,
}

impl Default for TcpGatewayConfig {
    fn default() -> Self {
        Self {
            ip_address: "###.###.###.###".to_owned(),
            port: 502,
            socket_status: TcpSocketStatus::Closed,
            data_order: ModbusDataOrderConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncSerialNetworkConfig {
    pub inter_message_delay_ms: u32,
    pub max_rx_inter_character_delay_ms: u32,
    pub min_rx_frame_end_ms: u32,
    pub rx_priority: bool,
    pub serial_port_config: SerialPortConfig,
    pub data_mode: ModbusDataMode,
    pub sniffer_mode: bool,
    pub rtu_sniffer_mode_buffer_size: u32,
    pub data_order: ModbusDataOrderConfig,
}

impl Default for AsyncSerialNetworkConfig {
    fn default() -> Self {
        Self {
            inter_message_delay_ms: 0,
            max_rx_inter_character_delay_ms: 50,
            min_rx_frame_end_ms: 20,
            rx_priority: false,
            serial_port_config: SerialPortConfig::default(),
            data_mode: ModbusDataMode::Rtu,
            sniffer_mode: false,
            rtu_sniffer_mode_buffer_size: 8,
            data_order: ModbusDataOrderConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsyncSerialDeviceConfig {
    pub device_address: u8,
    pub data_mode: DeviceDataMode,
}

impl Default for AsyncSerialDeviceConfig {
    fn default() -> Self {
        Self {
            device_address: 1,
            data_mode: DeviceDataMode::UseNetworkDataMode,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerialSlaveDeviceConfig {
    pub device_address: u8,
}

impl Default for SerialSlaveDeviceConfig {
    fn default() -> Self {
        Self { device_address: 1 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialSlaveNetworkConfig {
    pub inter_message_delay_ms: u32,
    /// Niagara serial RX frame boundary: maximum silence between RTU characters.
    pub max_rx_inter_character_delay_ms: u32,
    /// Niagara receiver thread scheduling priority (7 when enabled, 5 otherwise).
    pub rx_priority: bool,
    pub serial_port_config: SerialPortConfig,
    pub data_mode: ModbusDataMode,
    pub sniffer_mode: bool,
    pub data_order: ModbusDataOrderConfig,
}

impl Default for SerialSlaveNetworkConfig {
    fn default() -> Self {
        Self {
            inter_message_delay_ms: 0,
            max_rx_inter_character_delay_ms: 50,
            rx_priority: false,
            serial_port_config: SerialPortConfig::default(),
            data_mode: ModbusDataMode::Rtu,
            sniffer_mode: false,
            data_order: ModbusDataOrderConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpSlaveNetworkConfig {
    pub port: u16,
    pub socket_timeout_ms: u32,
    pub maximum_connections: u16,
    pub current_connections: u16,
    pub data_order: ModbusDataOrderConfig,
}

impl Default for TcpSlaveNetworkConfig {
    fn default() -> Self {
        Self {
            port: 502,
            socket_timeout_ms: 30_000,
            maximum_connections: 5,
            current_connections: 0,
            data_order: ModbusDataOrderConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpSlaveDeviceConfig {
    pub device_address: u8,
}

impl Default for TcpSlaveDeviceConfig {
    fn default() -> Self {
        Self { device_address: 1 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerDeviceConfig {
    pub device_address: u8,
    pub coils: RegisterRangeTable,
    pub discrete_inputs: RegisterRangeTable,
    pub holding_registers: RegisterRangeTable,
    pub input_registers: RegisterRangeTable,
}

impl Default for ServerDeviceConfig {
    fn default() -> Self {
        Self {
            device_address: 1,
            coils: RegisterRangeTable::with_default_range(),
            discrete_inputs: RegisterRangeTable::with_default_range(),
            holding_registers: RegisterRangeTable::with_default_range(),
            input_registers: RegisterRangeTable::with_default_range(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RegisterRangeEntry;

    #[test]
    fn niagara_transport_enum_ordinals_are_preserved() {
        assert_eq!(ModbusDataMode::Ascii.niagara_ordinal(), 0);
        assert_eq!(ModbusDataMode::Rtu.niagara_ordinal(), 1);
        assert_eq!(DeviceDataMode::UseNetworkDataMode.niagara_ordinal(), 0);
        assert_eq!(DeviceDataMode::Ascii.niagara_ordinal(), 1);
        assert_eq!(DeviceDataMode::Rtu.niagara_ordinal(), 2);
        assert_eq!(TcpSocketStatus::Closed.niagara_ordinal(), 0);
        assert_eq!(TcpSocketStatus::OpenPending.niagara_ordinal(), 1);
        assert_eq!(TcpSocketStatus::OpenFailed.niagara_ordinal(), 2);
        assert_eq!(TcpSocketStatus::Opened.niagara_ordinal(), 3);
    }

    #[test]
    fn tcp_client_defaults_match_niagara() {
        assert_eq!(TcpClientNetworkConfig::default().socket_option_timeout_ms, 60_000);
        assert_eq!(
            TcpClientDeviceConfig::default(),
            TcpClientDeviceConfig {
                device_address: 1,
                ip_address: "###.###.###.###".to_owned(),
                port: 502,
                socket_status: TcpSocketStatus::Closed,
                disable_transaction_id_check: false,
                max_transaction_id: 65_535,
            }
        );
    }

    #[test]
    fn async_serial_defaults_match_niagara() {
        let network = AsyncSerialNetworkConfig::default();
        assert_eq!(network.inter_message_delay_ms, 0);
        assert_eq!(network.max_rx_inter_character_delay_ms, 50);
        assert_eq!(network.min_rx_frame_end_ms, 20);
        assert!(!network.rx_priority);
        assert_eq!(network.data_mode, ModbusDataMode::Rtu);
        assert!(!network.sniffer_mode);
        assert_eq!(network.rtu_sniffer_mode_buffer_size, 8);
        assert_eq!(
            AsyncSerialDeviceConfig::default().data_mode,
            DeviceDataMode::UseNetworkDataMode
        );
    }

    #[test]
    fn slave_network_defaults_match_niagara() {
        assert_eq!(
            SerialSlaveNetworkConfig::default(),
            SerialSlaveNetworkConfig {
                inter_message_delay_ms: 0,
                max_rx_inter_character_delay_ms: 50,
                rx_priority: false,
                serial_port_config: SerialPortConfig::default(),
                data_mode: ModbusDataMode::Rtu,
                sniffer_mode: false,
                data_order: ModbusDataOrderConfig::default(),
            }
        );
        assert_eq!(
            TcpSlaveNetworkConfig::default(),
            TcpSlaveNetworkConfig {
                port: 502,
                socket_timeout_ms: 30_000,
                maximum_connections: 5,
                current_connections: 0,
                data_order: ModbusDataOrderConfig::default(),
            }
        );
        assert_eq!(TcpSlaveDeviceConfig::default().device_address, 1);
        assert_eq!(SerialSlaveDeviceConfig::default().device_address, 1);
        assert_eq!(AsyncSerialDeviceConfig::default().device_address, 1);
    }

    #[test]
    fn server_device_starts_with_one_default_range_per_register_family() {
        let server = ServerDeviceConfig::default();
        let expected = [RegisterRangeEntry::default()];
        assert_eq!(server.device_address, 1);
        assert_eq!(server.coils.entries(), expected);
        assert_eq!(server.discrete_inputs.entries(), expected);
        assert_eq!(server.holding_registers.entries(), expected);
        assert_eq!(server.input_registers.entries(), expected);
    }
}

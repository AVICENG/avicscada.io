//! Canonical Station engineering model for protocol networks, channels, devices and points.
//!
//! This is configuration/model data only. It contains no live values, Worker
//! process state, OS handles, or protocol execution. Runtime telemetry is
//! resolved against stable point IDs and must never mutate this document.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const STATION_MODEL_SCHEMA_VERSION: u16 = 1;
pub const MAX_STATION_OBJECTS: usize = 100_000;
pub const MAX_STATION_ID_BYTES: usize = 128;
pub const DEFAULT_BACNET_IP_PORT: u16 = 47808;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationDocument {
    pub schema_version: u16,
    pub station: StationModel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationModel {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub networks: Vec<Network>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkKind {
    Ethernet,
    SerialRs485,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    pub id: String,
    pub name: String,
    pub kind: NetworkKind,
    /// Ethernet interface name or canonical serial endpoint (COMx / /dev/tty*).
    /// The endpoint is configuration, not proof of ownership; Supervisor acquires
    /// the OS lease before a serial Worker can start.
    pub endpoint: String,
    pub channels: Vec<ProtocolChannel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelProtocol {
    BacnetIp,
    BacnetMstp,
    ModbusTcp,
    ModbusRtu,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "protocol", content = "settings", rename_all = "snake_case")]
pub enum ChannelSettings {
    BacnetIp {
        udp_port: u16,
    },
    BacnetMstp {
        baud_rate: u32,
        max_master: u8,
        max_info_frames: u8,
    },
    ModbusTcp {
        host: String,
        port: u16,
        timeout_ms: u32,
    },
    ModbusRtu {
        baud_rate: u32,
        parity: SerialParity,
        data_bits: u8,
        stop_bits: u8,
        timeout_ms: u32,
        rts_mode: RtsMode,
    },
}

impl ChannelSettings {
    pub const fn protocol(&self) -> ChannelProtocol {
        match self {
            Self::BacnetIp { .. } => ChannelProtocol::BacnetIp,
            Self::BacnetMstp { .. } => ChannelProtocol::BacnetMstp,
            Self::ModbusTcp { .. } => ChannelProtocol::ModbusTcp,
            Self::ModbusRtu { .. } => ChannelProtocol::ModbusRtu,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialParity {
    None,
    Even,
    Odd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RtsMode {
    None,
    Up,
    Down,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolChannel {
    pub id: String,
    pub name: String,
    pub settings: ChannelSettings,
    pub devices: Vec<ProtocolDevice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolDevice {
    pub id: String,
    pub name: String,
    pub address: DeviceAddress,
    pub points: Vec<ProtocolPoint>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeviceAddress {
    BacnetIp {
        device_instance: u32,
        host: Option<String>,
    },
    BacnetMstp {
        device_instance: u32,
        mac_address: u8,
    },
    ModbusTcp {
        unit_id: u8,
    },
    ModbusRtu {
        unit_id: u8,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolPoint {
    pub id: String,
    pub name: String,
    pub source: PointSource,
    pub value_type: PointValueType,
    pub unit: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PointSource {
    BacnetObject {
        object_type: String,
        instance: u32,
        property_id: u32,
    },
    ModbusRegister {
        table: ModbusRegisterTable,
        address: u16,
        data_type: ModbusDataType,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModbusRegisterTable {
    Coil,
    DiscreteInput,
    HoldingRegister,
    InputRegister,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModbusDataType {
    Bool,
    U16,
    I16,
    U32,
    I32,
    F32,
    U64,
    I64,
    F64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointValueType {
    Bool,
    I64,
    U64,
    F64,
    String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationModelError {
    InvalidId(String),
    InvalidName(String),
    InvalidRevision,
    UnsupportedSchemaVersion(u16),
    TooManyObjects,
    DuplicateId(String),
    InvalidNetworkTransport(String),
    InvalidChannelSettings(String),
    InvalidDeviceAddress(String),
    InvalidPointSource(String),
    InvalidSerialEndpoint(String),
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_STATION_ID_BYTES
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-/".contains(&b))
}

fn valid_name(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 256 && !value.bytes().any(|b| b.is_ascii_control())
}

fn valid_serial_endpoint(value: &str) -> bool {
    if value.is_empty() || value.len() > 4096 || value.bytes().any(|b| b.is_ascii_control()) {
        return false;
    }
    #[cfg(windows)]
    {
        let v = value.strip_prefix("\\\\.\\").unwrap_or(value);
        v.starts_with("COM") && v[3..].parse::<u32>().is_ok_and(|n| n > 0 && n <= 4096)
    }
    #[cfg(unix)]
    {
        value.starts_with("/dev/")
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

impl StationDocument {
    /// Validate the versioned persistence envelope before loading a Station snapshot.
    pub fn validate(&self) -> Result<(), StationModelError> {
        if self.schema_version != STATION_MODEL_SCHEMA_VERSION {
            return Err(StationModelError::UnsupportedSchemaVersion(
                self.schema_version,
            ));
        }
        self.station.validate()
    }
}

impl StationModel {
    /// Validate the full canonical station snapshot before persistence or UI projection.
    pub fn validate(&self) -> Result<(), StationModelError> {
        if !valid_id(&self.id) {
            return Err(StationModelError::InvalidId(self.id.clone()));
        }
        if !valid_name(&self.name) {
            return Err(StationModelError::InvalidName(self.id.clone()));
        }
        if self.revision == 0 {
            return Err(StationModelError::InvalidRevision);
        }

        let mut ids = BTreeSet::new();
        let mut count = 1usize;
        insert_id(&mut ids, &self.id)?;
        for network in &self.networks {
            count += 1;
            insert_id(&mut ids, &network.id)?;
            if !valid_name(&network.name) {
                return Err(StationModelError::InvalidName(network.id.clone()));
            }
            match network.kind {
                NetworkKind::Ethernet if network.endpoint.trim().is_empty() => {
                    return Err(StationModelError::InvalidNetworkTransport(
                        network.id.clone(),
                    ))
                }
                NetworkKind::SerialRs485 if !valid_serial_endpoint(&network.endpoint) => {
                    return Err(StationModelError::InvalidSerialEndpoint(network.id.clone()))
                }
                _ => {}
            }
            for channel in &network.channels {
                count += 1;
                insert_id(&mut ids, &channel.id)?;
                if !valid_name(&channel.name) {
                    return Err(StationModelError::InvalidName(channel.id.clone()));
                }
                let protocol = channel.settings.protocol();
                let network_ok = matches!(
                    (network.kind, protocol),
                    (
                        NetworkKind::Ethernet,
                        ChannelProtocol::BacnetIp | ChannelProtocol::ModbusTcp
                    ) | (
                        NetworkKind::SerialRs485,
                        ChannelProtocol::BacnetMstp | ChannelProtocol::ModbusRtu
                    )
                );
                if !network_ok {
                    return Err(StationModelError::InvalidNetworkTransport(
                        channel.id.clone(),
                    ));
                }
                validate_settings(&channel.settings)
                    .map_err(|_| StationModelError::InvalidChannelSettings(channel.id.clone()))?;
                for device in &channel.devices {
                    count += 1;
                    insert_id(&mut ids, &device.id)?;
                    if !valid_name(&device.name) {
                        return Err(StationModelError::InvalidName(device.id.clone()));
                    }
                    validate_address(protocol, &device.address)
                        .map_err(|_| StationModelError::InvalidDeviceAddress(device.id.clone()))?;
                    for point in &device.points {
                        count += 1;
                        insert_id(&mut ids, &point.id)?;
                        if !valid_name(&point.name) {
                            return Err(StationModelError::InvalidName(point.id.clone()));
                        }
                        validate_point_source(protocol, &point.source)
                            .map_err(|_| StationModelError::InvalidPointSource(point.id.clone()))?;
                        if point.unit.len() > 64 || point.unit.bytes().any(|b| b.is_ascii_control())
                        {
                            return Err(StationModelError::InvalidPointSource(point.id.clone()));
                        }
                    }
                }
            }
        }
        if count > MAX_STATION_OBJECTS {
            return Err(StationModelError::TooManyObjects);
        }
        Ok(())
    }
}

fn insert_id(ids: &mut BTreeSet<String>, id: &str) -> Result<(), StationModelError> {
    if !valid_id(id) {
        return Err(StationModelError::InvalidId(id.to_owned()));
    }
    if !ids.insert(id.to_owned()) {
        return Err(StationModelError::DuplicateId(id.to_owned()));
    }
    Ok(())
}

fn validate_settings(settings: &ChannelSettings) -> Result<(), ()> {
    match settings {
        ChannelSettings::BacnetIp { udp_port } => {
            if *udp_port == 0 {
                return Err(());
            }
        }
        ChannelSettings::BacnetMstp {
            baud_rate,
            max_master,
            max_info_frames,
        } => {
            if !valid_baud(*baud_rate) || *max_master > 127 || *max_info_frames == 0 {
                return Err(());
            }
        }
        ChannelSettings::ModbusTcp {
            host,
            port,
            timeout_ms,
        } => {
            if host.trim().is_empty()
                || host.len() > 255
                || *port == 0
                || !(50..=60_000).contains(timeout_ms)
            {
                return Err(());
            }
        }
        ChannelSettings::ModbusRtu {
            baud_rate,
            data_bits,
            stop_bits,
            timeout_ms,
            ..
        } => {
            if !valid_baud(*baud_rate)
                || !(5..=8).contains(data_bits)
                || !matches!(*stop_bits, 1 | 2)
                || !(100..=10_000).contains(timeout_ms)
            {
                return Err(());
            }
        }
    }
    Ok(())
}

fn valid_baud(value: u32) -> bool {
    matches!(
        value,
        1200 | 2400 | 4800 | 9600 | 19200 | 38400 | 57600 | 115200
    )
}

fn validate_address(protocol: ChannelProtocol, address: &DeviceAddress) -> Result<(), ()> {
    match (protocol, address) {
        (
            ChannelProtocol::BacnetIp,
            DeviceAddress::BacnetIp {
                device_instance, ..
            },
        ) if *device_instance <= 4_194_303 => Ok(()),
        (
            ChannelProtocol::BacnetMstp,
            DeviceAddress::BacnetMstp {
                device_instance,
                mac_address,
            },
        ) if *device_instance <= 4_194_303 && *mac_address <= 127 => Ok(()),
        (ChannelProtocol::ModbusTcp, DeviceAddress::ModbusTcp { unit_id })
        | (ChannelProtocol::ModbusRtu, DeviceAddress::ModbusRtu { unit_id })
            if (1..=247).contains(unit_id) =>
        {
            Ok(())
        }
        _ => Err(()),
    }
}

fn validate_point_source(protocol: ChannelProtocol, source: &PointSource) -> Result<(), ()> {
    match (protocol, source) {
        (
            ChannelProtocol::BacnetIp | ChannelProtocol::BacnetMstp,
            PointSource::BacnetObject {
                object_type,
                instance,
                ..
            },
        ) if !object_type.trim().is_empty()
            && object_type.len() <= 64
            && *instance <= 4_194_303 =>
        {
            Ok(())
        }
        (
            ChannelProtocol::ModbusTcp | ChannelProtocol::ModbusRtu,
            PointSource::ModbusRegister { .. },
        ) => Ok(()),
        _ => Err(()),
    }
}

/// Read-only flat tree projection. Node IDs are the canonical model IDs;
/// clients must not synthesize identity from labels, addresses or list positions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineeringTreeNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub kind: EngineeringTreeNodeKind,
    pub label: String,
    pub protocol: Option<ChannelProtocol>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineeringTreeNodeKind {
    Station,
    Networks,
    Network,
    Channel,
    Device,
    Point,
}

pub fn project_engineering_tree(
    station: &StationModel,
) -> Result<Vec<EngineeringTreeNode>, StationModelError> {
    station.validate()?;
    let mut nodes = vec![
        EngineeringTreeNode {
            id: station.id.clone(),
            parent_id: None,
            kind: EngineeringTreeNodeKind::Station,
            label: station.name.clone(),
            protocol: None,
        },
        EngineeringTreeNode {
            // Virtual grouping node: '@' is excluded from canonical model IDs.
            id: format!("@{}:networks", station.id),
            parent_id: Some(station.id.clone()),
            kind: EngineeringTreeNodeKind::Networks,
            label: "Networks".into(),
            protocol: None,
        },
    ];
    for network in &station.networks {
        nodes.push(EngineeringTreeNode {
            id: network.id.clone(),
            parent_id: Some(format!("@{}:networks", station.id)),
            kind: EngineeringTreeNodeKind::Network,
            label: network.name.clone(),
            protocol: None,
        });
        for channel in &network.channels {
            let protocol = channel.settings.protocol();
            nodes.push(EngineeringTreeNode {
                id: channel.id.clone(),
                parent_id: Some(network.id.clone()),
                kind: EngineeringTreeNodeKind::Channel,
                label: channel.name.clone(),
                protocol: Some(protocol),
            });
            for device in &channel.devices {
                nodes.push(EngineeringTreeNode {
                    id: device.id.clone(),
                    parent_id: Some(channel.id.clone()),
                    kind: EngineeringTreeNodeKind::Device,
                    label: device.name.clone(),
                    protocol: Some(protocol),
                });
                for point in &device.points {
                    nodes.push(EngineeringTreeNode {
                        id: point.id.clone(),
                        parent_id: Some(device.id.clone()),
                        kind: EngineeringTreeNodeKind::Point,
                        label: point.name.clone(),
                        protocol: Some(protocol),
                    });
                }
            }
        }
    }
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_serial_endpoint() -> String {
        #[cfg(windows)]
        {
            return "COM5".into();
        }
        #[cfg(unix)]
        {
            return "/dev/ttyUSB0".into();
        }
        #[allow(unreachable_code)]
        String::new()
    }

    fn sample_station() -> StationModel {
        StationModel {
            id: "station-1".into(),
            name: "Station".into(),
            revision: 1,
            networks: vec![
                Network {
                    id: "eth-1".into(),
                    name: "Ethernet".into(),
                    kind: NetworkKind::Ethernet,
                    endpoint: "eth0".into(),
                    channels: vec![
                        ProtocolChannel {
                            id: "bacnet-ip-1".into(),
                            name: "BACnet/IP".into(),
                            settings: ChannelSettings::BacnetIp {
                                udp_port: DEFAULT_BACNET_IP_PORT,
                            },
                            devices: vec![ProtocolDevice {
                                id: "device-1001".into(),
                                name: "AHU Controller".into(),
                                address: DeviceAddress::BacnetIp {
                                    device_instance: 1001,
                                    host: Some("192.0.2.10".into()),
                                },
                                points: vec![ProtocolPoint {
                                    id: "point-sat".into(),
                                    name: "Supply Air Temperature".into(),
                                    source: PointSource::BacnetObject {
                                        object_type: "analog-input".into(),
                                        instance: 1,
                                        property_id: 85,
                                    },
                                    value_type: PointValueType::F64,
                                    unit: "°C".into(),
                                }],
                            }],
                        },
                        ProtocolChannel {
                            id: "modbus-tcp-1".into(),
                            name: "Modbus TCP".into(),
                            settings: ChannelSettings::ModbusTcp {
                                host: "192.0.2.20".into(),
                                port: 502,
                                timeout_ms: 1000,
                            },
                            devices: vec![],
                        },
                    ],
                },
                Network {
                    id: "rs485-1".into(),
                    name: "RS-485".into(),
                    kind: NetworkKind::SerialRs485,
                    endpoint: sample_serial_endpoint(),
                    channels: vec![
                        ProtocolChannel {
                            id: "modbus-rtu-1".into(),
                            name: "Modbus RTU".into(),
                            settings: ChannelSettings::ModbusRtu {
                                baud_rate: 9600,
                                parity: SerialParity::Even,
                                data_bits: 8,
                                stop_bits: 1,
                                timeout_ms: 1000,
                                rts_mode: RtsMode::None,
                            },
                            devices: vec![ProtocolDevice {
                                id: "rtu-unit-1".into(),
                                name: "Meter".into(),
                                address: DeviceAddress::ModbusRtu { unit_id: 1 },
                                points: vec![ProtocolPoint {
                                    id: "meter-kwh".into(),
                                    name: "Energy".into(),
                                    source: PointSource::ModbusRegister {
                                        table: ModbusRegisterTable::HoldingRegister,
                                        address: 0,
                                        data_type: ModbusDataType::U32,
                                    },
                                    value_type: PointValueType::U64,
                                    unit: "kWh".into(),
                                }],
                            }],
                        },
                        ProtocolChannel {
                            id: "mstp-1".into(),
                            name: "BACnet MS/TP".into(),
                            settings: ChannelSettings::BacnetMstp {
                                baud_rate: 38400,
                                max_master: 127,
                                max_info_frames: 1,
                            },
                            devices: vec![ProtocolDevice {
                                id: "mstp-device-5".into(),
                                name: "VAV Controller".into(),
                                address: DeviceAddress::BacnetMstp {
                                    device_instance: 2005,
                                    mac_address: 5,
                                },
                                points: vec![],
                            }],
                        },
                    ],
                },
            ],
        }
    }

    #[test]
    fn validates_all_four_protocol_channels_in_their_physical_networks() {
        assert_eq!(sample_station().validate(), Ok(()));
    }

    #[test]
    fn rejects_protocol_on_wrong_physical_network() {
        let mut station = sample_station();
        station.networks[1].channels[0].settings = ChannelSettings::ModbusTcp {
            host: "127.0.0.1".into(),
            port: 502,
            timeout_ms: 1000,
        };
        assert_eq!(
            station.validate(),
            Err(StationModelError::InvalidNetworkTransport(
                "modbus-rtu-1".into()
            ))
        );
    }

    #[test]
    fn rejects_duplicate_stable_ids_across_different_object_kinds() {
        let mut station = sample_station();
        station.networks[0].channels[0].devices[0].points[0].id = "eth-1".into();
        assert_eq!(
            station.validate(),
            Err(StationModelError::DuplicateId("eth-1".into()))
        );
    }

    #[test]
    fn rejects_bacnet_objects_on_modbus_channels() {
        let mut station = sample_station();
        station.networks[1].channels[0].devices[0].points[0].source = PointSource::BacnetObject {
            object_type: "analog-input".into(),
            instance: 1,
            property_id: 85,
        };
        assert_eq!(
            station.validate(),
            Err(StationModelError::InvalidPointSource("meter-kwh".into()))
        );
    }

    #[test]
    fn tree_projection_preserves_canonical_ids_and_parent_relationships() {
        let station = sample_station();
        let nodes = project_engineering_tree(&station).unwrap();
        let point = nodes.iter().find(|node| node.id == "meter-kwh").unwrap();
        assert_eq!(point.parent_id.as_deref(), Some("rtu-unit-1"));
        assert_eq!(point.kind, EngineeringTreeNodeKind::Point);
        assert_eq!(point.protocol, Some(ChannelProtocol::ModbusRtu));
    }

    #[test]
    fn rejects_unsupported_station_document_schema_version() {
        let document = StationDocument {
            schema_version: STATION_MODEL_SCHEMA_VERSION + 1,
            station: sample_station(),
        };
        assert_eq!(
            document.validate(),
            Err(StationModelError::UnsupportedSchemaVersion(
                STATION_MODEL_SCHEMA_VERSION + 1
            ))
        );
    }

    #[test]
    fn virtual_network_folder_id_cannot_collide_with_canonical_ids() {
        let station = sample_station();
        let nodes = project_engineering_tree(&station).unwrap();
        let folder = nodes
            .iter()
            .find(|node| node.kind == EngineeringTreeNodeKind::Networks)
            .unwrap();
        assert!(folder.id.starts_with('@'));
        assert!(!valid_id(&folder.id));
    }

    #[test]
    fn rejects_invalid_mstp_mac_address() {
        let mut station = sample_station();
        station.networks[1].channels[1].devices[0].address = DeviceAddress::BacnetMstp {
            device_instance: 2005,
            mac_address: 128,
        };
        assert_eq!(
            station.validate(),
            Err(StationModelError::InvalidDeviceAddress(
                "mstp-device-5".into()
            ))
        );
    }

    #[test]
    fn rejects_invalid_mstp_device_instance() {
        let mut station = sample_station();
        station.networks[1].channels[1].devices[0].address = DeviceAddress::BacnetMstp {
            device_instance: 4_194_304,
            mac_address: 5,
        };
        assert_eq!(
            station.validate(),
            Err(StationModelError::InvalidDeviceAddress(
                "mstp-device-5".into()
            ))
        );
    }

    #[test]
    fn rejects_invalid_modbus_unit_id() {
        let mut station = sample_station();
        station.networks[1].channels[0].devices[0].address =
            DeviceAddress::ModbusRtu { unit_id: 248 };
        assert_eq!(
            station.validate(),
            Err(StationModelError::InvalidDeviceAddress(
                "rtu-unit-1".into()
            ))
        );
    }
}

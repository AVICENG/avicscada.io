//! Typed Modbus profile contracts recovered from Niagara Modbus XML families.
//!
//! This module models profile identity and profile-specific configuration.
//! It does not execute polling or publish server registers; those remain
//! Station Runtime responsibilities. Physical Point identity remains owned by
//! StationDomainDocument and is referenced here by stable Point ID.
use crate::modbus_mapping_contract::{PollRate, RegisterSpace};
use crate::station_model::{PointOwner, StationDomainDocument};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MODBUS_PROFILE_SCHEMA_VERSION: u16 = 1;
pub const MAX_MODBUS_POLL_GROUPS: usize = 4096;
pub const MAX_MODBUS_REGISTER_RANGES: usize = 65_536;
pub const MAX_MODBUS_PROFILE_POINT_REFS: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModbusProfileKind {
    Client,
    Server,
    TcpDevice,
    TcpGateway,
    TcpSlave,
    Slave,
    Async,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModbusDriverProfileDocument {
    pub schema_version: u16,
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub driver_id: String,
    pub driver_revision: u64,
    pub revision: u64,
    pub profile: ModbusDriverProfile,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModbusDriverProfile {
    /// Niagara modbusCore Client role. Poll execution is not performed here.
    Client { poll_groups: Vec<ModbusPollGroup> },
    /// Niagara modbusCore Server role. Publishing is not performed here.
    Server {
        register_ranges: Vec<ModbusRegisterRange>,
    },
    /// Niagara modbusTcp Network/Device family.
    TcpDevice,
    /// Niagara modbusTcp Gateway/GatewayDevice family.
    TcpGateway,
    /// Distinct Niagara modbusTcpSlave family.
    TcpSlave,
    /// Distinct Niagara modbusSlave family.
    Slave,
    /// Distinct Niagara modbusAsync family. Transport is deliberately not
    /// inferred from this profile name; it is configured by Driver transport.
    Async,
}

impl ModbusDriverProfile {
    pub const fn kind(&self) -> ModbusProfileKind {
        match self {
            Self::Client { .. } => ModbusProfileKind::Client,
            Self::Server { .. } => ModbusProfileKind::Server,
            Self::TcpDevice => ModbusProfileKind::TcpDevice,
            Self::TcpGateway => ModbusProfileKind::TcpGateway,
            Self::TcpSlave => ModbusProfileKind::TcpSlave,
            Self::Slave => ModbusProfileKind::Slave,
            Self::Async => ModbusProfileKind::Async,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModbusPollGroup {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub poll_rate: PollRate,
    /// Stable references to canonical Station Point IDs; no duplicate points.
    pub point_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModbusRegisterRange {
    pub id: String,
    pub name: String,
    pub unit_id: u8,
    pub space: RegisterSpace,
    pub start_address: u16,
    pub count: u16,
    /// Canonical Station Point IDs exposed by this range.
    pub point_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModbusProfileError {
    UnsupportedSchemaVersion,
    InvalidDriverIdentity,
    InvalidRevision,
    DriverNotFound,
    DriverRevisionMismatch,
    WrongProtocol,
    InvalidProfileShape,
    TooManyPollGroups,
    TooManyRegisterRanges,
    InvalidId(String),
    DuplicateId(String),
    InvalidName(String),
    EmptyPointSet(String),
    TooManyPointReferences,
    DuplicatePointReference(String),
    UnknownPoint(String),
    PointOwnedByDifferentDriver(String),
    InvalidUnitId(String),
    InvalidRegisterRange(String),
    OverlappingRegisterRanges(String),
}

impl ModbusDriverProfileDocument {
    /// Validate profile identity and all Point references against one canonical
    /// Station snapshot. The caller must commit this document in the same
    /// transaction generation as the Station document.
    pub fn validate_against(
        &self,
        station_document: &StationDomainDocument,
        station_id: &str,
    ) -> Result<(), ModbusProfileError> {
        if self.schema_version != MODBUS_PROFILE_SCHEMA_VERSION {
            return Err(ModbusProfileError::UnsupportedSchemaVersion);
        }
        if self.project_id.trim().is_empty()
            || self.application_id.trim().is_empty()
            || self.station_id.trim().is_empty()
            || self.driver_id.trim().is_empty()
            || self.driver_id.len() > 128
        {
            return Err(ModbusProfileError::InvalidDriverIdentity);
        }
        if self.driver_revision == 0 || self.revision == 0 {
            return Err(ModbusProfileError::InvalidRevision);
        }
        let station = station_document
            .stations
            .iter()
            .find(|station| station.id == station_id)
            .ok_or(ModbusProfileError::DriverNotFound)?;
        let driver = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .find(|driver| driver.id == self.driver_id)
            .ok_or(ModbusProfileError::DriverNotFound)?;
        if driver.revision != self.driver_revision {
            return Err(ModbusProfileError::DriverRevisionMismatch);
        }
        let manifest = station_document
            .driver_catalog
            .iter()
            .find(|manifest| {
                manifest.id == driver.manifest_id && manifest.version == driver.manifest_version
            })
            .ok_or(ModbusProfileError::WrongProtocol)?;
        if !manifest.protocol.0.eq_ignore_ascii_case("modbus") {
            return Err(ModbusProfileError::WrongProtocol);
        }

        match &self.profile {
            ModbusDriverProfile::Client { poll_groups } => {
                if poll_groups.len() > MAX_MODBUS_POLL_GROUPS {
                    return Err(ModbusProfileError::TooManyPollGroups);
                }
                let mut ids = BTreeSet::new();
                let mut references = 0usize;
                for group in poll_groups {
                    validate_id(&group.id)?;
                    validate_name(&group.name)?;
                    if !ids.insert(group.id.as_str()) {
                        return Err(ModbusProfileError::DuplicateId(group.id.clone()));
                    }
                    validate_point_refs(
                        &group.id,
                        &group.point_ids,
                        &mut references,
                        station.points.as_slice(),
                        Some(&self.driver_id),
                    )?;
                }
            }
            ModbusDriverProfile::Server { register_ranges } => {
                if register_ranges.len() > MAX_MODBUS_REGISTER_RANGES {
                    return Err(ModbusProfileError::TooManyRegisterRanges);
                }
                let mut ids = BTreeSet::new();
                let mut references = 0usize;
                let mut occupied = BTreeSet::new();
                for range in register_ranges {
                    validate_id(&range.id)?;
                    validate_name(&range.name)?;
                    if !ids.insert(range.id.as_str()) {
                        return Err(ModbusProfileError::DuplicateId(range.id.clone()));
                    }
                    if range.unit_id == 0 || range.unit_id > 247 {
                        return Err(ModbusProfileError::InvalidUnitId(range.id.clone()));
                    }
                    let max_count = if range.space.is_bit_space() {
                        2000
                    } else {
                        125
                    };
                    if range.count == 0
                        || range.count > max_count
                        || range.start_address.checked_add(range.count - 1).is_none()
                    {
                        return Err(ModbusProfileError::InvalidRegisterRange(range.id.clone()));
                    }
                    let last_address = range.start_address + range.count - 1;
                    for address in range.start_address..=last_address {
                        if !occupied.insert((range.unit_id, range.space, address)) {
                            return Err(ModbusProfileError::OverlappingRegisterRanges(
                                range.id.clone(),
                            ));
                        }
                    }
                    validate_point_refs(
                        &range.id,
                        &range.point_ids,
                        &mut references,
                        station.points.as_slice(),
                        None,
                    )?;
                }
            }
            ModbusDriverProfile::TcpDevice
            | ModbusDriverProfile::TcpGateway
            | ModbusDriverProfile::TcpSlave => {
                if !matches!(
                    &driver.transport,
                    crate::station_model::TransportBinding::Ip { .. }
                ) {
                    return Err(ModbusProfileError::InvalidProfileShape);
                }
            }
            // Generic Niagara Slave remains distinct from TcpSlave; the
            // transport is explicit in the Driver binding, not inferred here.
            ModbusDriverProfile::Slave => {}
            // Async transport remains explicit in Driver.transport and is not
            // inferred from the Niagara module/profile identifier.
            ModbusDriverProfile::Async => {}
        }
        Ok(())
    }
}

fn validate_point_refs(
    owner_id: &str,
    point_ids: &[String],
    total: &mut usize,
    points: &[crate::station_model::Point],
    expected_driver_id: Option<&str>,
) -> Result<(), ModbusProfileError> {
    if point_ids.is_empty() {
        return Err(ModbusProfileError::EmptyPointSet(owner_id.to_owned()));
    }
    *total = total.saturating_add(point_ids.len());
    if *total > MAX_MODBUS_PROFILE_POINT_REFS {
        return Err(ModbusProfileError::TooManyPointReferences);
    }
    let mut ids = BTreeSet::new();
    for point_id in point_ids {
        if !ids.insert(point_id.as_str()) {
            return Err(ModbusProfileError::DuplicatePointReference(
                point_id.clone(),
            ));
        }
        let point = points
            .iter()
            .find(|point| point.id == *point_id)
            .ok_or_else(|| ModbusProfileError::UnknownPoint(point_id.clone()))?;
        if let Some(expected_driver_id) = expected_driver_id {
            match &point.owner {
                PointOwner::Physical {
                    driver_id: owner, ..
                } if owner == expected_driver_id => {}
                _ => {
                    return Err(ModbusProfileError::PointOwnedByDifferentDriver(
                        point_id.clone(),
                    ))
                }
            }
        }
    }
    Ok(())
}

fn validate_id(value: &str) -> Result<(), ModbusProfileError> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
    {
        return Err(ModbusProfileError::InvalidId(value.to_owned()));
    }
    Ok(())
}

fn validate_name(value: &str) -> Result<(), ModbusProfileError> {
    if value.trim().is_empty() || value.len() > 256 {
        return Err(ModbusProfileError::InvalidName(value.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::station_model::{
        Device, DriverInstance, DriverManifest, Network, NetworkKind, Point, PointAccess,
        PointDirection, PointOwner, PointValueType, ProtocolId, QualitySemantics, ScalarType,
        Station, TransportBinding, TransportKind, UnitDimension, STATION_MODEL_SCHEMA_VERSION,
    };

    fn station_fixture() -> StationDomainDocument {
        StationDomainDocument {
            schema_version: STATION_MODEL_SCHEMA_VERSION,
            project_id: "project".into(),
            application_id: "app".into(),
            application_revision: 1,
            revision: 1,
            driver_catalog: vec![DriverManifest {
                id: "modbus".into(),
                version: 1,
                protocol: ProtocolId("modbus".into()),
                supported_transports: vec![TransportKind::Ip, TransportKind::Serial],
            }],
            stations: vec![Station {
                id: "station".into(),
                name: "Station".into(),
                revision: 1,
                networks: vec![Network {
                    id: "network".into(),
                    name: "Modbus".into(),
                    revision: 1,
                    kind: NetworkKind::Ip,
                    drivers: vec![DriverInstance {
                        id: "driver".into(),
                        name: "Modbus TCP".into(),
                        revision: 3,
                        manifest_id: "modbus".into(),
                        manifest_version: 1,
                        transport: TransportBinding::Ip {
                            host: "127.0.0.1".into(),
                            port: 502,
                        },
                        devices: vec![Device {
                            id: "device".into(),
                            name: "Device".into(),
                            revision: 1,
                            protocol_address: "1".into(),
                            origin: Default::default(),
                            verified_identity: None,
                            port_id: None,
                        }],
                        bacnet_ports: vec![],
                    }],
                }],
                points: vec![Point {
                    id: "point.temp".into(),
                    name: "Temperature".into(),
                    revision: 1,
                    value_type: PointValueType {
                        scalar: ScalarType::F64,
                        dimension: UnitDimension::Temperature,
                        unit_code: "degC".into(),
                    },
                    direction: PointDirection::Input,
                    access: PointAccess::ReadOnly,
                    owner: PointOwner::Physical {
                        network_id: "network".into(),
                        driver_id: "driver".into(),
                        device_id: "device".into(),
                        source_binding: "holding:0".into(),
                    },
                    quality_semantics: QualitySemantics::ReportedBySource,
                    bacnet_proxy: None,
                }],
                bacnet_schedules: vec![],
            }],
            discovery_inbox: vec![],
        }
    }

    fn document(profile: ModbusDriverProfile) -> ModbusDriverProfileDocument {
        ModbusDriverProfileDocument {
            schema_version: MODBUS_PROFILE_SCHEMA_VERSION,
            project_id: "project".into(),
            application_id: "app".into(),
            station_id: "station".into(),
            driver_id: "driver".into(),
            driver_revision: 3,
            revision: 1,
            profile,
        }
    }

    #[test]
    fn client_poll_group_references_canonical_station_point() {
        let station = station_fixture();
        let profile = document(ModbusDriverProfile::Client {
            poll_groups: vec![ModbusPollGroup {
                id: "fast".into(),
                name: "Fast".into(),
                enabled: true,
                poll_rate: PollRate::Fast,
                point_ids: vec!["point.temp".into()],
            }],
        });
        assert!(profile.validate_against(&station, "station").is_ok());
    }

    #[test]
    fn rejects_point_owned_by_another_driver() {
        let mut station = station_fixture();
        station.stations[0].points[0].owner = PointOwner::Virtual;
        let profile = document(ModbusDriverProfile::Client {
            poll_groups: vec![ModbusPollGroup {
                id: "fast".into(),
                name: "Fast".into(),
                enabled: true,
                poll_rate: PollRate::Fast,
                point_ids: vec!["point.temp".into()],
            }],
        });
        assert_eq!(
            profile.validate_against(&station, "station"),
            Err(ModbusProfileError::PointOwnedByDifferentDriver(
                "point.temp".into(),
            ))
        );
    }

    #[test]
    fn server_rejects_overlapping_register_ranges() {
        let station = station_fixture();
        let profile = document(ModbusDriverProfile::Server {
            register_ranges: vec![
                ModbusRegisterRange {
                    id: "range-a".into(),
                    name: "A".into(),
                    unit_id: 1,
                    space: RegisterSpace::HoldingRegister,
                    start_address: 0,
                    count: 10,
                    point_ids: vec!["point.temp".into()],
                },
                ModbusRegisterRange {
                    id: "range-b".into(),
                    name: "B".into(),
                    unit_id: 1,
                    space: RegisterSpace::HoldingRegister,
                    start_address: 9,
                    count: 4,
                    point_ids: vec!["point.temp".into()],
                },
            ],
        });
        assert_eq!(
            profile.validate_against(&station, "station"),
            Err(ModbusProfileError::OverlappingRegisterRanges(
                "range-b".into(),
            ))
        );
    }

    #[test]
    fn async_profile_does_not_infer_transport() {
        let mut station = station_fixture();
        let driver = &mut station.stations[0].networks[0].drivers[0];
        driver.transport = TransportBinding::Virtual;
        station.stations[0].networks[0].kind = NetworkKind::Virtual;
        station.driver_catalog[0]
            .supported_transports
            .push(TransportKind::Virtual);
        let profile = document(ModbusDriverProfile::Async);
        assert!(profile.validate_against(&station, "station").is_ok());
    }

    #[test]
    fn tcp_slave_requires_ip_transport() {
        let station = station_fixture();
        let profile = document(ModbusDriverProfile::TcpSlave);
        assert!(profile.validate_against(&station, "station").is_ok());
    }
}

//! Canonical, configuration-only Station domain model.
//!
//! This module defines Station → Network → Driver Instance → Device and
//! Station-owned Point identities. Discovery observations are deliberately
//! stored in a separate inbox and are never promoted by validation.
//! Live values, timestamps, quality, connection state and diagnostics belong
//! to a Runtime overlay and are intentionally absent from these structures.

use crate::bacnet_port_contract::{validate_bacnet_port_set, BacnetNetworkPort};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const STATION_MODEL_SCHEMA_VERSION: u16 = 1;
pub const MAX_STATION_ENTITIES: usize = 100_000;
pub const MAX_MODEL_ID_BYTES: usize = 128;
pub const MAX_STATION_DOCUMENT_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_DISPLAY_NAME_BYTES: usize = 256;

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_MODEL_ID_BYTES
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-/".contains(&b))
}

fn valid_name(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= MAX_DISPLAY_NAME_BYTES
}

/// Parse the two canonical BACnet address forms already used by Station
/// Devices. The device instance is identity, not a host/port suffix guess.
pub fn bacnet_device_instance_from_address(address: &str) -> Option<u32> {
    address
        .strip_prefix("device:")
        .or_else(|| {
            address
                .rsplit_once("/device-instance/")
                .map(|(_, value)| value)
        })
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value <= 4_194_302)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationDomainDocument {
    pub schema_version: u16,
    pub project_id: String,
    pub application_id: String,
    /// Application revision this station configuration was authored against.
    pub application_revision: u64,
    pub revision: u64,
    pub driver_catalog: Vec<DriverManifest>,
    pub stations: Vec<Station>,
    pub discovery_inbox: Vec<DiscoveryObservation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverManifest {
    /// Catalog identity, independent of configured driver instances.
    pub id: String,
    pub version: u16,
    pub protocol: ProtocolId,
    pub supported_transports: Vec<TransportKind>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProtocolId(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    Ip,
    Serial,
    Virtual,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Station {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub networks: Vec<Network>,
    /// Points are owned once by the Station. Physical device membership is a
    /// typed reference in PointOwner, not a second embedded copy.
    pub points: Vec<Point>,
    /// Niagara Schedule Manager components imported into this Station.
    #[serde(default)]
    pub schedules: Vec<StationSchedule>,
    /// Niagara Calendar components imported into this Station.
    #[serde(default)]
    pub calendars: Vec<StationCalendar>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub kind: NetworkKind,
    pub drivers: Vec<DriverInstance>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkKind {
    Ip,
    Serial,
    Virtual,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverInstance {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub manifest_id: String,
    pub manifest_version: u16,
    pub transport: TransportBinding,
    /// Additional Niagara-style BACnet link ports. Empty for legacy and non-BACnet drivers.
    #[serde(default)]
    pub bacnet_ports: Vec<BacnetNetworkPort>,
    pub devices: Vec<Device>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TransportBinding {
    Ip { host: String, port: u16 },
    Serial { port_name: String, baud_rate: u32 },
    Virtual,
}

impl TransportBinding {
    pub fn kind(&self) -> TransportKind {
        match self {
            Self::Ip { .. } => TransportKind::Ip,
            Self::Serial { .. } => TransportKind::Serial,
            Self::Virtual => TransportKind::Virtual,
        }
    }
}

/// Provenance is assigned by trusted Host provisioning, never inferred from
/// an address, device name, or Worker-supplied discovery payload.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceOrigin {
    #[default]
    Unknown,
    Simulator,
    RealDevice,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub revision: u64,
    /// Protocol-native address, scoped to this driver instance.
    pub protocol_address: String,
    /// Canonical BACnet link port that discovered/reaches this device. None for legacy records.
    #[serde(default)]
    pub port_id: Option<String>,
    /// Provenance from the trusted Worker profile; legacy records remain unknown.
    #[serde(default)]
    pub origin: DeviceOrigin,
    /// None means identity is unknown. The core never guesses it.
    pub verified_identity: Option<VerifiedDeviceIdentity>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StationScheduleKind {
    Boolean,
    Numeric,
    Enumerated,
    String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationSchedule {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub device_instance: u32,
    pub object_instance: u32,
    pub kind: StationScheduleKind,
    pub data_type: Option<String>,
    pub description: Option<String>,
    pub weekly_schedule: crate::bacnet_schedule_import::BacnetWeeklySchedule,
    pub exception_schedule_count: u32,
    pub exception_events: Vec<crate::bacnet_schedule_import::BacnetSpecialEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationCalendar {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub device_instance: u32,
    pub object_instance: u32,
    pub description: Option<String>,
    pub entries: Vec<crate::bacnet_schedule_import::BacnetCalendarEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedDeviceIdentity {
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub evidence_ids: Vec<String>,
    /// Immutable evidence captured when the identity was verified.
    pub evidence: Vec<IdentityEvidence>,
    /// Confidence in basis points: 0..=10_000.
    pub confidence_basis_points: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub value_type: PointValueType,
    pub direction: PointDirection,
    pub access: PointAccess,
    pub owner: PointOwner,
    pub quality_semantics: QualitySemantics,
    /// BACnet ProxyExt binding. None for non-BACnet and virtual points.
    #[serde(default)]
    pub bacnet_proxy: Option<BacnetProxyExt>,
}

/// Native equivalent of Niagara BacnetProxyExt's protocol object/property
/// binding. Runtime value and quality remain in Point Runtime, not here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetProxyExt {
    pub device_instance: u32,
    pub object_type: u32,
    pub object_instance: u32,
    pub property_id: u32,
    /// None means BACNET_ARRAY_ALL; Some(0) is the array length, not a point ELEMENT.
    pub array_index: Option<u32>,
    /// BACnet command priority, 1..=16. Default for SCADA writes is 16.
    pub write_priority: u8,
}

impl BacnetProxyExt {
    pub fn is_valid(&self) -> bool {
        self.device_instance <= 4_194_302
            && self.object_type < 64
            && self.object_instance <= 4_194_302
            && self.property_id <= 4_194_303
            && self
                .array_index
                .is_none_or(|index| (1..=4_194_303).contains(&index))
            && (1..=16).contains(&self.write_priority)
    }

    /// Build the signed Worker Data Plane address for this ProxyExt.
    /// Write priority stays in the engineering model and is never delegated
    /// to the telemetry publisher.
    pub fn to_worker_binding(&self, point_id: &str) -> serde_json::Value {
        let mut binding = serde_json::Map::new();
        binding.insert(
            "device_instance".into(),
            serde_json::json!(self.device_instance),
        );
        binding.insert("object_type".into(), serde_json::json!(self.object_type));
        binding.insert(
            "object_instance".into(),
            serde_json::json!(self.object_instance),
        );
        binding.insert("property_id".into(), serde_json::json!(self.property_id));
        if let Some(array_index) = self.array_index {
            binding.insert("array_index".into(), serde_json::json!(array_index));
        }
        binding.insert("point_id".into(), serde_json::json!(point_id));
        serde_json::Value::Object(binding)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalarType {
    Bool,
    I32,
    I64,
    U32,
    U64,
    F32,
    F64,
    String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitDimension {
    Dimensionless,
    Temperature,
    Pressure,
    Flow,
    Length,
    Time,
    Electrical,
    Energy,
    Humidity,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointValueType {
    pub scalar: ScalarType,
    pub dimension: UnitDimension,
    /// Stable unit code, e.g. "degC", "Pa", "m3/h"; not a display label.
    pub unit_code: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointDirection {
    Input,
    Output,
    Bidirectional,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointAccess {
    ReadOnly,
    WriteOnly,
    ReadWrite,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PointOwner {
    Physical {
        network_id: String,
        driver_id: String,
        device_id: String,
        /// Protocol object/property reference, not a live value.
        source_binding: String,
    },
    Virtual,
    FbdDerived {
        application_id: String,
        block_id: String,
        port_id: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualitySemantics {
    ReportedBySource,
    DerivedFromInputs,
    NotProvidedBySource,
}

/// Raw observation from a C Worker or another explicitly named discovery
/// source. It is not a configured Device and cannot appear in the equipment
/// tree until a separate, authorized acceptance command creates one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryObservation {
    pub id: String,
    pub source_driver_id: String,
    /// Port provenance injected by the trusted Supervisor, never trusted from Worker payload.
    #[serde(default)]
    pub port_id: Option<String>,
    pub protocol: ProtocolId,
    pub protocol_address: String,
    /// Injected by the trusted Host after validating the Worker response.
    /// Older observations intentionally deserialize as Unknown.
    #[serde(default)]
    pub origin: DeviceOrigin,
    pub observed_at_unix_ms: u64,
    pub confidence_basis_points: u16,
    pub identity_evidence: Vec<IdentityEvidence>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityEvidence {
    pub id: String,
    pub field: IdentityField,
    pub value: String,
    pub source: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentityField {
    Manufacturer,
    Model,
    Firmware,
    VendorIdentifier,
    ProductIdentifier,
    ObjectName,
    ObjectListCount,
    ProtocolServicesSupported,
    ApplicationSoftwareVersion,
    CharacterSet,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationModelError {
    UnsupportedSchema(u16),
    DocumentTooLarge,
    Serialization(String),
    InvalidProjectId,
    InvalidApplicationId,
    InvalidDocumentRevision,
    InvalidId(String),
    DuplicateId(String),
    InvalidName(String),
    InvalidRevision(String),
    TooManyEntities,
    InvalidManifest(String),
    DuplicateManifestVersion {
        id: String,
        version: u16,
    },
    UnknownManifest {
        driver_id: String,
        manifest_id: String,
    },
    UnsupportedTransport {
        driver_id: String,
    },
    NetworkTransportMismatch {
        network_id: String,
        driver_id: String,
    },
    InvalidTransport(String),
    InvalidBacnetPortSet(String),
    UnknownBacnetPort {
        entity_id: String,
        port_id: String,
    },
    InvalidDeviceAddress(String),
    ConflictingDeviceAddress {
        driver_id: String,
        address: String,
    },
    InvalidVerifiedIdentity(String),
    InvalidPointType(String),
    InvalidPointAccess(String),
    InvalidPointOwner(String),
    InvalidBacnetProxyExt(String),
    InvalidBacnetSchedule(String),
    UnknownPointNetwork(String),
    UnknownPointDriver(String),
    UnknownPointDevice(String),
    InvalidDiscoveryObservation(String),
    UnknownDiscoveryDriver(String),
    DiscoveryProtocolMismatch(String),
    RevisionConflict {
        expected: u64,
        actual: u64,
    },
    InvalidNextRevision {
        expected: u64,
        actual: u64,
    },
    IdentityChanged,
}

/// Validate the complete immutable configuration snapshot. This is a pure
/// validator; the durable store must commit only after an atomic CAS succeeds.
pub fn validate_station_document(
    document: &StationDomainDocument,
) -> Result<(), StationModelError> {
    if document.schema_version != STATION_MODEL_SCHEMA_VERSION {
        return Err(StationModelError::UnsupportedSchema(
            document.schema_version,
        ));
    }
    if !valid_id(&document.project_id) {
        return Err(StationModelError::InvalidProjectId);
    }
    if !valid_id(&document.application_id) {
        return Err(StationModelError::InvalidApplicationId);
    }
    if document.application_revision == 0 || document.revision == 0 {
        return Err(StationModelError::InvalidDocumentRevision);
    }

    let entity_count = document.driver_catalog.len()
        + document.stations.len()
        + document.discovery_inbox.len()
        + document
            .stations
            .iter()
            .map(|s| {
                s.networks.len()
                    + s.points.len()
                    + s.schedules.len()
                    + s.calendars.len()
                    + s.schedules
                        .iter()
                        .map(|schedule| {
                            schedule.exception_events.len()
                                + schedule
                                    .weekly_schedule
                                    .days
                                    .iter()
                                    .map(Vec::len)
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
                    + s.calendars
                        .iter()
                        .map(|calendar| calendar.entries.len())
                        .sum::<usize>()
                    + s.networks
                        .iter()
                        .map(|n| {
                            n.drivers.len()
                                + n.drivers.iter().map(|d| d.devices.len()).sum::<usize>()
                        })
                        .sum::<usize>()
            })
            .sum::<usize>();
    if entity_count > MAX_STATION_ENTITIES {
        return Err(StationModelError::TooManyEntities);
    }

    let mut ids = BTreeSet::new();
    let mut manifests = BTreeMap::new();
    for manifest in &document.driver_catalog {
        if !valid_id(&manifest.id)
            || manifest.version == 0
            || manifest.protocol.0.trim().is_empty()
            || manifest.supported_transports.is_empty()
        {
            return Err(StationModelError::InvalidManifest(manifest.id.clone()));
        }
        if manifests
            .insert((manifest.id.as_str(), manifest.version), manifest)
            .is_some()
        {
            return Err(StationModelError::DuplicateManifestVersion {
                id: manifest.id.clone(),
                version: manifest.version,
            });
        }
    }

    for station in &document.stations {
        validate_identity(&mut ids, &station.id, &station.name, station.revision)?;

        let mut network_ids = BTreeSet::new();
        let mut device_index: BTreeMap<&str, (&Network, &DriverInstance, &Device)> =
            BTreeMap::new();

        for network in &station.networks {
            validate_identity(&mut ids, &network.id, &network.name, network.revision)?;
            if !network_ids.insert(network.id.as_str()) {
                return Err(StationModelError::DuplicateId(network.id.clone()));
            }
            let mut driver_ids = BTreeSet::new();
            for driver in &network.drivers {
                validate_identity(&mut ids, &driver.id, &driver.name, driver.revision)?;
                if !driver_ids.insert(driver.id.as_str()) {
                    return Err(StationModelError::DuplicateId(driver.id.clone()));
                }
                let manifest = manifests
                    .get(&(driver.manifest_id.as_str(), driver.manifest_version))
                    .ok_or_else(|| StationModelError::UnknownManifest {
                        driver_id: driver.id.clone(),
                        manifest_id: driver.manifest_id.clone(),
                    })?;
                let transport = driver.transport.kind();
                if !manifest.supported_transports.contains(&transport) {
                    return Err(StationModelError::UnsupportedTransport {
                        driver_id: driver.id.clone(),
                    });
                }
                let expected_network = match network.kind {
                    NetworkKind::Ip => TransportKind::Ip,
                    NetworkKind::Serial => TransportKind::Serial,
                    NetworkKind::Virtual => TransportKind::Virtual,
                };
                if transport != expected_network {
                    return Err(StationModelError::NetworkTransportMismatch {
                        network_id: network.id.clone(),
                        driver_id: driver.id.clone(),
                    });
                }
                validate_transport(&driver.transport, &driver.id)?;
                if !driver.bacnet_ports.is_empty()
                    && (manifest.protocol.0 != "bacnet"
                        || driver
                            .bacnet_ports
                            .iter()
                            .any(|port| port.identity.network_id != network.id)
                        || validate_bacnet_port_set(&driver.bacnet_ports).is_err())
                {
                    return Err(StationModelError::InvalidBacnetPortSet(driver.id.clone()));
                }
                let mut addresses = BTreeSet::new();
                for device in &driver.devices {
                    validate_identity(&mut ids, &device.id, &device.name, device.revision)?;
                    if !valid_name(&device.protocol_address) {
                        return Err(StationModelError::InvalidDeviceAddress(device.id.clone()));
                    }
                    if let Some(port_id) = device.port_id.as_deref() {
                        if !driver
                            .bacnet_ports
                            .iter()
                            .any(|port| port.identity.port_id == port_id)
                        {
                            return Err(StationModelError::UnknownBacnetPort {
                                entity_id: device.id.clone(),
                                port_id: port_id.to_owned(),
                            });
                        }
                    }
                    if !addresses.insert(device.protocol_address.as_str()) {
                        return Err(StationModelError::ConflictingDeviceAddress {
                            driver_id: driver.id.clone(),
                            address: device.protocol_address.clone(),
                        });
                    }
                    if let Some(identity) = &device.verified_identity {
                        let evidence_ids: BTreeSet<&str> = identity
                            .evidence
                            .iter()
                            .map(|evidence| evidence.id.as_str())
                            .collect();
                        let listed_ids: BTreeSet<&str> =
                            identity.evidence_ids.iter().map(String::as_str).collect();
                        let manufacturer_supported =
                            identity.manufacturer.as_ref().is_none_or(|value| {
                                identity.evidence.iter().any(|e| {
                                    e.field == IdentityField::Manufacturer && &e.value == value
                                })
                            });
                        let model_supported = identity.model.as_ref().is_none_or(|value| {
                            identity
                                .evidence
                                .iter()
                                .any(|e| e.field == IdentityField::Model && &e.value == value)
                        });
                        if identity.evidence_ids.is_empty()
                            || identity.evidence.is_empty()
                            || identity.confidence_basis_points > 10_000
                            || identity
                                .manufacturer
                                .as_deref()
                                .is_some_and(|v| !valid_name(v))
                            || identity.model.as_deref().is_some_and(|v| !valid_name(v))
                            || (identity.manufacturer.is_none() && identity.model.is_none())
                            || evidence_ids.len() != identity.evidence.len()
                            || listed_ids != evidence_ids
                            || !manufacturer_supported
                            || !model_supported
                        {
                            return Err(StationModelError::InvalidVerifiedIdentity(
                                device.id.clone(),
                            ));
                        }
                        for evidence in &identity.evidence {
                            if !valid_id(&evidence.id)
                                || !valid_name(&evidence.value)
                                || !valid_name(&evidence.source)
                            {
                                return Err(StationModelError::InvalidVerifiedIdentity(
                                    device.id.clone(),
                                ));
                            }
                        }
                    }
                    device_index.insert(device.id.as_str(), (network, driver, device));
                }
            }
        }

        // Point IDs are scoped to their owning Station. The canonical
        // reference is (station_id, point_id), so independent Stations may
        // legitimately reuse a local Point ID.
        let mut imported_objects = BTreeSet::new();
        for schedule in &station.schedules {
            validate_identity(&mut ids, &schedule.id, &schedule.name, schedule.revision)?;
            if schedule.device_instance > 4_194_302
                || schedule.object_instance > 4_194_302
                || !valid_name(&schedule.name)
                || schedule.data_type.as_ref().is_some_and(|value| !valid_name(value))
                || schedule.description.as_ref().is_some_and(|value| value.len() > 4096)
                || !schedule.weekly_schedule.is_valid()
                || schedule.exception_schedule_count as usize != schedule.exception_events.len()
                || schedule.exception_events.iter().any(|event| !event.is_valid())
                || {
                    let component_kind = match schedule.kind {
                        StationScheduleKind::Boolean => crate::bacnet_schedule_import::BacnetScheduleComponentKind::BooleanSchedule,
                        StationScheduleKind::Numeric => crate::bacnet_schedule_import::BacnetScheduleComponentKind::NumericSchedule,
                        StationScheduleKind::Enumerated => crate::bacnet_schedule_import::BacnetScheduleComponentKind::EnumSchedule,
                        StationScheduleKind::String => crate::bacnet_schedule_import::BacnetScheduleComponentKind::StringSchedule,
                    };
                    schedule.weekly_schedule.days.iter().flatten().any(|item| {
                        !crate::bacnet_schedule_import::schedule_value_matches_component(
                            component_kind, &item.value
                        )
                    }) || schedule.exception_events.iter().any(|event| {
                        event.time_values.iter().any(|item| {
                            !crate::bacnet_schedule_import::schedule_value_matches_component(
                                component_kind, &item.value
                            )
                        })
                    })
                }
                || schedule.exception_events.iter().any(|event| {
                    matches!(
                        &event.period,
                        crate::bacnet_schedule_import::BacnetExceptionPeriod::CalendarReference { instance, .. }
                            if !station.calendars.iter().any(|calendar| {
                                calendar.device_instance == schedule.device_instance
                                    && calendar.object_instance == *instance
                            })
                    )
                })
                || station.points.iter().any(|point| point.id == schedule.id)
                || !imported_objects.insert((schedule.device_instance, 17, schedule.object_instance))
                || !station.networks.iter().flat_map(|network| network.drivers.iter())
                    .filter(|driver| manifests.get(&(driver.manifest_id.as_str(), driver.manifest_version))
                        .is_some_and(|manifest| manifest.protocol.0 == "bacnet"))
                    .flat_map(|driver| driver.devices.iter())
                    .any(|device| bacnet_device_instance_from_address(&device.protocol_address) == Some(schedule.device_instance))
            {
                return Err(StationModelError::InvalidBacnetSchedule(schedule.id.clone()));
            }
        }
        for calendar in &station.calendars {
            validate_identity(&mut ids, &calendar.id, &calendar.name, calendar.revision)?;
            if calendar.device_instance > 4_194_302
                || calendar.object_instance > 4_194_302
                || calendar
                    .description
                    .as_ref()
                    .is_some_and(|value| value.len() > 4096)
                || calendar.entries.len() > crate::bacnet_schedule_import::MAX_CALENDAR_ENTRIES
                || station.points.iter().any(|point| point.id == calendar.id)
                || !imported_objects.insert((calendar.device_instance, 6, calendar.object_instance))
                || !station
                    .networks
                    .iter()
                    .flat_map(|network| network.drivers.iter())
                    .filter(|driver| {
                        manifests
                            .get(&(driver.manifest_id.as_str(), driver.manifest_version))
                            .is_some_and(|manifest| manifest.protocol.0 == "bacnet")
                    })
                    .flat_map(|driver| driver.devices.iter())
                    .any(|device| {
                        bacnet_device_instance_from_address(&device.protocol_address)
                            == Some(calendar.device_instance)
                    })
                || calendar.entries.iter().any(|entry| !entry.is_valid())
            {
                return Err(StationModelError::InvalidBacnetSchedule(
                    calendar.id.clone(),
                ));
            }
        }

        let mut point_ids = BTreeSet::new();
        for point in &station.points {
            validate_identity(&mut point_ids, &point.id, &point.name, point.revision)?;
            if !valid_id(&point.value_type.unit_code) {
                return Err(StationModelError::InvalidPointType(point.id.clone()));
            }
            // FBD-derived Outputs are calculated internally and exposed
            // as read-only values. Physical/Virtual Outputs still require a
            // writable access mode because they represent command targets.
            let access_valid = match (&point.owner, point.direction) {
                (PointOwner::FbdDerived { .. }, PointDirection::Output) => {
                    point.access == PointAccess::ReadOnly
                }
                (_, PointDirection::Input) => point.access != PointAccess::WriteOnly,
                (_, PointDirection::Output) => point.access != PointAccess::ReadOnly,
                (_, PointDirection::Bidirectional) => point.access == PointAccess::ReadWrite,
            };
            if !access_valid {
                return Err(StationModelError::InvalidPointAccess(point.id.clone()));
            }
            if let Some(proxy) = &point.bacnet_proxy {
                if !proxy.is_valid() {
                    return Err(StationModelError::InvalidBacnetProxyExt(point.id.clone()));
                }
                let PointOwner::Physical {
                    driver_id,
                    device_id,
                    ..
                } = &point.owner
                else {
                    return Err(StationModelError::InvalidBacnetProxyExt(point.id.clone()));
                };
                let (_, _, device) = device_index
                    .get(device_id.as_str())
                    .copied()
                    .ok_or_else(|| StationModelError::UnknownPointDevice(device_id.clone()))?;
                if bacnet_device_instance_from_address(&device.protocol_address)
                    .is_some_and(|instance| instance != proxy.device_instance)
                {
                    return Err(StationModelError::InvalidBacnetProxyExt(point.id.clone()));
                }
                let driver_is_bacnet = station
                    .networks
                    .iter()
                    .flat_map(|network| network.drivers.iter())
                    .find(|driver| driver.id == *driver_id)
                    .and_then(|driver| {
                        manifests.get(&(driver.manifest_id.as_str(), driver.manifest_version))
                    })
                    .is_some_and(|manifest| manifest.protocol.0 == "bacnet");
                if !driver_is_bacnet {
                    return Err(StationModelError::InvalidBacnetProxyExt(point.id.clone()));
                }
            }
            match &point.owner {
                PointOwner::Physical {
                    network_id,
                    driver_id,
                    device_id,
                    source_binding,
                } => {
                    if !valid_name(source_binding) {
                        return Err(StationModelError::InvalidPointOwner(point.id.clone()));
                    }
                    let (network, driver, _) = device_index
                        .get(device_id.as_str())
                        .copied()
                        .ok_or_else(|| StationModelError::UnknownPointDevice(device_id.clone()))?;
                    if driver.id.as_str() != driver_id.as_str() {
                        return Err(StationModelError::UnknownPointDriver(driver_id.clone()));
                    }
                    if network.id.as_str() != network_id.as_str() {
                        return Err(StationModelError::UnknownPointNetwork(network_id.clone()));
                    }
                }
                PointOwner::Virtual => {}
                PointOwner::FbdDerived {
                    application_id,
                    block_id,
                    port_id,
                } => {
                    if application_id != &document.application_id
                        || !valid_id(application_id)
                        || !valid_id(block_id)
                        || !valid_id(port_id)
                    {
                        return Err(StationModelError::InvalidPointOwner(point.id.clone()));
                    }
                }
            }
        }
    }

    for observation in &document.discovery_inbox {
        if !valid_id(&observation.id)
            || !valid_name(&observation.protocol_address)
            || observation.observed_at_unix_ms == 0
            || observation.confidence_basis_points > 10_000
            || observation.protocol.0.trim().is_empty()
        {
            return Err(StationModelError::InvalidDiscoveryObservation(
                observation.id.clone(),
            ));
        }
        if !ids.insert(format!("discovery/{}", observation.id)) {
            return Err(StationModelError::DuplicateId(observation.id.clone()));
        }
        let source_driver = document
            .stations
            .iter()
            .flat_map(|station| station.networks.iter())
            .flat_map(|network| network.drivers.iter())
            .find(|driver| driver.id == observation.source_driver_id)
            .ok_or_else(|| {
                StationModelError::UnknownDiscoveryDriver(observation.source_driver_id.clone())
            })?;
        let source_manifest = manifests
            .get(&(
                source_driver.manifest_id.as_str(),
                source_driver.manifest_version,
            ))
            .ok_or_else(|| StationModelError::UnknownManifest {
                driver_id: source_driver.id.clone(),
                manifest_id: source_driver.manifest_id.clone(),
            })?;
        if source_manifest.protocol != observation.protocol {
            return Err(StationModelError::DiscoveryProtocolMismatch(
                observation.id.clone(),
            ));
        }
        if let Some(port_id) = observation.port_id.as_deref() {
            if !source_driver
                .bacnet_ports
                .iter()
                .any(|port| port.identity.port_id == port_id)
            {
                return Err(StationModelError::UnknownBacnetPort {
                    entity_id: observation.id.clone(),
                    port_id: port_id.to_owned(),
                });
            }
        }
        let mut evidence_ids = BTreeSet::new();
        for evidence in &observation.identity_evidence {
            if !valid_id(&evidence.id)
                || !valid_name(&evidence.value)
                || !valid_name(&evidence.source)
                || !evidence_ids.insert(evidence.id.as_str())
            {
                return Err(StationModelError::InvalidDiscoveryObservation(
                    observation.id.clone(),
                ));
            }
        }
    }
    Ok(())
}

/// Strict, bounded JSON codec for the Station configuration resource.
pub fn encode_station_document(
    document: &StationDomainDocument,
) -> Result<Vec<u8>, StationModelError> {
    validate_station_document(document)?;
    let bytes = serde_json::to_vec(document)
        .map_err(|error| StationModelError::Serialization(error.to_string()))?;
    if bytes.len() > MAX_STATION_DOCUMENT_BYTES {
        return Err(StationModelError::DocumentTooLarge);
    }
    Ok(bytes)
}

/// Decode untrusted Station configuration and validate all canonical links.
pub fn decode_station_document(bytes: &[u8]) -> Result<StationDomainDocument, StationModelError> {
    if bytes.len() > MAX_STATION_DOCUMENT_BYTES {
        return Err(StationModelError::DocumentTooLarge);
    }
    let document: StationDomainDocument = serde_json::from_slice(bytes)
        .map_err(|error| StationModelError::Serialization(error.to_string()))?;
    validate_station_document(&document)?;
    Ok(document)
}

fn validate_identity(
    ids: &mut BTreeSet<String>,
    id: &str,
    name: &str,
    revision: u64,
) -> Result<(), StationModelError> {
    if !valid_id(id) {
        return Err(StationModelError::InvalidId(id.to_owned()));
    }
    if !ids.insert(id.to_owned()) {
        return Err(StationModelError::DuplicateId(id.to_owned()));
    }
    if !valid_name(name) {
        return Err(StationModelError::InvalidName(id.to_owned()));
    }
    if revision == 0 {
        return Err(StationModelError::InvalidRevision(id.to_owned()));
    }
    Ok(())
}

fn validate_transport(
    transport: &TransportBinding,
    driver_id: &str,
) -> Result<(), StationModelError> {
    match transport {
        TransportBinding::Ip { host, port } if !valid_name(host) || *port == 0 => {
            Err(StationModelError::InvalidTransport(driver_id.to_owned()))
        }
        TransportBinding::Serial {
            port_name,
            baud_rate,
        } if !valid_name(port_name) || *baud_rate == 0 => {
            Err(StationModelError::InvalidTransport(driver_id.to_owned()))
        }
        _ => Ok(()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationWritePrecondition {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub expected_application_revision: u64,
    pub expected_document_revision: u64,
    pub expected_station_revision: u64,
}

/// Validate identity and revision preconditions before the Project Store's
/// atomic commit. Authorization and audit are enforced by the command/API layer.
pub fn validate_station_write(
    current: &StationDomainDocument,
    proposed: &StationDomainDocument,
    station_id: &str,
    precondition: &StationWritePrecondition,
) -> Result<(), StationModelError> {
    if current.project_id != precondition.project_id
        || current.application_id != precondition.application_id
        || proposed.project_id != current.project_id
        || proposed.application_id != current.application_id
        || proposed.application_revision != current.application_revision
        || current.schema_version != proposed.schema_version
    {
        return Err(StationModelError::IdentityChanged);
    }
    if current.application_revision != precondition.expected_application_revision {
        return Err(StationModelError::RevisionConflict {
            expected: precondition.expected_application_revision,
            actual: current.application_revision,
        });
    }
    if current.revision != precondition.expected_document_revision {
        return Err(StationModelError::RevisionConflict {
            expected: precondition.expected_document_revision,
            actual: current.revision,
        });
    }
    let expected = current
        .revision
        .checked_add(1)
        .ok_or(StationModelError::InvalidDocumentRevision)?;
    if proposed.revision != expected {
        return Err(StationModelError::InvalidNextRevision {
            expected,
            actual: proposed.revision,
        });
    }
    if current.stations.len() != proposed.stations.len()
        || current.stations.iter().any(|old| {
            old.id != station_id
                && proposed.stations.iter().find(|new| new.id == old.id) != Some(old)
        })
        || proposed
            .stations
            .iter()
            .any(|new| new.id != station_id && !current.stations.iter().any(|old| old.id == new.id))
    {
        return Err(StationModelError::IdentityChanged);
    }
    let old_station = current
        .stations
        .iter()
        .find(|s| s.id == station_id)
        .ok_or_else(|| StationModelError::InvalidId(station_id.to_owned()))?;
    let new_station = proposed
        .stations
        .iter()
        .find(|s| s.id == station_id)
        .ok_or_else(|| StationModelError::InvalidId(station_id.to_owned()))?;
    if old_station.revision != precondition.expected_station_revision {
        return Err(StationModelError::RevisionConflict {
            expected: precondition.expected_station_revision,
            actual: old_station.revision,
        });
    }
    if new_station.revision
        != old_station
            .revision
            .checked_add(1)
            .ok_or_else(|| StationModelError::InvalidRevision(station_id.to_owned()))?
    {
        return Err(StationModelError::InvalidNextRevision {
            expected: old_station.revision + 1,
            actual: new_station.revision,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> StationDomainDocument {
        StationDomainDocument {
            schema_version: STATION_MODEL_SCHEMA_VERSION,
            project_id: "project-a".into(),
            application_id: "application-a".into(),
            application_revision: 1,
            revision: 1,
            driver_catalog: vec![DriverManifest {
                id: "bacnet-ip".into(),
                version: 1,
                protocol: ProtocolId("bacnet".into()),
                supported_transports: vec![TransportKind::Ip],
            }],
            stations: vec![Station {
                id: "station-a".into(),
                name: "Main Station".into(),
                revision: 1,
                networks: vec![Network {
                    id: "network-a".into(),
                    name: "Building LAN".into(),
                    revision: 1,
                    kind: NetworkKind::Ip,
                    drivers: vec![DriverInstance {
                        id: "driver-a".into(),
                        name: "BACnet Driver".into(),
                        revision: 1,
                        manifest_id: "bacnet-ip".into(),
                        manifest_version: 1,
                        transport: TransportBinding::Ip {
                            host: "10.0.0.10".into(),
                            port: 47808,
                        },
                        bacnet_ports: vec![],
                        devices: vec![Device {
                            id: "device-a".into(),
                            name: "AHU Controller".into(),
                            revision: 1,
                            protocol_address: "device:1001".into(),
                            port_id: None,
                            origin: DeviceOrigin::Unknown,
                            verified_identity: None,
                        }],
                    }],
                }],
                schedules: vec![],
                calendars: vec![],
                points: vec![
                    Point {
                        id: "point-a".into(),
                        name: "Supply Air Temperature".into(),
                        revision: 1,
                        value_type: PointValueType {
                            scalar: ScalarType::F64,
                            dimension: UnitDimension::Temperature,
                            unit_code: "degC".into(),
                        },
                        direction: PointDirection::Input,
                        access: PointAccess::ReadOnly,
                        owner: PointOwner::Physical {
                            network_id: "network-a".into(),
                            driver_id: "driver-a".into(),
                            device_id: "device-a".into(),
                            source_binding: "analog-input:1/present-value".into(),
                        },
                        quality_semantics: QualitySemantics::ReportedBySource,
                        bacnet_proxy: Some(BacnetProxyExt {
                            device_instance: 1001,
                            object_type: 0,
                            object_instance: 1,
                            property_id: 85,
                            array_index: None,
                            write_priority: 16,
                        }),
                    },
                    Point {
                        id: "point-virtual".into(),
                        name: "Occupied Mode".into(),
                        revision: 1,
                        value_type: PointValueType {
                            scalar: ScalarType::Bool,
                            dimension: UnitDimension::Dimensionless,
                            unit_code: "none".into(),
                        },
                        direction: PointDirection::Bidirectional,
                        access: PointAccess::ReadWrite,
                        owner: PointOwner::Virtual,
                        quality_semantics: QualitySemantics::NotProvidedBySource,
                        bacnet_proxy: None,
                    },
                    Point {
                        id: "point-derived".into(),
                        name: "Supply Air Setpoint".into(),
                        revision: 1,
                        value_type: PointValueType {
                            scalar: ScalarType::F64,
                            dimension: UnitDimension::Temperature,
                            unit_code: "degC".into(),
                        },
                        direction: PointDirection::Output,
                        access: PointAccess::ReadOnly,
                        owner: PointOwner::FbdDerived {
                            application_id: "application-a".into(),
                            block_id: "setpoint".into(),
                            port_id: "out".into(),
                        },
                        quality_semantics: QualitySemantics::DerivedFromInputs,
                        bacnet_proxy: None,
                    },
                ],
            }],
            discovery_inbox: vec![],
        }
    }

    #[test]
    fn bacnet_proxy_ext_is_typed_bounded_and_only_allowed_on_bacnet_physical_points() {
        let mut document = fixture();
        assert_eq!(validate_station_document(&document), Ok(()));
        let proxy = document.stations[0].points[0]
            .bacnet_proxy
            .as_ref()
            .unwrap();
        assert_eq!(proxy.device_instance, 1001);
        assert_eq!(proxy.object_type, 0);
        assert_eq!(proxy.object_instance, 1);
        assert_eq!(proxy.property_id, 85);
        assert_eq!(proxy.write_priority, 16);

        document.stations[0].points[0]
            .bacnet_proxy
            .as_mut()
            .unwrap()
            .write_priority = 17;
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::InvalidBacnetProxyExt("point-a".into()))
        );

        let mut array_length_document = fixture();
        array_length_document.stations[0].points[0]
            .bacnet_proxy
            .as_mut()
            .unwrap()
            .array_index = Some(0);
        assert_eq!(
            validate_station_document(&array_length_document),
            Err(StationModelError::InvalidBacnetProxyExt("point-a".into()))
        );

        let mut virtual_document = fixture();
        virtual_document.stations[0].points[1].bacnet_proxy = Some(BacnetProxyExt {
            device_instance: 1001,
            object_type: 0,
            object_instance: 1,
            property_id: 85,
            array_index: None,
            write_priority: 16,
        });
        assert_eq!(
            validate_station_document(&virtual_document),
            Err(StationModelError::InvalidBacnetProxyExt(
                "point-virtual".into()
            ))
        );
    }

    #[test]
    fn bacnet_proxy_ext_compiles_to_device_scoped_worker_binding() {
        let document = fixture();
        let point = &document.stations[0].points[0];
        let binding = point
            .bacnet_proxy
            .as_ref()
            .unwrap()
            .to_worker_binding(&point.id);
        assert_eq!(binding["device_instance"], 1001);
        assert_eq!(binding["object_type"], 0);
        assert_eq!(binding["object_instance"], 1);
        assert_eq!(binding["property_id"], 85);
        assert!(binding.get("array_index").is_none());
        assert_eq!(binding["point_id"], "point-a");

        let mut invalid = document;
        invalid.stations[0].points[0]
            .bacnet_proxy
            .as_mut()
            .unwrap()
            .device_instance = 1002;
        assert_eq!(
            validate_station_document(&invalid),
            Err(StationModelError::InvalidBacnetProxyExt("point-a".into()))
        );
    }

    #[test]
    fn station_document_codec_roundtrips_validated_configuration() {
        let original = fixture();
        let encoded = encode_station_document(&original).unwrap();
        let decoded = decode_station_document(&encoded).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn accepts_canonical_physical_virtual_and_derived_points() {
        assert_eq!(validate_station_document(&fixture()), Ok(()));
    }

    #[test]
    fn stable_ids_do_not_depend_on_names_or_order() {
        let mut first = fixture();
        let mut second = fixture();
        second.stations[0].name = "Renamed".into();
        second.stations[0].networks.reverse();
        assert_eq!(first.stations[0].id, second.stations[0].id);
        first.stations[0].networks[0].name = "Renamed LAN".into();
        assert_eq!(validate_station_document(&first), Ok(()));
    }

    #[test]
    fn point_ids_are_station_scoped_but_unique_within_each_station() {
        let mut document = fixture();
        let mut second = document.stations[0].clone();
        second.id = "station-b".into();
        second.name = "Second Station".into();
        second.networks[0].id = "network-b".into();
        second.networks[0].drivers[0].id = "driver-b".into();
        second.networks[0].drivers[0].devices[0].id = "device-b".into();
        if let PointOwner::Physical {
            network_id,
            driver_id,
            device_id,
            ..
        } = &mut second.points[0].owner
        {
            *network_id = "network-b".into();
            *driver_id = "driver-b".into();
            *device_id = "device-b".into();
        }
        document.stations.push(second);
        assert_eq!(validate_station_document(&document), Ok(()));

        let duplicate = document.stations[0].points[0].clone();
        document.stations[0].points.push(duplicate);
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::DuplicateId("point-a".into()))
        );
    }

    #[test]
    fn rejects_duplicate_protocol_addresses_per_driver() {
        let mut document = fixture();
        let mut duplicate = document.stations[0].networks[0].drivers[0].devices[0].clone();
        duplicate.id = "device-b".into();
        document.stations[0].networks[0].drivers[0]
            .devices
            .push(duplicate);
        assert!(matches!(
            validate_station_document(&document),
            Err(StationModelError::ConflictingDeviceAddress { .. })
        ));
    }

    #[test]
    fn rejects_invalid_point_parent_references() {
        let mut document = fixture();
        if let PointOwner::Physical { device_id, .. } = &mut document.stations[0].points[0].owner {
            *device_id = "missing-device".into();
        }
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::UnknownPointDevice(
                "missing-device".into()
            ))
        );
    }

    #[test]
    fn unknown_manufacturer_and_model_remain_unknown() {
        let document = fixture();
        assert!(document.stations[0].networks[0].drivers[0].devices[0]
            .verified_identity
            .is_none());
        assert_eq!(validate_station_document(&document), Ok(()));
    }

    #[test]
    fn discovery_observations_are_not_configured_devices() {
        let mut document = fixture();
        document.discovery_inbox.push(DiscoveryObservation {
            id: "obs-1".into(),
            source_driver_id: "driver-a".into(),
            port_id: None,
            protocol: ProtocolId("bacnet".into()),
            protocol_address: "device:2002".into(),
            origin: DeviceOrigin::Unknown,
            observed_at_unix_ms: 1_800_000_000_000,
            confidence_basis_points: 8_500,
            identity_evidence: vec![
                IdentityEvidence {
                    id: "evidence-1".into(),
                    field: IdentityField::VendorIdentifier,
                    value: "123".into(),
                    source: "bacnet-i-am".into(),
                },
                IdentityEvidence {
                    id: "evidence-object-name".into(),
                    field: IdentityField::ObjectName,
                    value: "AHU-1".into(),
                    source: "bacnet.read_property".into(),
                },
                IdentityEvidence {
                    id: "evidence-object-list".into(),
                    field: IdentityField::ObjectListCount,
                    value: "12".into(),
                    source: "bacnet.read_property".into(),
                },
                IdentityEvidence {
                    id: "evidence-services".into(),
                    field: IdentityField::ProtocolServicesSupported,
                    value: "[true,false]".into(),
                    source: "bacnet.read_property".into(),
                },
                IdentityEvidence {
                    id: "evidence-app-version".into(),
                    field: IdentityField::ApplicationSoftwareVersion,
                    value: "1.2.3".into(),
                    source: "bacnet.read_property".into(),
                },
                IdentityEvidence {
                    id: "evidence-character-set".into(),
                    field: IdentityField::CharacterSet,
                    value: "0".into(),
                    source: "bacnet.read_property".into(),
                },
            ],
        });
        assert_eq!(validate_station_document(&document), Ok(()));
        assert_eq!(document.stations[0].networks[0].drivers[0].devices.len(), 1);
    }

    #[test]
    fn legacy_device_json_without_origin_deserializes_as_unknown() {
        let device: Device = serde_json::from_value(serde_json::json!({
            "id": "legacy-device",
            "name": "Legacy Device",
            "revision": 1,
            "protocol_address": "device:1001",
            "verified_identity": null
        }))
        .unwrap();
        assert_eq!(device.origin, DeviceOrigin::Unknown);
        assert_eq!(device.port_id, None);
    }

    #[test]
    fn rejects_direction_access_mismatch() {
        let mut document = fixture();
        document.stations[0].points[0].access = PointAccess::WriteOnly;
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::InvalidPointAccess("point-a".into()))
        );
    }

    #[test]
    fn bacnet_ip_and_mstp_ports_share_one_driver_and_keep_device_provenance() {
        let mut document = fixture();
        let driver = &mut document.stations[0].networks[0].drivers[0];
        driver.bacnet_ports = vec![
            BacnetNetworkPort {
                identity: crate::bacnet_port_contract::BacnetPortIdentity {
                    network_id: "network-a".into(),
                    port_id: "ip/uplink".into(),
                    network_number: 100,
                },
                transport: crate::bacnet_port_contract::BacnetPortTransport::Ip,
                enabled: true,
                mstp: None,
            },
            BacnetNetworkPort {
                identity: crate::bacnet_port_contract::BacnetPortIdentity {
                    network_id: "network-a".into(),
                    port_id: "mstp/floor-1".into(),
                    network_number: 200,
                },
                transport: crate::bacnet_port_contract::BacnetPortTransport::Mstp,
                enabled: true,
                mstp: Some(crate::bacnet_port_contract::MstpPortConfig {
                    serial_port: "/dev/ttyUSB0".into(),
                    baud_rate: 38_400,
                    node_role: crate::bacnet_port_contract::MstpNodeRole::Master,
                    station_mac: 10,
                    max_master: 127,
                    max_info_frames: 1,
                    direction_control:
                        crate::bacnet_port_contract::Rs485DirectionControl::KernelManaged,
                }),
            },
        ];
        driver.devices[0].port_id = Some("mstp/floor-1".into());
        assert_eq!(validate_station_document(&document), Ok(()));

        document.stations[0].networks[0].drivers[0].devices[0].port_id =
            Some("mstp/missing".into());
        assert!(matches!(
            validate_station_document(&document),
            Err(StationModelError::UnknownBacnetPort { .. })
        ));
    }

    #[test]
    fn rejects_transport_that_does_not_match_network_kind() {
        let mut document = fixture();
        document.stations[0].networks[0].kind = NetworkKind::Serial;
        assert!(matches!(
            validate_station_document(&document),
            Err(StationModelError::NetworkTransportMismatch { .. })
        ));
    }

    #[test]
    fn verified_manufacturer_identity_requires_matching_evidence() {
        let mut document = fixture();
        document.stations[0].networks[0].drivers[0].devices[0].verified_identity =
            Some(VerifiedDeviceIdentity {
                manufacturer: Some("Example Controls".into()),
                model: Some("EC-100".into()),
                evidence_ids: vec!["evidence-manufacturer".into(), "evidence-model".into()],
                evidence: vec![
                    IdentityEvidence {
                        id: "evidence-manufacturer".into(),
                        field: IdentityField::Manufacturer,
                        value: "Example Controls".into(),
                        source: "bacnet-vendor-id-database".into(),
                    },
                    IdentityEvidence {
                        id: "evidence-model".into(),
                        field: IdentityField::Model,
                        value: "EC-100".into(),
                        source: "device-object-model-name".into(),
                    },
                ],
                confidence_basis_points: 9_500,
            });
        assert_eq!(validate_station_document(&document), Ok(()));
        document.stations[0].networks[0].drivers[0].devices[0]
            .verified_identity
            .as_mut()
            .unwrap()
            .manufacturer = Some("Guessed Vendor".into());
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::InvalidVerifiedIdentity(
                "device-a".into()
            ))
        );
    }

    #[test]
    fn discovery_protocol_must_match_source_driver_manifest() {
        let mut document = fixture();
        document.discovery_inbox.push(DiscoveryObservation {
            id: "obs-wrong-protocol".into(),
            source_driver_id: "driver-a".into(),
            port_id: None,
            protocol: ProtocolId("modbus".into()),
            protocol_address: "slave:1".into(),
            origin: DeviceOrigin::Unknown,
            observed_at_unix_ms: 1_800_000_000_000,
            confidence_basis_points: 5_000,
            identity_evidence: vec![],
        });
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::DiscoveryProtocolMismatch(
                "obs-wrong-protocol".into()
            ))
        );
    }

    #[test]
    fn rejects_stale_station_revision_preconditions() {
        let current = fixture();
        let mut proposed = fixture();
        proposed.revision = 2;
        proposed.stations[0].revision = 2;
        let precondition = StationWritePrecondition {
            project_id: "project-a".into(),
            application_id: "application-a".into(),
            station_id: "station-a".into(),
            expected_application_revision: 1,
            expected_document_revision: 0,
            expected_station_revision: 1,
        };
        assert!(matches!(
            validate_station_write(&current, &proposed, "station-a", &precondition),
            Err(StationModelError::RevisionConflict { .. })
        ));
    }
}

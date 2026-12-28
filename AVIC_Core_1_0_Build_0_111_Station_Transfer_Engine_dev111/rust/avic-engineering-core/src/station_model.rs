//! Canonical, configuration-only Station domain model.
//!
//! This module defines Station → Network → Driver Instance → Device and
//! Station-owned Point identities. Discovery observations are deliberately
//! stored in a separate inbox and are never promoted by validation.
//! Live values, timestamps, quality, connection state and diagnostics belong
//! to a Runtime overlay and are intentionally absent from these structures.

use crate::bacnet_port_contract::{
    validate_bacnet_port_set, BacnetNetworkPort, BacnetPointPortBinding,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::driver_protocol_config::DriverProtocolConfiguration;

pub const STATION_MODEL_SCHEMA_VERSION: u16 = 2;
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
    /// Station-owned command interlocks. Missing configuration is non-permissive.
    #[serde(default)]
    pub interlocks: Vec<StationInterlock>,
    /// Imported Niagara-compatible BACnet Schedule objects are Station-owned
    /// configuration, not Worker state or transient discovery observations.
    #[serde(default)]
    pub bacnet_schedules: Vec<BacnetSchedule>,
    /// Imported BACnet Calendar objects; Calendar identity is scoped by
    /// Device Instance + object type + object instance.
    #[serde(default)]
    pub bacnet_calendars: Vec<BacnetCalendar>,
    /// Station-owned Notification Class Creator projections. The complete
    /// Niagara descriptor is retained losslessly; the server projection is
    /// not the sole owner of an engineered object.
    #[serde(default)]
    pub bacnet_notification_classes: Vec<BacnetNotificationClass>,
    /// Station-owned Event Enrollment Creator projections. References to
    /// Notification Class are validated transactionally on create/delete.
    #[serde(default)]
    pub bacnet_event_enrollments: Vec<BacnetEventEnrollment>,
    /// Station-owned Niagara Log Export projections (Trend Log Creator).
    /// History records remain owned by the Station History service.
    #[serde(default)]
    pub bacnet_trend_logs: Vec<BacnetTrendLog>,
}

/// Project the signed Point → Device → BACnet link-port bindings from the
/// canonical Station model for one Driver on one Niagara-style BACnet Network.
/// The result is deterministic and fails closed on incomplete or inconsistent
/// physical provenance; callers must never infer a port from a Worker reply.
pub fn project_bacnet_point_ports(
    station: &Station,
    network_id: &str,
    driver_id: &str,
) -> Result<Vec<BacnetPointPortBinding>, &'static str> {
    let network = station
        .networks
        .iter()
        .find(|network| network.id == network_id)
        .ok_or("bacnet_station_network_missing")?;
    if network.kind != NetworkKind::Bacnet {
        return Err("bacnet_station_network_kind_mismatch");
    }
    let driver = network
        .drivers
        .iter()
        .find(|driver| driver.id == driver_id)
        .ok_or("bacnet_station_driver_missing")?;
    let ports: Vec<_> = network
        .drivers
        .iter()
        .flat_map(|candidate| candidate.bacnet_ports.iter())
        .collect();
    let mut projected = Vec::new();

    for point in &station.points {
        let (owner_network_id, owner_driver_id, device_id) = match &point.owner {
            PointOwner::Physical {
                network_id,
                driver_id,
                device_id,
                ..
            } => (network_id, driver_id, device_id),
            _ if point.bacnet_proxy.is_some() => {
                return Err("bacnet_proxy_point_requires_physical_owner");
            }
            _ => continue,
        };
        if owner_network_id != network_id || owner_driver_id != driver_id {
            continue;
        }
        let Some(proxy) = point.bacnet_proxy.as_ref() else {
            continue;
        };
        if !proxy.is_valid() {
            return Err("bacnet_proxy_binding_invalid");
        }
        let device = driver
            .devices
            .iter()
            .find(|device| device.id == *device_id)
            .ok_or("bacnet_point_device_missing")?;
        if bacnet_device_instance_from_protocol_address(&device.protocol_address)
            != Some(proxy.device_instance)
        {
            return Err("bacnet_point_device_instance_mismatch");
        }
        let port_id = device
            .port_id
            .as_ref()
            .filter(|port_id| !port_id.trim().is_empty())
            .ok_or("bacnet_point_device_port_missing")?;
        let port = ports
            .iter()
            .find(|port| {
                port.identity.network_id == network.id
                    && port.identity.port_id == *port_id
                    && port.enabled
            })
            .ok_or("bacnet_point_device_port_unavailable")?;
        projected.push(BacnetPointPortBinding {
            point_id: point.id.clone(),
            device_instance: proxy.device_instance,
            port_id: port_id.clone(),
            network_number: port.identity.network_number,
        });
    }

    projected.sort_by(|left, right| left.point_id.cmp(&right.point_id));
    Ok(projected)
}

/// A Station-owned all-of interlock rule for one commandable Point.
/// Every condition must be GOOD, current-generation, fresh and equal to its
/// expected Boolean value before the target command can be admitted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationInterlock {
    pub id: String,
    pub target_point_id: String,
    pub max_age_ms: u32,
    pub conditions: Vec<StationInterlockCondition>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationInterlockCondition {
    pub point_id: String,
    pub expected: bool,
}

/// Persisted BACnet Schedule import. Typed protocol envelopes are retained
/// losslessly so unsupported BACnet value encodings are never coerced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetSchedule {
    pub id: String,
    /// Imported remote Device schedule or a local Station schedule exported by the Server.
    #[serde(default)]
    pub origin: BacnetScheduleOrigin,
    pub name: String,
    pub revision: u64,
    pub driver_id: String,
    pub device_id: String,
    pub device_instance: u32,
    pub object_instance: u32,
    pub protocol_revision: u8,
    pub value_kind: BacnetScheduleValueKind,
    #[serde(default)]
    pub schedule_default: Option<serde_json::Value>,
    #[serde(default)]
    pub present_value: Option<serde_json::Value>,
    #[serde(default)]
    pub weekly_schedule: Option<serde_json::Value>,
    #[serde(default)]
    pub exception_count: u16,
    #[serde(default)]
    pub exception_events: Vec<serde_json::Value>,
    #[serde(default)]
    pub reference_list: Option<serde_json::Value>,
    /// Typed full-precision BACnet Schedule Creator program for exact restart restore.
    #[serde(default)]
    pub wire_program: Option<crate::bacnet_server_schedule::BacnetScheduleWireProgram>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetCalendarOrigin {
    #[default]
    DeviceImport,
    StationExport,
}

/// Persisted BACnet Calendar import or local Station Calendar export. Date_List
/// values retain the exact typed C Worker envelope; unsupported choices reject.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCalendar {
    pub id: String,
    /// Imported remote Device Calendar or a local Station Calendar exported by the Server.
    #[serde(default)]
    pub origin: BacnetCalendarOrigin,
    pub name: String,
    pub revision: u64,
    pub driver_id: String,
    pub device_id: String,
    pub device_instance: u32,
    pub object_instance: u32,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub entries: Vec<serde_json::Value>,
}

/// Provenance for BACnet server-side Creator objects projected into Station.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetServerObjectOrigin {
    #[default]
    StationExport,
}

/// Lossless canonical Station projection of Niagara BBacnetNotificationClassDescriptor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetNotificationClass {
    pub id: String,
    pub origin: BacnetServerObjectOrigin,
    pub name: String,
    pub revision: u64,
    pub driver_id: String,
    pub device_id: String,
    pub device_instance: u32,
    pub object_instance: u32,
    pub description: String,
    pub priorities: [u8; 3],
    pub ack_required_mask: u8,
    pub recipients: Vec<crate::bacnet_server_events::BacnetNotificationRecipient>,
    pub folder_id: Option<String>,
    /// Complete source descriptor retained for forward-compatible round trips.
    pub descriptor: serde_json::Value,
}

/// Canonical Station projection of Niagara BBacnetEventEnrollmentDescriptor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventEnrollment {
    pub id: String,
    pub origin: BacnetServerObjectOrigin,
    pub name: String,
    pub revision: u64,
    pub driver_id: String,
    pub device_id: String,
    pub device_instance: u32,
    pub object_instance: u32,
    pub notification_class_instance: u32,
    pub description: String,
    pub monitored_object: crate::bacnet_server_contract::BacnetObjectId,
    pub monitored_property: crate::bacnet_server_events::BacnetEventPropertyReference,
    pub event_type: crate::bacnet_server_events::BacnetEventType,
    /// The BACnet event-parameter CHOICE is retained as a tagged typed envelope.
    pub event_parameters: serde_json::Value,
    pub notify_type: crate::bacnet_server_events::BacnetNotifyType,
    /// Niagara Event_Detection_Enable (property 353), independent of Event_Enable.
    #[serde(default)]
    pub event_detection_enable: bool,
    pub event_enable_mask: u8,
    pub folder_id: Option<String>,
    pub descriptor: serde_json::Value,
}

/// Canonical Station projection of Niagara BBacnetTrendLogDescriptor.
/// The bound History identities remain owned by the Station History service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTrendLog {
    pub id: String,
    pub origin: BacnetServerObjectOrigin,
    pub name: String,
    pub revision: u64,
    pub driver_id: String,
    pub device_id: String,
    pub device_instance: u32,
    pub object_instance: u32,
    pub description: String,
    pub log_kind: crate::bacnet_server_resources::BacnetTrendLogKind,
    pub record_mode: crate::bacnet_server_resources::BacnetHistoryRecordMode,
    pub histories: Vec<crate::bacnet_server_resources::BacnetHistoryBinding>,
    pub buffer_size: u32,
    pub stop_when_full: bool,
    pub enable: bool,
    pub folder_id: Option<String>,
    pub descriptor: serde_json::Value,
}

fn valid_bacnet_calendar_date(value: &serde_json::Value) -> bool {
    let get = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .and_then(|number| u8::try_from(number).ok())
    };
    let (Some(year), Some(month), Some(day), Some(weekday)) =
        (get("year"), get("month"), get("day"), get("weekday"))
    else {
        return false;
    };
    (year <= 254 || year == 255)
        && ((1..=14).contains(&month) || month == 255)
        && ((1..=34).contains(&day) || day == 255)
        && ((1..=7).contains(&weekday) || weekday == 255)
}

fn valid_bacnet_calendar_entry(value: &serde_json::Value) -> bool {
    if value.get("value_type").and_then(serde_json::Value::as_str) != Some("calendar_entry") {
        return false;
    }
    let Some(choice) = value.get("value") else {
        return false;
    };
    let Some(kind) = choice.get("kind").and_then(serde_json::Value::as_str) else {
        return false;
    };
    let Some(payload) = choice.get("value") else {
        return false;
    };
    match kind {
        "date" => valid_bacnet_calendar_date(payload),
        "date_range" => {
            payload.get("start").is_some_and(valid_bacnet_calendar_date)
                && payload.get("end").is_some_and(valid_bacnet_calendar_date)
        }
        "week_n_day" => {
            let get = |key: &str| {
                payload
                    .get(key)
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|number| u8::try_from(number).ok())
            };
            let (Some(month), Some(week), Some(day)) =
                (get("month"), get("week_of_month"), get("day_of_week"))
            else {
                return false;
            };
            ((1..=14).contains(&month) || month == 255)
                && ((1..=6).contains(&week) || week == 255)
                && ((1..=7).contains(&day) || day == 255)
        }
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetScheduleOrigin {
    #[default]
    DeviceImport,
    StationExport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetScheduleValueKind {
    Boolean,
    Numeric,
    Enumerated,
    String,
    Date,
    Time,
    ObjectIdentifier,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub kind: NetworkKind,
    /// Host-approved network resource identity. This is not an IP endpoint,
    /// interface display name, COM name, or a worker-owned port handle.
    /// None preserves older v2 documents whose host resource was not selected.
    #[serde(default)]
    pub configuration: Option<NetworkConfiguration>,
    pub drivers: Vec<DriverInstance>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "settings", rename_all = "snake_case")]
pub enum NetworkConfiguration {
    Ip(NetworkIpConfiguration),
    Serial(NetworkSerialConfiguration),
    /// A Niagara-style BACnet Network owns mixed IP/MS-TP link ports.
    /// Concrete adapter/serial resources are bound per port by the Host.
    Bacnet,
    Virtual,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkIpConfiguration {
    /// Opaque ID from the Runtime Host's approved adapter inventory.
    pub adapter_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkSerialConfiguration {
    /// Opaque ID from the Runtime Host's approved serial-port inventory.
    /// The Supervisor still owns the live OS handle/lease.
    pub port_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkKind {
    Ip,
    Serial,
    /// One canonical BACnet Network may contain IP and MS/TP ports together.
    Bacnet,
    Virtual,
}

/// Parse the canonical BACnet Device Instance from AVIC protocol-address
/// forms. Niagara discovery addresses may include the transport address and
/// end in /device-instance/<id>, while Station fixtures may use device:<id>.
pub fn bacnet_device_instance_from_protocol_address(address: &str) -> Option<u32> {
    let instance = address.strip_prefix("device:").or_else(|| {
        address
            .rsplit_once("/device-instance/")
            .map(|(_, value)| value)
    })?;
    let parsed = instance.parse::<u32>().ok()?;
    (parsed <= 4_194_302).then_some(parsed)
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
    /// Protocol-specific settings are explicit and separate from the generic transport endpoint.
    /// None is accepted only as a legacy decode state and rejected by v2 validation.
    #[serde(default)]
    pub protocol_configuration: Option<DriverProtocolConfiguration>,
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
    /// Niagara ProxyExt.enabled. Old Station documents default to enabled.
    #[serde(default = "default_bacnet_proxy_enabled")]
    pub enabled: bool,
    /// Niagara ProxyExt.tuningPolicyName. None means no named policy is assigned.
    #[serde(default)]
    pub tuning_policy_name: Option<String>,
    /// Niagara BacnetProxyExt.dataType: BACnet ASN application type ordinal.
    #[serde(default)]
    pub asn_type: Option<i32>,
    /// Niagara ControlPoint.facets, kept separate from device-derived facets.
    #[serde(default)]
    pub facets: Option<serde_json::Value>,
    /// Niagara BacnetProxyExt.deviceFacets filtered by the property's facetControl.
    #[serde(default)]
    pub device_facets: Option<serde_json::Value>,
    /// Niagara ProxyExt.conversion descriptor. Null means no converter is configured.
    #[serde(default)]
    pub conversion: Option<serde_json::Value>,
    /// Niagara PointLearn Description read from the BACnet object's Description property.
    #[serde(default)]
    pub description: Option<String>,
    /// Niagara ControlPoint subtype selected during PointLearn (for example BNumericPoint).
    #[serde(default)]
    pub niagara_type: Option<String>,
    /// Device/vendor-aware PropertyInfo display name for Niagara's Property column.
    #[serde(default)]
    pub property_name: Option<String>,
}

fn default_bacnet_proxy_enabled() -> bool {
    true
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
            && self.tuning_policy_name.as_ref().is_none_or(|name| {
                !name.trim().is_empty()
                    && name.len() <= 128
                    && !name.bytes().any(|byte| byte.is_ascii_control())
            })
            && self.niagara_type.as_ref().is_none_or(|name| {
                !name.trim().is_empty()
                    && name.len() <= 64
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b":._".contains(&byte))
            })
            && self
                .description
                .as_ref()
                .is_none_or(|value| value.len() <= 1024)
            && self.property_name.as_ref().is_none_or(|value| {
                !value.trim().is_empty()
                    && value.len() <= 128
                    && !value.bytes().any(|byte| byte.is_ascii_control())
            })
            && self
                .facets
                .as_ref()
                .is_none_or(|value| value.to_string().len() <= 16 * 1024)
            && self
                .device_facets
                .as_ref()
                .is_none_or(|value| value.to_string().len() <= 32 * 1024)
            && self
                .conversion
                .as_ref()
                .is_none_or(|value| value.to_string().len() <= 16 * 1024)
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
    MissingDriverProtocolConfiguration(String),
    InvalidDriverProtocolConfiguration(String),
    InvalidNetworkConfiguration(String),
    InvalidBacnetPortSet(String),
    UnknownBacnetPort {
        entity_id: String,
        port_id: String,
    },
    MissingBacnetPort(String),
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
    InvalidInterlock(String),
    InvalidBacnetSchedule(String),
    InvalidBacnetCalendar(String),
    InvalidBacnetServerObject(String),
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
                    + s.bacnet_schedules.len()
                    + s.bacnet_calendars.len()
                    + s.bacnet_notification_classes.len()
                    + s.bacnet_event_enrollments.len()
                    + s.bacnet_trend_logs.len()
                    + s.interlocks.len()
                    + s.interlocks
                        .iter()
                        .map(|rule| rule.conditions.len())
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
            if let Some(configuration) = &network.configuration {
                let valid_resource_id = |value: &str| valid_id(value);
                let valid = match (network.kind, configuration) {
                    (NetworkKind::Ip, NetworkConfiguration::Ip(settings)) => settings
                        .adapter_id
                        .as_deref()
                        .map(valid_resource_id)
                        .unwrap_or(true),
                    (NetworkKind::Serial, NetworkConfiguration::Serial(settings)) => settings
                        .port_id
                        .as_deref()
                        .map(valid_resource_id)
                        .unwrap_or(true),
                    (NetworkKind::Bacnet, NetworkConfiguration::Bacnet) => true,
                    (NetworkKind::Virtual, NetworkConfiguration::Virtual) => true,
                    _ => false,
                };
                if !valid {
                    return Err(StationModelError::InvalidNetworkConfiguration(
                        network.id.clone(),
                    ));
                }
            }
            // BACnet link ports are aggregated at the Network boundary. A
            // Device may select a port contributed by another BACnet driver
            // on this same Network; transport choice never creates a second
            // Device/Point manager hierarchy.
            let network_bacnet_ports: Vec<_> = network
                .drivers
                .iter()
                .flat_map(|driver| driver.bacnet_ports.iter().cloned())
                .collect();
            if !network_bacnet_ports.is_empty()
                && (validate_bacnet_port_set(&network_bacnet_ports).is_err()
                    || network_bacnet_ports
                        .iter()
                        .any(|port| port.identity.network_id != network.id))
            {
                return Err(StationModelError::InvalidBacnetPortSet(network.id.clone()));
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
                let network_transport_matches = match network.kind {
                    NetworkKind::Ip => transport == TransportKind::Ip,
                    NetworkKind::Serial => transport == TransportKind::Serial,
                    NetworkKind::Bacnet => {
                        manifest.protocol.0 == "bacnet"
                            && matches!(transport, TransportKind::Ip | TransportKind::Serial)
                    }
                    NetworkKind::Virtual => transport == TransportKind::Virtual,
                };
                if !network_transport_matches {
                    return Err(StationModelError::NetworkTransportMismatch {
                        network_id: network.id.clone(),
                        driver_id: driver.id.clone(),
                    });
                }
                validate_transport(&driver.transport, &driver.id)?;
                let protocol_configuration =
                    driver.protocol_configuration.as_ref().ok_or_else(|| {
                        StationModelError::MissingDriverProtocolConfiguration(driver.id.clone())
                    })?;
                protocol_configuration
                    .validate_for_manifest(&manifest.protocol.0, transport)
                    .map_err(|error| {
                        StationModelError::InvalidDriverProtocolConfiguration(format!(
                            "{}: {:?}",
                            driver.id, error
                        ))
                    })?;
                if !driver.bacnet_ports.is_empty() && manifest.protocol.0 != "bacnet" {
                    return Err(StationModelError::InvalidBacnetPortSet(driver.id.clone()));
                }
                let mut addresses = BTreeSet::new();
                for device in &driver.devices {
                    validate_identity(&mut ids, &device.id, &device.name, device.revision)?;
                    if !valid_name(&device.protocol_address) {
                        return Err(StationModelError::InvalidDeviceAddress(device.id.clone()));
                    }
                    if manifest.protocol.0 == "bacnet"
                        && !network_bacnet_ports.is_empty()
                        && device.port_id.is_none()
                    {
                        return Err(StationModelError::MissingBacnetPort(device.id.clone()));
                    }
                    if let Some(port_id) = device.port_id.as_deref() {
                        if manifest.protocol.0 != "bacnet"
                            || !network_bacnet_ports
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

        // Schedule IDs are scoped to their owning Station and share its
        // entity namespace with points, networks, drivers and devices.
        for schedule in &station.bacnet_schedules {
            validate_identity(&mut ids, &schedule.id, &schedule.name, schedule.revision)?;
            if schedule.device_instance > 4_194_302
                || schedule.object_instance > 4_194_302
                || schedule.exception_count > 512
                || schedule.exception_events.len() > 512
                || schedule.exception_events.len() > usize::from(schedule.exception_count)
                || schedule.schedule_default.as_ref().is_some_and(|value| {
                    serde_json::to_vec(value).map_or(true, |b| b.len() > 1_048_576)
                })
                || schedule.present_value.as_ref().is_some_and(|value| {
                    serde_json::to_vec(value).map_or(true, |b| b.len() > 1_048_576)
                })
                || schedule.weekly_schedule.as_ref().is_some_and(|value| {
                    serde_json::to_vec(value).map_or(true, |b| b.len() > 1_048_576)
                })
                || schedule.reference_list.as_ref().is_some_and(|value| {
                    serde_json::to_vec(value).map_or(true, |b| b.len() > 1_048_576)
                })
                || schedule.wire_program.as_ref().is_some_and(|program| {
                    program.validate().is_err()
                        || serde_json::to_vec(program).map_or(true, |bytes| bytes.len() > 1_048_576)
                })
                || schedule
                    .exception_events
                    .iter()
                    .any(|value| serde_json::to_vec(value).map_or(true, |b| b.len() > 1_048_576))
            {
                return Err(StationModelError::InvalidBacnetSchedule(
                    schedule.id.clone(),
                ));
            }
            let Some((_, driver, device)) = device_index.get(schedule.device_id.as_str()).copied()
            else {
                return Err(StationModelError::UnknownPointDevice(
                    schedule.device_id.clone(),
                ));
            };
            let is_bacnet = manifests
                .get(&(driver.manifest_id.as_str(), driver.manifest_version))
                .is_some_and(|manifest| manifest.protocol.0 == "bacnet");
            if !is_bacnet
                || driver.id != schedule.driver_id
                || bacnet_device_instance_from_protocol_address(&device.protocol_address)
                    != Some(schedule.device_instance)
            {
                return Err(StationModelError::InvalidBacnetSchedule(
                    schedule.id.clone(),
                ));
            }
        }

        // Calendar IDs and BACnet object identity are Station-scoped.
        let mut calendar_object_ids = BTreeSet::new();
        for calendar in &station.bacnet_calendars {
            validate_identity(&mut ids, &calendar.id, &calendar.name, calendar.revision)?;
            if calendar.device_instance > 4_194_302
                || calendar.object_instance > 4_194_302
                || calendar.entries.len() > 512
                || !calendar_object_ids.insert((
                    calendar.driver_id.as_str(),
                    calendar.device_id.as_str(),
                    calendar.device_instance,
                    calendar.object_instance,
                ))
                || calendar
                    .description
                    .as_ref()
                    .is_some_and(|value| value.len() > 4096 || value.chars().any(char::is_control))
                || calendar
                    .entries
                    .iter()
                    .any(|value| !valid_bacnet_calendar_entry(value))
                || serde_json::to_vec(&calendar.entries)
                    .map_or(true, |bytes| bytes.len() > 1_048_576)
            {
                return Err(StationModelError::InvalidBacnetCalendar(
                    calendar.id.clone(),
                ));
            }
            let Some((_, driver, device)) = device_index.get(calendar.device_id.as_str()).copied()
            else {
                return Err(StationModelError::UnknownPointDevice(
                    calendar.device_id.clone(),
                ));
            };
            let is_bacnet = manifests
                .get(&(driver.manifest_id.as_str(), driver.manifest_version))
                .is_some_and(|manifest| manifest.protocol.0 == "bacnet");
            if !is_bacnet
                || driver.id != calendar.driver_id
                || bacnet_device_instance_from_protocol_address(&device.protocol_address)
                    != Some(calendar.device_instance)
            {
                return Err(StationModelError::InvalidBacnetCalendar(
                    calendar.id.clone(),
                ));
            }
        }

        // Server-side Creator objects are first-class Station entities, not
        // detached BACnet projection blobs. Validate their identity scope,
        // device ownership, lossless descriptor size and cross-object links.
        let descriptor_object_matches =
            |descriptor: &serde_json::Value, object_type: u64, instance: u32| {
                descriptor
                    .get("id")
                    .and_then(|id| id.get("object_type"))
                    .and_then(serde_json::Value::as_u64)
                    == Some(object_type)
                    && descriptor
                        .get("id")
                        .and_then(|id| id.get("instance"))
                        .and_then(serde_json::Value::as_u64)
                        == Some(u64::from(instance))
            };

        let mut notification_class_objects = BTreeSet::new();
        for class in &station.bacnet_notification_classes {
            validate_identity(&mut ids, &class.id, &class.name, class.revision)?;
            if class.device_instance > 4_194_302
                || class.object_instance > 4_194_302
                || class.ack_required_mask & !0x07 != 0
                || class
                    .priorities
                    .iter()
                    .any(|priority| !(1..=16).contains(priority))
                || class.description.len() > 4096
                || class.description.chars().any(char::is_control)
                || class.recipients.len() > 256
                || class
                    .recipients
                    .iter()
                    .any(|recipient| recipient.validate().is_err())
                || class.folder_id.as_ref().is_some_and(|id| !valid_id(id))
                || !notification_class_objects.insert((
                    class.driver_id.as_str(),
                    class.device_id.as_str(),
                    class.device_instance,
                    class.object_instance,
                ))
                || !class.descriptor.is_object()
                || class
                    .descriptor
                    .get("object_name")
                    .and_then(serde_json::Value::as_str)
                    != Some(class.name.as_str())
                || class
                    .descriptor
                    .get("description")
                    .and_then(serde_json::Value::as_str)
                    != Some(class.description.as_str())
                || class
                    .descriptor
                    .get("revision")
                    .and_then(serde_json::Value::as_u64)
                    != Some(class.revision)
                || class.descriptor.get("priorities")
                    != Some(
                        &serde_json::to_value(class.priorities).unwrap_or(serde_json::Value::Null),
                    )
                || class
                    .descriptor
                    .get("ack_required_mask")
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(class.ack_required_mask))
                || class.descriptor.get("recipients")
                    != Some(
                        &serde_json::to_value(&class.recipients).unwrap_or(serde_json::Value::Null),
                    )
                || class.descriptor.get("folder_id")
                    != Some(
                        &serde_json::to_value(&class.folder_id).unwrap_or(serde_json::Value::Null),
                    )
                || class
                    .descriptor
                    .get("component")
                    .and_then(|component| component.get("station_id"))
                    .and_then(serde_json::Value::as_str)
                    != Some(station.id.as_str())
                || class
                    .descriptor
                    .get("component")
                    .and_then(|component| component.get("component_id"))
                    .and_then(serde_json::Value::as_str)
                    != Some(class.id.as_str())
                || class
                    .descriptor
                    .get("component")
                    .and_then(|component| component.get("generation"))
                    .and_then(serde_json::Value::as_u64)
                    .is_none_or(|generation| generation == 0)
                || serde_json::to_vec(&class.descriptor)
                    .map_or(true, |bytes| bytes.len() > 1_048_576)
            {
                return Err(StationModelError::InvalidBacnetServerObject(
                    class.id.clone(),
                ));
            }
            let Some((_, driver, device)) = device_index.get(class.device_id.as_str()).copied()
            else {
                return Err(StationModelError::UnknownPointDevice(
                    class.device_id.clone(),
                ));
            };
            if driver.id != class.driver_id
                || manifests
                    .get(&(driver.manifest_id.as_str(), driver.manifest_version))
                    .is_none_or(|manifest| manifest.protocol.0 != "bacnet")
                || bacnet_device_instance_from_protocol_address(&device.protocol_address)
                    != Some(class.device_instance)
                || !descriptor_object_matches(&class.descriptor, 15, class.object_instance)
            {
                return Err(StationModelError::InvalidBacnetServerObject(
                    class.id.clone(),
                ));
            }
        }

        let mut event_enrollment_objects = BTreeSet::new();
        for enrollment in &station.bacnet_event_enrollments {
            let event_parameters = serde_json::from_value::<
                crate::bacnet_server_events::BacnetEventParameters,
            >(enrollment.event_parameters.clone())
            .ok();
            let event_parameters_valid = event_parameters
                .as_ref()
                .is_some_and(|parameters| parameters.validate_for(enrollment.event_type).is_ok());
            // Niagara FloatingLimit uses a second DeviceObjectPropertyReference
            // for its setpoint. Resolve it against the same canonical Point
            // Manager index as the monitored Object_Property_Reference; never
            // persist a merely syntactic reference that has no Station point.
            let referenced_point_is_valid =
                |reference: &crate::bacnet_server_events::BacnetEventDeviceObjectPropertyReference| {
                    reference
                        .device_instance
                        .is_none_or(|instance| instance == enrollment.device_instance)
                        && station.points.iter().any(|point| {
                            let belongs_to_enrollment_device = matches!(
                                &point.owner,
                                PointOwner::Physical {
                                    driver_id,
                                    device_id,
                                    ..
                                } if driver_id == &enrollment.driver_id
                                    && device_id == &enrollment.device_id
                            );
                            belongs_to_enrollment_device
                                && point.bacnet_proxy.as_ref().is_some_and(|proxy| {
                                    proxy.device_instance == enrollment.device_instance
                                        && proxy.object_type
                                            == u32::from(reference.object.object_type)
                                        && proxy.object_instance == reference.object.instance
                                        && proxy.property_id == reference.property_identifier
                                        && proxy.array_index == reference.array_index
                                })
                        })
                };
            // Niagara uses DeviceObjectPropertyReference both for
            // FloatingLimit setpoints and CommandFailure feedback. Resolve
            // either against the same Station Point Manager index; do not
            // accept syntactically valid but unbound references.
            let event_reference_valid = match event_parameters.as_ref() {
                Some(
                    crate::bacnet_server_events::BacnetEventParameters::FloatingLimitSetpoint {
                        setpoint_reference,
                        ..
                    },
                ) => referenced_point_is_valid(setpoint_reference),
                Some(crate::bacnet_server_events::BacnetEventParameters::CommandFailure {
                    feedback_property_reference,
                    ..
                }) => referenced_point_is_valid(feedback_property_reference),
                Some(crate::bacnet_server_events::BacnetEventParameters::ChangeOfLifeSafety {
                    mode_property_reference,
                    ..
                }) => referenced_point_is_valid(mode_property_reference),
                _ => true,
            };
            validate_identity(
                &mut ids,
                &enrollment.id,
                &enrollment.name,
                enrollment.revision,
            )?;
            if enrollment.device_instance > 4_194_302
                || enrollment.object_instance > 4_194_302
                || enrollment.monitored_object.object_type
                    > crate::bacnet_server_events::BACNET_MAX_OBJECT_TYPE
                || enrollment.monitored_object.instance > 4_194_302
                || enrollment.monitored_property.property_identifier
                    > crate::bacnet_server_events::BACNET_MAX_PROPERTY_IDENTIFIER
                || enrollment.event_enable_mask & !0x07 != 0
                || enrollment
                    .descriptor
                    .get("event_detection_enable")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
                    != enrollment.event_detection_enable
                || enrollment
                    .descriptor
                    .get("object_name")
                    .and_then(serde_json::Value::as_str)
                    != Some(enrollment.name.as_str())
                || enrollment
                    .descriptor
                    .get("description")
                    .and_then(serde_json::Value::as_str)
                    != Some(enrollment.description.as_str())
                || enrollment
                    .descriptor
                    .get("revision")
                    .and_then(serde_json::Value::as_u64)
                    != Some(enrollment.revision)
                || enrollment.descriptor.get("folder_id")
                    != Some(
                        &serde_json::to_value(&enrollment.folder_id)
                            .unwrap_or(serde_json::Value::Null),
                    )
                || enrollment
                    .descriptor
                    .get("component")
                    .and_then(|component| component.get("station_id"))
                    .and_then(serde_json::Value::as_str)
                    != Some(station.id.as_str())
                || enrollment
                    .descriptor
                    .get("component")
                    .and_then(|component| component.get("component_id"))
                    .and_then(serde_json::Value::as_str)
                    != Some(enrollment.id.as_str())
                || enrollment
                    .descriptor
                    .get("component")
                    .and_then(|component| component.get("generation"))
                    .and_then(serde_json::Value::as_u64)
                    .is_none_or(|generation| generation == 0)
                || enrollment.descriptor.get("monitored_object")
                    != serde_json::to_value(enrollment.monitored_object)
                        .ok()
                        .as_ref()
                || enrollment.descriptor.get("monitored_property")
                    != serde_json::to_value(enrollment.monitored_property)
                        .ok()
                        .as_ref()
                || enrollment.descriptor.get("event_type")
                    != serde_json::to_value(enrollment.event_type).ok().as_ref()
                || enrollment.descriptor.get("event_parameters")
                    != Some(&enrollment.event_parameters)
                || enrollment
                    .descriptor
                    .get("event_enable_mask")
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(enrollment.event_enable_mask))
                || enrollment
                    .descriptor
                    .get("notification_class")
                    .and_then(|class| class.get("instance"))
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(enrollment.notification_class_instance))
                || enrollment
                    .descriptor
                    .get("notification_class")
                    .and_then(|class| class.get("object_type"))
                    .and_then(serde_json::Value::as_u64)
                    != Some(15)
                || enrollment.descriptor.get("notify_type")
                    != serde_json::to_value(enrollment.notify_type).ok().as_ref()
                || !event_parameters_valid
                || !event_reference_valid
                || enrollment
                    .folder_id
                    .as_ref()
                    .is_some_and(|id| !valid_id(id))
                || enrollment.notification_class_instance > 4_194_302
                || !event_enrollment_objects.insert((
                    enrollment.driver_id.as_str(),
                    enrollment.device_id.as_str(),
                    enrollment.device_instance,
                    enrollment.object_instance,
                ))
                || !enrollment.descriptor.is_object()
                || serde_json::to_vec(&enrollment.descriptor)
                    .map_or(true, |bytes| bytes.len() > 1_048_576)
                || !station.bacnet_notification_classes.iter().any(|class| {
                    class.driver_id == enrollment.driver_id
                        && class.device_id == enrollment.device_id
                        && class.device_instance == enrollment.device_instance
                        && class.object_instance == enrollment.notification_class_instance
                })
            {
                return Err(StationModelError::InvalidBacnetServerObject(
                    enrollment.id.clone(),
                ));
            }
            let Some((_, driver, device)) =
                device_index.get(enrollment.device_id.as_str()).copied()
            else {
                return Err(StationModelError::UnknownPointDevice(
                    enrollment.device_id.clone(),
                ));
            };
            if driver.id != enrollment.driver_id
                || manifests
                    .get(&(driver.manifest_id.as_str(), driver.manifest_version))
                    .is_none_or(|manifest| manifest.protocol.0 != "bacnet")
                || bacnet_device_instance_from_protocol_address(&device.protocol_address)
                    != Some(enrollment.device_instance)
                || !descriptor_object_matches(&enrollment.descriptor, 9, enrollment.object_instance)
                || enrollment
                    .descriptor
                    .get("notification_class")
                    .and_then(|id| id.get("instance"))
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(enrollment.notification_class_instance))
                || enrollment
                    .descriptor
                    .get("event_enable_mask")
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(enrollment.event_enable_mask))
                // Niagara Object_Property_Reference (property 78) must bind
                // to an actual Station Point/ProxyExt, not merely a syntactically
                // valid remote BACnet object identifier.
                || !station.points.iter().any(|point| {
                    let belongs_to_enrollment_device = matches!(
                        &point.owner,
                        PointOwner::Physical {
                            driver_id,
                            device_id,
                            ..
                        } if driver_id == &enrollment.driver_id
                            && device_id == &enrollment.device_id
                    );
                    belongs_to_enrollment_device
                        && point.bacnet_proxy.as_ref().is_some_and(|proxy| {
                            proxy.device_instance == enrollment.device_instance
                                && proxy.object_type == u32::from(enrollment.monitored_object.object_type)
                                && proxy.object_instance == enrollment.monitored_object.instance
                                && proxy.property_id
                                    == enrollment.monitored_property.property_identifier
                                && proxy.array_index == enrollment.monitored_property.array_index
                        })
                })
            {
                return Err(StationModelError::InvalidBacnetServerObject(
                    enrollment.id.clone(),
                ));
            }
        }

        let mut trend_log_objects = BTreeSet::new();
        for trend_log in &station.bacnet_trend_logs {
            validate_identity(&mut ids, &trend_log.id, &trend_log.name, trend_log.revision)?;
            if trend_log.device_instance > 4_194_302
                || trend_log.object_instance > 4_194_302
                || trend_log.log_kind
                    != crate::bacnet_server_resources::BacnetTrendLogKind::TrendLog
                || trend_log.record_mode
                    != crate::bacnet_server_resources::BacnetHistoryRecordMode::TimestampedValue
                || trend_log.histories.is_empty()
                || trend_log.histories.len() > 256
                || trend_log.buffer_size == 0
                || trend_log.buffer_size > 1_000_000
                || trend_log.folder_id.as_ref().is_some_and(|id| !valid_id(id))
                || trend_log
                    .histories
                    .iter()
                    .any(|binding| binding.station_id != station.id || binding.generation == 0)
                || !trend_log_objects.insert((
                    trend_log.driver_id.as_str(),
                    trend_log.device_id.as_str(),
                    trend_log.device_instance,
                    trend_log.object_instance,
                ))
                || !trend_log.descriptor.is_object()
                || serde_json::to_vec(&trend_log.descriptor)
                    .map_or(true, |bytes| bytes.len() > 1_048_576)
                || trend_log
                    .descriptor
                    .get("log_kind")
                    .and_then(serde_json::Value::as_str)
                    != Some("trend_log")
                || trend_log
                    .descriptor
                    .get("record_mode")
                    .and_then(serde_json::Value::as_str)
                    != Some("timestamped_value")
                || trend_log
                    .descriptor
                    .get("object_instance")
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(trend_log.object_instance))
                || trend_log
                    .descriptor
                    .get("buffer_size")
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(trend_log.buffer_size))
                || trend_log
                    .descriptor
                    .get("stop_when_full")
                    .and_then(serde_json::Value::as_bool)
                    != Some(trend_log.stop_when_full)
                || trend_log
                    .descriptor
                    .get("enable")
                    .and_then(serde_json::Value::as_bool)
                    != Some(trend_log.enable)
            {
                return Err(StationModelError::InvalidBacnetServerObject(
                    trend_log.id.clone(),
                ));
            }
            let Some((_, driver, device)) = device_index.get(trend_log.device_id.as_str()).copied()
            else {
                return Err(StationModelError::UnknownPointDevice(
                    trend_log.device_id.clone(),
                ));
            };
            if driver.id != trend_log.driver_id
                || manifests
                    .get(&(driver.manifest_id.as_str(), driver.manifest_version))
                    .is_none_or(|manifest| manifest.protocol.0 != "bacnet")
                || bacnet_device_instance_from_protocol_address(&device.protocol_address)
                    != Some(trend_log.device_instance)
            {
                return Err(StationModelError::InvalidBacnetServerObject(
                    trend_log.id.clone(),
                ));
            }
        }

        // Exception Schedule CalendarReferences must resolve to an imported
        // Calendar on the same BACnet Device; name-based matching is forbidden.
        for schedule in &station.bacnet_schedules {
            for event in &schedule.exception_events {
                let Some(period) = event
                    .get("period")
                    .or_else(|| event.pointer("/typed_value/value/period"))
                else {
                    continue;
                };
                if period.get("kind").and_then(serde_json::Value::as_str)
                    != Some("calendar_reference")
                {
                    continue;
                }
                let Some(reference) = period.get("value") else {
                    return Err(StationModelError::InvalidBacnetSchedule(
                        schedule.id.clone(),
                    ));
                };
                let object_type = reference
                    .get("object_type")
                    .and_then(serde_json::Value::as_u64);
                let instance = reference
                    .get("instance")
                    .and_then(serde_json::Value::as_u64);
                if object_type != Some(6)
                    || instance.is_none_or(|value| value > 4_194_302)
                    || !station.bacnet_calendars.iter().any(|calendar| {
                        calendar.device_instance == schedule.device_instance
                            && calendar.driver_id == schedule.driver_id
                            && calendar.device_id == schedule.device_id
                            && Some(u64::from(calendar.object_instance)) == instance
                    })
                {
                    return Err(StationModelError::InvalidBacnetSchedule(
                        schedule.id.clone(),
                    ));
                }
            }
        }

        // Point IDs are scoped to their owning Station. The canonical
        // reference is (station_id, point_id), so independent Stations may
        // legitimately reuse a local Point ID.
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
                if device
                    .protocol_address
                    .strip_prefix("device:")
                    .and_then(|value| value.parse::<u32>().ok())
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

        // Interlocks are part of the signed Station model. References are
        // resolved only after the canonical Point set has been validated.
        let mut interlock_targets = BTreeSet::new();
        for rule in &station.interlocks {
            if !valid_id(&rule.id)
                || !ids.insert(format!("interlock/{}", rule.id))
                || !valid_id(&rule.target_point_id)
                || rule.max_age_ms == 0
                || rule.max_age_ms > 60_000
                || rule.conditions.is_empty()
                || rule.conditions.len() > 64
                || !interlock_targets.insert(rule.target_point_id.as_str())
            {
                return Err(StationModelError::InvalidInterlock(rule.id.clone()));
            }
            let target = station
                .points
                .iter()
                .find(|point| point.id == rule.target_point_id)
                .ok_or_else(|| StationModelError::InvalidInterlock(rule.id.clone()))?;
            if target.bacnet_proxy.is_none()
                || target.access == PointAccess::ReadOnly
                || target.direction == PointDirection::Input
                || !matches!(&target.owner, PointOwner::Physical { .. })
            {
                return Err(StationModelError::InvalidInterlock(rule.id.clone()));
            }
            let mut condition_ids = BTreeSet::new();
            for condition in &rule.conditions {
                if !valid_id(&condition.point_id)
                    || condition.point_id == rule.target_point_id
                    || !condition_ids.insert(condition.point_id.as_str())
                {
                    return Err(StationModelError::InvalidInterlock(rule.id.clone()));
                }
                let input = station
                    .points
                    .iter()
                    .find(|point| point.id == condition.point_id)
                    .ok_or_else(|| StationModelError::InvalidInterlock(rule.id.clone()))?;
                let trusted_interlock_source = matches!(
                    (&input.owner, input.direction),
                    (PointOwner::Physical { .. }, PointDirection::Input)
                        | (PointOwner::FbdDerived { .. }, PointDirection::Output)
                );
                if input.value_type.scalar != ScalarType::Bool
                    || input.access != PointAccess::ReadOnly
                    || !trusted_interlock_source
                {
                    return Err(StationModelError::InvalidInterlock(rule.id.clone()));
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
        let source_network = document
            .stations
            .iter()
            .flat_map(|station| station.networks.iter())
            .find(|network| {
                network
                    .drivers
                    .iter()
                    .any(|driver| driver.id == observation.source_driver_id)
            })
            .ok_or_else(|| {
                StationModelError::UnknownDiscoveryDriver(observation.source_driver_id.clone())
            })?;
        let source_driver = source_network
            .drivers
            .iter()
            .find(|driver| driver.id == observation.source_driver_id)
            .ok_or_else(|| {
                StationModelError::UnknownDiscoveryDriver(observation.source_driver_id.clone())
            })?;
        let network_bacnet_ports: Vec<_> = source_network
            .drivers
            .iter()
            .flat_map(|driver| driver.bacnet_ports.iter())
            .collect();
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
        if observation.protocol.0 == "bacnet"
            && !network_bacnet_ports.is_empty()
            && observation.port_id.is_none()
        {
            return Err(StationModelError::MissingBacnetPort(observation.id.clone()));
        }
        if let Some(port_id) = observation.port_id.as_deref() {
            if observation.protocol.0 != "bacnet"
                || !network_bacnet_ports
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
    let header: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|error| StationModelError::Serialization(error.to_string()))?;
    let schema_version = header
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
        .ok_or_else(|| {
            StationModelError::Serialization("missing or invalid Station schema_version".into())
        })?;
    match schema_version {
        1 => {
            let mut document: StationDomainDocument = serde_json::from_value(header)
                .map_err(|error| StationModelError::Serialization(error.to_string()))?;
            migrate_station_v1_to_v2(&mut document)?;
            validate_station_document(&document)?;
            Ok(document)
        }
        STATION_MODEL_SCHEMA_VERSION => {
            let document: StationDomainDocument = serde_json::from_value(header)
                .map_err(|error| StationModelError::Serialization(error.to_string()))?;
            validate_station_document(&document)?;
            Ok(document)
        }
        version => Err(StationModelError::UnsupportedSchema(version)),
    }
}

fn migrate_station_v1_to_v2(document: &mut StationDomainDocument) -> Result<(), StationModelError> {
    for station in &mut document.stations {
        for network in &mut station.networks {
            for driver in &mut network.drivers {
                let manifest = document
                    .driver_catalog
                    .iter()
                    .find(|manifest| {
                        manifest.id == driver.manifest_id
                            && manifest.version == driver.manifest_version
                    })
                    .ok_or_else(|| StationModelError::UnknownManifest {
                        driver_id: driver.id.clone(),
                        manifest_id: driver.manifest_id.clone(),
                    })?;
                driver.protocol_configuration = Some(DriverProtocolConfiguration::Unconfigured {
                    protocol_id: manifest.protocol.0.clone(),
                    transport: driver.transport.kind(),
                });
            }
        }
    }
    document.schema_version = STATION_MODEL_SCHEMA_VERSION;
    Ok(())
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

/// Shared BACnet ProxyExt fixture for Engineering Core tests.
/// Keep the test bindings aligned with the canonical Station model fixture.
#[cfg(test)]
pub(crate) fn bacnet_proxy_ext_fixture(object_type: u32) -> BacnetProxyExt {
    BacnetProxyExt {
        device_instance: 1001,
        object_type,
        object_instance: 1,
        property_id: 85,
        array_index: None,
        write_priority: 16,
        enabled: true,
        tuning_policy_name: None,
        asn_type: None,
        facets: None,
        device_facets: None,
        conversion: None,
        description: None,
        niagara_type: None,
        property_name: None,
    }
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
                    configuration: None,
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
                        protocol_configuration: Some(DriverProtocolConfiguration::Unconfigured {
                            protocol_id: "bacnet".into(),
                            transport: TransportKind::Ip,
                        }),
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
                        bacnet_proxy: Some(bacnet_proxy_ext_fixture(0)),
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
                interlocks: vec![],
                bacnet_schedules: vec![],
                bacnet_calendars: vec![],
                bacnet_notification_classes: vec![],
                bacnet_event_enrollments: vec![],
                bacnet_trend_logs: vec![],
            }],
            discovery_inbox: vec![],
        }
    }

    #[test]
    fn station_interlocks_are_signed_validated_station_configuration() {
        let mut document = fixture();
        let station = &mut document.stations[0];
        let mut target = station.points[0].clone();
        target.id = "supply_fan_enable".into();
        target.name = "Supply Fan Enable".into();
        target.direction = PointDirection::Output;
        target.access = PointAccess::ReadWrite;
        target.bacnet_proxy.as_mut().unwrap().object_instance = 2;
        station.points.push(target);
        let mut safety_input = station.points[0].clone();
        safety_input.id = "safety_chain_ok".into();
        safety_input.name = "Safety Chain OK".into();
        safety_input.value_type.scalar = ScalarType::Bool;
        safety_input.value_type.dimension = UnitDimension::Dimensionless;
        safety_input.value_type.unit_code = "none".into();
        safety_input.bacnet_proxy = None;
        safety_input.quality_semantics = QualitySemantics::ReportedBySource;
        safety_input.owner = PointOwner::Physical {
            network_id: "network-a".into(),
            driver_id: "driver-a".into(),
            device_id: "device-a".into(),
            source_binding: "binary-input:2/present-value".into(),
        };
        station.points.push(safety_input);
        station
            .bacnet_notification_classes
            .push(BacnetNotificationClass {
                id: "notification_class_7".into(),
                origin: BacnetServerObjectOrigin::StationExport,
                name: "Plant Alarms".into(),
                revision: 1,
                driver_id: "driver-a".into(),
                device_id: "device-a".into(),
                device_instance: 1001,
                object_instance: 7,
                description: "Alarm class".into(),
                priorities: [1, 2, 3],
                ack_required_mask: 0b111,
                recipients: vec![],
                folder_id: None,
                descriptor: serde_json::json!({
                    "id": {"object_type": 15, "instance": 7},
                    "object_name": "Plant Alarms",
                    "description": "Alarm class",
                    "revision": 1,
                    "priorities": [1, 2, 3],
                    "ack_required_mask": 7,
                    "recipients": [],
                    "folder_id": null,
                    "component": {
                        "station_id": "station-a",
                        "component_id": "notification_class_7",
                        "generation": 1
                    }
                }),
            });
        station.interlocks.push(StationInterlock {
            id: "supply_fan_safety".into(),
            target_point_id: "supply_fan_enable".into(),
            max_age_ms: 500,
            conditions: vec![StationInterlockCondition {
                point_id: "safety_chain_ok".into(),
                expected: true,
            }],
        });
        validate_station_document(&document).unwrap();

        let mut invalid_class_priority_low = document.clone();
        invalid_class_priority_low.stations[0].bacnet_notification_classes[0].priorities[0] = 0;
        invalid_class_priority_low.stations[0].bacnet_notification_classes[0].descriptor
            ["priorities"] = serde_json::json!([0, 2, 3]);
        assert!(matches!(
            validate_station_document(&invalid_class_priority_low),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "notification_class_7"
        ));

        let mut invalid_class_priority_high = document.clone();
        invalid_class_priority_high.stations[0].bacnet_notification_classes[0].priorities[1] = 17;
        invalid_class_priority_high.stations[0].bacnet_notification_classes[0].descriptor
            ["priorities"] = serde_json::json!([1, 17, 3]);
        assert!(matches!(
            validate_station_document(&invalid_class_priority_high),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "notification_class_7"
        ));

        let mut mismatched_class_descriptor = document.clone();
        mismatched_class_descriptor.stations[0].bacnet_notification_classes[0].descriptor
            ["ack_required_mask"] = serde_json::json!(0);
        assert!(matches!(
            validate_station_document(&mismatched_class_descriptor),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "notification_class_7"
        ));

        let mut foreign_class_component = document.clone();
        foreign_class_component.stations[0].bacnet_notification_classes[0].descriptor
            ["component"]["station_id"] = serde_json::json!("another-station");
        assert!(matches!(
            validate_station_document(&foreign_class_component),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "notification_class_7"
        ));

        let mut invalid = document.clone();
        invalid.stations[0].interlocks[0].conditions[0].point_id = "missing-safety-input".into();
        assert!(matches!(
            validate_station_document(&invalid),
            Err(StationModelError::InvalidInterlock(_))
        ));

        let mut invalid_age = document;
        invalid_age.stations[0].interlocks[0].max_age_ms = 60_001;
        assert!(matches!(
            validate_station_document(&invalid_age),
            Err(StationModelError::InvalidInterlock(_))
        ));
    }

    #[test]
    fn canonical_bacnet_server_creator_objects_validate_and_keep_station_links() {
        let mut document = fixture();
        let station = &mut document.stations[0];
        station
            .bacnet_notification_classes
            .push(BacnetNotificationClass {
                id: "notification_class_7".into(),
                origin: BacnetServerObjectOrigin::StationExport,
                name: "Plant Alarms".into(),
                revision: 1,
                driver_id: "driver-a".into(),
                device_id: "device-a".into(),
                device_instance: 1001,
                object_instance: 7,
                description: "Alarm class".into(),
                priorities: [1, 2, 3],
                ack_required_mask: 0b111,
                recipients: vec![],
                folder_id: None,
                descriptor: serde_json::json!({
                    "id": {"object_type": 15, "instance": 7},
                    "object_name": "Plant Alarms",
                    "description": "Alarm class",
                    "revision": 1,
                    "priorities": [1, 2, 3],
                    "ack_required_mask": 7,
                    "recipients": [],
                    "folder_id": null,
                    "component": {
                        "station_id": "station-a",
                        "component_id": "notification_class_7",
                        "generation": 1
                    }
                }),
            });
        station
            .bacnet_event_enrollments
            .push(BacnetEventEnrollment {
                id: "event_enrollment_3".into(),
                origin: BacnetServerObjectOrigin::StationExport,
                name: "Supply Air High".into(),
                revision: 1,
                driver_id: "driver-a".into(),
                device_id: "device-a".into(),
                device_instance: 1001,
                object_instance: 3,
                notification_class_instance: 7,
                description: "Supply air high event".into(),
                monitored_object: crate::bacnet_server_contract::BacnetObjectId {
                    object_type: 0,
                    instance: 1,
                },
                monitored_property: crate::bacnet_server_events::BacnetEventPropertyReference {
                    property_identifier: 85,
                    array_index: None,
                },
                event_type: crate::bacnet_server_events::BacnetEventType::OutOfRange,
                event_parameters: serde_json::json!({
                    "kind": "out_of_range",
                    "low_limit": 0.0,
                    "high_limit": 40.0,
                    "deadband": 1.0
                }),
                notify_type: crate::bacnet_server_events::BacnetNotifyType::Alarm,
                event_detection_enable: true,
                event_enable_mask: 0b111,
                folder_id: None,
                descriptor: serde_json::json!({
                    "id": {"object_type": 9, "instance": 3},
                    "object_name": "Supply Air High",
                    "description": "Supply air high event",
                    "revision": 1,
                    "folder_id": null,
                    "component": {
                        "station_id": "station-a",
                        "component_id": "event_enrollment_3",
                        "generation": 1
                    },
                    "notification_class": {"object_type": 15, "instance": 7},
                    "event_enable_mask": 7,
                    "event_detection_enable": true,
                    "monitored_object": {"object_type": 0, "instance": 1},
                    "monitored_property": {"property_identifier": 85, "array_index": null},
                    "event_type": "out_of_range",
                    "event_parameters": {
                        "kind": "out_of_range",
                        "low_limit": 0.0,
                        "high_limit": 40.0,
                        "deadband": 1.0
                    },
                    "notify_type": "alarm"
                }),
            });
        station.bacnet_trend_logs.push(BacnetTrendLog {
            id: "trendLog5".into(),
            origin: BacnetServerObjectOrigin::StationExport,
            name: "Supply Air History".into(),
            revision: 1,
            driver_id: "driver-a".into(),
            device_id: "device-a".into(),
            device_instance: 1001,
            object_instance: 5,
            description: "History export".into(),
            log_kind: crate::bacnet_server_resources::BacnetTrendLogKind::TrendLog,
            record_mode: crate::bacnet_server_resources::BacnetHistoryRecordMode::TimestampedValue,
            histories: vec![crate::bacnet_server_resources::BacnetHistoryBinding {
                station_id: "station-a".into(),
                history_id: "history-a".into(),
                generation: 1,
            }],
            buffer_size: 100,
            stop_when_full: false,
            enable: true,
            folder_id: None,
            descriptor: serde_json::json!({
                "log_kind": "trend_log",
                "record_mode": "timestamped_value",
                "object_instance": 5,
                "buffer_size": 100,
                "stop_when_full": false,
                "enable": true
            }),
        });

        validate_station_document(&document).unwrap();

        // FloatingLimit's setpoint reference is a second Point Manager
        // dependency and must resolve to the same physical BACnet device.
        let mut floating_limit = document.clone();
        let floating_parameters = serde_json::json!({
            "kind": "floating_limit_setpoint",
            "time_delay_seconds": 5,
            "setpoint_reference": {
                "object": { "object_type": 0, "instance": 1 },
                "property_identifier": 85,
                "array_index": null,
                "device_instance": 1001
            },
            "low_diff_limit": 1.0,
            "high_diff_limit": 2.0,
            "deadband": 0.25
        });
        floating_limit.stations[0].bacnet_event_enrollments[0].event_type =
            crate::bacnet_server_events::BacnetEventType::FloatingLimit;
        floating_limit.stations[0].bacnet_event_enrollments[0].event_parameters =
            floating_parameters.clone();
        floating_limit.stations[0].bacnet_event_enrollments[0].descriptor["event_type"] =
            serde_json::json!("floating_limit");
        floating_limit.stations[0].bacnet_event_enrollments[0].descriptor["event_parameters"] =
            floating_parameters;
        validate_station_document(&floating_limit).unwrap();

        let mut unresolved_floating_setpoint = floating_limit.clone();
        unresolved_floating_setpoint.stations[0].bacnet_event_enrollments[0].event_parameters
            ["setpoint_reference"]["object"]["instance"] = serde_json::json!(999);
        unresolved_floating_setpoint.stations[0].bacnet_event_enrollments[0].descriptor
            ["event_parameters"]["setpoint_reference"]["object"]["instance"] =
            serde_json::json!(999);
        assert!(matches!(
            validate_station_document(&unresolved_floating_setpoint),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        // ChangeOfLifeSafety's modePropertyReference must resolve through
        // the same Point Manager index as FloatingLimit and CommandFailure.
        let mut life_safety = document.clone();
        let life_safety_parameters = serde_json::json!({
            "kind": "change_of_life_safety",
            "time_delay_seconds": 6,
            "list_of_life_safety_alarm_values": [2, 5],
            "list_of_alarm_values": [0, 7],
            "mode_property_reference": {
                "object": { "object_type": 0, "instance": 1 },
                "property_identifier": 85,
                "array_index": null,
                "device_instance": 1001
            }
        });
        life_safety.stations[0].bacnet_event_enrollments[0].event_type =
            crate::bacnet_server_events::BacnetEventType::ChangeOfLifeSafety;
        life_safety.stations[0].bacnet_event_enrollments[0].event_parameters =
            life_safety_parameters.clone();
        life_safety.stations[0].bacnet_event_enrollments[0].descriptor["event_type"] =
            serde_json::json!("change_of_life_safety");
        life_safety.stations[0].bacnet_event_enrollments[0].descriptor["event_parameters"] =
            life_safety_parameters;
        validate_station_document(&life_safety).unwrap();

        let mut unresolved_life_safety = life_safety.clone();
        unresolved_life_safety.stations[0].bacnet_event_enrollments[0].event_parameters
            ["mode_property_reference"]["object"]["instance"] = serde_json::json!(999);
        unresolved_life_safety.stations[0].bacnet_event_enrollments[0].descriptor
            ["event_parameters"]["mode_property_reference"]["object"]["instance"] =
            serde_json::json!(999);
        assert!(matches!(
            validate_station_document(&unresolved_life_safety),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        let mut invalid_property_reference = document.clone();
        invalid_property_reference.stations[0].bacnet_event_enrollments[0]
            .monitored_property
            .property_identifier = crate::bacnet_server_events::BACNET_MAX_PROPERTY_IDENTIFIER + 1;
        assert!(matches!(
            validate_station_document(&invalid_property_reference),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        let mut invalid_monitored_object_type = document.clone();
        invalid_monitored_object_type.stations[0].bacnet_event_enrollments[0]
            .monitored_object
            .object_type = crate::bacnet_server_events::BACNET_MAX_OBJECT_TYPE + 1;
        assert!(matches!(
            validate_station_document(&invalid_monitored_object_type),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        // Object_Property_Reference (78) must resolve to the actual
        // Station Point's BACnet ProxyExt binding.
        let mut unresolved_reference = document.clone();
        unresolved_reference.stations[0].bacnet_event_enrollments[0]
            .monitored_property
            .property_identifier = 111;
        assert!(matches!(
            validate_station_document(&unresolved_reference),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        let mut missing_descriptor_detection_enable = document.clone();
        missing_descriptor_detection_enable.stations[0].bacnet_event_enrollments[0]
            .event_detection_enable = false;
        missing_descriptor_detection_enable.stations[0].bacnet_event_enrollments[0]
            .descriptor
            .as_object_mut()
            .unwrap()
            .remove("event_detection_enable");
        // Legacy Station snapshots predate property 353 in the typed
        // descriptor. Serde defaults it to false; preserve that migration
        // behavior while still rejecting a present, conflicting value.
        validate_station_document(&missing_descriptor_detection_enable).unwrap();

        let mut mismatched_descriptor_detection_enable = document.clone();
        mismatched_descriptor_detection_enable.stations[0].bacnet_event_enrollments[0].descriptor
            ["event_detection_enable"] = serde_json::json!(false);
        assert!(matches!(
            validate_station_document(&mismatched_descriptor_detection_enable),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        let mut mismatched_descriptor_event_enable = document.clone();
        mismatched_descriptor_event_enable.stations[0].bacnet_event_enrollments[0].descriptor
            ["event_enable_mask"] = serde_json::json!(0);
        assert!(matches!(
            validate_station_document(&mismatched_descriptor_event_enable),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        let mut mismatched_descriptor_notification_class = document.clone();
        mismatched_descriptor_notification_class.stations[0].bacnet_event_enrollments[0]
            .descriptor["notification_class"]["instance"] = serde_json::json!(8);
        assert!(matches!(
            validate_station_document(&mismatched_descriptor_notification_class),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        let mut mismatched_descriptor_component = document.clone();
        mismatched_descriptor_component.stations[0].bacnet_event_enrollments[0].descriptor
            ["component"]["station_id"] = serde_json::json!("another-station");
        assert!(matches!(
            validate_station_document(&mismatched_descriptor_component),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        let mut mismatched_descriptor_name = document.clone();
        mismatched_descriptor_name.stations[0].bacnet_event_enrollments[0].descriptor
            ["object_name"] = serde_json::json!("Different Event");
        assert!(matches!(
            validate_station_document(&mismatched_descriptor_name),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        let mut mismatched_descriptor_revision = document.clone();
        mismatched_descriptor_revision.stations[0].bacnet_event_enrollments[0].descriptor
            ["revision"] = serde_json::json!(2);
        assert!(matches!(
            validate_station_document(&mismatched_descriptor_revision),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        let mut mismatched_descriptor_reference = document.clone();
        mismatched_descriptor_reference.stations[0].bacnet_event_enrollments[0].descriptor
            ["monitored_property"]["property_identifier"] = serde_json::json!(111);
        assert!(matches!(
            validate_station_document(&mismatched_descriptor_reference),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        let mut mismatched_descriptor_event = document.clone();
        mismatched_descriptor_event.stations[0].bacnet_event_enrollments[0].descriptor
            ["notify_type"] = serde_json::json!("ack_notification");
        assert!(matches!(
            validate_station_document(&mismatched_descriptor_event),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        // A matching BACnet address on a point owned by another Station
        // Device/Driver must not satisfy Niagara Object_Property_Reference.
        let mut wrong_owner = document.clone();
        if let PointOwner::Physical { device_id, .. } = &mut wrong_owner.stations[0].points[0].owner
        {
            *device_id = "different-device".into();
        }
        assert!(matches!(
            validate_station_document(&wrong_owner),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        // The compact Station projection and retained Niagara descriptor must
        // agree on Event_Detection_Enable (property 353).
        let mut inconsistent = document.clone();
        inconsistent.stations[0].bacnet_event_enrollments[0].descriptor["event_detection_enable"] =
            serde_json::json!(false);
        assert!(matches!(
            validate_station_document(&inconsistent),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));

        document.stations[0].bacnet_notification_classes.clear();
        assert!(matches!(
            validate_station_document(&document),
            Err(StationModelError::InvalidBacnetServerObject(id))
                if id == "event_enrollment_3"
        ));
    }

    #[test]
    fn bacnet_device_instance_parser_accepts_compact_and_niagara_addresses() {
        assert_eq!(
            bacnet_device_instance_from_protocol_address("device:1001"),
            Some(1001)
        );
        assert_eq!(
            bacnet_device_instance_from_protocol_address(
                "bacnet://10.0.0.10:47808/device-instance/1001"
            ),
            Some(1001)
        );
        assert_eq!(
            bacnet_device_instance_from_protocol_address("device:4194303"),
            None
        );
        assert_eq!(
            bacnet_device_instance_from_protocol_address("127.0.0.1:47808"),
            None
        );
    }

    #[test]
    fn imported_bacnet_schedules_are_station_owned_bounded_and_device_scoped() {
        let mut document = fixture();
        document.stations[0].bacnet_schedules.push(BacnetSchedule {
            id: "schedule-occupied".into(),
            origin: BacnetScheduleOrigin::DeviceImport,
            name: "Occupied Schedule".into(),
            revision: 1,
            driver_id: "driver-a".into(),
            device_id: "device-a".into(),
            device_instance: 1001,
            object_instance: 7,
            protocol_revision: 4,
            value_kind: BacnetScheduleValueKind::Boolean,
            schedule_default: Some(serde_json::json!({
                "value_type": "boolean",
                "value": false
            })),
            present_value: None,
            weekly_schedule: Some(serde_json::json!({
                "value_type": "weekly_schedule",
                "value": []
            })),
            exception_count: 0,
            exception_events: vec![],
            reference_list: None,
            wire_program: None,
        });
        assert_eq!(validate_station_document(&document), Ok(()));

        document.stations[0].bacnet_schedules[0].device_instance = 1002;
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::InvalidBacnetSchedule(
                "schedule-occupied".into()
            ))
        );

        let mut oversized = fixture();
        oversized.stations[0].bacnet_schedules.push(BacnetSchedule {
            id: "schedule-oversized".into(),
            origin: BacnetScheduleOrigin::DeviceImport,
            name: "Oversized Schedule".into(),
            revision: 1,
            driver_id: "driver-a".into(),
            device_id: "device-a".into(),
            device_instance: 1001,
            object_instance: 8,
            protocol_revision: 4,
            value_kind: BacnetScheduleValueKind::Unknown,
            schedule_default: None,
            present_value: None,
            weekly_schedule: None,
            exception_count: 513,
            exception_events: vec![],
            reference_list: None,
            wire_program: None,
        });
        assert_eq!(
            validate_station_document(&oversized),
            Err(StationModelError::InvalidBacnetSchedule(
                "schedule-oversized".into()
            ))
        );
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
            enabled: true,
            tuning_policy_name: None,
            asn_type: None,
            facets: None,
            device_facets: None,
            conversion: None,
            description: None,
            niagara_type: None,
            property_name: None,
        });
        assert_eq!(
            validate_station_document(&virtual_document),
            Err(StationModelError::InvalidBacnetProxyExt(
                "point-virtual".into()
            ))
        );
    }

    #[test]
    fn legacy_bacnet_proxy_ext_defaults_to_niagara_enabled_without_fabricating_metadata() {
        let proxy: BacnetProxyExt = serde_json::from_value(serde_json::json!({
            "device_instance": 1001,
            "object_type": 0,
            "object_instance": 1,
            "property_id": 85,
            "array_index": null,
            "write_priority": 16
        }))
        .unwrap();

        assert!(proxy.enabled);
        assert_eq!(proxy.tuning_policy_name, None);
        assert_eq!(proxy.asn_type, None);
        assert_eq!(proxy.facets, None);
        assert_eq!(proxy.device_facets, None);
        assert_eq!(proxy.conversion, None);
        assert_eq!(proxy.description, None);
        assert_eq!(proxy.niagara_type, None);
        assert_eq!(proxy.property_name, None);
        assert!(proxy.is_valid());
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
    fn dispatch_rejects_unknown_schema_before_payload_deserialization() {
        let mut value = serde_json::to_value(fixture()).unwrap();
        value["schema_version"] = serde_json::json!(3);
        value["stations"] = serde_json::json!("not-a-station-array");
        let bytes = serde_json::to_vec(&value).unwrap();
        assert_eq!(
            decode_station_document(&bytes),
            Err(StationModelError::UnsupportedSchema(3))
        );
    }

    #[test]
    fn schema_v1_migrates_to_explicit_unconfigured_without_guessing_settings() {
        let original = fixture();
        let mut value = serde_json::to_value(&original).unwrap();
        value["schema_version"] = serde_json::json!(1);
        value["stations"][0]["networks"][0]["drivers"][0]
            .as_object_mut()
            .unwrap()
            .remove("protocol_configuration");
        let bytes = serde_json::to_vec(&value).unwrap();

        let migrated = decode_station_document(&bytes).unwrap();
        assert_eq!(migrated.schema_version, STATION_MODEL_SCHEMA_VERSION);
        assert_eq!(
            migrated.stations[0].networks[0].drivers[0].protocol_configuration,
            Some(DriverProtocolConfiguration::Unconfigured {
                protocol_id: "bacnet".into(),
                transport: TransportKind::Ip,
            })
        );
        assert_eq!(migrated.stations[0].points, original.stations[0].points);
        assert_eq!(
            migrated.stations[0].networks[0].drivers[0].devices,
            original.stations[0].networks[0].drivers[0].devices
        );
        let encoded = encode_station_document(&migrated).unwrap();
        assert_eq!(decode_station_document(&encoded).unwrap(), migrated);
    }

    #[test]
    fn driver_protocol_configuration_must_match_manifest_and_transport() {
        let mut document = fixture();
        document.stations[0].networks[0].drivers[0].protocol_configuration =
            Some(DriverProtocolConfiguration::Unconfigured {
                protocol_id: "other-protocol".into(),
                transport: TransportKind::Ip,
            });
        assert!(matches!(
            validate_station_document(&document),
            Err(StationModelError::InvalidDriverProtocolConfiguration(message))
                if message.contains("ProtocolMismatch")
        ));
    }

    #[test]
    fn schema_v2_rejects_missing_protocol_configuration() {
        let mut value = serde_json::to_value(fixture()).unwrap();
        value["stations"][0]["networks"][0]["drivers"][0]
            .as_object_mut()
            .unwrap()
            .remove("protocol_configuration");
        let bytes = serde_json::to_vec(&value).unwrap();
        assert!(matches!(
            decode_station_document(&bytes),
            Err(StationModelError::MissingDriverProtocolConfiguration(id)) if id == "driver-a"
        ));
    }

    #[test]
    fn dispatch_rejects_missing_or_non_integer_schema_header() {
        let missing = br#"{"project_id":"p"}"#;
        assert!(matches!(
            decode_station_document(missing),
            Err(StationModelError::Serialization(_))
        ));
        let invalid = br#"{"schema_version":"1"}"#;
        assert!(matches!(
            decode_station_document(invalid),
            Err(StationModelError::Serialization(_))
        ));
    }

    #[test]
    fn network_ip_configuration_accepts_host_approved_adapter_identity() {
        let mut document = fixture();
        document.stations[0].networks[0].configuration =
            Some(NetworkConfiguration::Ip(NetworkIpConfiguration {
                adapter_id: Some("host-adapter-01".into()),
            }));
        assert_eq!(validate_station_document(&document), Ok(()));
    }

    #[test]
    fn network_configuration_must_match_network_kind() {
        let mut document = fixture();
        document.stations[0].networks[0].configuration =
            Some(NetworkConfiguration::Serial(NetworkSerialConfiguration {
                port_id: Some("host-port-01".into()),
            }));
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::InvalidNetworkConfiguration(
                "network-a".into()
            ))
        );
    }

    #[test]
    fn network_adapter_identity_must_be_a_valid_opaque_id() {
        let mut document = fixture();
        document.stations[0].networks[0].configuration =
            Some(NetworkConfiguration::Ip(NetworkIpConfiguration {
                adapter_id: Some("adapter name with spaces".into()),
            }));
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::InvalidNetworkConfiguration(
                "network-a".into()
            ))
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
    fn multi_port_bacnet_discovery_observation_requires_port_provenance() {
        let mut document = fixture();
        document.stations[0].networks[0].drivers[0].bacnet_ports = vec![BacnetNetworkPort {
            identity: crate::bacnet_port_contract::BacnetPortIdentity {
                network_id: "network-a".into(),
                port_id: "ip/uplink".into(),
                network_number: 100,
            },
            transport: crate::bacnet_port_contract::BacnetPortTransport::Ip,
            enabled: true,
            mstp: None,
        }];
        document.stations[0].networks[0].drivers[0].devices[0].port_id = Some("ip/uplink".into());
        document.discovery_inbox.push(DiscoveryObservation {
            id: "obs-port-required".into(),
            source_driver_id: "driver-a".into(),
            port_id: None,
            protocol: ProtocolId("bacnet".into()),
            protocol_address: "device:2002".into(),
            origin: DeviceOrigin::Unknown,
            observed_at_unix_ms: 1_800_000_000_000,
            confidence_basis_points: 8_500,
            identity_evidence: vec![],
        });
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::MissingBacnetPort(
                "obs-port-required".into()
            ))
        );
        document.discovery_inbox[0].port_id = Some("ip/uplink".into());
        assert_eq!(validate_station_document(&document), Ok(()));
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

        document.stations[0].networks[0].drivers[0].devices[0].port_id = None;
        assert_eq!(
            validate_station_document(&document),
            Err(StationModelError::MissingBacnetPort("device-a".into()))
        );

        document.stations[0].networks[0].drivers[0].devices[0].port_id =
            Some("mstp/missing".into());
        assert!(matches!(
            validate_station_document(&document),
            Err(StationModelError::UnknownBacnetPort { .. })
        ));
    }

    #[test]
    fn bacnet_devices_and_discovery_resolve_ports_contributed_by_another_driver_on_same_network() {
        let mut document = fixture();
        let mut port_owner = document.stations[0].networks[0].drivers[0].clone();
        port_owner.id = "driver-b".into();
        port_owner.name = "BACnet Port Owner".into();
        port_owner.devices.clear();
        port_owner.bacnet_ports = vec![BacnetNetworkPort {
            identity: crate::bacnet_port_contract::BacnetPortIdentity {
                network_id: "network-a".into(),
                port_id: "ip/secondary".into(),
                network_number: 101,
            },
            transport: crate::bacnet_port_contract::BacnetPortTransport::Ip,
            enabled: true,
            mstp: None,
        }];
        document.stations[0].networks[0].drivers[0]
            .bacnet_ports
            .clear();
        document.stations[0].networks[0].drivers[0].devices[0].port_id =
            Some("ip/secondary".into());
        document.stations[0].networks[0].drivers.push(port_owner);
        document.discovery_inbox.push(DiscoveryObservation {
            id: "obs-shared-network-port".into(),
            source_driver_id: "driver-a".into(),
            port_id: Some("ip/secondary".into()),
            protocol: ProtocolId("bacnet".into()),
            protocol_address: "device:2002".into(),
            origin: DeviceOrigin::Unknown,
            observed_at_unix_ms: 1_800_000_000_000,
            confidence_basis_points: 8_500,
            identity_evidence: vec![],
        });
        assert_eq!(validate_station_document(&document), Ok(()));
    }

    #[test]
    fn canonical_bacnet_network_accepts_ip_and_mstp_ports_from_separate_driver_bindings() {
        let mut document = fixture();
        let station = &mut document.stations[0];
        let network = &mut station.networks[0];
        network.kind = NetworkKind::Bacnet;
        network.configuration = Some(NetworkConfiguration::Bacnet);
        document.driver_catalog[0].supported_transports =
            vec![TransportKind::Ip, TransportKind::Serial];

        network.drivers[0].bacnet_ports = vec![BacnetNetworkPort {
            identity: crate::bacnet_port_contract::BacnetPortIdentity {
                network_id: "network-a".into(),
                port_id: "ip/uplink".into(),
                network_number: 100,
            },
            transport: crate::bacnet_port_contract::BacnetPortTransport::Ip,
            enabled: true,
            mstp: None,
        }];
        network.drivers[0].devices[0].port_id = Some("mstp/floor-1".into());

        let mut mstp_driver = network.drivers[0].clone();
        mstp_driver.id = "driver-b".into();
        mstp_driver.name = "BACnet MS/TP Port Binding".into();
        mstp_driver.transport = TransportBinding::Serial {
            port_name: "/dev/ttyUSB0".into(),
            baud_rate: 38_400,
        };
        mstp_driver.protocol_configuration = Some(DriverProtocolConfiguration::Unconfigured {
            protocol_id: "bacnet".into(),
            transport: TransportKind::Serial,
        });
        mstp_driver.devices.clear();
        mstp_driver.bacnet_ports = vec![BacnetNetworkPort {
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
        }];
        network.drivers.push(mstp_driver);

        document.discovery_inbox.push(DiscoveryObservation {
            id: "obs-on-mstp".into(),
            source_driver_id: "driver-a".into(),
            port_id: Some("mstp/floor-1".into()),
            protocol: ProtocolId("bacnet".into()),
            protocol_address: "device:2002".into(),
            origin: DeviceOrigin::Unknown,
            observed_at_unix_ms: 1_800_000_000_000,
            confidence_basis_points: 8_500,
            identity_evidence: vec![],
        });
        assert_eq!(validate_station_document(&document), Ok(()));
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
            protocol: ProtocolId("other-protocol".into()),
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
    #[test]
    fn bacnet_point_port_projection_uses_station_device_port_binding() {
        let mut document = fixture();
        let station = &mut document.stations[0];
        {
            let network = &mut station.networks[0];
            network.kind = NetworkKind::Bacnet;
            let driver = &mut network.drivers[0];
            driver.bacnet_ports = vec![BacnetNetworkPort {
                identity: crate::bacnet_port_contract::BacnetPortIdentity {
                    network_id: "network-a".into(),
                    port_id: "ip/uplink".into(),
                    network_number: 100,
                },
                transport: crate::bacnet_port_contract::BacnetPortTransport::Ip,
                enabled: true,
                mstp: None,
            }];
            driver.devices[0].port_id = Some("ip/uplink".into());
        }

        let projected = project_bacnet_point_ports(station, "network-a", "driver-a").unwrap();
        assert_eq!(
            projected,
            vec![BacnetPointPortBinding {
                point_id: "point-a".into(),
                device_instance: 1001,
                port_id: "ip/uplink".into(),
                network_number: 100,
            }]
        );

        station.networks[0].drivers[0].bacnet_ports[0].enabled = false;
        assert_eq!(
            project_bacnet_point_ports(station, "network-a", "driver-a"),
            Err("bacnet_point_device_port_unavailable")
        );

        station.networks[0].drivers[0].bacnet_ports[0].enabled = true;
        station.networks[0].drivers[0].devices[0].port_id = None;
        assert_eq!(
            project_bacnet_point_ports(station, "network-a", "driver-a"),
            Err("bacnet_point_device_port_missing")
        );
    }
}

//! Canonical, configuration-only Station domain model.
//!
//! This module defines Station → Network → Driver Instance → Device and
//! Station-owned Point identities. Discovery observations are deliberately
//! stored in a separate inbox and are never promoted by validation.
//! Live values, timestamps, quality, connection state and diagnostics belong
//! to a Runtime overlay and are intentionally absent from these structures.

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
    /// Protocol-specific settings are explicit and separate from the generic transport endpoint.
    /// None is accepted only as a legacy decode state and rejected by v2 validation.
    #[serde(default)]
    pub protocol_configuration: Option<DriverProtocolConfiguration>,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub revision: u64,
    /// Protocol-native address, scoped to this driver instance.
    pub protocol_address: String,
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
    pub protocol: ProtocolId,
    pub protocol_address: String,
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
    InvalidDeviceAddress(String),
    ConflictingDeviceAddress {
        driver_id: String,
        address: String,
    },
    InvalidVerifiedIdentity(String),
    InvalidPointType(String),
    InvalidPointAccess(String),
    InvalidPointOwner(String),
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
                    (NetworkKind::Virtual, NetworkConfiguration::Virtual) => true,
                    _ => false,
                };
                if !valid {
                    return Err(StationModelError::InvalidNetworkConfiguration(
                        network.id.clone(),
                    ));
                }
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
                let mut addresses = BTreeSet::new();
                for device in &driver.devices {
                    validate_identity(&mut ids, &device.id, &device.name, device.revision)?;
                    if !valid_name(&device.protocol_address) {
                        return Err(StationModelError::InvalidDeviceAddress(device.id.clone()));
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
///
/// Schema v1 is migrated deterministically in memory. Legacy driver settings are
/// never inferred from generic host/port values: each becomes explicit
/// Unconfigured(protocol_id, transport). Reads do not rewrite stored files;
/// the next authorized CAS commit persists the v2 representation.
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
                        devices: vec![Device {
                            id: "device-a".into(),
                            name: "AHU Controller".into(),
                            revision: 1,
                            protocol_address: "device:1001".into(),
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
                    },
                ],
            }],
            discovery_inbox: vec![],
        }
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
            Some(DriverProtocolConfiguration::ModbusTcp(
                crate::driver_protocol_config::ModbusTcpSettings {
                    tcp_port: 502,
                    connect_timeout_ms: 2_000,
                    response_timeout_ms: 1_000,
                    retries: 1,
                },
            ));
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
            protocol: ProtocolId("bacnet".into()),
            protocol_address: "device:2002".into(),
            observed_at_unix_ms: 1_800_000_000_000,
            confidence_basis_points: 8_500,
            identity_evidence: vec![IdentityEvidence {
                id: "evidence-1".into(),
                field: IdentityField::VendorIdentifier,
                value: "123".into(),
                source: "bacnet-i-am".into(),
            }],
        });
        assert_eq!(validate_station_document(&document), Ok(()));
        assert_eq!(document.stations[0].networks[0].drivers[0].devices.len(), 1);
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
            protocol: ProtocolId("modbus".into()),
            protocol_address: "slave:1".into(),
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

}

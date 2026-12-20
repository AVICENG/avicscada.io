//! Native AVIC manager contracts derived from Niagara JAR class structure.
//!
//! This is not a Java bridge and contains no copied Niagara implementation.
//! JAR inspection is used as behavioral evidence: manager classes expose
//! Model/Controller/Learn/State facets, device discovery hooks and typed
//! manager columns. AVIC defines its own stable IDs and Rust data contracts.
//!
//! A descriptor is evidence about the Workbench surface, not permission to
//! execute an operation. Commands must be implemented by AVIC managers and
//! authorized/audited independently by the AVIC command boundary.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ManagerFacet {
    Model,
    Controller,
    Learn,
    State,
    Discovery,
    ComponentEvents,
    AsyncLoad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ManagerOperation {
    Discover,
    WhoHas,
    SynchronizeDeviceClock,
    ChangeDeviceIdentity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagerColumnSpec {
    /// Stable AVIC field key; never a translated display label.
    pub field_key: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtocolManagerDescriptor {
    /// AVIC-owned identity. It is deliberately not a Niagara Java class name.
    pub avic_manager_id: &'static str,
    pub protocol_id: &'static str,
    /// Exact Niagara component type IDs recovered from module descriptors.
    pub target_component_types: &'static [&'static str],
    /// Original class is retained only as source provenance for cross-checking.
    pub source_class: &'static str,
    pub facets: &'static [ManagerFacet],
    pub columns: &'static [ManagerColumnSpec],
    /// Source-observed operations to implement behind AVIC's own command/RBAC boundary.
    pub operations: &'static [ManagerOperation],
}

// JAR evidence: BBacnetDeviceManager.makeModel/makeController/makeLearn/
// makeState. BacnetDeviceLearn supplies match/existing checks, typed learned
// rows and jobComplete; BacnetDeviceController exposes Discover, WhoHas,
// TimeSynch and ChangeId. Only Discover is currently admitted by the C-worker
// command contract. The other Java commands remain non-executable references.
const BACNET_DEVICE_FACETS: &[ManagerFacet] = &[
    ManagerFacet::Model,
    ManagerFacet::Controller,
    ManagerFacet::Learn,
    ManagerFacet::State,
    ManagerFacet::ComponentEvents,
];

// BacnetPointController.doDiscover() submits a BBacnetDiscoverPointsJob and
// attaches its asynchronous job Ord to PointLearn. The facet is source-derived;
// AVIC does not expose the operation until the C point-discovery command exists.
const BACNET_POINT_FACETS: &[ManagerFacet] = &[
    ManagerFacet::Model,
    ManagerFacet::Controller,
    ManagerFacet::Learn,
    ManagerFacet::State,
    ManagerFacet::ComponentEvents,
];

// bacnet-wb.jar: BBacnetConfigManager explicitly constructs Model, Learn,
// Controller and State. Its FolderModel is parameterized by
// bacnet:BacnetConfigFolder and dynamically offers configTypes except
// bacnet:BacnetDeviceObject.
const BACNET_CONFIG_FACETS: &[ManagerFacet] = &[
    ManagerFacet::Model,
    ManagerFacet::Controller,
    ManagerFacet::Learn,
    ManagerFacet::State,
];
const BACNET_CONFIG_COLUMNS: &[ManagerColumnSpec] = &[
    ManagerColumnSpec { field_key: "path" },
    ManagerColumnSpec { field_key: "name" },
    ManagerColumnSpec { field_key: "type" },
    ManagerColumnSpec { field_key: "value" },
    ManagerColumnSpec {
        field_key: "object_id",
    },
    ManagerColumnSpec {
        field_key: "object_name",
    },
    ManagerColumnSpec {
        field_key: "description",
    },
    ManagerColumnSpec {
        field_key: "poll_frequency",
    },
    // Learn columns are the discovery record's name/object_id/value/description.
];

// JAR evidence: BModbusDeviceManager creates Model + Controller only;
// ModbusController.promptForNew() constructs the profile-specific device
// editor. Unlike BACnet's manager, this class has no MgrLearn implementation.
// BModbusPointManager creates Model + Controller; its controller validates
// BFlexAddress and builds typed point-add edits. These are engineering UI
// contracts, not C protocol commands.
const MODBUS_DEVICE_FACETS: &[ManagerFacet] = &[ManagerFacet::Model, ManagerFacet::Controller];
const MODBUS_POINT_FACETS: &[ManagerFacet] = &[ManagerFacet::Model, ManagerFacet::Controller];
// The C Worker supports bounded TCP and RTU probes. Discovery is bound only
// to the Niagara TCP device and serial Async profiles. Gateway/slave profiles
// remain unexposed until their manager and worker semantics are verified.
const MODBUS_TCP_DEVICE_OPERATIONS: &[ManagerOperation] = &[ManagerOperation::Discover];
const MODBUS_ASYNC_DEVICE_OPERATIONS: &[ManagerOperation] = &[ManagerOperation::Discover];
const SNMP_DEVICE_FACETS: &[ManagerFacet] = &[ManagerFacet::Model, ManagerFacet::Controller];
const SNMP_POINT_FACETS: &[ManagerFacet] = &[
    ManagerFacet::Model,
    ManagerFacet::Controller,
    ManagerFacet::Learn,
    ManagerFacet::State,
];
// JAR bytecode confirms SnmpTableController exposes the WalkMib controller
// command. The UI/controller facet is represented, but WalkMib is not an AVIC
// operation until the C worker and Rust command path implement it.
const SNMP_TABLE_FACETS: &[ManagerFacet] = &[ManagerFacet::Controller];
// Java evidence: BacnetDeviceController.doDiscover builds
// BDeviceDiscoveryConfig from router DNETs, allows global/local networks and
// device-instance bounds, then submits BBacnetDiscoverDevicesJob. The job
// sends Who-Is and collects I-Am before reading device metadata. The AVIC C
// Worker implements the bounded Who-Is/I-Am device scan and exposes only that
// verified Discover action. Java Who-Has, TimeSynch and ChangeId are retained
// as source semantics, not executable AVIC actions yet.
const BACNET_DEVICE_OPERATIONS: &[ManagerOperation] = &[ManagerOperation::Discover];
// Niagara Java evidence (knxnetIp-wb.jar):
// BKnxDeviceManager.processDiscoveryRequest(BDiscoveryKnxInstallations, Context)
// clears its discovered rows, calls
// BKnxNetwork.getLocalInterfaces().submitDeviceDiscoveryJob(request), then
// attaches the returned job Ord to MgrLearn.setJob(). This is an asynchronous
// KNX installation-discovery job, not the generic Modbus-style probe contract.
// AVIC C Worker implements the Core Search Request/Response cycle for the
// worker's selected local egress interface, including multicast membership,
// bounded collection and validated Station observations. Niagara's multi-
// installation selection and per-installation progress/cancellation still
// require a multi-interface job layer; do not imply that scope is complete.
// Rust owns authorization, generation fencing and inbox admission.
const NO_OPERATIONS: &[ManagerOperation] = &[];

const KNX_DEVICE_FACETS: &[ManagerFacet] = &[
    ManagerFacet::Model,
    ManagerFacet::Controller,
    ManagerFacet::Learn,
    ManagerFacet::Discovery,
    ManagerFacet::State,
    ManagerFacet::ComponentEvents,
    ManagerFacet::AsyncLoad,
];

const BACNET_DEVICE_COLUMNS: &[ManagerColumnSpec] = &[
    ManagerColumnSpec { field_key: "name" },
    ManagerColumnSpec { field_key: "type" },
    ManagerColumnSpec {
        field_key: "device_extensions",
    },
    ManagerColumnSpec {
        field_key: "device_id",
    },
    ManagerColumnSpec {
        field_key: "status",
    },
    ManagerColumnSpec {
        field_key: "network_number",
    },
    ManagerColumnSpec {
        field_key: "mac_address",
    },
    ManagerColumnSpec {
        field_key: "max_apdu",
    },
    ManagerColumnSpec {
        field_key: "segmentation",
    },
    ManagerColumnSpec {
        field_key: "vendor_name",
    },
    ManagerColumnSpec {
        field_key: "model_name",
    },
    ManagerColumnSpec {
        field_key: "firmware_revision",
    },
    ManagerColumnSpec {
        field_key: "application_software_version",
    },
    ManagerColumnSpec {
        field_key: "character_set",
    },
    ManagerColumnSpec {
        field_key: "health",
    },
    ManagerColumnSpec {
        field_key: "enabled",
    },
    ManagerColumnSpec {
        field_key: "use_cov",
    },
    ManagerColumnSpec {
        field_key: "max_cov_subscriptions",
    },
    ManagerColumnSpec {
        field_key: "cov_subscriptions",
    },
];
/// Niagara bacnet-ux.jar Device Manager column behavior. Hidden columns are
/// still part of the manager contract and must remain available to the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagerColumnBehavior {
    pub field_key: &'static str,
    pub property_path: Option<&'static str>,
    pub editable: bool,
    pub read_only: bool,
    pub hidden_by_default: bool,
}

pub const BACNET_DEVICE_COLUMN_BEHAVIORS: &[ManagerColumnBehavior] = &[
    ManagerColumnBehavior {
        field_key: "name",
        property_path: None,
        editable: true,
        read_only: false,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "type",
        property_path: None,
        editable: false,
        read_only: false,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "device_extensions",
        property_path: Some("exts"),
        editable: false,
        read_only: false,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "device_id",
        property_path: None,
        editable: true,
        read_only: false,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "status",
        property_path: Some("status"),
        editable: false,
        read_only: true,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "network_number",
        property_path: Some("address/networkNumber"),
        editable: true,
        read_only: false,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "mac_address",
        property_path: Some("address/macAddress"),
        editable: true,
        read_only: false,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "max_apdu",
        property_path: Some("config/deviceObject/maxAPDULengthAccepted"),
        editable: false,
        read_only: false,
        hidden_by_default: true,
    },
    ManagerColumnBehavior {
        field_key: "segmentation",
        property_path: Some("config/deviceObject/segmentationSupported"),
        editable: false,
        read_only: false,
        hidden_by_default: true,
    },
    ManagerColumnBehavior {
        field_key: "vendor_name",
        property_path: Some("config/deviceObject/vendorName"),
        editable: false,
        read_only: true,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "model_name",
        property_path: Some("config/deviceObject/modelName"),
        editable: false,
        read_only: true,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "firmware_revision",
        property_path: Some("config/deviceObject/firmwareRevision"),
        editable: false,
        read_only: true,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "application_software_version",
        property_path: Some("config/deviceObject/applicationSoftwareVersion"),
        editable: false,
        read_only: true,
        hidden_by_default: false,
    },
    ManagerColumnBehavior {
        field_key: "character_set",
        property_path: Some("characterSet"),
        editable: false,
        read_only: false,
        hidden_by_default: true,
    },
    ManagerColumnBehavior {
        field_key: "health",
        property_path: Some("health"),
        editable: false,
        read_only: false,
        hidden_by_default: true,
    },
    ManagerColumnBehavior {
        field_key: "enabled",
        property_path: Some("enabled"),
        editable: true,
        read_only: false,
        hidden_by_default: true,
    },
    ManagerColumnBehavior {
        field_key: "use_cov",
        property_path: Some("useCov"),
        editable: true,
        read_only: false,
        hidden_by_default: true,
    },
    ManagerColumnBehavior {
        field_key: "max_cov_subscriptions",
        property_path: Some("maxCovSubscriptions"),
        editable: true,
        read_only: false,
        hidden_by_default: true,
    },
    ManagerColumnBehavior {
        field_key: "cov_subscriptions",
        property_path: Some("covSubscriptions"),
        editable: false,
        read_only: false,
        hidden_by_default: true,
    },
];

const BACNET_POINT_COLUMNS: &[ManagerColumnSpec] = &[
    ManagerColumnSpec { field_key: "path" },
    ManagerColumnSpec { field_key: "name" },
    ManagerColumnSpec { field_key: "type" },
    ManagerColumnSpec { field_key: "out" },
    ManagerColumnSpec {
        field_key: "enabled",
    },
    ManagerColumnSpec {
        field_key: "object_id",
    },
    ManagerColumnSpec {
        field_key: "property",
    },
    ManagerColumnSpec { field_key: "index" },
    ManagerColumnSpec {
        field_key: "tuning_policy",
    },
    ManagerColumnSpec {
        field_key: "data_type",
    },
    ManagerColumnSpec {
        field_key: "read_status",
    },
    ManagerColumnSpec {
        field_key: "write_status",
    },
    ManagerColumnSpec {
        field_key: "device_facets",
    },
    ManagerColumnSpec {
        field_key: "facets",
    },
    ManagerColumnSpec {
        field_key: "conversion",
    },
    ManagerColumnSpec {
        field_key: "read_value",
    },
    ManagerColumnSpec {
        field_key: "write_value",
    },
    ManagerColumnSpec {
        field_key: "fault_cause",
    },
];
const MODBUS_POINT_COLUMNS: &[ManagerColumnSpec] = &[
    ManagerColumnSpec { field_key: "path" },
    ManagerColumnSpec { field_key: "name" },
    ManagerColumnSpec { field_key: "type" },
    ManagerColumnSpec { field_key: "value" },
    ManagerColumnSpec {
        field_key: "poll_frequency",
    },
    ManagerColumnSpec {
        field_key: "data_address",
    },
    ManagerColumnSpec {
        field_key: "register_type",
    },
    ManagerColumnSpec {
        field_key: "data_type",
    },
    ManagerColumnSpec {
        field_key: "status_type",
    },
    ManagerColumnSpec {
        field_key: "bit_number",
    },
    ManagerColumnSpec {
        field_key: "beginning_bit",
    },
    ManagerColumnSpec {
        field_key: "number_of_bits",
    },
    ManagerColumnSpec {
        field_key: "device_facets",
    },
    ManagerColumnSpec {
        field_key: "facets",
    },
    ManagerColumnSpec {
        field_key: "conversion",
    },
    ManagerColumnSpec {
        field_key: "enabled",
    },
    ManagerColumnSpec {
        field_key: "device_value",
    },
    ManagerColumnSpec {
        field_key: "execution_result",
    },
    ManagerColumnSpec {
        field_key: "tuning",
    },
    ManagerColumnSpec {
        field_key: "absolute_address",
    },
    ManagerColumnSpec {
        field_key: "data_source",
    },
    ManagerColumnSpec {
        field_key: "fault_cause",
    },
    ManagerColumnSpec {
        field_key: "number_of_registers",
    },
];

const SNMP_DEVICE_COLUMNS: &[ManagerColumnSpec] = &[
    ManagerColumnSpec { field_key: "name" },
    ManagerColumnSpec { field_key: "type" },
    ManagerColumnSpec {
        field_key: "device_extensions",
    },
    ManagerColumnSpec {
        field_key: "status",
    },
    ManagerColumnSpec {
        field_key: "enabled",
    },
    ManagerColumnSpec {
        field_key: "health",
    },
    ManagerColumnSpec {
        field_key: "poll_frequency",
    },
    ManagerColumnSpec {
        field_key: "version",
    },
    ManagerColumnSpec {
        field_key: "address",
    },
    ManagerColumnSpec { field_key: "port" },
    ManagerColumnSpec {
        field_key: "community_secret_ref",
    },
    ManagerColumnSpec {
        field_key: "max_var_binds",
    },
    ManagerColumnSpec {
        field_key: "retries",
    },
    ManagerColumnSpec {
        field_key: "timeout",
    },
];

const SNMP_POINT_COLUMNS: &[ManagerColumnSpec] = &[
    ManagerColumnSpec { field_key: "path" },
    ManagerColumnSpec { field_key: "name" },
    ManagerColumnSpec { field_key: "type" },
    ManagerColumnSpec { field_key: "value" },
    ManagerColumnSpec {
        field_key: "object_identifier",
    },
    ManagerColumnSpec {
        field_key: "variable_type",
    },
    ManagerColumnSpec {
        field_key: "enabled",
    },
    ManagerColumnSpec {
        field_key: "device_facets",
    },
    ManagerColumnSpec {
        field_key: "facets",
    },
    ManagerColumnSpec {
        field_key: "conversion",
    },
    ManagerColumnSpec {
        field_key: "device_value",
    },
    ManagerColumnSpec {
        field_key: "execution_result",
    },
    ManagerColumnSpec {
        field_key: "tuning",
    },
    ManagerColumnSpec {
        field_key: "fault_cause",
    },
];

const KNX_DEVICE_COLUMNS: &[ManagerColumnSpec] = &[
    ManagerColumnSpec {
        field_key: "installation",
    },
    ManagerColumnSpec {
        field_key: "ip_address",
    },
    ManagerColumnSpec { field_key: "port" },
    ManagerColumnSpec {
        field_key: "individual_device_address",
    },
    ManagerColumnSpec {
        field_key: "connection_method",
    },
    ManagerColumnSpec {
        field_key: "proxy_device",
    },
    ManagerColumnSpec {
        field_key: "friendly_name",
    },
    ManagerColumnSpec {
        field_key: "mac_address",
    },
];

/// Resolve the exact Niagara network component type for one configured
/// protocol driver. Modbus profiles and physical transports remain distinct;
/// unsupported profile/transport pairs intentionally yield no manager target.
pub fn driver_manager_target_component_types(
    protocol_id: &str,
    modbus_profile: Option<&crate::modbus_profile_contract::ModbusDriverProfile>,
    transport_kind: Option<crate::station_model::TransportKind>,
) -> Vec<&'static str> {
    match protocol_id {
        "bacnet" => vec!["bacnet:BacnetNetwork"],
        "snmp" => vec!["snmp:SnmpNetwork"],
        "knx" => vec!["knxnetIp:KnxNetwork"],
        "modbus" => match (modbus_profile, transport_kind) {
            (
                Some(crate::modbus_profile_contract::ModbusDriverProfile::TcpDevice),
                Some(crate::station_model::TransportKind::Ip),
            ) => vec!["modbusTcp:ModbusTcpNetwork"],
            (
                Some(crate::modbus_profile_contract::ModbusDriverProfile::TcpGateway),
                Some(crate::station_model::TransportKind::Ip),
            ) => vec!["modbusTcp:ModbusTcpGateway"],
            (
                Some(crate::modbus_profile_contract::ModbusDriverProfile::TcpSlave),
                Some(crate::station_model::TransportKind::Ip),
            ) => vec!["modbusTcpSlave:ModbusTcpSlaveNetwork"],
            (
                Some(crate::modbus_profile_contract::ModbusDriverProfile::Async),
                Some(crate::station_model::TransportKind::Serial),
            ) => vec!["modbusAsync:ModbusAsyncNetwork"],
            (Some(crate::modbus_profile_contract::ModbusDriverProfile::Slave), _) => {
                vec!["modbusSlave:ModbusSlaveNetwork"]
            }
            (Some(crate::modbus_profile_contract::ModbusDriverProfile::Client { .. }), _)
            | (Some(crate::modbus_profile_contract::ModbusDriverProfile::Server { .. }), _)
            | (Some(crate::modbus_profile_contract::ModbusDriverProfile::TcpDevice), _)
            | (Some(crate::modbus_profile_contract::ModbusDriverProfile::TcpGateway), _)
            | (Some(crate::modbus_profile_contract::ModbusDriverProfile::TcpSlave), _)
            | (Some(crate::modbus_profile_contract::ModbusDriverProfile::Async), _)
            | (None, _) => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Initial source-verified manager surface catalog. This intentionally starts
/// with the manager families whose JAR class signatures were inspected.
pub const PROTOCOL_MANAGER_CATALOG: &[ProtocolManagerDescriptor] = &[
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.bacnet.device-manager",
        protocol_id: "bacnet",
        target_component_types: &["bacnet:BacnetNetwork", "bacnet:BacnetDeviceFolder"],
        source_class: "com.tridium.bacnet.ui.device.BBacnetDeviceManager",
        facets: BACNET_DEVICE_FACETS,
        columns: BACNET_DEVICE_COLUMNS,
        operations: BACNET_DEVICE_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.bacnet.point-manager",
        protocol_id: "bacnet",
        target_component_types: &["bacnet:BacnetPointDeviceExt", "bacnet:BacnetPointFolder"],
        source_class: "com.tridium.bacnet.ui.point.BBacnetPointManager",
        facets: BACNET_POINT_FACETS,
        columns: BACNET_POINT_COLUMNS,
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.bacnet.config-manager",
        protocol_id: "bacnet",
        target_component_types: &["bacnet:BacnetConfigDeviceExt", "bacnet:BacnetConfigFolder"],
        source_class: "com.tridium.bacnet.ui.config.BBacnetConfigManager",
        facets: BACNET_CONFIG_FACETS,
        columns: BACNET_CONFIG_COLUMNS,
        // Niagara exposes Discover, but AVIC's C worker does not yet implement
        // BACnet configuration-object enumeration/import.
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.modbus-tcp.device-manager",
        protocol_id: "modbus",
        target_component_types: &[
            "modbusTcp:ModbusTcpNetwork",
            "modbusTcp:ModbusTcpDeviceFolder",
        ],
        source_class: "com.tridium.modbusTcp.ui.BModbusTcpDeviceManager",
        facets: MODBUS_DEVICE_FACETS,
        columns: &[],
        operations: MODBUS_TCP_DEVICE_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.modbus-tcp.gateway-device-manager",
        protocol_id: "modbus",
        target_component_types: &[
            "modbusTcp:ModbusTcpGateway",
            "modbusTcp:ModbusTcpGatewayDeviceFolder",
        ],
        source_class: "com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager",
        facets: MODBUS_DEVICE_FACETS,
        columns: &[],
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.modbus-tcp-slave.device-manager",
        protocol_id: "modbus",
        target_component_types: &[
            "modbusTcpSlave:ModbusTcpSlaveNetwork",
            "modbusTcpSlave:ModbusTcpSlaveDeviceFolder",
        ],
        source_class: "com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager",
        facets: MODBUS_DEVICE_FACETS,
        columns: &[],
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.modbus-async.device-manager",
        protocol_id: "modbus",
        target_component_types: &[
            "modbusAsync:ModbusAsyncNetwork",
            "modbusAsync:ModbusAsyncDeviceFolder",
        ],
        source_class: "com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager",
        facets: MODBUS_DEVICE_FACETS,
        columns: &[],
        operations: MODBUS_ASYNC_DEVICE_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.modbus-slave.device-manager",
        protocol_id: "modbus",
        target_component_types: &[
            "modbusSlave:ModbusSlaveNetwork",
            "modbusSlave:ModbusSlaveDeviceFolder",
        ],
        source_class: "com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager",
        facets: MODBUS_DEVICE_FACETS,
        columns: &[],
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.modbus.point-manager",
        protocol_id: "modbus",
        target_component_types: &[
            "modbusCore:ModbusClientPointDeviceExt",
            "modbusCore:ModbusClientPointFolder",
            "modbusCore:ModbusServerPointDeviceExt",
            "modbusCore:ModbusServerPointFolder",
        ],
        source_class: "com.tridium.modbusCore.ui.BModbusPointManager",
        facets: MODBUS_POINT_FACETS,
        columns: MODBUS_POINT_COLUMNS,
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.snmp.device-manager",
        protocol_id: "snmp",
        target_component_types: &["snmp:SnmpNetwork", "snmp:SnmpDeviceFolder"],
        source_class: "com.tridium.snmp.ui.BSnmpDeviceManager",
        facets: SNMP_DEVICE_FACETS,
        columns: SNMP_DEVICE_COLUMNS,
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.snmp.point-manager",
        protocol_id: "snmp",
        target_component_types: &[
            "snmp:SnmpPointDeviceExt",
            "snmp:SnmpPointFolder",
            "snmp:SnmpTable",
        ],
        source_class: "com.tridium.snmp.ui.BSnmpPointManager",
        facets: SNMP_POINT_FACETS,
        columns: SNMP_POINT_COLUMNS,
        operations: NO_OPERATIONS,
    },
    // SNMP auxiliary managers are registered against distinct Niagara component
    // types in the archived SNMP module descriptors. These are registration
    // bindings only: no actions are advertised until their native Rust/C paths
    // and source-class behavior have been verified end to end.
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.snmp.object-manager",
        protocol_id: "snmp",
        target_component_types: &["snmp:SnmpObjectDeviceExt"],
        source_class: "com.tridium.snmp.ui.BSnmpObjectManager",
        facets: &[],
        columns: &[],
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.snmp.table-manager",
        protocol_id: "snmp",
        target_component_types: &["snmp:SnmpTable"],
        source_class: "com.tridium.snmp.ui.BSnmpTableManager",
        facets: SNMP_TABLE_FACETS,
        columns: &[],
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.snmp.trap-manager",
        protocol_id: "snmp",
        target_component_types: &["snmp:SnmpAlarmDeviceExt"],
        source_class: "com.tridium.snmp.ui.BSnmpTrapManager",
        facets: &[],
        columns: &[],
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.snmp.export-manager",
        protocol_id: "snmp",
        target_component_types: &["snmp:SnmpExportTable", "snmp:SnmpExportFolder"],
        source_class: "com.tridium.snmp.ui.BSnmpExportManager",
        facets: &[],
        columns: &[],
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.snmp.agent-point-manager",
        protocol_id: "snmp",
        target_component_types: &["snmp:SnmpAgentPointDeviceExt", "snmp:SnmpAgentPointFolder"],
        source_class: "com.tridium.snmp.ui.BSnmpAgentPointManager",
        facets: &[],
        columns: &[],
        operations: NO_OPERATIONS,
    },
    ProtocolManagerDescriptor {
        avic_manager_id: "avic.knx.device-manager",
        protocol_id: "knx",
        target_component_types: &["knxnetIp:KnxNetwork", "knxnetIp:KnxDeviceFolder"],
        source_class: "com.tridiumX.knxnetIp.ui.BKnxDeviceManager",
        facets: KNX_DEVICE_FACETS,
        columns: KNX_DEVICE_COLUMNS,
        operations: NO_OPERATIONS,
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManagerCatalogError {
    EmptyManagerId,
    DuplicateManagerId(String),
    EmptyProtocolId(String),
    InvalidTargetType { manager_id: String, target: String },
    DuplicateTarget { manager_id: String, target: String },
    DuplicateColumn { manager_id: String, column: String },
}

#[derive(Clone, Debug, Default)]
pub struct ProtocolManagerRegistry {
    by_target: BTreeMap<&'static str, Vec<&'static ProtocolManagerDescriptor>>,
    manager_count: usize,
}

impl ProtocolManagerRegistry {
    pub fn embedded() -> Result<Self, ManagerCatalogError> {
        Self::from_descriptors(PROTOCOL_MANAGER_CATALOG)
    }

    pub fn from_descriptors(
        descriptors: &'static [ProtocolManagerDescriptor],
    ) -> Result<Self, ManagerCatalogError> {
        let mut manager_ids = BTreeSet::new();
        let mut by_target: BTreeMap<&'static str, Vec<&'static ProtocolManagerDescriptor>> =
            BTreeMap::new();

        for descriptor in descriptors {
            if descriptor.avic_manager_id.trim().is_empty() {
                return Err(ManagerCatalogError::EmptyManagerId);
            }
            if !manager_ids.insert(descriptor.avic_manager_id) {
                return Err(ManagerCatalogError::DuplicateManagerId(
                    descriptor.avic_manager_id.to_owned(),
                ));
            }
            if descriptor.protocol_id.trim().is_empty() {
                return Err(ManagerCatalogError::EmptyProtocolId(
                    descriptor.avic_manager_id.to_owned(),
                ));
            }

            let mut targets = BTreeSet::new();
            for target in descriptor.target_component_types {
                let Some((module, type_name)) = target.split_once(':') else {
                    return Err(ManagerCatalogError::InvalidTargetType {
                        manager_id: descriptor.avic_manager_id.to_owned(),
                        target: (*target).to_owned(),
                    });
                };
                if module.is_empty()
                    || type_name.is_empty()
                    || type_name.contains(':')
                    || !target
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
                {
                    return Err(ManagerCatalogError::InvalidTargetType {
                        manager_id: descriptor.avic_manager_id.to_owned(),
                        target: (*target).to_owned(),
                    });
                }
                if !targets.insert(*target) {
                    return Err(ManagerCatalogError::DuplicateTarget {
                        manager_id: descriptor.avic_manager_id.to_owned(),
                        target: (*target).to_owned(),
                    });
                }
                by_target.entry(*target).or_default().push(descriptor);
            }

            let mut columns = BTreeSet::new();
            for column in descriptor.columns {
                if !columns.insert(column.field_key) {
                    return Err(ManagerCatalogError::DuplicateColumn {
                        manager_id: descriptor.avic_manager_id.to_owned(),
                        column: column.field_key.to_owned(),
                    });
                }
            }
        }

        for managers in by_target.values_mut() {
            managers.sort_by_key(|manager| manager.avic_manager_id);
        }
        Ok(Self {
            by_target,
            manager_count: descriptors.len(),
        })
    }

    /// Return all AVIC manager contracts applicable to one exact component type.
    /// Multiple managers may compose on the same node; display labels are not used.
    pub fn managers_for_target(
        &self,
        component_type_id: &str,
    ) -> Vec<&'static ProtocolManagerDescriptor> {
        self.by_target
            .get(component_type_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn target_count(&self) -> usize {
        self.by_target.len()
    }

    pub fn manager_count(&self) -> usize {
        self.manager_count
    }

    pub fn operation_names_for_target(&self, component_type_id: &str) -> Vec<&'static str> {
        let mut operations = BTreeSet::new();
        for manager in self.managers_for_target(component_type_id) {
            operations.extend(manager.operations.iter().copied());
        }
        operations
            .into_iter()
            .map(|operation| match operation {
                ManagerOperation::Discover => "discover",
                ManagerOperation::WhoHas => "who_has",
                ManagerOperation::SynchronizeDeviceClock => "synchronize_device_clock",
                ManagerOperation::ChangeDeviceIdentity => "change_device_identity",
            })
            .collect()
    }

    /// Union of operations for a configured driver's exact Niagara component
    /// types. This intentionally avoids protocol-wide capability leakage:
    /// Modbus TCP, gateway, slave and async profiles resolve independently.
    pub fn operation_names_for_targets<'a>(
        &self,
        component_type_ids: impl IntoIterator<Item = &'a str>,
    ) -> Vec<&'static str> {
        let mut operations = BTreeSet::new();
        for component_type_id in component_type_ids {
            operations.extend(self.operation_names_for_target(component_type_id));
        }
        operations.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_operations_are_derived_from_registered_manager_contracts() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        assert_eq!(
            registry.operation_names_for_target("bacnet:BacnetNetwork"),
            vec!["discover"]
        );
        assert!(registry
            .operation_names_for_target("bacnet:BacnetPointDeviceExt")
            .is_empty());
        assert_eq!(
            registry.operation_names_for_targets([
                "modbusTcp:ModbusTcpNetwork",
                "modbusTcp:ModbusTcpDeviceFolder"
            ]),
            vec!["discover"]
        );
        assert!(registry
            .operation_names_for_targets(["modbusTcp:ModbusTcpGateway"])
            .is_empty());
        assert!(registry
            .operation_names_for_targets(["modbusTcpSlave:ModbusTcpSlaveNetwork"])
            .is_empty());
        assert!(registry
            .operation_names_for_targets(["modbusSlave:ModbusSlaveNetwork"])
            .is_empty());
        assert_eq!(
            registry.operation_names_for_targets(["modbusAsync:ModbusAsyncNetwork"]),
            vec!["discover"]
        );
    }

    #[test]
    fn driver_profiles_resolve_distinct_niagara_network_targets() {
        use crate::modbus_profile_contract::ModbusDriverProfile as Profile;
        assert_eq!(
            driver_manager_target_component_types(
                "modbus",
                Some(&Profile::TcpDevice),
                Some(crate::station_model::TransportKind::Ip),
            ),
            vec!["modbusTcp:ModbusTcpNetwork"]
        );
        assert_eq!(
            driver_manager_target_component_types(
                "modbus",
                Some(&Profile::TcpGateway),
                Some(crate::station_model::TransportKind::Ip),
            ),
            vec!["modbusTcp:ModbusTcpGateway"]
        );
        assert_eq!(
            driver_manager_target_component_types(
                "modbus",
                Some(&Profile::TcpSlave),
                Some(crate::station_model::TransportKind::Ip),
            ),
            vec!["modbusTcpSlave:ModbusTcpSlaveNetwork"]
        );
        assert_eq!(
            driver_manager_target_component_types(
                "modbus",
                Some(&Profile::Slave),
                Some(crate::station_model::TransportKind::Serial),
            ),
            vec!["modbusSlave:ModbusSlaveNetwork"]
        );
        assert_eq!(
            driver_manager_target_component_types(
                "modbus",
                Some(&Profile::Async),
                Some(crate::station_model::TransportKind::Serial),
            ),
            vec!["modbusAsync:ModbusAsyncNetwork"]
        );
        assert!(driver_manager_target_component_types(
            "modbus",
            Some(&Profile::Async),
            Some(crate::station_model::TransportKind::Ip),
        )
        .is_empty());
        assert!(driver_manager_target_component_types(
            "modbus",
            Some(&Profile::TcpDevice),
            Some(crate::station_model::TransportKind::Serial),
        )
        .is_empty());
        assert!(driver_manager_target_component_types("modbus", None, None).is_empty());
        assert_eq!(
            driver_manager_target_component_types("bacnet", None, None),
            vec!["bacnet:BacnetNetwork"]
        );
    }

    #[test]
    fn bacnet_device_manager_keeps_all_niagara_columns_and_hidden_properties() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        let manager = registry
            .managers_for_target("bacnet:BacnetNetwork")
            .pop()
            .unwrap();
        assert_eq!(manager.columns.len(), 19);
        assert_eq!(BACNET_DEVICE_COLUMN_BEHAVIORS.len(), 19);
        assert_eq!(manager.columns[0].field_key, "name");
        assert_eq!(manager.columns[1].field_key, "type");
        assert_eq!(manager.columns[5].field_key, "network_number");
        assert_eq!(manager.columns[6].field_key, "mac_address");
        assert_eq!(manager.columns[18].field_key, "cov_subscriptions");

        let status = BACNET_DEVICE_COLUMN_BEHAVIORS
            .iter()
            .find(|column| column.field_key == "status")
            .unwrap();
        assert!(status.read_only && !status.editable);
        let use_cov = BACNET_DEVICE_COLUMN_BEHAVIORS
            .iter()
            .find(|column| column.field_key == "use_cov")
            .unwrap();
        assert!(use_cov.editable && use_cov.hidden_by_default);
        let max_apdu = BACNET_DEVICE_COLUMN_BEHAVIORS
            .iter()
            .find(|column| column.field_key == "max_apdu")
            .unwrap();
        assert_eq!(
            max_apdu.property_path,
            Some("config/deviceObject/maxAPDULengthAccepted")
        );
        assert!(max_apdu.hidden_by_default);
    }

    #[test]
    fn exact_component_types_resolve_native_avic_manager_contracts() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        let bacnet_network = registry.managers_for_target("bacnet:BacnetNetwork");
        assert_eq!(bacnet_network.len(), 1);
        assert_eq!(
            bacnet_network[0].avic_manager_id,
            "avic.bacnet.device-manager"
        );

        let bacnet_device_extension = registry.managers_for_target("bacnet:BacnetPointDeviceExt");
        assert_eq!(bacnet_device_extension.len(), 1);
        assert_eq!(
            bacnet_device_extension[0].avic_manager_id,
            "avic.bacnet.point-manager"
        );

        assert!(registry
            .managers_for_target("baja:UnknownComponent")
            .is_empty());
    }

    #[test]
    fn one_manager_contract_can_bind_multiple_niagara_component_types() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        for target in [
            "modbusTcp:ModbusTcpNetwork",
            "modbusTcp:ModbusTcpDeviceFolder",
        ] {
            assert_eq!(
                registry.managers_for_target(target)[0].avic_manager_id,
                "avic.modbus-tcp.device-manager"
            );
        }
    }

    #[test]
    fn snmp_point_manager_binds_exact_device_extension_and_folder_types() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        for target in ["snmp:SnmpPointDeviceExt", "snmp:SnmpPointFolder"] {
            let managers = registry.managers_for_target(target);
            assert_eq!(managers.len(), 1, "{target}");
            assert_eq!(managers[0].avic_manager_id, "avic.snmp.point-manager");
            assert!(managers[0].facets.contains(&ManagerFacet::Learn));
            assert!(managers[0].facets.contains(&ManagerFacet::Controller));
            assert!(managers[0].operations.is_empty());
        }
    }

    #[test]
    fn class_surface_evidence_is_translated_into_rust_facets_not_java_execution() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        let knx = registry.managers_for_target("knxnetIp:KnxNetwork");
        assert!(knx[0].facets.contains(&ManagerFacet::Discovery));
        assert!(knx[0].facets.contains(&ManagerFacet::AsyncLoad));
        assert!(knx[0].facets.contains(&ManagerFacet::Learn));
    }

    #[test]
    fn operation_catalog_never_claims_unimplemented_protocol_worker_commands() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        let bacnet = registry.managers_for_target("bacnet:BacnetNetwork");
        assert_eq!(bacnet.len(), 1);
        assert_eq!(bacnet[0].operations, &[ManagerOperation::Discover]);

        let modbus_tcp = registry.managers_for_target("modbusTcp:ModbusTcpNetwork");
        assert_eq!(modbus_tcp.len(), 1);
        assert_eq!(modbus_tcp[0].operations, &[ManagerOperation::Discover]);

        let modbus_async = registry.managers_for_target("modbusAsync:ModbusAsyncNetwork");
        assert_eq!(modbus_async.len(), 1);
        assert_eq!(modbus_async[0].operations, &[ManagerOperation::Discover]);

        let knx = registry.managers_for_target("knxnetIp:KnxNetwork");
        assert_eq!(knx.len(), 1);
        assert!(knx[0].operations.is_empty());
    }

    #[test]
    fn all_modbus_network_profiles_resolve_their_own_native_device_manager() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        let expected = [
            (
                "modbusTcp:ModbusTcpNetwork",
                "avic.modbus-tcp.device-manager",
            ),
            (
                "modbusTcp:ModbusTcpGateway",
                "avic.modbus-tcp.gateway-device-manager",
            ),
            (
                "modbusTcpSlave:ModbusTcpSlaveNetwork",
                "avic.modbus-tcp-slave.device-manager",
            ),
            (
                "modbusAsync:ModbusAsyncNetwork",
                "avic.modbus-async.device-manager",
            ),
            (
                "modbusSlave:ModbusSlaveNetwork",
                "avic.modbus-slave.device-manager",
            ),
            (
                "modbusCore:ModbusClientPointFolder",
                "avic.modbus.point-manager",
            ),
            (
                "modbusCore:ModbusServerPointFolder",
                "avic.modbus.point-manager",
            ),
        ];
        for (component_type, manager_id) in expected {
            let managers = registry.managers_for_target(component_type);
            assert_eq!(managers.len(), 1, "{component_type}");
            assert_eq!(managers[0].avic_manager_id, manager_id);
        }
        assert_eq!(registry.manager_count(), 17);
    }

    #[test]
    fn bacnet_config_manager_binds_folder_and_device_extension_targets() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        for target in ["bacnet:BacnetConfigDeviceExt", "bacnet:BacnetConfigFolder"] {
            let managers = registry.managers_for_target(target);
            assert_eq!(managers.len(), 1, "{target}");
            assert_eq!(managers[0].avic_manager_id, "avic.bacnet.config-manager");
            assert_eq!(
                managers[0].source_class,
                "com.tridium.bacnet.ui.config.BBacnetConfigManager"
            );
            assert_eq!(managers[0].facets, BACNET_CONFIG_FACETS);
            assert!(managers[0].operations.is_empty());
        }
        let manager = registry
            .managers_for_target("bacnet:BacnetConfigFolder")
            .pop()
            .unwrap();
        for column in ["object_id", "object_name", "poll_frequency", "description"] {
            assert!(
                manager
                    .columns
                    .iter()
                    .any(|entry| entry.field_key == column),
                "{column}"
            );
        }
    }

    #[test]
    fn snmp_auxiliary_manager_registrations_resolve_exact_niagara_targets() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        let expected = [
            ("snmp:SnmpObjectDeviceExt", "avic.snmp.object-manager"),
            ("snmp:SnmpTable", "avic.snmp.table-manager"),
            ("snmp:SnmpAlarmDeviceExt", "avic.snmp.trap-manager"),
            ("snmp:SnmpExportTable", "avic.snmp.export-manager"),
            ("snmp:SnmpExportFolder", "avic.snmp.export-manager"),
            (
                "snmp:SnmpAgentPointDeviceExt",
                "avic.snmp.agent-point-manager",
            ),
            ("snmp:SnmpAgentPointFolder", "avic.snmp.agent-point-manager"),
        ];
        for (target, manager_id) in expected {
            let managers = registry.managers_for_target(target);
            assert!(
                managers
                    .iter()
                    .any(|manager| manager.avic_manager_id == manager_id),
                "{target}"
            );
            assert!(
                managers.iter().all(|manager| manager.operations.is_empty()),
                "{target}"
            );
        }
        // SnmpTable participates in both the point manager's include model
        // and the dedicated table manager; preserve this many-to-many binding.
        let table = registry.managers_for_target("snmp:SnmpTable");
        let table_manager = table
            .iter()
            .find(|manager| manager.avic_manager_id == "avic.snmp.table-manager")
            .unwrap();
        assert_eq!(table_manager.facets, SNMP_TABLE_FACETS);
        assert!(table_manager.operations.is_empty());
        assert!(table
            .iter()
            .any(|manager| manager.avic_manager_id == "avic.snmp.point-manager"));
        assert!(table
            .iter()
            .any(|manager| manager.avic_manager_id == "avic.snmp.table-manager"));
    }

    #[test]
    fn source_class_methods_become_non_executable_avic_operation_contracts() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        let bacnet = registry
            .managers_for_target("bacnet:BacnetNetwork")
            .pop()
            .unwrap();
        assert_eq!(bacnet.operations, &[ManagerOperation::Discover]);

        let modbus_tcp = registry
            .managers_for_target("modbusTcp:ModbusTcpNetwork")
            .pop()
            .unwrap();
        assert_eq!(modbus_tcp.operations, &[ManagerOperation::Discover]);

        let knx = registry
            .managers_for_target("knxnetIp:KnxNetwork")
            .pop()
            .unwrap();
        assert!(knx.operations.is_empty());
    }

    #[test]
    fn modbus_device_manager_facets_match_java_class_surface() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        let manager = registry
            .managers_for_target("modbusTcp:ModbusTcpNetwork")
            .pop()
            .unwrap();
        assert!(manager.facets.contains(&ManagerFacet::Model));
        assert!(manager.facets.contains(&ManagerFacet::Controller));
    }

    #[test]
    fn bacnet_point_manager_column_order_matches_niagara_workbench() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        let manager = registry
            .managers_for_target("bacnet:BacnetPointFolder")
            .pop()
            .unwrap();
        let keys = manager
            .columns
            .iter()
            .map(|column| column.field_key)
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            [
                "path",
                "name",
                "type",
                "out",
                "enabled",
                "object_id",
                "property",
                "index",
                "tuning_policy",
                "data_type",
                "read_status",
                "write_status",
                "device_facets",
                "facets",
                "conversion",
                "read_value",
                "write_value",
                "fault_cause",
            ]
        );
    }

    #[test]
    fn point_manager_columns_preserve_protocol_specific_workbench_fields() {
        let registry = ProtocolManagerRegistry::embedded().unwrap();
        let bacnet = registry
            .managers_for_target("bacnet:BacnetPointFolder")
            .pop()
            .unwrap();
        assert!(bacnet
            .columns
            .iter()
            .any(|column| column.field_key == "object_id"));
        assert!(bacnet
            .columns
            .iter()
            .any(|column| column.field_key == "read_status"));

        let modbus = registry
            .managers_for_target("modbusCore:ModbusClientPointFolder")
            .pop()
            .unwrap();
        assert!(modbus
            .columns
            .iter()
            .any(|column| column.field_key == "data_address"));
        assert!(modbus
            .columns
            .iter()
            .any(|column| column.field_key == "register_type"));
    }
}

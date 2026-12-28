//! Native Rust contracts for Niagara-compatible BACnet Workbench managers.
//!
//! Niagara XML/JAR class names are reference identifiers only. This module
//! does not embed Java code or protocol I/O. C workers perform BACnet transport
//! operations; Rust owns manager routing, authorization, durable engineering
//! commands, and promotion of accepted discovery results into the Station model.

use crate::bacnet_port_contract::{
    dispatch_for_port, BacnetNetworkPort, BacnetPortConfigError, BacnetPortDispatch,
};
use serde::{Deserialize, Serialize};

/// Niagara bacnetUtil runtime capability overrides. The values are configuration
/// inputs only; the Station still validates peer capabilities and policy before
/// creating a worker request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetSegmentationMode {
    NoSegmentation,
    SegmentedTransmit,
    SegmentedReceive,
    SegmentedBoth,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetCapabilityOverrides {
    /// Maximum APDU accepted for this peer, in octets.
    pub max_apdu_length: Option<u16>,
    /// Whether ReadPropertyMultiple may be used for this peer.
    pub rpm_enabled: Option<bool>,
    /// Explicit segmentation capability override.
    pub segmentation: Option<BacnetSegmentationMode>,
    /// Per-service support override keyed by BACnet confirmed/unconfirmed
    /// service choice. A value of false explicitly disables the service.
    #[serde(default)]
    pub services_supported: std::collections::BTreeMap<u8, bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetDiscoveredCapabilities {
    pub max_apdu_length: Option<u16>,
    pub rpm_enabled: Option<bool>,
    pub segmentation: Option<BacnetSegmentationMode>,
    #[serde(default)]
    pub services_supported: std::collections::BTreeMap<u8, bool>,
}

/// Effective peer capabilities use Niagara's narrow override model:
/// device-specific override wins over service-wide override, which wins over
/// the values discovered from the remote Device object. Service maps merge
/// in the same order, so explicit false values are preserved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetEffectiveCapabilities {
    pub max_apdu_length: Option<u16>,
    pub rpm_enabled: Option<bool>,
    pub segmentation: Option<BacnetSegmentationMode>,
    pub services_supported: std::collections::BTreeMap<u8, bool>,
}

impl BacnetEffectiveCapabilities {
    pub fn resolve(
        discovered: &BacnetDiscoveredCapabilities,
        service: &BacnetCapabilityOverrides,
        device: &BacnetCapabilityOverrides,
    ) -> Self {
        let mut services_supported = discovered.services_supported.clone();
        services_supported.extend(service.services_supported.iter().map(|(k, v)| (*k, *v)));
        services_supported.extend(device.services_supported.iter().map(|(k, v)| (*k, *v)));
        Self {
            max_apdu_length: device
                .max_apdu_length
                .or(service.max_apdu_length)
                .or(discovered.max_apdu_length),
            rpm_enabled: device
                .rpm_enabled
                .or(service.rpm_enabled)
                .or(discovered.rpm_enabled),
            segmentation: device
                .segmentation
                .or(service.segmentation)
                .or(discovered.segmentation),
            services_supported,
        }
    }

    pub fn supports_service(&self, service_choice: u8) -> bool {
        self.services_supported
            .get(&service_choice)
            .copied()
            .unwrap_or(false)
    }
}

/// Runtime counters corresponding to Niagara bacnetUtil metrics slots.
/// Counters are monotonic and saturating so long-running Station instances do
/// not wrap and turn diagnostics into misleading negative deltas.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetRuntimeMetrics {
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub messages_sent: u64,
    pub messages_received: u64,
    pub latency_samples: u64,
    pub latency_total_micros: u64,
    pub latency_min_micros: Option<u64>,
    pub latency_max_micros: Option<u64>,
    pub mstp_tokens_seen: u64,
}

impl BacnetRuntimeMetrics {
    pub fn record_sent(&mut self, octets: usize) {
        self.messages_sent = self.messages_sent.saturating_add(1);
        self.bytes_sent = self.bytes_sent.saturating_add(octets as u64);
    }

    pub fn record_received(&mut self, octets: usize) {
        self.messages_received = self.messages_received.saturating_add(1);
        self.bytes_received = self.bytes_received.saturating_add(octets as u64);
    }

    pub fn record_latency_micros(&mut self, sample: u64) {
        self.latency_samples = self.latency_samples.saturating_add(1);
        self.latency_total_micros = self.latency_total_micros.saturating_add(sample);
        self.latency_min_micros = Some(self.latency_min_micros.map_or(sample, |v| v.min(sample)));
        self.latency_max_micros = Some(self.latency_max_micros.map_or(sample, |v| v.max(sample)));
    }

    pub fn record_mstp_token(&mut self) {
        self.mstp_tokens_seen = self.mstp_tokens_seen.saturating_add(1);
    }

    pub fn average_latency_micros(&self) -> Option<u64> {
        (self.latency_samples != 0).then(|| self.latency_total_micros / self.latency_samples)
    }
}

/// Stable AVIC identity for a manager instance in the engineering tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetManagerId {
    Device,
    Point,
    Config,
    ScheduleImport,
    ScheduleExport,
    HistoryImport,
    Bdt,
    Fdt,
    NiagaraLogExport,
    FileExport,
    Export,
    ForeignDevice,
}

/// The Niagara component/folder role to which a manager is attached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetManagerOwner {
    BacnetNetwork,
    BacnetDeviceFolder,
    BacnetPointDeviceExtension,
    BacnetPointFolder,
    BacnetConfigDeviceExtension,
    BacnetConfigFolder,
    BacnetScheduleDeviceExtension,
    BacnetHistoryDeviceExtension,
    BacnetBdtFolder,
    BacnetFdtFolder,
    BacnetForeignDeviceFolder,
    BacnetLogFolder,
    BacnetExportTable,
    BacnetExportFolder,
}

/// Commands exposed by a manager. Authorization is evaluated by the
/// Engineering command service; this enum is not an authorization grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetManagerOperation {
    DiscoverDevices,
    AcceptDiscoveredDevice,
    ChangeDeviceIds,
    TimeSynchronize,
    WhoHas,
    LearnPoints,
    DiscoverPoints,
    DiscoverPointFacets,
    DiscoverPointArrayElements,
    CheckPriorityArray,
    ReadPoint,
    PollPoints,
    ImportPoints,
    DiscoverConfiguration,
    ReadConfiguration,
    WriteConfiguration,
    DiscoverSchedules,
    ImportSchedules,
    ExportSchedules,
    DiscoverTrendLogs,
    ImportHistory,
    ReadBdt,
    WriteBdt,
    ReadFdt,
    WriteFdt,
    ExportLogs,
    ExportFiles,
    ExportObjects,
    CreateExportObject,
    DeleteExportObject,
    CreateExportFolder,
    DeleteExportFolder,
    CreateFileExport,
    DeleteFileExport,
    CreateHistoryExport,
    DeleteHistoryExport,
    CreateScheduleExport,
    DeleteScheduleExport,
    CreateCalendarExport,
    DeleteCalendarExport,
    CreateNotificationClassExport,
    DeleteNotificationClassExport,
    CreateEventEnrollmentExport,
    DeleteEventEnrollmentExport,
    CreateTrendLogExport,
    DeleteTrendLogExport,
    ReadExportProperty,
    WriteExportProperty,
    SubscribeCov,
    UnsubscribeCov,
}

/// BACnet manager job phases routed to generic C Worker wire operations.
/// Rust owns the multi-request job lifecycle, authorization and result
/// promotion; this enum is not a grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDiscoveryJob {
    Devices,
    ChangeDeviceIds,
    TimeSynchronize,
    WhoHas,
    PointLearn,
    PointDiscover,
    PointFacets,
    PointArrayElements,
    PriorityArray,
    PointRead,
    PointPoll,
    Configuration,
    ConfigurationDiscover,
    ConfigurationRead,
    Schedules,
    SchedulePropertyRead,
    TrendLogDiscover,
    TrendLogs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetManagerDescriptor {
    pub id: BacnetManagerId,
    /// Reference class name from Niagara; never instantiated by AVIC.
    pub niagara_reference_class: &'static str,
    pub owners: &'static [BacnetManagerOwner],
    pub operations: &'static [BacnetManagerOperation],
}

/// Station permission required to expose/execute a Niagara manager command.
/// This is metadata for the Station authorization boundary, not a UI-only hint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetManagerPermission {
    Write,
}

impl BacnetManagerDescriptor {
    pub fn is_attached_to(&self, owner: BacnetManagerOwner) -> bool {
        self.owners.contains(&owner)
    }

    pub fn supports(&self, operation: BacnetManagerOperation) -> bool {
        self.operations.contains(&operation)
    }

    /// Mirrors the Niagara bacnet-wb module's agent requiredPermissions="W"
    /// declarations. Keep this keyed to the exact registered manager class:
    /// unrelated managers must not inherit write access by folder proximity.
    pub fn required_permission(&self) -> Option<BacnetManagerPermission> {
        match self.niagara_reference_class {
            "BBacnetPointManager"
            | "BBacnetHistoryImportManager"
            | "BBacnetScheduleExportManager"
            | "BBacnetScheduleImportManager"
            | "BBdtManager"
            | "BFdtManager" => Some(BacnetManagerPermission::Write),
            _ => None,
        }
    }
}

const NETWORK: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetNetwork];
const DEVICE_FOLDER: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetDeviceFolder];
const POINT_OWNERS: &[BacnetManagerOwner] = &[
    BacnetManagerOwner::BacnetPointDeviceExtension,
    BacnetManagerOwner::BacnetPointFolder,
];
const CONFIG_OWNERS: &[BacnetManagerOwner] = &[
    BacnetManagerOwner::BacnetConfigDeviceExtension,
    BacnetManagerOwner::BacnetConfigFolder,
];
const SCHEDULE_OWNER: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetScheduleDeviceExtension];
const HISTORY_OWNER: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetHistoryDeviceExtension];
const BDT_OWNER: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetBdtFolder];
const FDT_OWNER: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetFdtFolder];
const FOREIGN_OWNER: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetForeignDeviceFolder];
const LOG_OWNER: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetLogFolder];
const FILE_OWNERS: &[BacnetManagerOwner] = &[
    BacnetManagerOwner::BacnetExportTable,
    BacnetManagerOwner::BacnetExportFolder,
];
const EXPORT_OWNER: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetExportFolder];

const DEVICE_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::DiscoverDevices,
    BacnetManagerOperation::AcceptDiscoveredDevice,
    BacnetManagerOperation::ChangeDeviceIds,
    BacnetManagerOperation::TimeSynchronize,
    BacnetManagerOperation::WhoHas,
];
const POINT_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::LearnPoints,
    BacnetManagerOperation::DiscoverPoints,
    BacnetManagerOperation::DiscoverPointFacets,
    BacnetManagerOperation::DiscoverPointArrayElements,
    BacnetManagerOperation::CheckPriorityArray,
    BacnetManagerOperation::ReadPoint,
    BacnetManagerOperation::PollPoints,
    BacnetManagerOperation::ImportPoints,
];
const CONFIG_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::DiscoverConfiguration,
    BacnetManagerOperation::ReadConfiguration,
    BacnetManagerOperation::WriteConfiguration,
];
const SCHEDULE_IMPORT_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::DiscoverSchedules,
    BacnetManagerOperation::ImportSchedules,
];
const SCHEDULE_EXPORT_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::ExportSchedules,
    BacnetManagerOperation::CreateScheduleExport,
    BacnetManagerOperation::DeleteScheduleExport,
];
const HISTORY_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::DiscoverTrendLogs,
    BacnetManagerOperation::ImportHistory,
];
const BDT_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::ReadBdt,
    BacnetManagerOperation::WriteBdt,
];
const FDT_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::ReadFdt,
    BacnetManagerOperation::WriteFdt,
];
const LOG_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::ExportLogs,
    BacnetManagerOperation::CreateHistoryExport,
    BacnetManagerOperation::DeleteHistoryExport,
    BacnetManagerOperation::CreateTrendLogExport,
    BacnetManagerOperation::DeleteTrendLogExport,
];
const FILE_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::ExportFiles,
    BacnetManagerOperation::CreateFileExport,
    BacnetManagerOperation::DeleteFileExport,
];
const EXPORT_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::ExportObjects,
    BacnetManagerOperation::CreateExportObject,
    BacnetManagerOperation::DeleteExportObject,
    BacnetManagerOperation::CreateExportFolder,
    BacnetManagerOperation::DeleteExportFolder,
    BacnetManagerOperation::CreateCalendarExport,
    BacnetManagerOperation::DeleteCalendarExport,
    BacnetManagerOperation::CreateNotificationClassExport,
    BacnetManagerOperation::DeleteNotificationClassExport,
    BacnetManagerOperation::CreateEventEnrollmentExport,
    BacnetManagerOperation::DeleteEventEnrollmentExport,
    BacnetManagerOperation::CreateTrendLogExport,
    BacnetManagerOperation::DeleteTrendLogExport,
    BacnetManagerOperation::ReadExportProperty,
    BacnetManagerOperation::WriteExportProperty,
    BacnetManagerOperation::SubscribeCov,
    BacnetManagerOperation::UnsubscribeCov,
];

/// Registry derived from the verified Niagara module descriptors/class names.
/// Owners and operation sets are explicit so the UI cannot invent menu paths.
pub const BACNET_MANAGER_CATALOG: &[BacnetManagerDescriptor] = &[
    BacnetManagerDescriptor {
        id: BacnetManagerId::Device,
        niagara_reference_class: "BBacnetDeviceManager",
        owners: NETWORK,
        operations: DEVICE_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::Device,
        niagara_reference_class: "BBacnetDeviceManager",
        owners: DEVICE_FOLDER,
        operations: DEVICE_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::Point,
        niagara_reference_class: "BBacnetPointManager",
        owners: POINT_OWNERS,
        operations: POINT_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::Config,
        niagara_reference_class: "BBacnetConfigManager",
        owners: CONFIG_OWNERS,
        operations: CONFIG_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::ScheduleImport,
        niagara_reference_class: "BBacnetScheduleImportManager",
        owners: SCHEDULE_OWNER,
        operations: SCHEDULE_IMPORT_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::ScheduleExport,
        niagara_reference_class: "BBacnetScheduleExportManager",
        owners: SCHEDULE_OWNER,
        operations: SCHEDULE_EXPORT_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::HistoryImport,
        niagara_reference_class: "BBacnetHistoryImportManager",
        owners: HISTORY_OWNER,
        operations: HISTORY_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::Bdt,
        niagara_reference_class: "BBdtManager",
        owners: BDT_OWNER,
        operations: BDT_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::Fdt,
        niagara_reference_class: "BFdtManager",
        owners: FDT_OWNER,
        operations: FDT_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::NiagaraLogExport,
        niagara_reference_class: "BacnetNiagaraLogExportManager",
        owners: LOG_OWNER,
        operations: LOG_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::FileExport,
        niagara_reference_class: "BacnetFileExportManager",
        owners: FILE_OWNERS,
        operations: FILE_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::Export,
        niagara_reference_class: "BacnetExportManager",
        owners: EXPORT_OWNER,
        operations: EXPORT_OPS,
    },
    BacnetManagerDescriptor {
        id: BacnetManagerId::ForeignDevice,
        niagara_reference_class: "BFdtManager",
        owners: FOREIGN_OWNER,
        operations: FDT_OPS,
    },
];

/// Station-local BBMD table operations. These are deliberately not C Worker
/// IPC commands: BDT/FDT configuration and lease state belong to the Station.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetStationManagerOperation {
    ReadBdt,
    WriteBdt,
    ReadFdt,
    WriteFdt,
}

pub fn station_operation_for_manager_operation(
    operation: BacnetManagerOperation,
) -> Option<BacnetStationManagerOperation> {
    match operation {
        BacnetManagerOperation::ReadBdt => Some(BacnetStationManagerOperation::ReadBdt),
        BacnetManagerOperation::WriteBdt => Some(BacnetStationManagerOperation::WriteBdt),
        BacnetManagerOperation::ReadFdt => Some(BacnetStationManagerOperation::ReadFdt),
        BacnetManagerOperation::WriteFdt => Some(BacnetStationManagerOperation::WriteFdt),
        _ => None,
    }
}

/// A manager command routed through one selected BACnet Network port.
/// Manager identity and C worker remain shared; the selected port determines
/// which link-layer profile the worker uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetManagerPortDispatch {
    pub manager: BacnetManagerId,
    pub owner: BacnetManagerOwner,
    pub operation: BacnetManagerOperation,
    pub port: BacnetPortDispatch,
    /// None means the manager operation is modeled but not yet wired to a
    /// versioned C Worker IPC command. Callers must not invent a command.
    pub worker_ipc_kind: Option<&'static str>,
    /// Station-local manager operation, when no C Worker command is involved.
    pub station_operation: Option<BacnetStationManagerOperation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetManagerDispatchError {
    ManagerNotAttached,
    OperationNotSupported,
    Port(BacnetPortConfigError),
    DisabledPort,
}

/// Resolve a Niagara-registered manager operation against a Network port.
/// This validates manager ownership first, then resolves the shared BACnet worker.
pub fn resolve_manager_port_dispatch(
    manager: BacnetManagerId,
    owner: BacnetManagerOwner,
    operation: BacnetManagerOperation,
    port: &BacnetNetworkPort,
) -> Result<BacnetManagerPortDispatch, BacnetManagerDispatchError> {
    let descriptor = BACNET_MANAGER_CATALOG
        .iter()
        .find(|entry| entry.id == manager && entry.is_attached_to(owner))
        .ok_or(BacnetManagerDispatchError::ManagerNotAttached)?;
    if !descriptor.supports(operation) {
        return Err(BacnetManagerDispatchError::OperationNotSupported);
    }
    let port = dispatch_for_port(port)
        .map_err(BacnetManagerDispatchError::Port)?
        .ok_or(BacnetManagerDispatchError::DisabledPort)?;
    Ok(BacnetManagerPortDispatch {
        manager,
        owner,
        operation,
        port,
        worker_ipc_kind: worker_ipc_kind_for_operation(operation),
        station_operation: station_operation_for_manager_operation(operation),
    })
}

pub fn manager_descriptors_for(owner: BacnetManagerOwner) -> Vec<&'static BacnetManagerDescriptor> {
    BACNET_MANAGER_CATALOG
        .iter()
        .filter(|descriptor| descriptor.is_attached_to(owner))
        .collect()
}

/// Existing BACnet C Worker v1 IPC command kind for a supported manager operation.
/// The Supervisor owns framing and lifecycle; this is only the worker command name.
pub fn worker_ipc_kind_for_operation(operation: BacnetManagerOperation) -> Option<&'static str> {
    match job_for_operation(operation)? {
        BacnetDiscoveryJob::Devices => Some("discover"),
        // Change Device ID is intentionally absent from this generic
        // operation-to-IPC map: it is dispatched through the authenticated
        // Host mutation envelope and dedicated C Worker batch transaction
        // (collision probe -> WriteProperty -> readback -> Station generation
        // CAS). Never downgrade it to an uncorrelated one-shot IPC command.
        BacnetDiscoveryJob::ChangeDeviceIds => None,
        BacnetDiscoveryJob::TimeSynchronize => Some("time_synchronize"),
        BacnetDiscoveryJob::WhoHas => Some("who_has"),
        BacnetDiscoveryJob::PointLearn => Some("read_object_list_page"),
        BacnetDiscoveryJob::PointDiscover => Some("read_object_all_properties_rpm"),
        BacnetDiscoveryJob::PointFacets => Some("read_property_wire"),
        BacnetDiscoveryJob::PointArrayElements => Some("read_property_wire"),
        BacnetDiscoveryJob::PriorityArray => Some("read_property_wire"),
        BacnetDiscoveryJob::PointRead => Some("read"),
        BacnetDiscoveryJob::PointPoll => Some("poll_batch"),
        BacnetDiscoveryJob::TrendLogDiscover => Some("read_object_list_page"),
        BacnetDiscoveryJob::TrendLogs => Some("read_history"),
        BacnetDiscoveryJob::Schedules => Some("read_object_list_page"),
        BacnetDiscoveryJob::SchedulePropertyRead => Some("read_property_wire"),
        // The aggregate Configuration job is Station-owned; only the typed
        // Discover/Read variants are dispatched as BACnet worker IPC.
        BacnetDiscoveryJob::Configuration => None,
        BacnetDiscoveryJob::ConfigurationDiscover => Some("read_object_all_properties_rpm"),
        BacnetDiscoveryJob::ConfigurationRead => Some("read_property_wire"),
    }
}

pub fn job_for_operation(operation: BacnetManagerOperation) -> Option<BacnetDiscoveryJob> {
    match operation {
        BacnetManagerOperation::DiscoverDevices => Some(BacnetDiscoveryJob::Devices),
        BacnetManagerOperation::ChangeDeviceIds => Some(BacnetDiscoveryJob::ChangeDeviceIds),
        BacnetManagerOperation::TimeSynchronize => Some(BacnetDiscoveryJob::TimeSynchronize),
        BacnetManagerOperation::WhoHas => Some(BacnetDiscoveryJob::WhoHas),
        BacnetManagerOperation::LearnPoints => Some(BacnetDiscoveryJob::PointLearn),
        BacnetManagerOperation::DiscoverPoints => Some(BacnetDiscoveryJob::PointDiscover),
        BacnetManagerOperation::DiscoverPointFacets => Some(BacnetDiscoveryJob::PointFacets),
        BacnetManagerOperation::DiscoverPointArrayElements => {
            Some(BacnetDiscoveryJob::PointArrayElements)
        }
        BacnetManagerOperation::CheckPriorityArray => Some(BacnetDiscoveryJob::PriorityArray),
        BacnetManagerOperation::ReadPoint => Some(BacnetDiscoveryJob::PointRead),
        BacnetManagerOperation::PollPoints => Some(BacnetDiscoveryJob::PointPoll),
        BacnetManagerOperation::DiscoverTrendLogs => Some(BacnetDiscoveryJob::TrendLogDiscover),
        BacnetManagerOperation::ImportHistory => Some(BacnetDiscoveryJob::TrendLogs),
        BacnetManagerOperation::DiscoverConfiguration => {
            Some(BacnetDiscoveryJob::ConfigurationDiscover)
        }
        BacnetManagerOperation::ReadConfiguration => Some(BacnetDiscoveryJob::ConfigurationRead),
        BacnetManagerOperation::DiscoverSchedules => Some(BacnetDiscoveryJob::Schedules),
        BacnetManagerOperation::ImportSchedules => Some(BacnetDiscoveryJob::SchedulePropertyRead),
        _ => None,
    }
}

/// Niagara BACnet Schedule Import discovery property selection.
///
/// The class-file implementation uses protocol revision 4 as the boundary
/// for Schedule_Default (174). Calendar objects are description-only.
pub const BACNET_PROPERTY_DATE_LIST: u32 = 23;
pub const BACNET_PROPERTY_DESCRIPTION: u32 = 28;
pub const BACNET_PROPERTY_PRESENT_VALUE: u32 = 85;
pub const BACNET_PROPERTY_EXCEPTION_SCHEDULE: u32 = 38;
pub const BACNET_PROPERTY_LIST_OF_OBJECT_PROPERTY_REFERENCES: u32 = 54;
pub const BACNET_PROPERTY_WEEKLY_SCHEDULE: u32 = 123;
pub const BACNET_PROPERTY_LOG_BUFFER: u32 = 131;
pub const BACNET_OBJECT_TYPE_TREND_LOG: u32 = 20;
pub const BACNET_OBJECT_TYPE_TREND_LOG_MULTIPLE: u32 = 27;
pub const BACNET_PROPERTY_SCHEDULE_DEFAULT: u32 = 174;
pub const BACNET_OBJECT_TYPE_CALENDAR: u32 = 6;
pub const BACNET_OBJECT_TYPE_SCHEDULE: u32 = 17;

/// Returns the ordered property IDs requested by Niagara's schedule
/// discovery job. Other object types intentionally receive Description only.
pub fn schedule_discovery_property_ids(object_type: u32, protocol_revision: u32) -> &'static [u32] {
    const DESCRIPTION_ONLY: &[u32] = &[BACNET_PROPERTY_DESCRIPTION];
    const SCHEDULE_PRE_V4: &[u32] = &[
        BACNET_PROPERTY_PRESENT_VALUE,
        BACNET_PROPERTY_LIST_OF_OBJECT_PROPERTY_REFERENCES,
        BACNET_PROPERTY_DESCRIPTION,
    ];
    const SCHEDULE_V4_PLUS: &[u32] = &[
        BACNET_PROPERTY_SCHEDULE_DEFAULT,
        BACNET_PROPERTY_PRESENT_VALUE,
        BACNET_PROPERTY_LIST_OF_OBJECT_PROPERTY_REFERENCES,
        BACNET_PROPERTY_DESCRIPTION,
    ];

    if object_type != BACNET_OBJECT_TYPE_SCHEDULE {
        return DESCRIPTION_ONLY;
    }
    if protocol_revision >= 4 {
        SCHEDULE_V4_PLUS
    } else {
        SCHEDULE_PRE_V4
    }
}

/// Niagara PropertyInfo ASN classification reproduced as a native Rust
/// metadata contract. The C worker owns wire decoding; this layer owns the
/// engineering type/facet interpretation of decoded metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetPropertyShape {
    Scalar,
    Constructed,
    Array,
    List,
    Choice,
    Any,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetPropertyValueType {
    Null,
    Boolean,
    Unsigned,
    Integer,
    Real,
    Double,
    OctetString,
    String,
    BitString,
    Enumerated,
    Date,
    Time,
    ObjectIdentifier,
    Any,
    Declared,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPropertyInfo {
    pub property_id: u32,
    pub name: String,
    pub asn_type: i32,
    pub required: bool,
    pub extensible: bool,
    pub facet: bool,
    pub declared_type: Option<String>,
    pub bit_string_name: Option<String>,
    pub fixed_array_size: Option<u32>,
    pub facet_control: String,
    pub priority: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPropertyInfoFields {
    pub property_id: u32,
    pub name: String,
    pub asn_type: i32,
    pub required: bool,
    pub extensible: bool,
    pub facet: bool,
    pub declared_type: Option<String>,
    pub bit_string_name: Option<String>,
    pub fixed_array_size: Option<u32>,
    pub facet_control: Option<String>,
    pub priority: Option<u8>,
}

impl BacnetPropertyInfo {
    /// Mirrors PropertyInfo(XElem, defaultPriority): c defaults to "no",
    /// enum ASN (9) forces facet-control to "enum", and priority inherits
    /// the containing object's default (8 when absent).
    pub fn from_niagara_fields(fields: BacnetPropertyInfoFields, default_priority: u8) -> Self {
        let control = if fields.asn_type == 9 {
            "enum".to_owned()
        } else {
            fields.facet_control.unwrap_or_else(|| "no".to_owned())
        };
        Self {
            property_id: fields.property_id,
            name: fields.name,
            asn_type: fields.asn_type,
            required: fields.required,
            extensible: fields.extensible,
            facet: fields.facet,
            declared_type: fields.declared_type,
            bit_string_name: fields.bit_string_name,
            fixed_array_size: fields.fixed_array_size,
            facet_control: control,
            priority: fields.priority.unwrap_or(default_priority),
        }
    }

    pub fn shape(&self) -> BacnetPropertyShape {
        match self.asn_type {
            -1 => BacnetPropertyShape::Constructed,
            -2 => BacnetPropertyShape::Array,
            -3 => BacnetPropertyShape::List,
            -5 => BacnetPropertyShape::Choice,
            -4 => BacnetPropertyShape::Any,
            0..=12 => BacnetPropertyShape::Scalar,
            _ => BacnetPropertyShape::Unknown,
        }
    }

    pub fn value_type(&self) -> BacnetPropertyValueType {
        match self.asn_type {
            0 => BacnetPropertyValueType::Null,
            1 => BacnetPropertyValueType::Boolean,
            2 => BacnetPropertyValueType::Unsigned,
            3 => BacnetPropertyValueType::Integer,
            4 => BacnetPropertyValueType::Real,
            5 => BacnetPropertyValueType::Double,
            6 => BacnetPropertyValueType::OctetString,
            7 => BacnetPropertyValueType::String,
            8 => BacnetPropertyValueType::BitString,
            9 => BacnetPropertyValueType::Enumerated,
            10 => BacnetPropertyValueType::Date,
            11 => BacnetPropertyValueType::Time,
            12 => BacnetPropertyValueType::ObjectIdentifier,
            -4 => BacnetPropertyValueType::Any,
            -1 | -2 | -3 | -5 => BacnetPropertyValueType::Declared,
            _ => BacnetPropertyValueType::Unknown,
        }
    }

    /// PropertyInfo.getSize() is meaningful only for ARRAY declarations.
    pub fn array_size(&self) -> Option<u32> {
        (self.shape() == BacnetPropertyShape::Array)
            .then_some(self.fixed_array_size)
            .flatten()
    }

    pub fn is_facet_discoverable(&self) -> bool {
        self.facet_control != "no"
    }
}

/// Resolve Niagara List_Of_Object_Property_References using the exact
/// decoded C Worker envelope. The value is either one typed reference object
/// or an ordered array of typed reference objects; no target point is read.
pub fn bacnet_schedule_reference_property_asn_types(
    typed_value: &serde_json::Value,
) -> Vec<Option<i32>> {
    fn resolve(item: &serde_json::Value) -> Option<i32> {
        if item.get("value_type").and_then(serde_json::Value::as_str)
            != Some("device_object_property_reference")
        {
            return None;
        }
        let value = item.get("value")?;
        let object_type = value.get("object_type")?.as_u64()?;
        let property_id = value.get("property_id")?.as_u64()?;
        let object_type = u32::try_from(object_type).ok()?;
        let property_id = u32::try_from(property_id).ok()?;
        crate::bacnet_niagara_property_catalog::niagara_property_asn_type(object_type, property_id)
    }

    match typed_value {
        serde_json::Value::Array(items) => items.iter().map(resolve).collect(),
        serde_json::Value::Object(_)
            if typed_value
                .get("value_type")
                .and_then(serde_json::Value::as_str)
                == Some("sequence") =>
        {
            typed_value
                .get("value")
                .and_then(serde_json::Value::as_array)
                .map(|items| items.iter().map(resolve).collect())
                .unwrap_or_default()
        }
        serde_json::Value::Object(_)
            if typed_value
                .get("value_type")
                .and_then(serde_json::Value::as_str)
                == Some("device_object_property_reference") =>
        {
            vec![resolve(typed_value)]
        }
        _ => Vec::new(),
    }
}

/// Ordered Schedule type-inference probes from Niagara's import job.
/// The caller asks the C Worker to read these properties in order and uses
/// the returned ASN metadata to classify the schedule value/reference type.
pub fn schedule_type_probe_property_ids(protocol_revision: u32) -> &'static [u32] {
    const PRE_V4: &[u32] = &[
        BACNET_PROPERTY_PRESENT_VALUE,
        BACNET_PROPERTY_LIST_OF_OBJECT_PROPERTY_REFERENCES,
    ];
    const V4_PLUS: &[u32] = &[
        BACNET_PROPERTY_SCHEDULE_DEFAULT,
        BACNET_PROPERTY_PRESENT_VALUE,
        BACNET_PROPERTY_LIST_OF_OBJECT_PROPERTY_REFERENCES,
    ];
    if protocol_revision >= 4 {
        V4_PLUS
    } else {
        PRE_V4
    }
}

/// Niagara's schedule type inference reads Weekly_Schedule indices 1..7,
/// then Exception_Schedule index 0 for its element count and indices 1..N.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduleDetailReadPlan {
    pub weekly_schedule_property_id: u32,
    pub weekly_schedule_first_index: u32,
    pub weekly_schedule_last_index: u32,
    pub exception_schedule_property_id: u32,
    pub exception_schedule_count_index: u32,
    pub exception_schedule_first_index: u32,
}

pub const fn schedule_detail_read_plan() -> ScheduleDetailReadPlan {
    ScheduleDetailReadPlan {
        weekly_schedule_property_id: BACNET_PROPERTY_WEEKLY_SCHEDULE,
        weekly_schedule_first_index: 1,
        weekly_schedule_last_index: 7,
        exception_schedule_property_id: BACNET_PROPERTY_EXCEPTION_SCHEDULE,
        exception_schedule_count_index: 0,
        exception_schedule_first_index: 1,
    }
}

/// Engineering value family inferred by Niagara's Schedule Import probe order.
/// Unknown is deliberately retained instead of coercing an unsupported BACnet type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetScheduleValueKind {
    Boolean,
    Numeric,
    Enumerated,
    String,
    OctetString,
    BitString,
    Date,
    Time,
    ObjectIdentifier,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetScheduleTypeEvidence {
    ScheduleDefault,
    PresentValue,
    WeeklySchedule,
    ExceptionSchedule,
    ReferencedObjectProperty,
    ReferenceList,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetScheduleTypeInference {
    pub value_kind: BacnetScheduleValueKind,
    pub evidence: BacnetScheduleTypeEvidence,
}

/// Reads the worker's typed-value envelope (value_type/value/raw_hex).
/// Probe order mirrors Niagara: Schedule_Default (when supported), then
/// Present_Value, then schedule content. A reference list is evidence of
/// linked properties, not permission to guess their engineering type.
pub fn infer_bacnet_schedule_value_kind(
    schedule_default: Option<&serde_json::Value>,
    present_value: Option<&serde_json::Value>,
    weekly_schedule: Option<&serde_json::Value>,
    exception_schedule: Option<&serde_json::Value>,
    has_object_property_references: bool,
) -> BacnetScheduleTypeInference {
    fn kind(value: &serde_json::Value) -> BacnetScheduleValueKind {
        let direct = match value.get("value_type").and_then(serde_json::Value::as_str) {
            Some("boolean") => BacnetScheduleValueKind::Boolean,
            Some("unsigned" | "signed" | "enumerated") => BacnetScheduleValueKind::Enumerated,
            Some("real" | "double") => BacnetScheduleValueKind::Numeric,
            Some("character_string" | "string") => BacnetScheduleValueKind::String,
            Some("octet_string") => BacnetScheduleValueKind::OctetString,
            Some("bit_string") => BacnetScheduleValueKind::BitString,
            Some("date") => BacnetScheduleValueKind::Date,
            Some("time") => BacnetScheduleValueKind::Time,
            Some("object_identifier") => BacnetScheduleValueKind::ObjectIdentifier,
            _ => BacnetScheduleValueKind::Unknown,
        };
        if direct != BacnetScheduleValueKind::Unknown {
            return direct;
        }
        match value {
            serde_json::Value::Array(items) => items
                .iter()
                .map(kind)
                .find(|item| *item != BacnetScheduleValueKind::Unknown)
                .unwrap_or(BacnetScheduleValueKind::Unknown),
            serde_json::Value::Object(fields) => fields
                .values()
                .map(kind)
                .find(|item| *item != BacnetScheduleValueKind::Unknown)
                .unwrap_or(BacnetScheduleValueKind::Unknown),
            _ => BacnetScheduleValueKind::Unknown,
        }
    }

    for (candidate, evidence) in [
        (
            schedule_default,
            BacnetScheduleTypeEvidence::ScheduleDefault,
        ),
        (present_value, BacnetScheduleTypeEvidence::PresentValue),
        (weekly_schedule, BacnetScheduleTypeEvidence::WeeklySchedule),
        (
            exception_schedule,
            BacnetScheduleTypeEvidence::ExceptionSchedule,
        ),
    ] {
        if let Some(candidate) = candidate {
            let inferred = kind(candidate);
            if inferred != BacnetScheduleValueKind::Unknown {
                return BacnetScheduleTypeInference {
                    value_kind: inferred,
                    evidence,
                };
            }
        }
    }

    BacnetScheduleTypeInference {
        value_kind: BacnetScheduleValueKind::Unknown,
        evidence: if has_object_property_references {
            BacnetScheduleTypeEvidence::ReferenceList
        } else {
            BacnetScheduleTypeEvidence::None
        },
    }
}

/// Niagara resolves List_Of_Object_Property_References through the device's
/// PropertyInfo catalog, not by reading each referenced point's live value.
/// The caller supplies the referenced property's ASN type in original list
/// order; None means the device has no PropertyInfo entry for that reference.
pub fn infer_bacnet_schedule_value_kind_with_references(
    schedule_default: Option<&serde_json::Value>,
    present_value: Option<&serde_json::Value>,
    referenced_property_asn_types: &[Option<i32>],
    weekly_schedule: Option<&serde_json::Value>,
    exception_schedule: Option<&serde_json::Value>,
    has_object_property_references: bool,
) -> BacnetScheduleTypeInference {
    let primary = infer_bacnet_schedule_value_kind(
        schedule_default,
        present_value,
        None,
        None,
        has_object_property_references,
    );
    if primary.value_kind != BacnetScheduleValueKind::Unknown {
        return primary;
    }

    // Exact Niagara ASN mapping: 1 -> Boolean; 4/5 -> Numeric;
    // 2/3/9 -> Enum; other registered PropertyInfo ASN shapes -> String.
    if let Some(asn_type) = referenced_property_asn_types.iter().flatten().next() {
        let value_kind = match asn_type {
            1 => BacnetScheduleValueKind::Boolean,
            4 | 5 => BacnetScheduleValueKind::Numeric,
            2 | 3 | 9 => BacnetScheduleValueKind::Enumerated,
            _ => BacnetScheduleValueKind::String,
        };
        return BacnetScheduleTypeInference {
            value_kind,
            evidence: BacnetScheduleTypeEvidence::ReferencedObjectProperty,
        };
    }

    infer_bacnet_schedule_value_kind(
        None,
        None,
        weekly_schedule,
        exception_schedule,
        has_object_property_references,
    )
}

/// Ordered WriteProperty targets used by Niagara's Schedule Export manager.
/// This is a planning contract only: the Supervisor must attach a valid
/// LEASE/ARB/VALID authority before any C Worker write command is enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduleExportWrite {
    pub property_id: u32,
    pub array_index: Option<u32>,
}

pub fn schedule_export_write_plan(
    object_type: u32,
    protocol_revision: u32,
    include_schedule_default: bool,
    write_weekly_as_one_array: bool,
    write_exception_as_one_array: bool,
    exception_count: u32,
) -> Option<Vec<ScheduleExportWrite>> {
    let mut writes = Vec::new();
    if object_type == BACNET_OBJECT_TYPE_CALENDAR {
        writes.push(ScheduleExportWrite {
            property_id: BACNET_PROPERTY_DATE_LIST,
            array_index: None,
        });
        return Some(writes);
    }
    if object_type != BACNET_OBJECT_TYPE_SCHEDULE || exception_count > 512 {
        return None;
    }
    if protocol_revision >= 4 && include_schedule_default {
        writes.push(ScheduleExportWrite {
            property_id: BACNET_PROPERTY_SCHEDULE_DEFAULT,
            array_index: None,
        });
    }
    if write_weekly_as_one_array {
        writes.push(ScheduleExportWrite {
            property_id: BACNET_PROPERTY_WEEKLY_SCHEDULE,
            array_index: None,
        });
    } else {
        for index in 1..=7 {
            writes.push(ScheduleExportWrite {
                property_id: BACNET_PROPERTY_WEEKLY_SCHEDULE,
                array_index: Some(index),
            });
        }
    }
    if write_exception_as_one_array {
        writes.push(ScheduleExportWrite {
            property_id: BACNET_PROPERTY_EXCEPTION_SCHEDULE,
            array_index: None,
        });
    } else {
        writes.push(ScheduleExportWrite {
            property_id: BACNET_PROPERTY_EXCEPTION_SCHEDULE,
            array_index: Some(0),
        });
        for index in 1..=exception_count {
            writes.push(ScheduleExportWrite {
                property_id: BACNET_PROPERTY_EXCEPTION_SCHEDULE,
                array_index: Some(index),
            });
        }
    }
    Some(writes)
}

/// Niagara ScheduleSupport0/4 daily time-value used by BACnet TimeValue.
#[derive(Clone, Debug, PartialEq)]
pub enum NiagaraScheduleScalar {
    Boolean(bool),
    Numeric(f64),
    Enum(i32),
    String(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct NiagaraDailyInterval {
    pub start_ms: u32,
    pub finish_ms: u32,
    pub value: NiagaraScheduleScalar,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NiagaraScheduleTransition {
    pub time_ms: u32,
    pub value: Option<NiagaraScheduleScalar>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NiagaraScheduleNormalizeError {
    InvalidTime,
    EmptyOrReversedInterval,
    OverlappingIntervals,
}

/// Mirrors ScheduleSupport0/4.makeDay(): each interval contributes its start
/// value; a gap contributes the prior interval's finish/default value; a
/// non-midnight final finish contributes the default. TimeValue ordering is
/// by milliseconds since midnight only, so duplicate times keep the first
/// inserted transition (TreeSet comparator equality).
pub fn normalize_niagara_daily_schedule(
    default_value: Option<NiagaraScheduleScalar>,
    intervals: &[NiagaraDailyInterval],
) -> Result<Vec<NiagaraScheduleTransition>, NiagaraScheduleNormalizeError> {
    const DAY_MS: u32 = 86_400_000;
    let mut ordered = intervals.to_vec();
    for interval in &ordered {
        if interval.start_ms > DAY_MS || interval.finish_ms > DAY_MS {
            return Err(NiagaraScheduleNormalizeError::InvalidTime);
        }
        if interval.start_ms >= interval.finish_ms {
            return Err(NiagaraScheduleNormalizeError::EmptyOrReversedInterval);
        }
    }
    ordered.sort_by_key(|interval| interval.start_ms);
    for pair in ordered.windows(2) {
        if pair[0].finish_ms > pair[1].start_ms {
            return Err(NiagaraScheduleNormalizeError::OverlappingIntervals);
        }
    }

    let mut transitions = Vec::new();
    if let Some(first) = ordered.first() {
        if first.start_ms > 0 {
            transitions.push(NiagaraScheduleTransition {
                time_ms: 0,
                value: default_value.clone(),
            });
        }
    } else {
        transitions.push(NiagaraScheduleTransition {
            time_ms: 0,
            value: default_value.clone(),
        });
    }

    let mut previous_finish: Option<u32> = None;
    for interval in &ordered {
        if let Some(finish_ms) = previous_finish {
            if finish_ms != interval.start_ms {
                transitions.push(NiagaraScheduleTransition {
                    time_ms: finish_ms,
                    value: default_value.clone(),
                });
            }
        }
        transitions.push(NiagaraScheduleTransition {
            time_ms: interval.start_ms,
            value: Some(interval.value.clone()),
        });
        previous_finish = Some(interval.finish_ms);
    }
    if let Some(finish_ms) = previous_finish {
        if finish_ms > 0 {
            transitions.push(NiagaraScheduleTransition {
                time_ms: finish_ms,
                value: default_value,
            });
        }
    }

    transitions.sort_by_key(|transition| transition.time_ms);
    transitions.dedup_by_key(|transition| transition.time_ms);
    Ok(transitions)
}

pub const BACNET_PROPERTY_EFFECTIVE_PERIOD: u32 = 32;
pub const BACNET_PROPERTY_PRIORITY_FOR_WRITING: u32 = 88;

/// Niagara BBacnetScheduleDeviceExt.sendSchedule() ordered write controls.
/// The worker/manager retries a bulk weekly or exception write as indexed
/// writes when the bulk attempt fails; this plan describes the chosen path
/// before transport execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduleExportWritePlanOptions {
    pub protocol_revision: u32,
    pub exception_count: u32,
    pub include_schedule_default: bool,
    pub include_effective_period: bool,
    pub include_priority_for_writing: bool,
    pub weekly_bulk_allowed: bool,
    pub exception_bulk_allowed: bool,
    pub skip_date_list: bool,
    pub skip_schedule_default: bool,
    pub skip_weekly_schedule: bool,
    pub skip_weekly_schedule_entire: bool,
    pub skip_exception_schedule: bool,
    pub skip_exception_schedule_entire: bool,
    pub skip_effective_period: bool,
    pub skip_priority_for_writing: bool,
}

pub fn schedule_export_complete_write_plan(
    object_type: u32,
    options: ScheduleExportWritePlanOptions,
) -> Option<Vec<ScheduleExportWrite>> {
    let mut writes = Vec::new();
    if object_type == BACNET_OBJECT_TYPE_CALENDAR {
        if !options.skip_date_list {
            writes.push(ScheduleExportWrite {
                property_id: BACNET_PROPERTY_DATE_LIST,
                array_index: None,
            });
        }
        return Some(writes);
    }
    if object_type != BACNET_OBJECT_TYPE_SCHEDULE || options.exception_count > 512 {
        return None;
    }

    if options.protocol_revision >= 4
        && options.include_schedule_default
        && !options.skip_schedule_default
    {
        writes.push(ScheduleExportWrite {
            property_id: BACNET_PROPERTY_SCHEDULE_DEFAULT,
            array_index: None,
        });
    }

    if !options.skip_weekly_schedule {
        if options.weekly_bulk_allowed && !options.skip_weekly_schedule_entire {
            writes.push(ScheduleExportWrite {
                property_id: BACNET_PROPERTY_WEEKLY_SCHEDULE,
                array_index: None,
            });
        } else {
            for index in 1..=7 {
                writes.push(ScheduleExportWrite {
                    property_id: BACNET_PROPERTY_WEEKLY_SCHEDULE,
                    array_index: Some(index),
                });
            }
        }
    }

    if !options.skip_exception_schedule {
        if options.exception_bulk_allowed && !options.skip_exception_schedule_entire {
            writes.push(ScheduleExportWrite {
                property_id: BACNET_PROPERTY_EXCEPTION_SCHEDULE,
                array_index: None,
            });
        } else {
            writes.push(ScheduleExportWrite {
                property_id: BACNET_PROPERTY_EXCEPTION_SCHEDULE,
                array_index: Some(0),
            });
            for index in 1..=options.exception_count {
                writes.push(ScheduleExportWrite {
                    property_id: BACNET_PROPERTY_EXCEPTION_SCHEDULE,
                    array_index: Some(index),
                });
            }
        }
    }

    if options.include_effective_period && !options.skip_effective_period {
        writes.push(ScheduleExportWrite {
            property_id: BACNET_PROPERTY_EFFECTIVE_PERIOD,
            array_index: None,
        });
    }
    if options.include_priority_for_writing && !options.skip_priority_for_writing {
        writes.push(ScheduleExportWrite {
            property_id: BACNET_PROPERTY_PRIORITY_FOR_WRITING,
            array_index: None,
        });
    }
    Some(writes)
}

/// A bounded BACnet ReadRange-by-sequence request for a Trend Log buffer.
/// The C Worker performs transport and decodes BACnetLogRecord; Rust owns
/// page bounds, cursor progression and durable history ingestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryReadRangeRequest {
    pub object_type: u32,
    pub object_instance: u32,
    pub first_sequence: u32,
    pub count: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryReadRangePage {
    pub first_sequence: u32,
    pub item_count: u32,
    pub more_items: bool,
    pub includes_last_item: bool,
}

impl HistoryReadRangeRequest {
    pub const MAX_PAGE_ITEMS: u16 = 512;

    pub fn new(
        object_type: u32,
        object_instance: u32,
        first_sequence: u32,
        count: u16,
    ) -> Option<Self> {
        if !matches!(
            object_type,
            BACNET_OBJECT_TYPE_TREND_LOG | BACNET_OBJECT_TYPE_TREND_LOG_MULTIPLE
        ) || object_instance > 4_194_302
            || first_sequence == 0
            || count == 0
            || count > Self::MAX_PAGE_ITEMS
        {
            return None;
        }
        Some(Self {
            object_type,
            object_instance,
            first_sequence,
            count,
        })
    }

    /// BACnet ReadRange uses Log_Buffer (131) and RR_BY_SEQUENCE.
    pub fn property_id(self) -> u32 {
        BACNET_PROPERTY_LOG_BUFFER
    }

    pub fn next_page(self, page: HistoryReadRangePage) -> Option<Self> {
        if page.item_count == 0
            || page.item_count > u32::from(self.count)
            || page.first_sequence != self.first_sequence
            || (!page.more_items && page.includes_last_item)
        {
            return None;
        }
        let mut next = self.first_sequence;
        for _ in 0..page.item_count {
            next = if next == u32::MAX { 1 } else { next + 1 };
        }
        Self::new(self.object_type, self.object_instance, next, self.count)
    }
}

/// Schedule Export is restricted to BACnet Schedule properties. The Schedule
/// object is not commandable, so a write priority is not accepted.
pub fn is_supported_schedule_export_target(object_type: u32, property_id: u32) -> bool {
    (object_type == BACNET_OBJECT_TYPE_CALENDAR && property_id == BACNET_PROPERTY_DATE_LIST)
        || (object_type == BACNET_OBJECT_TYPE_SCHEDULE
            && matches!(
                property_id,
                BACNET_PROPERTY_EXCEPTION_SCHEDULE
                    | BACNET_PROPERTY_WEEKLY_SCHEDULE
                    | BACNET_PROPERTY_SCHEDULE_DEFAULT
            ))
}

/// Niagara history type resolution is evidence ordered: an explicit
/// Log_DeviceObjectProperty reference wins, then a decoded record type, and
/// only then the referenced property's ASN type. A wildcard instance is
/// evidence of a reference, not a concrete object instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryTypeEvidence {
    LogDeviceObjectProperty {
        object_type: u32,
        object_instance: u32,
        referenced_property_asn: Option<i32>,
    },
    RecordValueAsn {
        asn_type: i32,
    },
    ReferencedPropertyAsn {
        asn_type: i32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryValueType {
    Boolean,
    Unsigned,
    Integer,
    Real,
    Double,
    OctetString,
    String,
    BitString,
    Enumerated,
    Date,
    Time,
    ObjectIdentifier,
    Any,
    Constructed,
    Unknown,
}

impl HistoryValueType {
    pub fn from_bacnet_asn(asn_type: i32) -> Self {
        match asn_type {
            1 => Self::Boolean,
            2 => Self::Unsigned,
            3 => Self::Integer,
            4 => Self::Real,
            5 => Self::Double,
            6 => Self::OctetString,
            7 => Self::String,
            8 => Self::BitString,
            9 => Self::Enumerated,
            10 => Self::Date,
            11 => Self::Time,
            12 => Self::ObjectIdentifier,
            -4 => Self::Any,
            -1 | -2 | -3 | -5 => Self::Constructed,
            _ => Self::Unknown,
        }
    }
}

/// Selects the best available history type evidence without mistaking
/// BACnet's wildcard object instance (4194303) for a concrete target.
pub fn resolve_history_value_type(evidence: &[HistoryTypeEvidence]) -> Option<HistoryValueType> {
    const WILDCARD_INSTANCE: u32 = 4_194_303;

    // First resolve Log_DeviceObjectProperty against object/property metadata.
    // A wildcard instance is not a concrete target.
    for item in evidence {
        if let HistoryTypeEvidence::LogDeviceObjectProperty {
            object_type: _,
            object_instance,
            referenced_property_asn: Some(asn_type),
        } = item
        {
            if *object_instance != WILDCARD_INSTANCE {
                let value_type = HistoryValueType::from_bacnet_asn(*asn_type);
                if value_type != HistoryValueType::Unknown {
                    return Some(value_type);
                }
            }
        }
    }

    // Fall back to decoded history records, then referenced-property metadata.
    for item in evidence {
        if let HistoryTypeEvidence::RecordValueAsn { asn_type } = item {
            let value_type = HistoryValueType::from_bacnet_asn(*asn_type);
            if value_type != HistoryValueType::Unknown {
                return Some(value_type);
            }
        }
    }
    for item in evidence {
        if let HistoryTypeEvidence::ReferencedPropertyAsn { asn_type } = item {
            let value_type = HistoryValueType::from_bacnet_asn(*asn_type);
            if value_type != HistoryValueType::Unknown {
                return Some(value_type);
            }
        }
    }
    None
}

/// Niagara's sequence number ceiling from BacnetTrendLogUtil.MAX_SEQ_NUM.
pub const BACNET_TREND_LOG_MAX_SEQUENCE: u32 = u32::MAX;

/// Mirrors BAbstractBacnetHistory.determineNextIndex(): compare the last
/// imported sequence with Total_Record_Count (145) and Record_Count (141),
/// then skip overwritten records in the circular buffer.
pub fn niagara_history_next_sequence(
    last_sequence_processed: i64,
    total_record_count: u32,
    record_count: u32,
) -> Option<u32> {
    if record_count == 0 || last_sequence_processed == i64::from(total_record_count) {
        return None;
    }

    let expected = if last_sequence_processed < 0
        || last_sequence_processed >= i64::from(BACNET_TREND_LOG_MAX_SEQUENCE)
    {
        1
    } else {
        (last_sequence_processed as u32) + 1
    };

    if record_count <= total_record_count {
        let oldest = total_record_count - record_count + 1;
        if expected < oldest || expected > total_record_count {
            return Some(oldest);
        }
        return Some(expected);
    }

    let oldest = BACNET_TREND_LOG_MAX_SEQUENCE
        .saturating_sub(record_count)
        .saturating_add(total_record_count)
        .saturating_add(1);
    if expected < oldest && expected > total_record_count {
        Some(oldest)
    } else {
        Some(expected)
    }
}

/// Niagara BBacnetHistoryImport ReadRange selection values observed in bytecode.
pub const NIAGARA_READ_RANGE_LEGACY_MODE: u8 = 4;
pub const NIAGARA_READ_RANGE_BY_SEQUENCE: u8 = 6;
pub const NIAGARA_READ_RANGE_BY_REFERENCE_TIME: u8 = 7;
pub const NIAGARA_HISTORY_DEFAULT_MAX_RECORDS: u16 = 10;
pub const NIAGARA_REJECT_REASON_UNRECOGNIZED_SERVICE: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NiagaraHistoryImportPlan {
    pub range_type: u8,
    pub first_sequence: Option<u32>,
    pub max_records_per_request: u16,
    pub uses_reference_time: bool,
}

/// Mirrors BBacnetHistoryImport.importHistoryData() initial request selection.
/// Protocol revisions below 3 use range type 4; revision 3+ starts by
/// sequence unless the user has selected reference-time mode.
pub fn niagara_history_import_plan(
    protocol_revision: u32,
    always_request_by_reference_time: bool,
    configured_max_records: u16,
    last_sequence_processed: i64,
    total_record_count: u32,
    record_count: u32,
) -> Option<NiagaraHistoryImportPlan> {
    let max_records_per_request = if configured_max_records == 0 {
        NIAGARA_HISTORY_DEFAULT_MAX_RECORDS
    } else {
        configured_max_records
    };
    if max_records_per_request > HistoryReadRangeRequest::MAX_PAGE_ITEMS {
        return None;
    }
    if always_request_by_reference_time {
        return Some(NiagaraHistoryImportPlan {
            range_type: NIAGARA_READ_RANGE_BY_REFERENCE_TIME,
            first_sequence: None,
            max_records_per_request,
            uses_reference_time: true,
        });
    }
    if protocol_revision < 3 {
        return Some(NiagaraHistoryImportPlan {
            range_type: NIAGARA_READ_RANGE_LEGACY_MODE,
            first_sequence: None,
            max_records_per_request,
            uses_reference_time: false,
        });
    }
    let first_sequence =
        niagara_history_next_sequence(last_sequence_processed, total_record_count, record_count)?;
    Some(NiagaraHistoryImportPlan {
        range_type: NIAGARA_READ_RANGE_BY_SEQUENCE,
        first_sequence: Some(first_sequence),
        max_records_per_request,
        uses_reference_time: false,
    })
}

/// Niagara switches any rejected ReadRange mode to reference-time mode
/// when RejectException reason 6 is returned. The bytecode does not restrict
/// this fallback to sequence mode.
pub fn niagara_history_range_reject_fallback(
    _current_range_type: u8,
    reject_reason: u8,
) -> Option<u8> {
    (reject_reason == NIAGARA_REJECT_REASON_UNRECOGNIZED_SERVICE)
        .then_some(NIAGARA_READ_RANGE_BY_REFERENCE_TIME)
}

/// Niagara's TrendLog discovery record category. This mirrors
/// BBacnetDiscoverTrendLogsJob.findHistoryType(), whose direct Present_Value
/// heuristics precede record and referenced-property type inference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryRecordCategory {
    Boolean,
    Numeric,
    Enum,
    String,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryDiscoveryReference {
    pub object_type: u32,
    pub object_instance: u32,
    pub property_id: u32,
}

/// Maps PropertyInfo ASN tags using BBacnetDiscoverTrendLogsJob.asnTypeToHistoryRecordType().
fn history_record_category_from_asn(asn_type: i32) -> HistoryRecordCategory {
    match asn_type {
        0 => HistoryRecordCategory::Unknown,
        1 => HistoryRecordCategory::Boolean,
        2 | 3 | 9 => HistoryRecordCategory::Enum,
        4 | 5 => HistoryRecordCategory::Numeric,
        6..=8 | 10..=12 => HistoryRecordCategory::String,
        _ => HistoryRecordCategory::String,
    }
}

/// Niagara resolution order: concrete Log_DeviceObject_Property Present_Value
/// heuristic; then actual log-record type; then referenced PropertyInfo ASN.
/// Wildcard object instance 4194303 disables the direct reference heuristic.
pub fn resolve_history_record_category(
    reference: Option<HistoryDiscoveryReference>,
    record_value_asn: Option<i32>,
    referenced_property_asn: Option<i32>,
) -> HistoryRecordCategory {
    const WILDCARD_INSTANCE: u32 = 4_194_303;
    if let Some(reference) = reference {
        if reference.object_instance != WILDCARD_INSTANCE
            && reference.property_id == BACNET_PROPERTY_PRESENT_VALUE
        {
            match reference.object_type {
                0..=2 => return HistoryRecordCategory::Numeric,
                3..=5 => return HistoryRecordCategory::Boolean,
                13 | 14 | 19 => return HistoryRecordCategory::Enum,
                _ => {}
            }
        }
    }
    if let Some(asn_type) = record_value_asn {
        let category = history_record_category_from_asn(asn_type);
        if category != HistoryRecordCategory::Unknown {
            return category;
        }
    }
    if let Some(asn_type) = referenced_property_asn {
        return history_record_category_from_asn(asn_type);
    }
    if reference.is_some() {
        HistoryRecordCategory::String
    } else {
        HistoryRecordCategory::Unknown
    }
}

/// BACnet Device Manager discovery filter reconstructed from
/// bacnet-rt.jar: BBacnetDiscoverDevicesJob.run/receiveIAm.
///
/// Niagara sends global Who-Is when all networks are selected; otherwise it
/// sends Who-Is on each selected network. An optional Device Instance range
/// is inclusive and is applied again to received I-Am announcements.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetDeviceDiscoveryFilter {
    pub all_networks: bool,
    pub network_numbers: Vec<u16>,
    /// Inclusive BACnet Device Instance bounds; None means Niagara default range.
    pub device_instance_range: Option<(u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetDeviceDiscoveryFilterError {
    ExplicitNetworksRequired,
    NetworksMustBeUnique,
    NetworkNumberOutOfRange,
    InvalidDeviceInstanceRange,
    DeviceInstanceOutOfRange,
}

impl BacnetDeviceDiscoveryFilter {
    pub fn validate(&self) -> Result<(), BacnetDeviceDiscoveryFilterError> {
        if self.all_networks && !self.network_numbers.is_empty() {
            return Err(BacnetDeviceDiscoveryFilterError::ExplicitNetworksRequired);
        }
        if !self.all_networks && self.network_numbers.is_empty() {
            return Err(BacnetDeviceDiscoveryFilterError::ExplicitNetworksRequired);
        }
        for (index, network) in self.network_numbers.iter().enumerate() {
            if *network == u16::MAX {
                return Err(BacnetDeviceDiscoveryFilterError::NetworkNumberOutOfRange);
            }
            if self.network_numbers[..index].contains(network) {
                return Err(BacnetDeviceDiscoveryFilterError::NetworksMustBeUnique);
            }
        }
        if let Some((low, high)) = self.device_instance_range {
            if low > high || high > 4_194_303 {
                return Err(BacnetDeviceDiscoveryFilterError::InvalidDeviceInstanceRange);
            }
        }
        Ok(())
    }

    pub fn accepts_i_am(&self, network_number: u16, device_instance: u32) -> bool {
        if self.validate().is_err() || device_instance > 4_194_303 {
            return false;
        }
        let network_matches = self.all_networks || self.network_numbers.contains(&network_number);
        let instance_matches = self
            .device_instance_range
            .map(|(low, high)| (low..=high).contains(&device_instance))
            .unwrap_or(true);
        network_matches && instance_matches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niagara_server_export_managers_expose_separate_descriptor_lifecycle_contracts() {
        let find = |id: BacnetManagerId| {
            BACNET_MANAGER_CATALOG
                .iter()
                .find(|manager| manager.id == id)
                .unwrap()
        };
        let export = find(BacnetManagerId::Export);
        assert!(export.supports(BacnetManagerOperation::CreateExportFolder));
        assert!(export.supports(BacnetManagerOperation::DeleteExportFolder));
        assert!(export.supports(BacnetManagerOperation::CreateCalendarExport));
        assert!(export.supports(BacnetManagerOperation::CreateNotificationClassExport));
        assert!(export.supports(BacnetManagerOperation::CreateEventEnrollmentExport));

        let files = find(BacnetManagerId::FileExport);
        assert!(files.supports(BacnetManagerOperation::CreateFileExport));
        assert!(files.supports(BacnetManagerOperation::DeleteFileExport));

        let logs = find(BacnetManagerId::NiagaraLogExport);
        assert!(logs.supports(BacnetManagerOperation::CreateHistoryExport));
        assert!(logs.supports(BacnetManagerOperation::DeleteHistoryExport));
        assert!(logs.supports(BacnetManagerOperation::CreateTrendLogExport));
        assert!(logs.supports(BacnetManagerOperation::DeleteTrendLogExport));

        let schedules = find(BacnetManagerId::ScheduleExport);
        assert!(schedules.supports(BacnetManagerOperation::CreateScheduleExport));
        assert!(schedules.supports(BacnetManagerOperation::DeleteScheduleExport));
    }

    #[test]
    fn server_export_lifecycle_contracts_do_not_dispatch_directly_to_c_worker() {
        for operation in [
            BacnetManagerOperation::CreateExportFolder,
            BacnetManagerOperation::DeleteExportFolder,
            BacnetManagerOperation::CreateFileExport,
            BacnetManagerOperation::DeleteFileExport,
            BacnetManagerOperation::CreateHistoryExport,
            BacnetManagerOperation::DeleteHistoryExport,
            BacnetManagerOperation::CreateScheduleExport,
            BacnetManagerOperation::DeleteScheduleExport,
            BacnetManagerOperation::CreateCalendarExport,
            BacnetManagerOperation::DeleteCalendarExport,
            BacnetManagerOperation::CreateNotificationClassExport,
            BacnetManagerOperation::DeleteNotificationClassExport,
            BacnetManagerOperation::CreateEventEnrollmentExport,
            BacnetManagerOperation::DeleteEventEnrollmentExport,
            BacnetManagerOperation::CreateTrendLogExport,
            BacnetManagerOperation::DeleteTrendLogExport,
        ] {
            assert_eq!(worker_ipc_kind_for_operation(operation), None);
        }
    }

    #[test]
    fn property_info_defaults_and_enum_control_match_niagara_constructor() {
        let enum_property = BacnetPropertyInfo::from_niagara_fields(
            BacnetPropertyInfoFields {
                property_id: 117,
                name: "units".into(),
                asn_type: 9,
                required: true,
                extensible: true,
                facet: true,
                declared_type: Some("bacnet:BacnetEngineeringUnits".into()),
                bit_string_name: None,
                fixed_array_size: None,
                facet_control: Some("no".into()),
                priority: None,
            },
            8,
        );
        assert_eq!(enum_property.facet_control, "enum");
        assert_eq!(enum_property.priority, 8);
        assert!(enum_property.is_facet_discoverable());

        let scalar = BacnetPropertyInfo::from_niagara_fields(
            BacnetPropertyInfoFields {
                property_id: 85,
                name: "presentValue".into(),
                asn_type: 4,
                required: true,
                extensible: false,
                facet: false,
                declared_type: None,
                bit_string_name: None,
                fixed_array_size: None,
                facet_control: None,
                priority: None,
            },
            8,
        );
        assert_eq!(scalar.facet_control, "no");
        assert!(!scalar.is_facet_discoverable());
        assert_eq!(scalar.value_type(), BacnetPropertyValueType::Real);
    }

    #[test]
    fn property_info_maps_all_niagara_asn_shapes_and_array_size() {
        let cases = [
            (
                0,
                BacnetPropertyValueType::Null,
                BacnetPropertyShape::Scalar,
            ),
            (
                1,
                BacnetPropertyValueType::Boolean,
                BacnetPropertyShape::Scalar,
            ),
            (
                2,
                BacnetPropertyValueType::Unsigned,
                BacnetPropertyShape::Scalar,
            ),
            (
                3,
                BacnetPropertyValueType::Integer,
                BacnetPropertyShape::Scalar,
            ),
            (
                4,
                BacnetPropertyValueType::Real,
                BacnetPropertyShape::Scalar,
            ),
            (
                5,
                BacnetPropertyValueType::Double,
                BacnetPropertyShape::Scalar,
            ),
            (
                6,
                BacnetPropertyValueType::OctetString,
                BacnetPropertyShape::Scalar,
            ),
            (
                7,
                BacnetPropertyValueType::String,
                BacnetPropertyShape::Scalar,
            ),
            (
                8,
                BacnetPropertyValueType::BitString,
                BacnetPropertyShape::Scalar,
            ),
            (
                9,
                BacnetPropertyValueType::Enumerated,
                BacnetPropertyShape::Scalar,
            ),
            (
                10,
                BacnetPropertyValueType::Date,
                BacnetPropertyShape::Scalar,
            ),
            (
                11,
                BacnetPropertyValueType::Time,
                BacnetPropertyShape::Scalar,
            ),
            (
                12,
                BacnetPropertyValueType::ObjectIdentifier,
                BacnetPropertyShape::Scalar,
            ),
            (-4, BacnetPropertyValueType::Any, BacnetPropertyShape::Any),
            (
                -1,
                BacnetPropertyValueType::Declared,
                BacnetPropertyShape::Constructed,
            ),
            (
                -2,
                BacnetPropertyValueType::Declared,
                BacnetPropertyShape::Array,
            ),
            (
                -3,
                BacnetPropertyValueType::Declared,
                BacnetPropertyShape::List,
            ),
            (
                -5,
                BacnetPropertyValueType::Declared,
                BacnetPropertyShape::Choice,
            ),
        ];
        for (asn, value_type, shape) in cases {
            let property = BacnetPropertyInfo::from_niagara_fields(
                BacnetPropertyInfoFields {
                    property_id: 87,
                    name: "priorityArray".into(),
                    asn_type: asn,
                    required: false,
                    extensible: false,
                    facet: false,
                    declared_type: Some("bacnet:BacnetPriorityValue".into()),
                    bit_string_name: None,
                    fixed_array_size: (asn == -2).then_some(16),
                    facet_control: None,
                    priority: Some(4),
                },
                8,
            );
            assert_eq!(property.value_type(), value_type, "ASN {asn}");
            assert_eq!(property.shape(), shape, "ASN {asn}");
            assert_eq!(property.array_size(), (asn == -2).then_some(16));
            assert_eq!(property.priority, 4);
        }
    }

    #[test]
    fn point_manager_read_uses_the_bounded_read_property_worker_command() {
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::ReadPoint),
            Some("read")
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::ReadPoint),
            Some(BacnetDiscoveryJob::PointRead)
        );
        let point_manager = BACNET_MANAGER_CATALOG
            .iter()
            .find(|manager| {
                manager.id == BacnetManagerId::Point
                    && manager.is_attached_to(BacnetManagerOwner::BacnetPointDeviceExtension)
            })
            .unwrap();
        assert!(point_manager.supports(BacnetManagerOperation::ReadPoint));
    }

    #[test]
    fn point_manager_poll_routes_to_the_device_scoped_batch_worker_command() {
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::PollPoints),
            Some("poll_batch")
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::PollPoints),
            Some(BacnetDiscoveryJob::PointPoll)
        );
        let point_manager = BACNET_MANAGER_CATALOG
            .iter()
            .find(|manager| {
                manager.id == BacnetManagerId::Point
                    && manager.is_attached_to(BacnetManagerOwner::BacnetPointDeviceExtension)
            })
            .unwrap();
        assert!(point_manager.supports(BacnetManagerOperation::PollPoints));
    }

    #[test]
    fn schedule_import_routes_to_the_rust_orchestrated_object_list_worker_command() {
        assert_eq!(
            job_for_operation(BacnetManagerOperation::DiscoverSchedules),
            Some(BacnetDiscoveryJob::Schedules)
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::DiscoverSchedules),
            Some("read_object_list_page")
        );
        let schedule_manager = BACNET_MANAGER_CATALOG
            .iter()
            .find(|manager| {
                manager.id == BacnetManagerId::ScheduleImport
                    && manager.is_attached_to(BacnetManagerOwner::BacnetScheduleDeviceExtension)
            })
            .unwrap();
        assert!(schedule_manager.supports(BacnetManagerOperation::DiscoverSchedules));
    }

    #[test]
    fn schedule_import_uses_generic_raw_property_worker_command() {
        assert_eq!(
            job_for_operation(BacnetManagerOperation::ImportSchedules),
            Some(BacnetDiscoveryJob::SchedulePropertyRead)
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::ImportSchedules),
            Some("read_property_wire")
        );
    }

    #[test]
    fn schedule_import_property_selection_matches_niagara_revision_rules() {
        assert_eq!(
            schedule_discovery_property_ids(BACNET_OBJECT_TYPE_SCHEDULE, 3),
            &[85, 54, 28]
        );
        assert_eq!(
            schedule_discovery_property_ids(BACNET_OBJECT_TYPE_SCHEDULE, 4),
            &[174, 85, 54, 28]
        );
        assert_eq!(
            schedule_discovery_property_ids(BACNET_OBJECT_TYPE_CALENDAR, 4),
            &[28]
        );
        assert_eq!(schedule_discovery_property_ids(0, 99), &[28]);
    }

    #[test]
    fn schedule_type_probe_order_matches_niagara_import_job() {
        assert_eq!(schedule_type_probe_property_ids(3), &[85, 54]);
        assert_eq!(schedule_type_probe_property_ids(4), &[174, 85, 54]);
    }

    #[test]
    fn schedule_value_inference_obeys_niagara_probe_precedence_and_fails_closed() {
        let default = serde_json::json!({"value_type": "boolean", "value": true});
        let present = serde_json::json!({"value_type": "real", "value": 21.5});
        let weekly = serde_json::json!({"value_type": "weekly_schedule", "value": []});
        let inferred = infer_bacnet_schedule_value_kind(
            Some(&default),
            Some(&present),
            Some(&weekly),
            None,
            true,
        );
        assert_eq!(inferred.value_kind, BacnetScheduleValueKind::Boolean);
        assert_eq!(
            inferred.evidence,
            BacnetScheduleTypeEvidence::ScheduleDefault
        );

        let inferred =
            infer_bacnet_schedule_value_kind(None, Some(&present), Some(&weekly), None, true);
        assert_eq!(inferred.value_kind, BacnetScheduleValueKind::Numeric);
        assert_eq!(inferred.evidence, BacnetScheduleTypeEvidence::PresentValue);

        let unknown = serde_json::json!({"value_type": "weekly_schedule", "value": []});
        let inferred = infer_bacnet_schedule_value_kind(None, None, Some(&unknown), None, true);
        assert_eq!(inferred.value_kind, BacnetScheduleValueKind::Unknown);
        assert_eq!(inferred.evidence, BacnetScheduleTypeEvidence::ReferenceList);

        let weekly_boolean = serde_json::json!({
            "value_type": "weekly_schedule",
            "value": [[{
                "time": {"hour": 7, "minute": 30},
                "value": {"value_type": "boolean", "value": true}
            }]]
        });
        let inferred =
            infer_bacnet_schedule_value_kind(None, None, Some(&weekly_boolean), None, false);
        assert_eq!(inferred.value_kind, BacnetScheduleValueKind::Boolean);
        assert_eq!(
            inferred.evidence,
            BacnetScheduleTypeEvidence::WeeklySchedule
        );
    }

    #[test]
    fn schedule_export_write_plan_matches_niagara_property_and_array_order() {
        let weekly = schedule_export_write_plan(17, 4, true, false, false, 2).unwrap();
        assert_eq!(
            weekly[0],
            ScheduleExportWrite {
                property_id: 174,
                array_index: None,
            }
        );
        assert_eq!(
            weekly[1..8],
            [
                ScheduleExportWrite {
                    property_id: 123,
                    array_index: Some(1),
                },
                ScheduleExportWrite {
                    property_id: 123,
                    array_index: Some(2),
                },
                ScheduleExportWrite {
                    property_id: 123,
                    array_index: Some(3),
                },
                ScheduleExportWrite {
                    property_id: 123,
                    array_index: Some(4),
                },
                ScheduleExportWrite {
                    property_id: 123,
                    array_index: Some(5),
                },
                ScheduleExportWrite {
                    property_id: 123,
                    array_index: Some(6),
                },
                ScheduleExportWrite {
                    property_id: 123,
                    array_index: Some(7),
                },
            ]
        );
        assert_eq!(
            weekly[8],
            ScheduleExportWrite {
                property_id: 38,
                array_index: Some(0),
            }
        );
        assert_eq!(
            weekly[9],
            ScheduleExportWrite {
                property_id: 38,
                array_index: Some(1),
            }
        );
        assert_eq!(
            weekly[10],
            ScheduleExportWrite {
                property_id: 38,
                array_index: Some(2),
            }
        );

        let calendar = schedule_export_write_plan(6, 4, false, true, true, 0).unwrap();
        assert_eq!(
            calendar,
            vec![ScheduleExportWrite {
                property_id: 23,
                array_index: None,
            }]
        );
        assert!(schedule_export_write_plan(2, 4, true, true, true, 0).is_none());
        assert!(schedule_export_write_plan(17, 4, true, true, false, 513).is_none());
    }

    #[test]
    fn niagara_schedule_day_normalization_inserts_default_and_gap_transitions() {
        let default = NiagaraScheduleScalar::Boolean(false);
        let intervals = vec![
            NiagaraDailyInterval {
                start_ms: 8 * 3_600_000,
                finish_ms: 10 * 3_600_000,
                value: NiagaraScheduleScalar::Boolean(true),
            },
            NiagaraDailyInterval {
                start_ms: 13 * 3_600_000,
                finish_ms: 17 * 3_600_000,
                value: NiagaraScheduleScalar::Boolean(true),
            },
        ];
        let result = normalize_niagara_daily_schedule(Some(default.clone()), &intervals).unwrap();
        assert_eq!(
            result.iter().map(|t| t.time_ms).collect::<Vec<_>>(),
            vec![
                0,
                8 * 3_600_000,
                10 * 3_600_000,
                13 * 3_600_000,
                17 * 3_600_000
            ]
        );
        assert_eq!(result[0].value, Some(default.clone()));
        assert_eq!(result[1].value, Some(NiagaraScheduleScalar::Boolean(true)));
        assert_eq!(result[2].value, Some(default.clone()));
        assert_eq!(result[3].value, Some(NiagaraScheduleScalar::Boolean(true)));
        assert_eq!(result[4].value, Some(default));
    }

    #[test]
    fn niagara_schedule_day_normalization_sorts_and_deduplicates_time_values() {
        let intervals = vec![
            NiagaraDailyInterval {
                start_ms: 12 * 3_600_000,
                finish_ms: 14 * 3_600_000,
                value: NiagaraScheduleScalar::Enum(2),
            },
            NiagaraDailyInterval {
                start_ms: 8 * 3_600_000,
                finish_ms: 12 * 3_600_000,
                value: NiagaraScheduleScalar::Enum(1),
            },
        ];
        let result = normalize_niagara_daily_schedule(None, &intervals).unwrap();
        assert_eq!(
            result.iter().map(|t| t.time_ms).collect::<Vec<_>>(),
            vec![0, 8 * 3_600_000, 12 * 3_600_000, 14 * 3_600_000]
        );
        assert_eq!(result[2].value, Some(NiagaraScheduleScalar::Enum(2)));
    }

    #[test]
    fn niagara_schedule_day_normalization_rejects_invalid_intervals() {
        let reversed = [NiagaraDailyInterval {
            start_ms: 10,
            finish_ms: 10,
            value: NiagaraScheduleScalar::Numeric(1.0),
        }];
        assert_eq!(
            normalize_niagara_daily_schedule(None, &reversed),
            Err(NiagaraScheduleNormalizeError::EmptyOrReversedInterval)
        );
        let overlapping = [
            NiagaraDailyInterval {
                start_ms: 10,
                finish_ms: 30,
                value: NiagaraScheduleScalar::Numeric(1.0),
            },
            NiagaraDailyInterval {
                start_ms: 20,
                finish_ms: 40,
                value: NiagaraScheduleScalar::Numeric(2.0),
            },
        ];
        assert_eq!(
            normalize_niagara_daily_schedule(None, &overlapping),
            Err(NiagaraScheduleNormalizeError::OverlappingIntervals)
        );
    }

    #[test]
    fn schedule_export_complete_plan_includes_all_niagara_schedule_properties_in_order() {
        let options = ScheduleExportWritePlanOptions {
            protocol_revision: 4,
            exception_count: 2,
            include_schedule_default: true,
            include_effective_period: true,
            include_priority_for_writing: true,
            weekly_bulk_allowed: false,
            exception_bulk_allowed: false,
            skip_date_list: false,
            skip_schedule_default: false,
            skip_weekly_schedule: false,
            skip_weekly_schedule_entire: false,
            skip_exception_schedule: false,
            skip_exception_schedule_entire: false,
            skip_effective_period: false,
            skip_priority_for_writing: false,
        };
        let writes = schedule_export_complete_write_plan(17, options).unwrap();
        assert_eq!(writes[0].property_id, BACNET_PROPERTY_SCHEDULE_DEFAULT);
        assert_eq!(writes[1].array_index, Some(1));
        assert_eq!(writes[7].array_index, Some(7));
        assert_eq!(writes[8].property_id, BACNET_PROPERTY_EXCEPTION_SCHEDULE);
        assert_eq!(writes[8].array_index, Some(0));
        assert_eq!(writes[10].array_index, Some(2));
        assert_eq!(writes[11].property_id, BACNET_PROPERTY_EFFECTIVE_PERIOD);
        assert_eq!(writes[12].property_id, BACNET_PROPERTY_PRIORITY_FOR_WRITING);
    }

    #[test]
    fn schedule_export_complete_plan_honors_bulk_skip_and_calendar_rules() {
        let options = ScheduleExportWritePlanOptions {
            protocol_revision: 4,
            exception_count: 1,
            include_schedule_default: true,
            include_effective_period: true,
            include_priority_for_writing: true,
            weekly_bulk_allowed: true,
            exception_bulk_allowed: true,
            skip_date_list: false,
            skip_schedule_default: false,
            skip_weekly_schedule: false,
            skip_weekly_schedule_entire: false,
            skip_exception_schedule: false,
            skip_exception_schedule_entire: true,
            skip_effective_period: true,
            skip_priority_for_writing: false,
        };
        let writes = schedule_export_complete_write_plan(17, options).unwrap();
        assert_eq!(writes[0].property_id, BACNET_PROPERTY_SCHEDULE_DEFAULT);
        assert_eq!(
            writes[1],
            ScheduleExportWrite {
                property_id: BACNET_PROPERTY_WEEKLY_SCHEDULE,
                array_index: None,
            }
        );
        assert_eq!(writes[2].array_index, Some(0));
        assert_eq!(writes[4].property_id, BACNET_PROPERTY_PRIORITY_FOR_WRITING);
        let calendar = schedule_export_complete_write_plan(6, options).unwrap();
        assert_eq!(
            calendar,
            vec![ScheduleExportWrite {
                property_id: BACNET_PROPERTY_DATE_LIST,
                array_index: None,
            }]
        );
    }

    #[test]
    fn schedule_detail_reads_match_niagara_weekly_and_exception_schedule_loops() {
        let plan = schedule_detail_read_plan();
        assert_eq!(plan.weekly_schedule_property_id, 123);
        assert_eq!(plan.weekly_schedule_first_index, 1);
        assert_eq!(plan.weekly_schedule_last_index, 7);
        assert_eq!(plan.exception_schedule_property_id, 38);
        assert_eq!(plan.exception_schedule_count_index, 0);
        assert_eq!(plan.exception_schedule_first_index, 1);
    }

    #[test]
    fn schedule_properties_use_standard_bacnet_property_identifiers() {
        assert_eq!(BACNET_PROPERTY_WEEKLY_SCHEDULE, 123);
        assert_eq!(BACNET_PROPERTY_EXCEPTION_SCHEDULE, 38);
        assert_ne!(BACNET_PROPERTY_WEEKLY_SCHEDULE, 54);
        assert!(is_supported_schedule_export_target(17, 123));
        assert!(is_supported_schedule_export_target(17, 38));
        assert!(is_supported_schedule_export_target(17, 174));
        assert!(!is_supported_schedule_export_target(17, 54));
        assert!(is_supported_schedule_export_target(6, 23));
        assert!(!is_supported_schedule_export_target(6, 38));
        assert!(!is_supported_schedule_export_target(2, 123));
    }

    #[test]
    fn history_read_range_pages_are_bounded_and_sequence_contiguous() {
        let request = HistoryReadRangeRequest::new(20, 7, 100, 50).unwrap();
        assert_eq!(request.property_id(), 131);
        assert_eq!(
            request.next_page(HistoryReadRangePage {
                first_sequence: 100,
                item_count: 50,
                more_items: true,
                includes_last_item: false,
            }),
            Some(HistoryReadRangeRequest {
                object_type: 20,
                object_instance: 7,
                first_sequence: 150,
                count: 50,
            })
        );
        assert_eq!(
            request.next_page(HistoryReadRangePage {
                first_sequence: 100,
                item_count: 20,
                more_items: false,
                includes_last_item: true,
            }),
            None
        );

        assert_eq!(
            request.next_page(HistoryReadRangePage {
                first_sequence: 100,
                item_count: 20,
                more_items: false,
                includes_last_item: false,
            }),
            Some(HistoryReadRangeRequest {
                object_type: 20,
                object_instance: 7,
                first_sequence: 120,
                count: 50,
            })
        );
        assert!(HistoryReadRangeRequest::new(0, 7, 100, 50).is_none());
        assert!(HistoryReadRangeRequest::new(20, 7, 0, 10).is_none());
        assert!(HistoryReadRangeRequest::new(20, 7, 100, 0).is_none());
        assert!(HistoryReadRangeRequest::new(20, 7, 100, 513).is_none());
        assert!(request
            .next_page(HistoryReadRangePage {
                first_sequence: 99,
                item_count: 50,
                more_items: true,
                includes_last_item: false,
            })
            .is_none());
        let wrap = HistoryReadRangeRequest::new(20, 7, u32::MAX, 1).unwrap();
        assert_eq!(
            wrap.next_page(HistoryReadRangePage {
                first_sequence: u32::MAX,
                item_count: 1,
                more_items: true,
                includes_last_item: false,
            }),
            Some(HistoryReadRangeRequest {
                object_type: 20,
                object_instance: 7,
                first_sequence: 1,
                count: 1,
            })
        );
    }

    #[test]
    fn history_type_resolution_prefers_record_then_referenced_property_asn() {
        let evidence = [
            HistoryTypeEvidence::ReferencedPropertyAsn { asn_type: 7 },
            HistoryTypeEvidence::RecordValueAsn { asn_type: 4 },
        ];
        assert_eq!(
            resolve_history_value_type(&evidence),
            Some(HistoryValueType::Real)
        );
        assert_eq!(
            HistoryValueType::from_bacnet_asn(9),
            HistoryValueType::Enumerated
        );
    }

    #[test]
    fn history_reference_metadata_precedes_record_inference_when_concrete() {
        let evidence = [
            HistoryTypeEvidence::LogDeviceObjectProperty {
                object_type: 2,
                object_instance: 17,
                referenced_property_asn: Some(9),
            },
            HistoryTypeEvidence::RecordValueAsn { asn_type: 4 },
        ];
        assert_eq!(
            resolve_history_value_type(&evidence),
            Some(HistoryValueType::Enumerated)
        );
    }

    #[test]
    fn history_type_resolution_ignores_unknown_and_wildcard_reference_as_identity() {
        let evidence = [
            HistoryTypeEvidence::LogDeviceObjectProperty {
                object_type: 2,
                object_instance: 4_194_303,
                referenced_property_asn: Some(4),
            },
            HistoryTypeEvidence::RecordValueAsn { asn_type: 999 },
            HistoryTypeEvidence::ReferencedPropertyAsn { asn_type: 2 },
        ];
        assert_eq!(
            resolve_history_value_type(&evidence),
            Some(HistoryValueType::Unsigned)
        );
    }

    #[test]
    fn niagara_history_import_selects_sequence_or_reference_time_as_in_niagara() {
        let sequence = niagara_history_import_plan(3, false, 0, 90, 100, 10).unwrap();
        assert_eq!(sequence.range_type, NIAGARA_READ_RANGE_BY_SEQUENCE);
        assert_eq!(sequence.first_sequence, Some(91));
        assert_eq!(sequence.max_records_per_request, 10);
        let legacy = niagara_history_import_plan(2, false, 25, 0, 100, 10).unwrap();
        assert_eq!(legacy.range_type, NIAGARA_READ_RANGE_LEGACY_MODE);
        assert_eq!(legacy.first_sequence, None);
        assert_eq!(legacy.max_records_per_request, 25);
        let by_time = niagara_history_import_plan(5, true, 20, 0, 100, 10).unwrap();
        assert_eq!(by_time.range_type, NIAGARA_READ_RANGE_BY_REFERENCE_TIME);
        assert!(by_time.uses_reference_time);
        assert!(niagara_history_import_plan(3, false, 513, 0, 100, 10).is_none());
    }

    #[test]
    fn niagara_history_only_falls_back_on_unrecognized_service_reject() {
        assert_eq!(
            niagara_history_range_reject_fallback(
                NIAGARA_READ_RANGE_BY_SEQUENCE,
                NIAGARA_REJECT_REASON_UNRECOGNIZED_SERVICE
            ),
            Some(NIAGARA_READ_RANGE_BY_REFERENCE_TIME)
        );
        assert_eq!(
            niagara_history_range_reject_fallback(NIAGARA_READ_RANGE_LEGACY_MODE, 5),
            None
        );
        assert_eq!(
            niagara_history_range_reject_fallback(NIAGARA_READ_RANGE_LEGACY_MODE, 6),
            Some(NIAGARA_READ_RANGE_BY_REFERENCE_TIME)
        );
        assert_eq!(
            niagara_history_range_reject_fallback(NIAGARA_READ_RANGE_BY_REFERENCE_TIME, 6),
            Some(NIAGARA_READ_RANGE_BY_REFERENCE_TIME)
        );
    }

    #[test]
    fn niagara_history_next_sequence_matches_linear_and_wrapped_buffers() {
        assert_eq!(niagara_history_next_sequence(-1, 100, 10), Some(91));
        assert_eq!(niagara_history_next_sequence(90, 100, 10), Some(91));
        assert_eq!(niagara_history_next_sequence(10, 100, 10), Some(91));
        assert_eq!(niagara_history_next_sequence(100, 100, 10), None);
        assert_eq!(niagara_history_next_sequence(0, 100, 0), None);
        assert_eq!(
            niagara_history_next_sequence(4_294_967_294, 5, 10),
            Some(4_294_967_295)
        );
        assert_eq!(niagara_history_next_sequence(4_294_967_295, 5, 10), Some(1));
    }

    #[test]
    fn niagara_history_discovery_uses_present_value_object_type_rules_first() {
        let reference = |object_type| {
            Some(HistoryDiscoveryReference {
                object_type,
                object_instance: 17,
                property_id: BACNET_PROPERTY_PRESENT_VALUE,
            })
        };
        assert_eq!(
            resolve_history_record_category(reference(0), Some(4), Some(9)),
            HistoryRecordCategory::Numeric
        );
        assert_eq!(
            resolve_history_record_category(reference(3), Some(4), Some(9)),
            HistoryRecordCategory::Boolean
        );
        assert_eq!(
            resolve_history_record_category(reference(13), Some(4), Some(9)),
            HistoryRecordCategory::Enum
        );
    }

    #[test]
    fn niagara_history_discovery_falls_back_from_wildcard_reference_to_records() {
        let wildcard = Some(HistoryDiscoveryReference {
            object_type: 0,
            object_instance: 4_194_303,
            property_id: BACNET_PROPERTY_PRESENT_VALUE,
        });
        assert_eq!(
            resolve_history_record_category(wildcard, Some(4), Some(1)),
            HistoryRecordCategory::Numeric
        );
        assert_eq!(
            resolve_history_record_category(None, None, Some(9)),
            HistoryRecordCategory::Enum
        );
        assert_eq!(
            resolve_history_record_category(None, None, None),
            HistoryRecordCategory::Unknown
        );
    }

    #[test]
    fn niagara_device_discovery_filter_applies_network_and_instance_ranges_to_i_am() {
        let filter = BacnetDeviceDiscoveryFilter {
            all_networks: false,
            network_numbers: vec![10, 120],
            device_instance_range: Some((100, 200)),
        };
        assert_eq!(filter.validate(), Ok(()));
        assert!(filter.accepts_i_am(10, 100));
        assert!(filter.accepts_i_am(120, 200));
        assert!(!filter.accepts_i_am(11, 150));
        assert!(!filter.accepts_i_am(10, 99));
        assert!(!filter.accepts_i_am(10, 201));
    }

    #[test]
    fn niagara_global_discovery_accepts_any_network_with_default_instance_range() {
        let filter = BacnetDeviceDiscoveryFilter {
            all_networks: true,
            network_numbers: vec![],
            device_instance_range: None,
        };
        assert!(filter.accepts_i_am(0, 4_194_303));
        assert!(filter.accepts_i_am(65_534, 0));
        assert!(!filter.accepts_i_am(65_534, 4_194_304));
    }

    #[test]
    fn niagara_discovery_filter_rejects_ambiguous_network_and_instance_ranges() {
        let mut filter = BacnetDeviceDiscoveryFilter {
            all_networks: true,
            network_numbers: vec![10],
            device_instance_range: None,
        };
        assert_eq!(
            filter.validate(),
            Err(BacnetDeviceDiscoveryFilterError::ExplicitNetworksRequired)
        );
        filter.all_networks = false;
        filter.network_numbers = vec![10, 10];
        assert_eq!(
            filter.validate(),
            Err(BacnetDeviceDiscoveryFilterError::NetworksMustBeUnique)
        );
        filter.network_numbers = vec![10];
        filter.device_instance_range = Some((200, 100));
        assert_eq!(
            filter.validate(),
            Err(BacnetDeviceDiscoveryFilterError::InvalidDeviceInstanceRange)
        );
    }

    #[test]
    fn network_exposes_device_manager_not_a_standalone_discover_page() {
        let managers = manager_descriptors_for(BacnetManagerOwner::BacnetNetwork);
        assert!(managers.iter().any(|manager| {
            manager.id == BacnetManagerId::Device
                && manager.supports(BacnetManagerOperation::DiscoverDevices)
        }));
    }

    #[test]
    fn point_manager_is_attached_to_device_extension_and_folder() {
        for owner in [
            BacnetManagerOwner::BacnetPointDeviceExtension,
            BacnetManagerOwner::BacnetPointFolder,
        ] {
            assert!(manager_descriptors_for(owner)
                .iter()
                .any(|manager| manager.id == BacnetManagerId::Point));
        }
    }

    #[test]
    fn discovery_operations_map_to_worker_jobs_only() {
        assert_eq!(
            job_for_operation(BacnetManagerOperation::DiscoverDevices),
            Some(BacnetDiscoveryJob::Devices)
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::DiscoverTrendLogs),
            None
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::ImportPoints),
            None
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::LearnPoints),
            Some(BacnetDiscoveryJob::PointLearn)
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::DiscoverPoints),
            Some(BacnetDiscoveryJob::PointDiscover)
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::DiscoverPointFacets),
            Some(BacnetDiscoveryJob::PointFacets)
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::DiscoverPointArrayElements),
            Some(BacnetDiscoveryJob::PointArrayElements)
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::DiscoverPointArrayElements),
            Some("read_property_wire")
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::CheckPriorityArray),
            Some(BacnetDiscoveryJob::PriorityArray)
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::DiscoverConfiguration),
            None
        );
    }

    #[test]
    fn device_manager_routes_only_to_the_existing_c_worker_discover_command() {
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::DiscoverDevices),
            Some("discover")
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::LearnPoints),
            Some("read_object_list_page")
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::DiscoverPoints),
            Some("read_object_all_properties_rpm")
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::DiscoverPointFacets),
            Some("read_property_wire")
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::CheckPriorityArray),
            Some("read_property_wire")
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::DiscoverConfiguration),
            None
        );
    }

    #[test]
    fn device_manager_discovery_uses_selected_link_backend_without_new_manager() {
        use crate::bacnet_port_contract::{
            BacnetNetworkPort, BacnetPortIdentity, BacnetPortTransport, MstpNodeRole,
            MstpPortConfig, Rs485DirectionControl,
        };

        let port = BacnetNetworkPort {
            identity: BacnetPortIdentity {
                network_id: "plant/bacnet".into(),
                port_id: "mstp/level-1".into(),
                network_number: 120,
            },
            transport: BacnetPortTransport::Mstp,
            enabled: true,
            mstp: Some(MstpPortConfig {
                serial_port: "/dev/ttyUSB0".into(),
                baud_rate: 38_400,
                node_role: MstpNodeRole::Master,
                station_mac: 10,
                max_master: 127,
                max_info_frames: 1,
                direction_control: Rs485DirectionControl::KernelManaged,
            }),
        };
        let dispatch = resolve_manager_port_dispatch(
            BacnetManagerId::Device,
            BacnetManagerOwner::BacnetNetwork,
            BacnetManagerOperation::DiscoverDevices,
            &port,
        )
        .unwrap();
        assert_eq!(dispatch.port.network_id, "plant/bacnet");
        assert_eq!(dispatch.port.port_id, "mstp/level-1");
        assert_eq!(
            dispatch.port.backend,
            crate::bacnet_port_contract::BacnetPortWorkerBackend::BacnetCWorker
        );
        assert_eq!(dispatch.worker_ipc_kind, Some("discover"));
        assert_eq!(dispatch.manager, BacnetManagerId::Device);
    }

    #[test]
    fn manager_port_dispatch_rejects_wrong_owner_unsupported_operation_and_disabled_port() {
        use crate::bacnet_port_contract::{
            BacnetNetworkPort, BacnetPortIdentity, BacnetPortTransport,
        };
        let mut port = BacnetNetworkPort {
            identity: BacnetPortIdentity {
                network_id: "plant/bacnet".into(),
                port_id: "ip/main".into(),
                network_number: 10,
            },
            transport: BacnetPortTransport::Ip,
            enabled: true,
            mstp: None,
        };
        assert_eq!(
            resolve_manager_port_dispatch(
                BacnetManagerId::Point,
                BacnetManagerOwner::BacnetNetwork,
                BacnetManagerOperation::LearnPoints,
                &port,
            ),
            Err(BacnetManagerDispatchError::ManagerNotAttached)
        );
        assert_eq!(
            resolve_manager_port_dispatch(
                BacnetManagerId::Device,
                BacnetManagerOwner::BacnetNetwork,
                BacnetManagerOperation::LearnPoints,
                &port,
            ),
            Err(BacnetManagerDispatchError::OperationNotSupported)
        );
        port.enabled = false;
        assert_eq!(
            resolve_manager_port_dispatch(
                BacnetManagerId::Device,
                BacnetManagerOwner::BacnetNetwork,
                BacnetManagerOperation::DiscoverDevices,
                &port,
            ),
            Err(BacnetManagerDispatchError::DisabledPort)
        );
    }

    #[test]
    fn manager_operations_do_not_grant_authorization() {
        let descriptor = manager_descriptors_for(BacnetManagerOwner::BacnetNetwork)
            .into_iter()
            .find(|manager| manager.id == BacnetManagerId::Device)
            .expect("device manager descriptor");
        assert!(descriptor.supports(BacnetManagerOperation::AcceptDiscoveredDevice));
        // Authorization remains an Engineering command-service responsibility.
    }
}

// ---------------------------------------------------------------------------
// Niagara BBacnetDiscoverPointsJob response semantics (verified with javap -c).
// ---------------------------------------------------------------------------

/// Why Niagara leaves the RPM path and performs individual required-property
/// reads during initial Point Discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetPointRpmFallbackReason {
    ServiceNotAdvertised,
    RequestFailed,
    NullResponse,
}

/// Per-object RPM result disposition. A property-level access error is kept as
/// a discovery row; it is not silently converted into a value or whole-job
/// failure. Any RPM result with property ID ALL (8) triggers required-property reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetPointRpmDisposition {
    UseIndividualRequiredPropertyReads(BacnetPointRpmFallbackReason),
    PreserveRpmResults,
    RetryRequiredPropertiesAfterAllPropertyResult,
}

pub const BACNET_PROPERTY_ALL: u32 = 8;
pub const BACNET_PROPERTY_LIST: u32 = 371;

/// Mirrors BBacnetDiscoverPointsJob.discoverProperties().
pub fn point_discovery_rpm_disposition(
    service_advertised: bool,
    request_failed: bool,
    response_is_null: bool,
    all_property_result_seen: bool,
) -> BacnetPointRpmDisposition {
    if !service_advertised {
        return BacnetPointRpmDisposition::UseIndividualRequiredPropertyReads(
            BacnetPointRpmFallbackReason::ServiceNotAdvertised,
        );
    }
    if request_failed {
        return BacnetPointRpmDisposition::UseIndividualRequiredPropertyReads(
            BacnetPointRpmFallbackReason::RequestFailed,
        );
    }
    if response_is_null {
        return BacnetPointRpmDisposition::UseIndividualRequiredPropertyReads(
            BacnetPointRpmFallbackReason::NullResponse,
        );
    }
    if all_property_result_seen {
        return BacnetPointRpmDisposition::RetryRequiredPropertiesAfterAllPropertyResult;
    }
    BacnetPointRpmDisposition::PreserveRpmResults
}

/// A decoded RPM item retains its BACnet property identity and access error.
/// An access error has no value/facets; it must never be represented as a
/// successful null/zero/default value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetPointPropertyRead {
    pub property_id: u32,
    pub value: Option<Vec<u8>>,
    pub access_error: Option<String>,
}

impl BacnetPointPropertyRead {
    pub fn is_success(&self) -> bool {
        self.access_error.is_none() && self.value.is_some()
    }
}

/// Niagara's element discovery requests each array child using the child's
/// exact BACnet array index (not its row ordinal). BACnet array index zero is
/// the element-count read and is therefore not a discovered child.
pub fn point_array_element_read_indices(child_array_indices: &[u32]) -> Option<Vec<u32>> {
    if child_array_indices.contains(&0) {
        return None;
    }
    Some(child_array_indices.to_vec())
}

/// Exact facet-property lookup table from BacnetDiscoveryUtil's static
/// initializer. doDiscoverFacets separately adds `priPV` only for object
/// types 2 (Analog Value), 5 (Binary Value) and 19 (Multi-state Value) after a Priority_Array index-zero read. That probe is
/// not proof that writes are permitted or that the point is commandable.
/// Exact BBacnetDiscoverJob.getDiscoveryPropIds() mapping extracted from
/// bacnet-wb.jar. Every Learn object reads its name separately, then this
/// type-specific property and Description (28); unknown types use Present_Value.
pub const fn niagara_point_learn_property_ids(object_type: u32) -> [u32; 2] {
    let first = match object_type {
        8 => 112,
        9 => 36,
        10 => 42,
        15 => 17,
        16 => 92,
        18 => 125,
        20 | 25 | 27 => 141,
        29 => 208,
        _ => 85,
    };
    [first, 28]
}

pub fn point_facet_probe_property_ids(object_type: u32) -> Vec<u32> {
    let mut properties = crate::bacnet_property_metadata_catalog::BACNET_NIAGARA_PROPERTY_CATALOG
        .iter()
        .filter(|property| property.object_type == object_type && property.facet)
        .collect::<Vec<_>>();
    // Preserve Niagara BacnetDiscoveryUtil.getFacetProps order while deriving
    // membership and metadata from the XML PropertyInfo catalog.
    properties.sort_by_key(|property| match property.name {
        "resolution" => 0u8,
        "minPresValue" => 1,
        "maxPresValue" => 2,
        "units" => 3,
        "activeText" => 0,
        "inactiveText" => 1,
        "stateText" => 0,
        _ => 255,
    });
    properties
        .into_iter()
        .map(|property| property.property_id)
        .collect()
}

pub const BACNET_PROPERTY_PRIORITY_ARRAY: u32 = 87;
pub const BACNET_PROPERTY_RELINQUISH_DEFAULT: u32 = 104;
pub const BACNET_PROPERTY_ENGINEERING_UNITS: u32 = 117;
pub const BACNET_PROPERTY_POLARITY: u32 = 65;

pub const BACNET_PROPERTY_STATUS_FLAGS: u32 = 111;
pub const BACNET_PROPERTY_OUT_OF_SERVICE: u32 = 81;

/// Niagara's Priority_Array support flag is exactly the result of a successful
/// ReadProperty(87, array index 0). It is not a write authorization decision.
pub fn priority_array_probe_supported(read_succeeded: bool) -> bool {
    read_succeeded
}

#[cfg(test)]
mod niagara_point_discovery_contract_tests {
    use super::*;

    #[test]
    fn rpm_fallback_conditions_match_niagara_initial_discovery() {
        assert_eq!(BACNET_PROPERTY_ALL, 8);
        assert_eq!(BACNET_PROPERTY_LIST, 371);
        assert_eq!(
            point_discovery_rpm_disposition(false, false, false, false),
            BacnetPointRpmDisposition::UseIndividualRequiredPropertyReads(
                BacnetPointRpmFallbackReason::ServiceNotAdvertised
            )
        );
        assert_eq!(
            point_discovery_rpm_disposition(true, true, false, false),
            BacnetPointRpmDisposition::UseIndividualRequiredPropertyReads(
                BacnetPointRpmFallbackReason::RequestFailed
            )
        );
        assert_eq!(
            point_discovery_rpm_disposition(true, false, true, false),
            BacnetPointRpmDisposition::UseIndividualRequiredPropertyReads(
                BacnetPointRpmFallbackReason::NullResponse
            )
        );
        assert_eq!(
            point_discovery_rpm_disposition(true, false, false, true),
            BacnetPointRpmDisposition::RetryRequiredPropertiesAfterAllPropertyResult
        );
        assert_eq!(
            point_discovery_rpm_disposition(true, false, false, false),
            BacnetPointRpmDisposition::PreserveRpmResults
        );
    }

    #[test]
    fn property_access_errors_remain_errors_not_values() {
        let error = BacnetPointPropertyRead {
            property_id: 85,
            value: None,
            access_error: Some("property-not-available".into()),
        };
        assert!(!error.is_success());
        let value = BacnetPointPropertyRead {
            property_id: 85,
            value: Some(vec![0x3e, 0x42, 0x00, 0x00, 0x00, 0x3f]),
            access_error: None,
        };
        assert!(value.is_success());
    }

    #[test]
    fn array_children_use_their_bacnet_indices_and_exclude_count_index() {
        assert_eq!(
            point_array_element_read_indices(&[1, 2, 3]),
            Some(vec![1, 2, 3])
        );
        assert_eq!(point_array_element_read_indices(&[]), Some(vec![]));
        assert_eq!(point_array_element_read_indices(&[0, 1]), None);
    }

    #[test]
    fn facet_probe_matches_niagara_discovery_util_property_table() {
        let analog = vec![106, 69, 65, 117];
        let binary = vec![4, 46];
        let multi_state = vec![110];
        for object_type in [0, 1, 2, 45, 46, 48] {
            assert_eq!(point_facet_probe_property_ids(object_type), analog);
        }
        for object_type in [3, 4, 5] {
            assert_eq!(point_facet_probe_property_ids(object_type), binary);
        }
        for object_type in [13, 14, 19] {
            assert_eq!(point_facet_probe_property_ids(object_type), multi_state);
        }
        assert!(point_facet_probe_property_ids(6).is_empty());
    }

    #[test]
    fn priority_array_probe_reports_read_success_not_commandability() {
        assert!(priority_array_probe_supported(true));
        assert!(!priority_array_probe_supported(false));
    }
}

// ---------------------------------------------------------------------------
// Niagara BBacnetPoll / BBacnetMultiPoll scheduling semantics.
// Verified against bacnet-rt.jar bytecode; this is a Rust-owned scheduler
// contract. C workers receive already-selected protocol batches only.
// ---------------------------------------------------------------------------

/// Niagara tuning-policy polling buckets. Rates are milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NiagaraPollFrequency {
    Fast,
    Normal,
    Slow,
}

impl NiagaraPollFrequency {
    pub const fn interval_ms(self) -> u64 {
        match self {
            Self::Fast => 1_000,
            Self::Normal => 5_000,
            Self::Slow => 30_000,
        }
    }
}

/// Per-device ReadPropertyMultiple capability. Niagara keeps RPM support
/// on the remote Device and degrades it independently for each device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NiagaraRpmCapability {
    pub enabled: bool,
    pub max_apdu: u32,
}

impl NiagaraRpmCapability {
    pub fn new(max_apdu: u32) -> Self {
        Self {
            enabled: true,
            max_apdu,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NiagaraRpmReject {
    UnrecognizedService,
    BufferOverflow,
    Other(u8),
}

impl NiagaraRpmReject {
    /// Decode the BACnet Reject-PDU reason octet. Only reason 1 (buffer
    /// overflow) and reason 9 (unrecognized service) receive Niagara's
    /// automatic RPM downgrade; all other values remain explicit.
    pub const fn from_bacnet_reason(reason: u8) -> Self {
        match reason {
            1 => Self::BufferOverflow,
            9 => Self::UnrecognizedService,
            other => Self::Other(other),
        }
    }

    pub const fn bacnet_reason(self) -> u8 {
        match self {
            Self::BufferOverflow => 1,
            Self::UnrecognizedService => 9,
            Self::Other(reason) => reason,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NiagaraRpmRecovery {
    UseReadPropertyFallback,
    ReduceApduAndRetry,
    SplitPollList,
    NoAutomaticFallback,
}

/// Apply the BBacnetDevice.poll() reject handling verified in Niagara bytecode.
/// Reject 9 disables RPM for this device; reject 1 lowers its APDU ceiling by
/// five bytes and requests a smaller retry, disabling RPM at 50 bytes or less.
pub fn niagara_apply_rpm_reject(
    capability: &mut NiagaraRpmCapability,
    reject: NiagaraRpmReject,
) -> NiagaraRpmRecovery {
    match reject {
        NiagaraRpmReject::UnrecognizedService => {
            capability.enabled = false;
            NiagaraRpmRecovery::UseReadPropertyFallback
        }
        NiagaraRpmReject::BufferOverflow => {
            capability.max_apdu = capability.max_apdu.saturating_sub(5);
            if capability.max_apdu <= 50 {
                capability.enabled = false;
                NiagaraRpmRecovery::UseReadPropertyFallback
            } else {
                NiagaraRpmRecovery::ReduceApduAndRetry
            }
        }
        NiagaraRpmReject::Other(_) => NiagaraRpmRecovery::NoAutomaticFallback,
    }
}

/// Niagara BBacnetProxyExt subscription state. Numeric values are kept
/// stable for compatibility with the reference component's state encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NiagaraCovState {
    Unsubscribed = 0,
    Polled = 1,
    Cov = 2,
    CovPending = 3,
    PolledAfterCovFailure = 4,
    CovRenewalPending = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NiagaraCovPolicy {
    pub use_cov: bool,
    pub use_confirmed_cov: bool,
    pub subscription_lifetime_ms: u64,
}

impl Default for NiagaraCovPolicy {
    fn default() -> Self {
        Self {
            use_cov: false,
            use_confirmed_cov: true,
            subscription_lifetime_ms: 15 * 60 * 1_000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NiagaraCovAction {
    None,
    QueueSubscribe,
    QueueRenewal,
    ContinuePolling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NiagaraCovTransition {
    pub state: NiagaraCovState,
    pub action: NiagaraCovAction,
    pub retry_after_ms: Option<u64>,
}

/// BBacnetProxyExt.readSubscribed() permits COV only when the tuning policy
/// enables it, the device can add COV subscriptions, the BACnet object type
/// supports COV on that device, and the point targets Present_Value (85).
pub fn niagara_cov_is_eligible(
    use_cov: bool,
    device_can_add_cov: bool,
    object_type_supports_cov: bool,
    property_id: u32,
) -> bool {
    use_cov
        && device_can_add_cov
        && object_type_supports_cov
        && property_id == BACNET_PROPERTY_PRESENT_VALUE
}

/// Mirrors BBacnetProxyExt.doSubscribeCov(): initial states enter pending;
/// state 3 suppresses duplicate requests; failure and renewal states retry.
pub fn niagara_cov_request(
    state: NiagaraCovState,
    policy: NiagaraCovPolicy,
) -> NiagaraCovTransition {
    if !policy.use_cov {
        return NiagaraCovTransition {
            state: NiagaraCovState::Polled,
            action: NiagaraCovAction::ContinuePolling,
            retry_after_ms: None,
        };
    }
    match state {
        NiagaraCovState::Unsubscribed | NiagaraCovState::Polled => NiagaraCovTransition {
            state: NiagaraCovState::CovPending,
            action: NiagaraCovAction::QueueSubscribe,
            retry_after_ms: None,
        },
        NiagaraCovState::Cov => NiagaraCovTransition {
            state: NiagaraCovState::CovRenewalPending,
            action: NiagaraCovAction::QueueRenewal,
            retry_after_ms: None,
        },
        NiagaraCovState::CovPending => NiagaraCovTransition {
            state,
            action: NiagaraCovAction::None,
            retry_after_ms: None,
        },
        NiagaraCovState::PolledAfterCovFailure => NiagaraCovTransition {
            state,
            action: NiagaraCovAction::QueueSubscribe,
            retry_after_ms: None,
        },
        NiagaraCovState::CovRenewalPending => NiagaraCovTransition {
            state,
            action: NiagaraCovAction::QueueRenewal,
            retry_after_ms: None,
        },
    }
}

/// Apply the readSubscribed() eligibility gate before entering doSubscribeCov().
pub fn niagara_cov_request_for_point(
    state: NiagaraCovState,
    policy: NiagaraCovPolicy,
    device_can_add_cov: bool,
    object_type_supports_cov: bool,
    property_id: u32,
) -> NiagaraCovTransition {
    if !niagara_cov_is_eligible(
        policy.use_cov,
        device_can_add_cov,
        object_type_supports_cov,
        property_id,
    ) {
        return NiagaraCovTransition {
            state: NiagaraCovState::Polled,
            action: NiagaraCovAction::ContinuePolling,
            retry_after_ms: None,
        };
    }
    niagara_cov_request(state, policy)
}

/// Niagara retries a failed subscription after 10 seconds. Successful
/// subscriptions are renewed at half their lifetime, with a five-minute
/// minimum; a non-positive lifetime uses Niagara's 24-hour default.
pub fn niagara_cov_resubscribe_delay_ms(error: bool, lifetime_ms: i64) -> u64 {
    if error {
        return 10_000;
    }
    if lifetime_ms <= 0 {
        return 24 * 60 * 60 * 1_000;
    }
    ((lifetime_ms as u64) / 2).max(5 * 60 * 1_000)
}

/// Apply the result of an asynchronous SubscribeCOV request. A failed
/// subscription falls back to polling while preserving a bounded retry delay.
pub fn niagara_cov_subscribe_result(success: bool, lifetime_ms: i64) -> NiagaraCovTransition {
    if success {
        NiagaraCovTransition {
            state: NiagaraCovState::Cov,
            action: NiagaraCovAction::None,
            retry_after_ms: Some(niagara_cov_resubscribe_delay_ms(false, lifetime_ms)),
        }
    } else {
        NiagaraCovTransition {
            state: NiagaraCovState::PolledAfterCovFailure,
            action: NiagaraCovAction::ContinuePolling,
            retry_after_ms: Some(niagara_cov_resubscribe_delay_ms(true, lifetime_ms)),
        }
    }
}

/// One protocol property selected for a device poll batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NiagaraPollEntry {
    pub point_id: String,
    pub device_instance: u32,
    pub network_number: u16,
    /// Conservative encoded ReadAccessSpecification size estimate.
    pub estimated_data_size: u32,
}

/// A PollList never mixes BACnet Device Instances. Niagara also bounds it by
/// min(local_max_apdu, remote_max_apdu) - 5.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NiagaraPollList {
    pub device_instance: u32,
    pub network_number: u16,
    pub entries: Vec<NiagaraPollEntry>,
    pub estimated_data_size: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NiagaraPollPlanError {
    InvalidApdu,
    InvalidEntry,
}

/// Pack entries in input order into device-scoped PollLists. A single entry
/// larger than the negotiated payload budget is kept alone so the protocol
/// layer can return the authoritative BACnet error; it is never silently lost.
pub fn niagara_build_poll_lists(
    entries: &[NiagaraPollEntry],
    local_max_apdu: u32,
    remote_max_apdu: u32,
) -> Result<Vec<NiagaraPollList>, NiagaraPollPlanError> {
    let negotiated = local_max_apdu.min(remote_max_apdu);
    let budget = negotiated
        .checked_sub(5)
        .filter(|value| *value > 0)
        .ok_or(NiagaraPollPlanError::InvalidApdu)?;
    let mut result: Vec<NiagaraPollList> = Vec::new();
    let mut last_list_by_device: std::collections::BTreeMap<(u32, u16), usize> =
        std::collections::BTreeMap::new();
    for entry in entries {
        if entry.point_id.is_empty() || entry.device_instance > 4_194_302 {
            return Err(NiagaraPollPlanError::InvalidEntry);
        }
        let key = (entry.device_instance, entry.network_number);
        let append_index = last_list_by_device.get(&key).copied().filter(|index| {
            result[*index]
                .estimated_data_size
                .saturating_add(entry.estimated_data_size)
                <= budget
        });
        if let Some(index) = append_index {
            let list = &mut result[index];
            list.estimated_data_size = list
                .estimated_data_size
                .saturating_add(entry.estimated_data_size);
            list.entries.push(entry.clone());
        } else {
            let index = result.len();
            result.push(NiagaraPollList {
                device_instance: entry.device_instance,
                network_number: entry.network_number,
                entries: vec![entry.clone()],
                estimated_data_size: entry.estimated_data_size,
            });
            last_list_by_device.insert(key, index);
        }
    }
    Ok(result)
}

/// Optional Niagara BBacnetBalancedPollOrder: group by BACnet network and
/// interleave one PollList from each network in round-robin order.
pub fn niagara_balance_poll_order(lists: &[NiagaraPollList]) -> Vec<NiagaraPollList> {
    let mut networks: std::collections::BTreeMap<u16, std::collections::VecDeque<NiagaraPollList>> =
        std::collections::BTreeMap::new();
    for list in lists {
        networks
            .entry(list.network_number)
            .or_default()
            .push_back(list.clone());
    }
    let mut ordered = Vec::with_capacity(lists.len());
    while networks.values().any(|queue| !queue.is_empty()) {
        for queue in networks.values_mut() {
            if let Some(list) = queue.pop_front() {
                ordered.push(list);
            }
        }
    }
    ordered
}

/// A stateful, deterministic representation of Niagara's three poll queues.
/// One due PollList is selected per bucket per scheduler pass. The 5 ms
/// look-ahead and rate/queue-size spacing match BBacnetPoll.pollQueue().
#[derive(Clone, Debug, Default)]
pub struct NiagaraPollScheduler {
    fast: Vec<NiagaraPollList>,
    normal: Vec<NiagaraPollList>,
    slow: Vec<NiagaraPollList>,
    fast_cursor: usize,
    normal_cursor: usize,
    slow_cursor: usize,
    fast_next_ticks: u64,
    normal_next_ticks: u64,
    slow_next_ticks: u64,
    fast_last_poll_duration_ms: u64,
    normal_last_poll_duration_ms: u64,
    slow_last_poll_duration_ms: u64,
    dibs: Vec<NiagaraPollList>,
}

impl NiagaraPollScheduler {
    pub fn replace_bucket(&mut self, frequency: NiagaraPollFrequency, lists: Vec<NiagaraPollList>) {
        let (queue, cursor, next) = match frequency {
            NiagaraPollFrequency::Fast => (
                &mut self.fast,
                &mut self.fast_cursor,
                &mut self.fast_next_ticks,
            ),
            NiagaraPollFrequency::Normal => (
                &mut self.normal,
                &mut self.normal_cursor,
                &mut self.normal_next_ticks,
            ),
            NiagaraPollFrequency::Slow => (
                &mut self.slow,
                &mut self.slow_cursor,
                &mut self.slow_next_ticks,
            ),
        };
        *queue = lists;
        *cursor = 0;
        *next = 0;
        match frequency {
            NiagaraPollFrequency::Fast => self.fast_last_poll_duration_ms = 0,
            NiagaraPollFrequency::Normal => self.normal_last_poll_duration_ms = 0,
            NiagaraPollFrequency::Slow => self.slow_last_poll_duration_ms = 0,
        }
    }

    /// Niagara pollNow() pushes onto a priority stack; DIBS is LIFO.
    pub fn poll_now(&mut self, list: NiagaraPollList) {
        self.dibs.push(list);
    }

    pub fn pop_dibs(&mut self) -> Option<NiagaraPollList> {
        self.dibs.pop()
    }

    /// Returns at most one scheduled list from each due bucket, in Fast,
    /// Normal, Slow order. DIBS is deliberately drained separately first.
    pub fn poll_due(&mut self, now_ticks: u64) -> Vec<(NiagaraPollFrequency, NiagaraPollList)> {
        let mut due = Vec::with_capacity(3);
        Self::take_due(
            NiagaraPollFrequency::Fast,
            &self.fast,
            &mut self.fast_cursor,
            &mut self.fast_next_ticks,
            &mut self.fast_last_poll_duration_ms,
            now_ticks,
            &mut due,
        );
        Self::take_due(
            NiagaraPollFrequency::Normal,
            &self.normal,
            &mut self.normal_cursor,
            &mut self.normal_next_ticks,
            &mut self.normal_last_poll_duration_ms,
            now_ticks,
            &mut due,
        );
        Self::take_due(
            NiagaraPollFrequency::Slow,
            &self.slow,
            &mut self.slow_cursor,
            &mut self.slow_next_ticks,
            &mut self.slow_last_poll_duration_ms,
            now_ticks,
            &mut due,
        );
        due
    }

    fn take_due(
        frequency: NiagaraPollFrequency,
        queue: &[NiagaraPollList],
        cursor: &mut usize,
        next_ticks: &mut u64,
        last_poll_duration_ms: &mut u64,
        now_ticks: u64,
        output: &mut Vec<(NiagaraPollFrequency, NiagaraPollList)>,
    ) {
        if queue.is_empty() || *next_ticks > now_ticks.saturating_add(5) {
            return;
        }
        *cursor %= queue.len();
        let list = queue[*cursor].clone();
        *cursor = (*cursor + 1) % queue.len();
        let spacing =
            (frequency.interval_ms() / queue.len() as u64).saturating_sub(*last_poll_duration_ms);
        *next_ticks = now_ticks.saturating_add(spacing);
        output.push((frequency, list));
    }

    /// Retry a failed RPM poll using Niagara's adaptive split behavior.
    /// The right half is pushed first because DIBS is LIFO; callers therefore
    /// receive the left half first and preserve original point order.
    /// Returns false when Niagara's split threshold is not reached or the
    /// failed list contains only one entry; the caller must then apply the
    /// device-level RPM downgrade/fallback policy.
    pub fn retry_failed_poll_list(
        &mut self,
        list: &NiagaraPollList,
        failed_count: u32,
        split_count: u32,
    ) -> bool {
        let Some((left, right)) = niagara_split_failed_poll_list(list, failed_count, split_count)
        else {
            return false;
        };
        self.dibs.push(right);
        self.dibs.push(left);
        true
    }

    /// Record the measured duration of the most recently completed PollList.
    /// Niagara subtracts this processing time from the per-list bucket spacing.
    pub fn record_poll_duration(&mut self, frequency: NiagaraPollFrequency, duration_ms: u64) {
        let slot = match frequency {
            NiagaraPollFrequency::Fast => &mut self.fast_last_poll_duration_ms,
            NiagaraPollFrequency::Normal => &mut self.normal_last_poll_duration_ms,
            NiagaraPollFrequency::Slow => &mut self.slow_last_poll_duration_ms,
        };
        *slot = duration_ms;
    }

    pub fn dibs_len(&self) -> usize {
        self.dibs.len()
    }
}

/// Niagara BBacnetPoll defaults splitCount to zero: after the first failed
/// batch, a multi-entry PollList is divided into smaller lists for retry.
pub fn niagara_split_failed_poll_list(
    list: &NiagaraPollList,
    failed_count: u32,
    split_count: u32,
) -> Option<(NiagaraPollList, NiagaraPollList)> {
    if failed_count <= split_count || list.entries.len() < 2 {
        return None;
    }
    let middle = list.entries.len() / 2;
    let make = |entries: &[NiagaraPollEntry]| NiagaraPollList {
        device_instance: list.device_instance,
        network_number: list.network_number,
        entries: entries.to_vec(),
        estimated_data_size: entries.iter().fold(0_u32, |total, entry| {
            total.saturating_add(entry.estimated_data_size)
        }),
    };
    Some((make(&list.entries[..middle]), make(&list.entries[middle..])))
}

#[cfg(test)]
mod niagara_poll_scheduler_contract_tests {
    use super::*;

    fn entry(point: &str, device: u32, network: u16, size: u32) -> NiagaraPollEntry {
        NiagaraPollEntry {
            point_id: point.into(),
            device_instance: device,
            network_number: network,
            estimated_data_size: size,
        }
    }

    fn list(device: u32, network: u16, point: &str) -> NiagaraPollList {
        NiagaraPollList {
            device_instance: device,
            network_number: network,
            entries: vec![entry(point, device, network, 8)],
            estimated_data_size: 8,
        }
    }

    #[test]
    fn tuning_policy_rates_match_niagara_defaults() {
        assert_eq!(NiagaraPollFrequency::Fast.interval_ms(), 1_000);
        assert_eq!(NiagaraPollFrequency::Normal.interval_ms(), 5_000);
        assert_eq!(NiagaraPollFrequency::Slow.interval_ms(), 30_000);
    }

    #[test]
    fn poll_lists_are_device_scoped_and_respect_negotiated_apdu_budget() {
        let entries = vec![
            entry("a", 10, 1, 20),
            entry("b", 10, 1, 20),
            entry("c", 11, 1, 20),
            entry("d", 10, 1, 20),
        ];
        let lists = niagara_build_poll_lists(&entries, 75, 80).unwrap();
        assert_eq!(lists.len(), 2);
        assert_eq!(lists[0].entries.len(), 3);
        assert_eq!(lists[0].estimated_data_size, 60);
        assert_eq!(lists[0].device_instance, 10);
        assert_eq!(lists[1].device_instance, 11);
        assert_eq!(lists[1].estimated_data_size, 20);
    }

    #[test]
    fn balanced_order_round_robins_network_queues() {
        let lists = vec![
            list(1, 7, "a"),
            list(2, 7, "b"),
            list(3, 8, "c"),
            list(4, 9, "d"),
        ];
        let ordered = niagara_balance_poll_order(&lists);
        assert_eq!(
            ordered
                .iter()
                .map(|item| item.network_number)
                .collect::<Vec<_>>(),
            vec![7, 8, 9, 7]
        );
    }

    #[test]
    fn dibs_is_lifo_and_scheduled_buckets_are_fast_normal_slow() {
        let mut scheduler = NiagaraPollScheduler::default();
        scheduler.poll_now(list(1, 1, "first"));
        scheduler.poll_now(list(2, 1, "second"));
        assert_eq!(scheduler.pop_dibs().unwrap().device_instance, 2);
        scheduler.replace_bucket(NiagaraPollFrequency::Slow, vec![list(3, 1, "slow")]);
        scheduler.replace_bucket(NiagaraPollFrequency::Normal, vec![list(2, 1, "normal")]);
        scheduler.replace_bucket(NiagaraPollFrequency::Fast, vec![list(1, 1, "fast")]);
        let due = scheduler.poll_due(0);
        assert_eq!(
            due.iter()
                .map(|(frequency, _)| *frequency)
                .collect::<Vec<_>>(),
            vec![
                NiagaraPollFrequency::Fast,
                NiagaraPollFrequency::Normal,
                NiagaraPollFrequency::Slow
            ]
        );
    }

    #[test]
    fn bucket_spacing_uses_previous_poll_duration_and_round_robins_lists() {
        let mut scheduler = NiagaraPollScheduler::default();
        scheduler.replace_bucket(
            NiagaraPollFrequency::Fast,
            vec![list(1, 1, "first"), list(2, 1, "second")],
        );
        let first = scheduler.poll_due(0);
        assert_eq!(first[0].1.device_instance, 1);
        scheduler.record_poll_duration(NiagaraPollFrequency::Fast, 100);

        let second = scheduler.poll_due(500);
        assert_eq!(second[0].1.device_instance, 2);
        scheduler.record_poll_duration(NiagaraPollFrequency::Fast, 50);

        assert!(scheduler.poll_due(894).is_empty());
        let third = scheduler.poll_due(895);
        assert_eq!(third[0].1.device_instance, 1);
    }

    #[test]
    fn failed_poll_retry_splits_lifo_dibs_without_reordering_points() {
        let mut scheduler = NiagaraPollScheduler::default();
        let failed = NiagaraPollList {
            device_instance: 22,
            network_number: 3,
            entries: vec![
                entry("p1", 22, 3, 10),
                entry("p2", 22, 3, 12),
                entry("p3", 22, 3, 14),
                entry("p4", 22, 3, 16),
                entry("p5", 22, 3, 18),
            ],
            estimated_data_size: 70,
        };
        assert!(!scheduler.retry_failed_poll_list(&failed, 0, 0));
        assert!(scheduler.retry_failed_poll_list(&failed, 1, 0));
        assert_eq!(scheduler.dibs_len(), 2);

        let first = scheduler.pop_dibs().unwrap();
        let second = scheduler.pop_dibs().unwrap();
        assert_eq!(
            first
                .entries
                .iter()
                .map(|e| e.point_id.as_str())
                .collect::<Vec<_>>(),
            vec!["p1", "p2"]
        );
        assert_eq!(
            second
                .entries
                .iter()
                .map(|e| e.point_id.as_str())
                .collect::<Vec<_>>(),
            vec!["p3", "p4", "p5"]
        );
        assert_eq!(first.estimated_data_size, 22);
        assert_eq!(second.estimated_data_size, 48);
        assert_eq!(first.device_instance, 22);
        assert_eq!(second.network_number, 3);
    }

    #[test]
    fn failed_single_entry_poll_does_not_create_empty_retry_lists() {
        let mut scheduler = NiagaraPollScheduler::default();
        let single = list(5, 2, "only");
        assert!(!scheduler.retry_failed_poll_list(&single, 1, 0));
        assert_eq!(scheduler.dibs_len(), 0);
    }

    #[test]
    fn rpm_reject_nine_disables_only_the_device_rpm_path() {
        let mut capability = NiagaraRpmCapability::new(1_476);
        assert_eq!(
            niagara_apply_rpm_reject(&mut capability, NiagaraRpmReject::UnrecognizedService),
            NiagaraRpmRecovery::UseReadPropertyFallback
        );
        assert!(!capability.enabled);
        assert_eq!(capability.max_apdu, 1_476);
    }

    #[test]
    fn rpm_buffer_overflow_reduces_apdu_by_five_then_disables_at_fifty() {
        let mut capability = NiagaraRpmCapability::new(480);
        assert_eq!(
            niagara_apply_rpm_reject(&mut capability, NiagaraRpmReject::BufferOverflow),
            NiagaraRpmRecovery::ReduceApduAndRetry
        );
        assert_eq!(capability.max_apdu, 475);
        let mut edge = NiagaraRpmCapability::new(55);
        assert_eq!(
            niagara_apply_rpm_reject(&mut edge, NiagaraRpmReject::BufferOverflow),
            NiagaraRpmRecovery::UseReadPropertyFallback
        );
        assert_eq!(edge.max_apdu, 50);
        assert!(!edge.enabled);
    }

    #[test]
    fn unknown_rpm_reject_does_not_change_device_capability() {
        let mut capability = NiagaraRpmCapability::new(1_024);
        assert_eq!(
            niagara_apply_rpm_reject(&mut capability, NiagaraRpmReject::Other(7)),
            NiagaraRpmRecovery::NoAutomaticFallback
        );
        assert_eq!(capability, NiagaraRpmCapability::new(1_024));
    }

    #[test]
    fn cov_defaults_and_state_transitions_match_niagara() {
        let policy = NiagaraCovPolicy::default();
        assert!(!policy.use_cov);
        assert!(policy.use_confirmed_cov);
        assert_eq!(policy.subscription_lifetime_ms, 900_000);
        let initial = niagara_cov_request(
            NiagaraCovState::Polled,
            NiagaraCovPolicy {
                use_cov: true,
                ..policy
            },
        );
        assert_eq!(initial.state, NiagaraCovState::CovPending);
        assert_eq!(initial.action, NiagaraCovAction::QueueSubscribe);
        let failed_retry = niagara_cov_request(
            NiagaraCovState::PolledAfterCovFailure,
            NiagaraCovPolicy {
                use_cov: true,
                ..policy
            },
        );
        assert_eq!(failed_retry.state, NiagaraCovState::PolledAfterCovFailure);
        assert_eq!(failed_retry.action, NiagaraCovAction::QueueSubscribe);
        let renewal_retry = niagara_cov_request(
            NiagaraCovState::CovRenewalPending,
            NiagaraCovPolicy {
                use_cov: true,
                ..policy
            },
        );
        assert_eq!(renewal_retry.action, NiagaraCovAction::QueueRenewal);
        assert!(niagara_cov_is_eligible(
            true,
            true,
            true,
            BACNET_PROPERTY_PRESENT_VALUE
        ));
        assert!(!niagara_cov_is_eligible(true, true, true, 77));
        assert!(!niagara_cov_is_eligible(
            true,
            false,
            true,
            BACNET_PROPERTY_PRESENT_VALUE
        ));
        let ineligible = niagara_cov_request_for_point(
            NiagaraCovState::Polled,
            NiagaraCovPolicy {
                use_cov: true,
                ..policy
            },
            true,
            true,
            77,
        );
        assert_eq!(ineligible.state, NiagaraCovState::Polled);
        assert_eq!(ineligible.action, NiagaraCovAction::ContinuePolling);
        let active = niagara_cov_request(
            NiagaraCovState::Cov,
            NiagaraCovPolicy {
                use_cov: true,
                ..policy
            },
        );
        assert_eq!(active.state, NiagaraCovState::CovRenewalPending);
        assert_eq!(active.action, NiagaraCovAction::QueueRenewal);
        let failed = niagara_cov_subscribe_result(false, policy.subscription_lifetime_ms as i64);
        assert_eq!(failed.state, NiagaraCovState::PolledAfterCovFailure);
        assert_eq!(failed.retry_after_ms, Some(10_000));
        let renewed = niagara_cov_subscribe_result(true, policy.subscription_lifetime_ms as i64);
        assert_eq!(renewed.state, NiagaraCovState::Cov);
        assert_eq!(renewed.retry_after_ms, Some(450_000));
    }

    #[test]
    fn cov_renewal_delay_respects_minimum_and_zero_lifetime_default() {
        assert_eq!(niagara_cov_resubscribe_delay_ms(false, 60_000), 300_000);
        assert_eq!(niagara_cov_resubscribe_delay_ms(false, 0), 86_400_000);
        assert_eq!(niagara_cov_resubscribe_delay_ms(true, 900_000), 10_000);
    }

    #[test]
    fn scheduler_spacing_subtracts_measured_poll_duration_and_keeps_five_ms_lookahead() {
        let mut scheduler = NiagaraPollScheduler::default();
        scheduler.replace_bucket(NiagaraPollFrequency::Fast, vec![list(1, 1, "fast")]);
        assert_eq!(scheduler.poll_due(0).len(), 1);
        scheduler.record_poll_duration(NiagaraPollFrequency::Fast, 100);
        assert!(scheduler.poll_due(994).is_empty());
        assert_eq!(scheduler.poll_due(995).len(), 1);
        scheduler.record_poll_duration(NiagaraPollFrequency::Fast, 100);
        assert!(scheduler.poll_due(1_889).is_empty());
        assert_eq!(scheduler.poll_due(1_890).len(), 1);
    }

    #[test]
    fn failed_batch_splits_after_first_failure_by_default() {
        let batch = NiagaraPollList {
            device_instance: 22,
            network_number: 4,
            entries: vec![
                entry("a", 22, 4, 10),
                entry("b", 22, 4, 11),
                entry("c", 22, 4, 12),
            ],
            estimated_data_size: 33,
        };
        let (left, right) = niagara_split_failed_poll_list(&batch, 1, 0).unwrap();
        assert_eq!(left.entries.len(), 1);
        assert_eq!(right.entries.len(), 2);
        assert!(niagara_split_failed_poll_list(&batch, 1, 1).is_none());
    }
}

/// Verified Niagara 4.7 BACnet Point Manager / PointLearn semantics, expressed
/// as native Rust contracts. Source: bacnet-wb.jar classes
/// BBacnetPointManager and PointLearn (niagara.zip). This is metadata and
/// engineering policy only; protocol I/O remains in the BACnet C Worker.
pub mod niagara_point_manager_parity {
    /// Exact Niagara Point Manager column order (19 columns), including icon.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PointManagerColumn {
        Icon,
        Path,
        Name,
        Type,
        Out,
        Enabled,
        ObjectId,
        Property,
        Index,
        TuningPolicy,
        DataType,
        ReadStatus,
        WriteStatus,
        DeviceFacets,
        Facets,
        Conversion,
        ReadValue,
        WriteValue,
        FaultCause,
    }

    pub const NIAGARA_POINT_MANAGER_COLUMNS: [PointManagerColumn; 19] = [
        PointManagerColumn::Icon,
        PointManagerColumn::Path,
        PointManagerColumn::Name,
        PointManagerColumn::Type,
        PointManagerColumn::Out,
        PointManagerColumn::Enabled,
        PointManagerColumn::ObjectId,
        PointManagerColumn::Property,
        PointManagerColumn::Index,
        PointManagerColumn::TuningPolicy,
        PointManagerColumn::DataType,
        PointManagerColumn::ReadStatus,
        PointManagerColumn::WriteStatus,
        PointManagerColumn::DeviceFacets,
        PointManagerColumn::Facets,
        PointManagerColumn::Conversion,
        PointManagerColumn::ReadValue,
        PointManagerColumn::WriteValue,
        PointManagerColumn::FaultCause,
    ];

    /// Niagara Point Manager columns carry independent visibility/editability
    /// flags. Preserve the unusual EDITABLE|READONLY combinations: the table
    /// framework uses them for property-backed status/facet cells.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct PointManagerColumnContract {
        pub column: PointManagerColumn,
        pub property_path: Option<&'static str>,
        pub editable: bool,
        pub read_only: bool,
        pub unseen: bool,
    }

    pub const NIAGARA_POINT_MANAGER_COLUMN_CONTRACTS: [PointManagerColumnContract; 19] = [
        PointManagerColumnContract {
            column: PointManagerColumn::Icon,
            property_path: None,
            editable: false,
            read_only: false,
            unseen: false,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::Path,
            property_path: None,
            editable: false,
            read_only: true,
            unseen: true,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::Name,
            property_path: None,
            editable: true,
            read_only: false,
            unseen: false,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::Type,
            property_path: None,
            editable: true,
            read_only: false,
            unseen: true,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::Out,
            property_path: Some("out"),
            editable: false,
            read_only: true,
            unseen: false,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::Enabled,
            property_path: Some("proxyExt/enabled"),
            editable: true,
            read_only: false,
            unseen: true,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::ObjectId,
            property_path: Some("proxyExt/objectId"),
            editable: true,
            read_only: false,
            unseen: false,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::Property,
            property_path: Some("proxyExt/propertyId"),
            editable: true,
            read_only: false,
            unseen: false,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::Index,
            property_path: Some("proxyExt/propertyArrayIndex"),
            editable: true,
            read_only: false,
            unseen: false,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::TuningPolicy,
            property_path: Some("proxyExt/tuningPolicyName"),
            editable: true,
            read_only: false,
            unseen: true,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::DataType,
            property_path: Some("proxyExt/dataType"),
            editable: true,
            read_only: true,
            unseen: true,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::ReadStatus,
            property_path: Some("proxyExt/readStatus"),
            editable: true,
            read_only: true,
            unseen: false,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::WriteStatus,
            property_path: Some("proxyExt/writeStatus"),
            editable: true,
            read_only: true,
            unseen: false,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::DeviceFacets,
            property_path: Some("proxyExt/deviceFacets"),
            editable: true,
            read_only: true,
            unseen: true,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::Facets,
            property_path: Some("facets"),
            editable: true,
            read_only: false,
            unseen: true,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::Conversion,
            property_path: Some("proxyExt/conversion"),
            editable: true,
            read_only: false,
            unseen: true,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::ReadValue,
            property_path: Some("proxyExt/readValue"),
            editable: false,
            read_only: false,
            unseen: true,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::WriteValue,
            property_path: Some("proxyExt/writeValue"),
            editable: false,
            read_only: false,
            unseen: true,
        },
        PointManagerColumnContract {
            column: PointManagerColumn::FaultCause,
            property_path: Some("proxyExt/faultCause"),
            editable: false,
            read_only: false,
            unseen: true,
        },
    ];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PointLearnColumn {
        Icon,
        ObjectName,
        ObjectId,
        PropertyIdentifier,
        Index,
        Value,
        Description,
    }

    pub const NIAGARA_POINT_LEARN_COLUMNS: [PointLearnColumn; 7] = [
        PointLearnColumn::Icon,
        PointLearnColumn::ObjectName,
        PointLearnColumn::ObjectId,
        PointLearnColumn::PropertyIdentifier,
        PointLearnColumn::Index,
        PointLearnColumn::Value,
        PointLearnColumn::Description,
    ];

    /// Niagara component choices returned by PointLearn.toTypes().
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum LearnTargetType {
        NumericPoint,
        NumericWritable,
        BooleanPoint,
        BooleanWritable,
        EnumPoint,
        EnumWritable,
        StringPoint,
        StringWritable,
    }

    /// The discovery facts used by Niagara PointLearn.toTypes().
    /// ASN values are the PropertyInfo/AsnConst numeric tags from bacnet-rt.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct PointLearnCandidate {
        pub object_type: u32,
        pub property_id: u32,
        pub array_index: Option<u32>,
        pub asn_type: i32,
        pub declared_type: Option<String>,
    }

    /// Niagara HTML5's BacnetPointUxManager adds String Point/Writable
    /// after the ASN switch even when an ARRAY row has no positive element
    /// index. Classic Workbench PointLearn returns no candidates for that
    /// unindexed array row. Keep the two client contracts distinct.
    pub fn html5_to_types(candidate: &PointLearnCandidate) -> Vec<LearnTargetType> {
        if candidate.asn_type == -2 && candidate.array_index.is_none_or(|index| index == 0) {
            return vec![
                LearnTargetType::StringPoint,
                LearnTargetType::StringWritable,
            ];
        }
        to_types(candidate)
    }

    fn append_numeric(out: &mut Vec<LearnTargetType>, writable_first: bool) {
        if writable_first {
            out.extend([
                LearnTargetType::NumericWritable,
                LearnTargetType::NumericPoint,
            ]);
        } else {
            out.extend([
                LearnTargetType::NumericPoint,
                LearnTargetType::NumericWritable,
            ]);
        }
    }

    fn append_boolean(out: &mut Vec<LearnTargetType>, writable_first: bool) {
        if writable_first {
            out.extend([
                LearnTargetType::BooleanWritable,
                LearnTargetType::BooleanPoint,
            ]);
        } else {
            out.extend([
                LearnTargetType::BooleanPoint,
                LearnTargetType::BooleanWritable,
            ]);
        }
    }

    fn append_enum(out: &mut Vec<LearnTargetType>, writable_first: bool) {
        if writable_first {
            out.extend([LearnTargetType::EnumWritable, LearnTargetType::EnumPoint]);
        } else {
            out.extend([LearnTargetType::EnumPoint, LearnTargetType::EnumWritable]);
        }
    }

    fn append_string(out: &mut Vec<LearnTargetType>) {
        out.extend([
            LearnTargetType::StringPoint,
            LearnTargetType::StringWritable,
        ]);
    }

    /// Reproduces Niagara's ordered PointLearn.toTypes() decision tree.
    ///
    /// ASN 0, constructed and list values do not produce a target. ARRAY
    /// values require a positive array index. Unmapped tags use Niagara's
    /// String fallback. Scalar values use the
    /// declared PropertyInfo ASN type; enumerated BacnetBinaryPv is offered as
    /// Boolean before Enum. The writable-first preference is Niagara's object
    /// type rule, not evidence that a remote object accepted a write.
    pub fn to_types(candidate: &PointLearnCandidate) -> Vec<LearnTargetType> {
        let object_type = candidate.object_type;
        let mut out = Vec::new();

        match candidate.asn_type {
            0 | -1 | -3 => return out,
            -2 => {
                if candidate.array_index.is_none_or(|index| index == 0) {
                    return out;
                }
                match object_type {
                    1 | 2 => {
                        append_numeric(&mut out, true);
                        append_boolean(&mut out, true);
                        append_enum(&mut out, true);
                    }
                    4 | 5 => {
                        append_boolean(&mut out, true);
                        append_enum(&mut out, true);
                        append_numeric(&mut out, true);
                    }
                    14 | 19 => {
                        append_enum(&mut out, true);
                        append_numeric(&mut out, true);
                        append_boolean(&mut out, true);
                    }
                    _ => {
                        append_numeric(&mut out, false);
                        append_boolean(&mut out, false);
                        append_enum(&mut out, false);
                    }
                }
                append_string(&mut out);
                return out;
            }
            _ => {}
        }

        // Niagara prefers Writable first for Analog Output (1), Binary Output
        // (4), and Multi-state Output (14); all other object types prefer Point.
        let writable_first = matches!(object_type, 1 | 4 | 14);
        match candidate.asn_type {
            1 => append_boolean(&mut out, writable_first),
            2 | 3 => {
                append_enum(&mut out, writable_first);
                append_boolean(&mut out, writable_first);
            }
            4 | 5 => append_numeric(&mut out, writable_first),
            // BACnet real, octet, bit-string, date, time and other
            // non-scalar ASN tags are not mapped to numeric/boolean/enum.
            // Niagara still appends String Point/Writable after every
            // non-null scalar branch.
            6 | 7 | 8 | 10 | 11 | 12 => {}
            9 => {
                if candidate.declared_type.as_deref() == Some("bacnet:BacnetBinaryPv") {
                    append_boolean(&mut out, writable_first);
                }
                append_enum(&mut out, writable_first);
            }
            // Niagara's default switch branch reaches the common String tail.
            _ => {}
        }
        append_string(&mut out);
        out
    }

    /// Classic Niagara Workbench's PointLearn table omits the HTML5 icon column.
    pub const NIAGARA_WORKBENCH_POINT_LEARN_COLUMNS: [PointLearnColumn; 6] = [
        PointLearnColumn::ObjectName,
        PointLearnColumn::ObjectId,
        PointLearnColumn::PropertyIdentifier,
        PointLearnColumn::Index,
        PointLearnColumn::Value,
        PointLearnColumn::Description,
    ];

    /// Classic Niagara Workbench Point Manager uses the same engineering
    /// columns as HTML5 but omits the icon cell.
    pub const NIAGARA_WORKBENCH_POINT_MANAGER_COLUMNS: [PointManagerColumn; 18] = [
        PointManagerColumn::Path,
        PointManagerColumn::Name,
        PointManagerColumn::Type,
        PointManagerColumn::Out,
        PointManagerColumn::Enabled,
        PointManagerColumn::ObjectId,
        PointManagerColumn::Property,
        PointManagerColumn::Index,
        PointManagerColumn::TuningPolicy,
        PointManagerColumn::DataType,
        PointManagerColumn::ReadStatus,
        PointManagerColumn::WriteStatus,
        PointManagerColumn::DeviceFacets,
        PointManagerColumn::Facets,
        PointManagerColumn::Conversion,
        PointManagerColumn::ReadValue,
        PointManagerColumn::WriteValue,
        PointManagerColumn::FaultCause,
    ];

    /// HTML5 BacnetPointUxManager.getProposedValuesFromDiscovery() name
    /// proposal: raw Object_Name/ObjectId, property suffix except Present_Value,
    /// array suffix, then slash-to-dot replacement. SlotPath escaping is not
    /// performed in this HTML5 proposal function.
    pub fn html5_default_point_name(
        object_name: Option<&str>,
        object_id_display: &str,
        property_id: u32,
        property_identifier: &str,
        index: Option<&str>,
    ) -> String {
        let mut name = object_name
            .filter(|value| !value.is_empty())
            .unwrap_or(object_id_display)
            .to_owned();
        if property_id != 85 {
            name.push('-');
            name.push_str(property_identifier);
        }
        if let Some(index) = index.filter(|value| !value.is_empty()) {
            name.push('_');
            name.push_str(index);
        }
        name.replace('/', ".")
    }

    /// BACnet identity of a discovered PointLearn row.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct PointLearnIdentity {
        pub object_type: u32,
        pub object_instance: u32,
        pub property_id: u32,
        pub array_index: Option<u32>,
    }

    /// Existing component identity. Non-BACnet proxy extensions are explicitly
    /// excluded rather than being cast to a BACnet proxy extension.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ExistingBacnetPointIdentity {
        pub is_control_point: bool,
        pub has_bacnet_proxy_extension: bool,
        pub object_type: u32,
        pub object_instance: u32,
        pub property_id: u32,
        pub array_index: Option<u32>,
    }

    /// Mirrors PointLearn.isExisting(): component must be a ControlPoint with
    /// BacnetProxyExt and all three remote identity fields must match exactly.
    pub fn is_existing(
        candidate: &PointLearnIdentity,
        existing: &ExistingBacnetPointIdentity,
    ) -> bool {
        existing.is_control_point
            && existing.has_bacnet_proxy_extension
            && candidate.object_type == existing.object_type
            && candidate.object_instance == existing.object_instance
            && candidate.property_id == existing.property_id
            && candidate.array_index == existing.array_index
    }

    /// Niagara PointLearn.toRow default slot name: use Object_Name when
    /// present, otherwise the Object Identifier string; append non-Present_Value
    /// property and array index, replace '/' with '.', then SlotPath.escape.
    pub fn default_point_name(
        object_name: Option<&str>,
        object_id_text: &str,
        property_id: u32,
        property_identifier: &str,
        array_index: Option<u32>,
    ) -> String {
        let mut name = object_name
            .filter(|value| !value.is_empty())
            .unwrap_or(object_id_text)
            .to_owned();
        if property_id != 85 {
            name.push('-');
            name.push_str(property_identifier);
        }
        if let Some(index) = array_index {
            name.push('_');
            name.push_str(&index.to_string());
        }
        let normalized = name.replace('/', ".");
        crate::bacnet_manager_contract::niagara_device_config_manager_parity::slot_path_escape(
            &normalized,
        )
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PointReadStatus {
        Unsubscribed,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PointWriteStatus {
        ReadOnly,
        Writable,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct PointLearnRowDefaults {
        pub read_status: PointReadStatus,
        pub write_status: PointWriteStatus,
        /// Niagara only writes Enabled=false for a writable point on a
        /// commandable BACnet object (or a value object with Priority_Array).
        /// None means leave the component's default Enabled value unchanged.
        pub enabled_override: Option<bool>,
    }

    pub fn learn_row_defaults(
        writable_point: bool,
        object_type: u32,
        has_priority_array: bool,
    ) -> PointLearnRowDefaults {
        let commandable_object = matches!(object_type, 1 | 4 | 14)
            || (matches!(object_type, 2 | 5 | 19) && has_priority_array);
        PointLearnRowDefaults {
            read_status: PointReadStatus::Unsubscribed,
            write_status: if writable_point {
                PointWriteStatus::Writable
            } else {
                PointWriteStatus::ReadOnly
            },
            enabled_override: (writable_point && commandable_object).then_some(false),
        }
    }

    /// Niagara PropertyInfo facet-control policy used when constructing a
    /// newly learned point. "enum" follows the default non-empty-facets path
    /// after the enum range has been attached.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FacetControl {
        All,
        Units,
        None,
        Default,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ProxyFacetSlot {
        ObjectId,
        PropertyId,
        Other,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ProxyFacetSource {
        DeviceObjectTypeFacets,
        DevicePropertyIdFacets,
        ProxyExtensionDefault,
    }

    /// Mirrors HTML5 BacnetProxyExt.getFacets(): mounted BACnet points use
    /// the nearest device's dynamic enumeration facets for object/property
    /// identifiers; every other slot/context uses Driver ProxyExt defaults.
    pub fn proxy_facet_source(
        slot: ProxyFacetSlot,
        is_mounted: bool,
        containing_device_found: bool,
    ) -> ProxyFacetSource {
        if !is_mounted || !containing_device_found {
            return ProxyFacetSource::ProxyExtensionDefault;
        }
        match slot {
            ProxyFacetSlot::ObjectId => ProxyFacetSource::DeviceObjectTypeFacets,
            ProxyFacetSlot::PropertyId => ProxyFacetSource::DevicePropertyIdFacets,
            ProxyFacetSlot::Other => ProxyFacetSource::ProxyExtensionDefault,
        }
    }

    /// Niagara first uses the declared enum type's default range. An
    /// extensible PropertyInfo replaces that range with the connected
    /// BACnet device's enumerationList range for the declared type.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum EnumRangeSource {
        DeclaredType,
        DeviceEnumerationList,
    }

    pub fn enum_range_source(is_enum_property: bool, extensible: bool) -> Option<EnumRangeSource> {
        if !is_enum_property {
            None
        } else if extensible {
            Some(EnumRangeSource::DeviceEnumerationList)
        } else {
            Some(EnumRangeSource::DeclaredType)
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FacetSelection {
        KeepPointDefaults,
        AllDiscovered,
        UnitsOnly,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct PointFacetPlan {
        /// Selection copied to proxyExt/deviceFacets.
        pub device_facets: FacetSelection,
        /// Same selected facets, but with priPV removed before assigning to
        /// ControlPoint.facets.
        pub point_facets: FacetSelection,
        /// Attach the property's declared enum range before facet selection.
        pub attach_enum_range: bool,
        pub remove_pri_pv_from_point_facets: bool,
    }

    pub fn point_facet_plan(
        control: FacetControl,
        discovered_facets_nonempty: bool,
        is_enum_property: bool,
    ) -> PointFacetPlan {
        let selection = match control {
            FacetControl::All => FacetSelection::AllDiscovered,
            FacetControl::Units => FacetSelection::UnitsOnly,
            FacetControl::None => FacetSelection::KeepPointDefaults,
            FacetControl::Default if discovered_facets_nonempty => FacetSelection::AllDiscovered,
            FacetControl::Default => FacetSelection::KeepPointDefaults,
        };
        PointFacetPlan {
            device_facets: selection,
            point_facets: selection,
            attach_enum_range: is_enum_property,
            remove_pri_pv_from_point_facets: true,
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ControlPointKind {
        Boolean,
        Numeric,
        Enum,
        String,
        Other,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum BacnetProxyExtensionKind {
        Boolean,
        Numeric,
        Enum,
        String,
        Null,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum DefaultFacetProfile {
        BooleanTrueFalse,
        NumericNullUnitsPrecisionOneUnbounded,
        EnumDefaultRange,
        GenericDefault,
    }

    pub fn proxy_extension_for(point_kind: ControlPointKind) -> BacnetProxyExtensionKind {
        match point_kind {
            ControlPointKind::Boolean => BacnetProxyExtensionKind::Boolean,
            ControlPointKind::Numeric => BacnetProxyExtensionKind::Numeric,
            ControlPointKind::Enum => BacnetProxyExtensionKind::Enum,
            ControlPointKind::String => BacnetProxyExtensionKind::String,
            ControlPointKind::Other => BacnetProxyExtensionKind::Null,
        }
    }

    pub fn default_facet_profile(point_kind: ControlPointKind) -> DefaultFacetProfile {
        match point_kind {
            ControlPointKind::Boolean => DefaultFacetProfile::BooleanTrueFalse,
            ControlPointKind::Numeric => DefaultFacetProfile::NumericNullUnitsPrecisionOneUnbounded,
            ControlPointKind::Enum => DefaultFacetProfile::EnumDefaultRange,
            ControlPointKind::String | ControlPointKind::Other => {
                DefaultFacetProfile::GenericDefault
            }
        }
    }

    pub fn proxy_extension_copies_facets_to_device_facets(
        proxy_extension: BacnetProxyExtensionKind,
    ) -> bool {
        proxy_extension != BacnetProxyExtensionKind::Null
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn candidate(object_type: u32, asn_type: i32) -> PointLearnCandidate {
            PointLearnCandidate {
                object_type,
                property_id: 85,
                array_index: None,
                asn_type,
                declared_type: None,
            }
        }

        #[test]
        fn default_names_and_row_defaults_match_niagara_point_learn() {
            assert_eq!(
                default_point_name(
                    Some("AHU/Supply Fan"),
                    "analogInput:1",
                    85,
                    "presentValue",
                    None
                ),
                "AHU$2eSupply$20Fan"
            );
            assert_eq!(
                default_point_name(None, "analogInput:1", 87, "priorityArray", Some(2)),
                "analogInput$3a1$2dpriorityArray_2"
            );
            let writable_output = learn_row_defaults(true, 1, false);
            assert_eq!(writable_output.write_status, PointWriteStatus::Writable);
            assert_eq!(writable_output.enabled_override, Some(false));
            assert_eq!(writable_output.read_status, PointReadStatus::Unsubscribed);
            assert_eq!(learn_row_defaults(true, 2, false).enabled_override, None);
            assert_eq!(
                learn_row_defaults(true, 2, true).enabled_override,
                Some(false)
            );
        }

        #[test]
        fn point_facets_follow_niagara_property_info_policy() {
            let all = point_facet_plan(FacetControl::All, false, true);
            assert_eq!(all.device_facets, FacetSelection::AllDiscovered);
            assert!(all.attach_enum_range);
            assert!(all.remove_pri_pv_from_point_facets);

            let units = point_facet_plan(FacetControl::Units, true, false);
            assert_eq!(units.device_facets, FacetSelection::UnitsOnly);
            assert_eq!(units.point_facets, FacetSelection::UnitsOnly);

            let none = point_facet_plan(FacetControl::None, true, false);
            assert_eq!(none.device_facets, FacetSelection::KeepPointDefaults);

            assert_eq!(enum_range_source(false, true), None);
            assert_eq!(
                enum_range_source(true, false),
                Some(EnumRangeSource::DeclaredType)
            );
            assert_eq!(
                enum_range_source(true, true),
                Some(EnumRangeSource::DeviceEnumerationList)
            );
            assert_eq!(
                proxy_facet_source(ProxyFacetSlot::ObjectId, true, true),
                ProxyFacetSource::DeviceObjectTypeFacets
            );
            assert_eq!(
                proxy_facet_source(ProxyFacetSlot::PropertyId, true, true),
                ProxyFacetSource::DevicePropertyIdFacets
            );
            assert_eq!(
                proxy_facet_source(ProxyFacetSlot::ObjectId, false, true),
                ProxyFacetSource::ProxyExtensionDefault
            );
            assert_eq!(
                proxy_facet_source(ProxyFacetSlot::Other, true, true),
                ProxyFacetSource::ProxyExtensionDefault
            );

            let default_with_facets = point_facet_plan(FacetControl::Default, true, false);
            assert_eq!(
                default_with_facets.device_facets,
                FacetSelection::AllDiscovered
            );
            let default_without_facets = point_facet_plan(FacetControl::Default, false, false);
            assert_eq!(
                default_without_facets.device_facets,
                FacetSelection::KeepPointDefaults
            );
        }

        #[test]
        fn point_manager_selects_typed_proxy_extensions_and_default_facets() {
            assert_eq!(
                proxy_extension_for(ControlPointKind::Boolean),
                BacnetProxyExtensionKind::Boolean
            );
            assert_eq!(
                proxy_extension_for(ControlPointKind::Numeric),
                BacnetProxyExtensionKind::Numeric
            );
            assert_eq!(
                default_facet_profile(ControlPointKind::Numeric),
                DefaultFacetProfile::NumericNullUnitsPrecisionOneUnbounded
            );
            assert_eq!(
                default_facet_profile(ControlPointKind::Enum),
                DefaultFacetProfile::EnumDefaultRange
            );
            assert!(proxy_extension_copies_facets_to_device_facets(
                BacnetProxyExtensionKind::Boolean
            ));
            assert!(!proxy_extension_copies_facets_to_device_facets(
                BacnetProxyExtensionKind::Null
            ));
        }

        #[test]
        fn point_manager_columns_match_niagara_order_and_count() {
            assert_eq!(NIAGARA_POINT_MANAGER_COLUMNS.len(), 19);
            assert_eq!(NIAGARA_POINT_MANAGER_COLUMNS[0], PointManagerColumn::Icon);
            assert_eq!(NIAGARA_POINT_MANAGER_COLUMNS[1], PointManagerColumn::Path);
            assert_eq!(
                NIAGARA_POINT_MANAGER_COLUMNS[5],
                PointManagerColumn::Enabled
            );
            assert_eq!(
                NIAGARA_POINT_MANAGER_COLUMNS[10],
                PointManagerColumn::DataType
            );
            assert_eq!(
                NIAGARA_POINT_MANAGER_COLUMNS[18],
                PointManagerColumn::FaultCause
            );
        }

        #[test]
        fn html5_point_learn_name_matches_ux_proposal_rules() {
            assert_eq!(
                html5_default_point_name(
                    Some("AHU/Supply Fan"),
                    "analogInput:1",
                    85,
                    "presentValue",
                    None
                ),
                "AHU.Supply Fan"
            );
            assert_eq!(
                html5_default_point_name(None, "analogInput:1", 87, "outOfService", Some("2")),
                "analogInput:1-outOfService_2"
            );
            assert_eq!(
                super::super::niagara_device_learn_parity::html5_device_learn_default_name(
                    "AHU/Device 1"
                ),
                "AHU/Device 1"
            );
        }

        #[test]
        fn point_manager_columns_preserve_niagara_property_paths_and_flags() {
            assert_eq!(NIAGARA_POINT_MANAGER_COLUMN_CONTRACTS.len(), 19);
            let enabled = NIAGARA_POINT_MANAGER_COLUMN_CONTRACTS[5];
            assert_eq!(enabled.property_path, Some("proxyExt/enabled"));
            assert!(enabled.editable && enabled.unseen);
            let read_status = NIAGARA_POINT_MANAGER_COLUMN_CONTRACTS[11];
            assert!(read_status.editable && read_status.read_only);
            assert!(!read_status.unseen);
            assert_eq!(
                NIAGARA_POINT_LEARN_COLUMNS,
                [
                    PointLearnColumn::Icon,
                    PointLearnColumn::ObjectName,
                    PointLearnColumn::ObjectId,
                    PointLearnColumn::PropertyIdentifier,
                    PointLearnColumn::Index,
                    PointLearnColumn::Value,
                    PointLearnColumn::Description,
                ]
            );
        }

        #[test]
        fn scalar_type_choices_follow_niagara_asn_and_output_preference() {
            assert_eq!(
                to_types(&candidate(0, 4)),
                vec![
                    LearnTargetType::NumericPoint,
                    LearnTargetType::NumericWritable,
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
            assert_eq!(
                to_types(&candidate(1, 4)),
                vec![
                    LearnTargetType::NumericWritable,
                    LearnTargetType::NumericPoint,
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
            assert_eq!(
                to_types(&candidate(3, 1)),
                vec![
                    LearnTargetType::BooleanPoint,
                    LearnTargetType::BooleanWritable,
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
            assert_eq!(
                to_types(&candidate(2, 2)),
                vec![
                    LearnTargetType::EnumPoint,
                    LearnTargetType::EnumWritable,
                    LearnTargetType::BooleanPoint,
                    LearnTargetType::BooleanWritable,
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
        }

        #[test]
        fn binary_present_value_enum_offers_boolean_before_enum() {
            let mut item = candidate(5, 9);
            item.declared_type = Some("bacnet:BacnetBinaryPv".into());
            assert_eq!(
                to_types(&item),
                vec![
                    LearnTargetType::BooleanPoint,
                    LearnTargetType::BooleanWritable,
                    LearnTargetType::EnumPoint,
                    LearnTargetType::EnumWritable,
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
        }

        #[test]
        fn html5_unindexed_array_rows_keep_the_string_fallback() {
            let array = candidate(1, -2);
            assert!(to_types(&array).is_empty());
            assert_eq!(
                html5_to_types(&array),
                vec![
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
            let mut array_length = array.clone();
            array_length.array_index = Some(0);
            assert_eq!(
                html5_to_types(&array_length),
                vec![
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
        }

        #[test]
        fn constructed_and_unindexed_array_properties_are_not_learnable() {
            assert!(to_types(&candidate(0, 0)).is_empty());
            assert!(to_types(&candidate(0, -1)).is_empty());
            assert!(to_types(&candidate(0, -3)).is_empty());
            assert_eq!(
                to_types(&candidate(0, -4)),
                vec![
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
            assert_eq!(
                to_types(&candidate(0, -5)),
                vec![
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
            let mut array = candidate(1, -2);
            assert!(to_types(&array).is_empty());
            array.array_index = Some(0);
            assert!(to_types(&array).is_empty());
        }

        #[test]
        fn indexed_array_type_order_matches_object_class() {
            let mut array = candidate(1, -2);
            array.array_index = Some(1);
            assert_eq!(
                to_types(&array),
                vec![
                    LearnTargetType::NumericWritable,
                    LearnTargetType::NumericPoint,
                    LearnTargetType::BooleanWritable,
                    LearnTargetType::BooleanPoint,
                    LearnTargetType::EnumWritable,
                    LearnTargetType::EnumPoint,
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
            array.object_type = 6;
            assert_eq!(
                to_types(&array),
                vec![
                    LearnTargetType::NumericPoint,
                    LearnTargetType::NumericWritable,
                    LearnTargetType::BooleanPoint,
                    LearnTargetType::BooleanWritable,
                    LearnTargetType::EnumPoint,
                    LearnTargetType::EnumWritable,
                    LearnTargetType::StringPoint,
                    LearnTargetType::StringWritable
                ]
            );
        }

        #[test]
        fn existing_point_requires_exact_object_property_and_array_identity() {
            let candidate = PointLearnIdentity {
                object_type: 0,
                object_instance: 17,
                property_id: 85,
                array_index: None,
            };
            let existing = ExistingBacnetPointIdentity {
                is_control_point: true,
                has_bacnet_proxy_extension: true,
                object_type: 0,
                object_instance: 17,
                property_id: 85,
                array_index: None,
            };
            assert!(is_existing(&candidate, &existing));
            let mut other = existing.clone();
            other.array_index = Some(1);
            assert!(!is_existing(&candidate, &other));
            other = existing.clone();
            other.property_id = 103;
            assert!(!is_existing(&candidate, &other));
            other = existing.clone();
            other.object_instance = 18;
            assert!(!is_existing(&candidate, &other));
            other = existing.clone();
            other.has_bacnet_proxy_extension = false;
            assert!(!is_existing(&candidate, &other));
        }
    }
}

/// Niagara 4.7 BACnet Device Manager Learn table and identity semantics,
/// extracted from bacnet-wb.jar: BacnetDeviceLearn.
pub mod niagara_device_learn_parity {
    /// Exact Niagara Device Learn column order (15 columns), including icon.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum DeviceLearnColumn {
        Icon,
        Name,
        ObjectId,
        Network,
        Address,
        VendorName,
        ModelName,
        MaxApdu,
        Segmentation,
        VendorId,
        Size,
        CharacterSet,
        FirmwareRevision,
        ApplicationSoftwareVersion,
        Duplicate,
    }

    pub const NIAGARA_DEVICE_LEARN_COLUMNS: [DeviceLearnColumn; 15] = [
        DeviceLearnColumn::Icon,
        DeviceLearnColumn::Name,
        DeviceLearnColumn::ObjectId,
        DeviceLearnColumn::Network,
        DeviceLearnColumn::Address,
        DeviceLearnColumn::VendorName,
        DeviceLearnColumn::ModelName,
        DeviceLearnColumn::MaxApdu,
        DeviceLearnColumn::Segmentation,
        DeviceLearnColumn::VendorId,
        DeviceLearnColumn::Size,
        DeviceLearnColumn::CharacterSet,
        DeviceLearnColumn::FirmwareRevision,
        DeviceLearnColumn::ApplicationSoftwareVersion,
        DeviceLearnColumn::Duplicate,
    ];

    /// Classic Workbench Learn has 14 columns (no icon) and places Duplicate
    /// immediately after Address. HTML5 uses the 15-column ordering above,
    /// with Duplicate at the end.
    pub const NIAGARA_WORKBENCH_DEVICE_LEARN_COLUMNS: [DeviceLearnColumn; 14] = [
        DeviceLearnColumn::Name,
        DeviceLearnColumn::ObjectId,
        DeviceLearnColumn::Network,
        DeviceLearnColumn::Address,
        DeviceLearnColumn::Duplicate,
        DeviceLearnColumn::VendorName,
        DeviceLearnColumn::ModelName,
        DeviceLearnColumn::MaxApdu,
        DeviceLearnColumn::Segmentation,
        DeviceLearnColumn::VendorId,
        DeviceLearnColumn::Size,
        DeviceLearnColumn::CharacterSet,
        DeviceLearnColumn::FirmwareRevision,
        DeviceLearnColumn::ApplicationSoftwareVersion,
    ];

    /// Niagara BDeviceDiscoveryConfig filter. Its default device range is
    /// exactly 0..=4_194_302; all-network selection bypasses DNET filtering.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct DeviceDiscoveryFilter {
        pub device_low_limit: u32,
        pub device_high_limit: u32,
        pub default_device_range: bool,
        pub all_networks: bool,
        pub selected_network_numbers: Vec<u16>,
    }

    impl DeviceDiscoveryFilter {
        pub fn niagara_default() -> Self {
            Self {
                device_low_limit: 0,
                device_high_limit: 4_194_302,
                default_device_range: true,
                all_networks: true,
                selected_network_numbers: Vec::new(),
            }
        }

        pub fn accepts_i_am(&self, device_instance: u32, network_number: u16) -> bool {
            let in_device_range = if self.default_device_range {
                (0..=4_194_302).contains(&device_instance)
            } else {
                (self.device_low_limit..=self.device_high_limit).contains(&device_instance)
            };
            let in_network_range =
                self.all_networks || self.selected_network_numbers.contains(&network_number);
            in_device_range && in_network_range
        }
    }

    /// Niagara first flags repeated I-Am instance numbers, then marks all
    /// rows sharing an exact Device Object Identifier as duplicates too.
    /// The instance-number check intentionally ignores DNET and object type.
    pub fn is_duplicate_i_am_instance(existing_instances: &[u32], candidate_instance: u32) -> bool {
        existing_instances.contains(&candidate_instance)
    }

    pub const NIAGARA_DEVICE_DISCOVERY_DEFAULT_WAIT_SECONDS: u16 = 10;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct BacnetDeviceObjectIdentity {
        pub object_type: u32,
        pub object_instance: u32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ExistingDeviceIdentity {
        pub is_bacnet_device: bool,
        pub object_type: u32,
        pub object_instance: u32,
    }

    /// Niagara BacnetDeviceLearn.isMatchable() accepts every candidate row.
    pub fn is_matchable() -> bool {
        true
    }

    /// Niagara isExisting() requires a BACnet Device component and compares
    /// only its BACnet Device Object Identifier (type + instance).
    pub fn is_existing(
        candidate: BacnetDeviceObjectIdentity,
        existing: ExistingDeviceIdentity,
    ) -> bool {
        existing.is_bacnet_device
            && candidate.object_type == existing.object_type
            && candidate.object_instance == existing.object_instance
    }

    /// HTML5 BacnetDeviceUxManager proposes the discovered deviceName
    /// verbatim; classic Workbench applies SlotPath.escape instead.
    pub fn html5_device_learn_default_name(device_name: &str) -> String {
        device_name.to_owned()
    }

    /// Device Learn's additional Use COV cell is derived from the device's
    /// Services_Supported subscribeCov bit at Niagara's bit index 5. It is not
    /// inferred from a point's COV subscription state.
    pub const NIAGARA_SUBSCRIBE_COV_BIT_INDEX: usize = 5;

    pub fn use_cov_from_services_supported(subscribe_cov_supported: bool) -> bool {
        subscribe_cov_supported
    }

    pub fn use_cov_from_services_supported_bits(bits: &[bool]) -> bool {
        bits.get(NIAGARA_SUBSCRIBE_COV_BIT_INDEX)
            .copied()
            .unwrap_or(false)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn device_learn_columns_match_niagara_order_and_count() {
            assert_eq!(NIAGARA_DEVICE_LEARN_COLUMNS.len(), 15);
            assert_eq!(NIAGARA_DEVICE_LEARN_COLUMNS[0], DeviceLearnColumn::Icon);
            assert_eq!(NIAGARA_DEVICE_LEARN_COLUMNS[1], DeviceLearnColumn::Name);
            assert_eq!(NIAGARA_DEVICE_LEARN_COLUMNS[3], DeviceLearnColumn::Network);
            assert_eq!(
                NIAGARA_DEVICE_LEARN_COLUMNS[14],
                DeviceLearnColumn::Duplicate
            );
            assert_eq!(
                NIAGARA_DEVICE_LEARN_COLUMNS[13],
                DeviceLearnColumn::ApplicationSoftwareVersion
            );
        }

        #[test]
        fn workbench_and_html5_learn_tables_keep_their_distinct_column_orders() {
            assert_eq!(NIAGARA_WORKBENCH_DEVICE_LEARN_COLUMNS.len(), 14);
            assert_eq!(
                NIAGARA_WORKBENCH_DEVICE_LEARN_COLUMNS[4],
                DeviceLearnColumn::Duplicate
            );
            assert_eq!(NIAGARA_DEVICE_LEARN_COLUMNS[0], DeviceLearnColumn::Icon);
            assert_eq!(
                NIAGARA_DEVICE_LEARN_COLUMNS[14],
                DeviceLearnColumn::Duplicate
            );
            assert_eq!(
                super::super::niagara_point_manager_parity::NIAGARA_WORKBENCH_POINT_LEARN_COLUMNS
                    .len(),
                6
            );
            assert_eq!(
                super::super::niagara_point_manager_parity::NIAGARA_POINT_LEARN_COLUMNS.len(),
                7
            );
            assert_eq!(
                super::super::niagara_point_manager_parity::NIAGARA_WORKBENCH_POINT_MANAGER_COLUMNS
                    .len(),
                18
            );
            assert_eq!(
                super::super::niagara_point_manager_parity::NIAGARA_POINT_MANAGER_COLUMNS.len(),
                19
            );
        }

        #[test]
        fn device_discovery_filters_match_niagara_ranges_and_network_selection() {
            let default = DeviceDiscoveryFilter::niagara_default();
            assert!(default.accepts_i_am(0, 0));
            assert!(default.accepts_i_am(4_194_302, 65_534));
            assert!(!default.accepts_i_am(4_194_303, 0));
            assert_eq!(NIAGARA_DEVICE_DISCOVERY_DEFAULT_WAIT_SECONDS, 10);

            let selected = DeviceDiscoveryFilter {
                device_low_limit: 100,
                device_high_limit: 200,
                default_device_range: false,
                all_networks: false,
                selected_network_numbers: vec![10, 20],
            };
            assert!(selected.accepts_i_am(100, 10));
            assert!(selected.accepts_i_am(200, 20));
            assert!(!selected.accepts_i_am(99, 10));
            assert!(!selected.accepts_i_am(150, 30));
            assert!(is_duplicate_i_am_instance(&[17, 18], 17));
            assert!(!is_duplicate_i_am_instance(&[17, 18], 19));
        }

        #[test]
        fn device_manager_columns_preserve_niagara_paths_and_flags() {
            assert_eq!(super::super::niagara_device_config_manager_parity::NIAGARA_DEVICE_MANAGER_COLUMN_CONTRACTS.len(), 19);
            assert_eq!(
                super::super::niagara_device_config_manager_parity::NIAGARA_DEVICE_MANAGER_COLUMN_CONTRACTS[5].property_path,
                Some("address/networkNumber")
            );
            let enabled = super::super::niagara_device_config_manager_parity::NIAGARA_DEVICE_MANAGER_COLUMN_CONTRACTS[14];
            assert!(enabled.editable && enabled.unseen);
            let status = super::super::niagara_device_config_manager_parity::NIAGARA_DEVICE_MANAGER_COLUMN_CONTRACTS[4];
            assert!(status.read_only && !status.editable);
            let use_cov = super::super::niagara_device_config_manager_parity::NIAGARA_DEVICE_MANAGER_COLUMN_CONTRACTS[16];
            assert!(use_cov.editable && use_cov.unseen);
        }

        #[test]
        fn device_manager_html5_and_workbench_columns_keep_distinct_leading_fields() {
            assert_eq!(
                super::super::niagara_device_config_manager_parity::NIAGARA_DEVICE_MANAGER_COLUMNS
                    .len(),
                19
            );
            assert_eq!(
                super::super::niagara_device_config_manager_parity::NIAGARA_DEVICE_MANAGER_COLUMNS
                    [0],
                super::super::niagara_device_config_manager_parity::DeviceManagerColumn::Icon
            );
            assert_eq!(
                super::super::niagara_device_config_manager_parity::NIAGARA_DEVICE_MANAGER_COLUMNS
                    [1],
                super::super::niagara_device_config_manager_parity::DeviceManagerColumn::Name
            );
            assert_eq!(
                super::super::niagara_device_config_manager_parity::NIAGARA_DEVICE_MANAGER_COLUMNS
                    [14],
                super::super::niagara_device_config_manager_parity::DeviceManagerColumn::Enabled
            );
            assert_eq!(
                super::super::niagara_device_config_manager_parity::NIAGARA_WORKBENCH_DEVICE_MANAGER_COLUMNS
                    .len(),
                19
            );
            assert_eq!(
                super::super::niagara_device_config_manager_parity::NIAGARA_WORKBENCH_DEVICE_MANAGER_COLUMNS[0],
                super::super::niagara_device_config_manager_parity::DeviceManagerColumn::Name
            );
            assert_eq!(
                super::super::niagara_device_config_manager_parity::NIAGARA_WORKBENCH_DEVICE_MANAGER_COLUMNS[1],
                super::super::niagara_device_config_manager_parity::DeviceManagerColumn::Type
            );
            assert_eq!(
                super::super::niagara_device_config_manager_parity::NIAGARA_WORKBENCH_DEVICE_MANAGER_COLUMNS[14],
                super::super::niagara_device_config_manager_parity::DeviceManagerColumn::Health
            );
        }

        #[test]
        fn device_learn_matchability_and_existing_identity_match_niagara() {
            assert!(is_matchable());
            let candidate = BacnetDeviceObjectIdentity {
                object_type: 8,
                object_instance: 123,
            };
            let existing = ExistingDeviceIdentity {
                is_bacnet_device: true,
                object_type: 8,
                object_instance: 123,
            };
            assert!(is_existing(candidate, existing));
            assert!(!is_existing(
                candidate,
                ExistingDeviceIdentity {
                    is_bacnet_device: false,
                    ..existing
                }
            ));
            assert!(!is_existing(
                candidate,
                ExistingDeviceIdentity {
                    object_instance: 124,
                    ..existing
                }
            ));
        }

        #[test]
        fn use_cov_is_taken_from_services_supported_subscribe_cov_bit() {
            assert!(use_cov_from_services_supported(true));
            assert!(!use_cov_from_services_supported(false));
            assert_eq!(NIAGARA_SUBSCRIBE_COV_BIT_INDEX, 5);
            assert!(use_cov_from_services_supported_bits(&[
                false, false, false, false, false, true
            ]));
            assert!(!use_cov_from_services_supported_bits(&[
                false, false, false, false, false
            ]));
        }
    }
}

/// Niagara 4.7 BACnet Device Manager and Config Manager table contracts.
pub mod niagara_device_config_manager_parity {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum DeviceManagerColumn {
        Icon,
        Name,
        Type,
        DeviceExtensions,
        DeviceId,
        Status,
        NetworkNumber,
        MacAddress,
        MaxApdu,
        Segmentation,
        VendorName,
        ModelName,
        FirmwareRevision,
        ApplicationSoftwareVersion,
        CharacterSet,
        Enabled,
        Health,
        UseCov,
        MaxCovSubscriptions,
        CovSubscriptions,
    }

    pub const NIAGARA_DEVICE_MANAGER_COLUMNS: [DeviceManagerColumn; 19] = [
        DeviceManagerColumn::Icon,
        DeviceManagerColumn::Name,
        DeviceManagerColumn::DeviceExtensions,
        DeviceManagerColumn::DeviceId,
        DeviceManagerColumn::Status,
        DeviceManagerColumn::NetworkNumber,
        DeviceManagerColumn::MacAddress,
        DeviceManagerColumn::MaxApdu,
        DeviceManagerColumn::Segmentation,
        DeviceManagerColumn::VendorName,
        DeviceManagerColumn::ModelName,
        DeviceManagerColumn::FirmwareRevision,
        DeviceManagerColumn::ApplicationSoftwareVersion,
        DeviceManagerColumn::CharacterSet,
        DeviceManagerColumn::Enabled,
        DeviceManagerColumn::Health,
        DeviceManagerColumn::UseCov,
        DeviceManagerColumn::MaxCovSubscriptions,
        DeviceManagerColumn::CovSubscriptions,
    ];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct DeviceManagerColumnContract {
        pub column: DeviceManagerColumn,
        pub property_path: Option<&'static str>,
        pub editable: bool,
        pub read_only: bool,
        pub unseen: bool,
    }

    pub const NIAGARA_DEVICE_MANAGER_COLUMN_CONTRACTS: [DeviceManagerColumnContract; 19] = [
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::Icon,
            property_path: None,
            editable: false,
            read_only: false,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::Name,
            property_path: None,
            editable: true,
            read_only: false,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::DeviceExtensions,
            property_path: Some("exts"),
            editable: false,
            read_only: false,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::DeviceId,
            property_path: None,
            editable: true,
            read_only: false,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::Status,
            property_path: Some("status"),
            editable: false,
            read_only: true,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::NetworkNumber,
            property_path: Some("address/networkNumber"),
            editable: true,
            read_only: false,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::MacAddress,
            property_path: Some("address/macAddress"),
            editable: true,
            read_only: false,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::MaxApdu,
            property_path: Some("config/deviceObject/maxAPDULengthAccepted"),
            editable: false,
            read_only: false,
            unseen: true,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::Segmentation,
            property_path: Some("config/deviceObject/segmentationSupported"),
            editable: false,
            read_only: false,
            unseen: true,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::VendorName,
            property_path: Some("config/deviceObject/vendorName"),
            editable: false,
            read_only: true,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::ModelName,
            property_path: Some("config/deviceObject/modelName"),
            editable: false,
            read_only: true,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::FirmwareRevision,
            property_path: Some("config/deviceObject/firmwareRevision"),
            editable: false,
            read_only: true,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::ApplicationSoftwareVersion,
            property_path: Some("config/deviceObject/applicationSoftwareVersion"),
            editable: false,
            read_only: true,
            unseen: false,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::CharacterSet,
            property_path: Some("characterSet"),
            editable: false,
            read_only: false,
            unseen: true,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::Enabled,
            property_path: Some("enabled"),
            editable: true,
            read_only: false,
            unseen: true,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::Health,
            property_path: Some("health"),
            editable: false,
            read_only: false,
            unseen: true,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::UseCov,
            property_path: Some("useCov"),
            editable: true,
            read_only: false,
            unseen: true,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::MaxCovSubscriptions,
            property_path: Some("maxCovSubscriptions"),
            editable: true,
            read_only: false,
            unseen: true,
        },
        DeviceManagerColumnContract {
            column: DeviceManagerColumn::CovSubscriptions,
            property_path: Some("covSubscriptions"),
            editable: false,
            read_only: false,
            unseen: true,
        },
    ];

    /// Classic Workbench uses Type instead of the HTML5 icon column and
    /// orders Health before Enabled.
    pub const NIAGARA_WORKBENCH_DEVICE_MANAGER_COLUMNS: [DeviceManagerColumn; 19] = [
        DeviceManagerColumn::Name,
        DeviceManagerColumn::Type,
        DeviceManagerColumn::DeviceExtensions,
        DeviceManagerColumn::DeviceId,
        DeviceManagerColumn::Status,
        DeviceManagerColumn::NetworkNumber,
        DeviceManagerColumn::MacAddress,
        DeviceManagerColumn::MaxApdu,
        DeviceManagerColumn::Segmentation,
        DeviceManagerColumn::VendorName,
        DeviceManagerColumn::ModelName,
        DeviceManagerColumn::FirmwareRevision,
        DeviceManagerColumn::ApplicationSoftwareVersion,
        DeviceManagerColumn::CharacterSet,
        DeviceManagerColumn::Health,
        DeviceManagerColumn::Enabled,
        DeviceManagerColumn::UseCov,
        DeviceManagerColumn::MaxCovSubscriptions,
        DeviceManagerColumn::CovSubscriptions,
    ];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum DeviceIdChangeColumn {
        Name,
        Type,
        ObjectId,
    }

    pub const NIAGARA_DEVICE_ID_CHANGE_COLUMNS: [DeviceIdChangeColumn; 3] = [
        DeviceIdChangeColumn::Name,
        DeviceIdChangeColumn::Type,
        DeviceIdChangeColumn::ObjectId,
    ];

    pub const DEFAULT_BACNET_DEVICE_TYPE: &str = "bacnet:BacnetDevice";

    /// Niagara asks the registry for concrete children of the Network's
    /// configured Device Type, then keeps only types legal under that Network.
    pub fn legal_device_types<T>(concrete_types: impl IntoIterator<Item = (T, bool)>) -> Vec<T> {
        concrete_types
            .into_iter()
            .filter_map(|(device_type, parent_legal)| parent_legal.then_some(device_type))
            .collect()
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ConfigManagerColumn {
        Path,
        Name,
        Type,
        Value,
        ObjectId,
        ObjectName,
        Description,
        PollFrequency,
    }

    pub const NIAGARA_CONFIG_MANAGER_COLUMNS: [ConfigManagerColumn; 8] = [
        ConfigManagerColumn::Path,
        ConfigManagerColumn::Name,
        ConfigManagerColumn::Type,
        ConfigManagerColumn::Value,
        ConfigManagerColumn::ObjectId,
        ConfigManagerColumn::ObjectName,
        ConfigManagerColumn::Description,
        ConfigManagerColumn::PollFrequency,
    ];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ConfigLearnColumn {
        Name,
        ObjectId,
        Value,
        Description,
    }

    pub const NIAGARA_CONFIG_LEARN_COLUMNS: [ConfigLearnColumn; 4] = [
        ConfigLearnColumn::Name,
        ConfigLearnColumn::ObjectId,
        ConfigLearnColumn::Value,
        ConfigLearnColumn::Description,
    ];

    #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct BacnetObjectIdentity {
        pub object_type: u32,
        pub object_instance: u32,
    }

    /// Config Learn only matches an existing BACnetObject with the same
    /// Object Identifier; the object name is not the identity key.
    pub fn config_is_existing(
        existing_is_bacnet_object: bool,
        candidate: BacnetObjectIdentity,
        existing: BacnetObjectIdentity,
    ) -> bool {
        existing_is_bacnet_object && candidate == existing
    }

    /// Niagara DiscoveryConfig.typeSpecs is a semicolon-delimited list of
    /// Baja type specifications. Preserve order while dropping empty entries.
    pub fn config_type_specs(type_specs: &str) -> Vec<String> {
        type_specs
            .split(';')
            .map(str::trim)
            .filter(|item| !item.is_empty() && *item != "bacnet:BacnetDeviceObject")
            .map(str::to_owned)
            .collect()
    }

    /// SlotPath.escape operates on UTF-16 code units. This mirrors that
    /// behavior, including supplementary Unicode characters represented by
    /// two escaped surrogate units.
    pub fn slot_path_escape(value: &str) -> String {
        let mut escaped = String::new();
        for (index, unit) in value.encode_utf16().enumerate() {
            let letter = (65..=90).contains(&unit) || (97..=122).contains(&unit);
            let valid = if index == 0 {
                letter
            } else {
                letter || (48..=57).contains(&unit) || unit == 95
            };
            if valid {
                escaped.push(char::from_u32(unit as u32).expect("ASCII code unit"));
            } else if unit < 16 {
                escaped.push_str("$0");
                escaped.push_str(&format!("{unit:x}"));
            } else if unit < 256 {
                escaped.push('$');
                escaped.push_str(&format!("{unit:02x}"));
            } else if unit < 4096 {
                escaped.push_str("$u0");
                escaped.push_str(&format!("{unit:03x}"));
            } else {
                escaped.push_str("$u");
                escaped.push_str(&format!("{unit:04x}"));
            }
        }
        escaped
    }

    pub fn device_learn_default_name(device_name: &str) -> String {
        slot_path_escape(device_name)
    }

    pub fn config_learn_default_name(object_name: &str) -> String {
        slot_path_escape(object_name)
    }

    /// Exact HTML5 Workbench column order. These include the icon column;
    /// the older Java Workbench arrays above describe data columns separately.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum HtmlManagerColumn {
        Icon,
        Path,
        Name,
        Type,
        Out,
        Enabled,
        ObjectId,
        Property,
        Index,
        TuningPolicy,
        DataType,
        ReadStatus,
        WriteStatus,
        DeviceFacets,
        Facets,
        Conversion,
        ReadValue,
        WriteValue,
        FaultCause,
        DeviceExtensions,
        DeviceId,
        Status,
        NetworkNumber,
        MacAddress,
        MaxApdu,
        Segmentation,
        VendorName,
        ModelName,
        FirmwareRevision,
        ApplicationSoftwareVersion,
        CharacterSet,
        Health,
        UseCov,
        MaxCovSubscriptions,
        CovSubscriptions,
        Value,
        ObjectName,
        Description,
        PollFrequency,
        DeviceName,
        Address,
        VendorId,
        ListSize,
        Encoding,
        Duplicate,
        PropertyIdentifier,
    }

    pub const NIAGARA_POINT_MANAGER_HTML_COLUMNS: [HtmlManagerColumn; 19] = [
        HtmlManagerColumn::Icon,
        HtmlManagerColumn::Path,
        HtmlManagerColumn::Name,
        HtmlManagerColumn::Type,
        HtmlManagerColumn::Out,
        HtmlManagerColumn::Enabled,
        HtmlManagerColumn::ObjectId,
        HtmlManagerColumn::Property,
        HtmlManagerColumn::Index,
        HtmlManagerColumn::TuningPolicy,
        HtmlManagerColumn::DataType,
        HtmlManagerColumn::ReadStatus,
        HtmlManagerColumn::WriteStatus,
        HtmlManagerColumn::DeviceFacets,
        HtmlManagerColumn::Facets,
        HtmlManagerColumn::Conversion,
        HtmlManagerColumn::ReadValue,
        HtmlManagerColumn::WriteValue,
        HtmlManagerColumn::FaultCause,
    ];

    pub const NIAGARA_DEVICE_MANAGER_HTML_COLUMNS: [HtmlManagerColumn; 19] = [
        HtmlManagerColumn::Icon,
        HtmlManagerColumn::Name,
        HtmlManagerColumn::DeviceExtensions,
        HtmlManagerColumn::DeviceId,
        HtmlManagerColumn::Status,
        HtmlManagerColumn::NetworkNumber,
        HtmlManagerColumn::MacAddress,
        HtmlManagerColumn::MaxApdu,
        HtmlManagerColumn::Segmentation,
        HtmlManagerColumn::VendorName,
        HtmlManagerColumn::ModelName,
        HtmlManagerColumn::FirmwareRevision,
        HtmlManagerColumn::ApplicationSoftwareVersion,
        HtmlManagerColumn::CharacterSet,
        HtmlManagerColumn::Enabled,
        HtmlManagerColumn::Health,
        HtmlManagerColumn::UseCov,
        HtmlManagerColumn::MaxCovSubscriptions,
        HtmlManagerColumn::CovSubscriptions,
    ];

    pub const NIAGARA_CONFIG_MANAGER_HTML_COLUMNS: [HtmlManagerColumn; 9] = [
        HtmlManagerColumn::Icon,
        HtmlManagerColumn::Path,
        HtmlManagerColumn::Name,
        HtmlManagerColumn::Type,
        HtmlManagerColumn::Value,
        HtmlManagerColumn::ObjectId,
        HtmlManagerColumn::ObjectName,
        HtmlManagerColumn::Description,
        HtmlManagerColumn::PollFrequency,
    ];

    pub const NIAGARA_POINT_LEARN_HTML_COLUMNS: [HtmlManagerColumn; 7] = [
        HtmlManagerColumn::Icon,
        HtmlManagerColumn::ObjectName,
        HtmlManagerColumn::ObjectId,
        HtmlManagerColumn::PropertyIdentifier,
        HtmlManagerColumn::Index,
        HtmlManagerColumn::Value,
        HtmlManagerColumn::Description,
    ];

    pub const NIAGARA_DEVICE_LEARN_HTML_COLUMNS: [HtmlManagerColumn; 15] = [
        HtmlManagerColumn::Icon,
        HtmlManagerColumn::DeviceName,
        HtmlManagerColumn::ObjectId,
        HtmlManagerColumn::NetworkNumber,
        HtmlManagerColumn::Address,
        HtmlManagerColumn::VendorName,
        HtmlManagerColumn::ModelName,
        HtmlManagerColumn::MaxApdu,
        HtmlManagerColumn::Segmentation,
        HtmlManagerColumn::VendorId,
        HtmlManagerColumn::ListSize,
        HtmlManagerColumn::Encoding,
        HtmlManagerColumn::FirmwareRevision,
        HtmlManagerColumn::ApplicationSoftwareVersion,
        HtmlManagerColumn::Duplicate,
    ];

    pub const NIAGARA_CONFIG_LEARN_HTML_COLUMNS: [HtmlManagerColumn; 5] = [
        HtmlManagerColumn::Icon,
        HtmlManagerColumn::ObjectName,
        HtmlManagerColumn::ObjectId,
        HtmlManagerColumn::Value,
        HtmlManagerColumn::Description,
    ];

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn html5_manager_and_learn_columns_include_niagara_icon_columns() {
            assert_eq!(NIAGARA_POINT_MANAGER_HTML_COLUMNS.len(), 19);
            assert_eq!(NIAGARA_DEVICE_MANAGER_HTML_COLUMNS.len(), 19);
            assert_eq!(NIAGARA_CONFIG_MANAGER_HTML_COLUMNS.len(), 9);
            assert_eq!(NIAGARA_POINT_LEARN_HTML_COLUMNS.len(), 7);
            assert_eq!(NIAGARA_DEVICE_LEARN_HTML_COLUMNS.len(), 15);
            assert_eq!(NIAGARA_CONFIG_LEARN_HTML_COLUMNS.len(), 5);
            assert_eq!(
                NIAGARA_POINT_MANAGER_HTML_COLUMNS[0],
                HtmlManagerColumn::Icon
            );
            assert_eq!(
                NIAGARA_DEVICE_LEARN_HTML_COLUMNS[14],
                HtmlManagerColumn::Duplicate
            );
        }

        #[test]
        fn device_manager_and_change_id_columns_match_niagara_order() {
            assert_eq!(NIAGARA_WORKBENCH_DEVICE_MANAGER_COLUMNS.len(), 19);
            assert_eq!(
                NIAGARA_WORKBENCH_DEVICE_MANAGER_COLUMNS[0],
                DeviceManagerColumn::Name
            );
            assert_eq!(
                NIAGARA_WORKBENCH_DEVICE_MANAGER_COLUMNS[6],
                DeviceManagerColumn::MacAddress
            );
            assert_eq!(
                NIAGARA_WORKBENCH_DEVICE_MANAGER_COLUMNS[16],
                DeviceManagerColumn::UseCov
            );
            assert_eq!(
                NIAGARA_WORKBENCH_DEVICE_MANAGER_COLUMNS[18],
                DeviceManagerColumn::CovSubscriptions
            );
            assert_eq!(
                NIAGARA_DEVICE_ID_CHANGE_COLUMNS,
                [
                    DeviceIdChangeColumn::Name,
                    DeviceIdChangeColumn::Type,
                    DeviceIdChangeColumn::ObjectId
                ]
            );
        }

        #[test]
        fn device_types_are_filtered_by_parent_legality() {
            let types = legal_device_types([
                ("bacnet:BacnetDevice", true),
                ("vendor:SpecialDevice", false),
                ("vendor:AllowedDevice", true),
            ]);
            assert_eq!(types, ["bacnet:BacnetDevice", "vendor:AllowedDevice"]);
            assert_eq!(DEFAULT_BACNET_DEVICE_TYPE, "bacnet:BacnetDevice");
        }

        #[test]
        fn config_manager_and_learn_columns_match_niagara_order() {
            assert_eq!(NIAGARA_CONFIG_MANAGER_COLUMNS.len(), 8);
            assert_eq!(NIAGARA_CONFIG_MANAGER_COLUMNS[0], ConfigManagerColumn::Path);
            assert_eq!(
                NIAGARA_CONFIG_MANAGER_COLUMNS[7],
                ConfigManagerColumn::PollFrequency
            );
            assert_eq!(
                NIAGARA_CONFIG_LEARN_COLUMNS,
                [
                    ConfigLearnColumn::Name,
                    ConfigLearnColumn::ObjectId,
                    ConfigLearnColumn::Value,
                    ConfigLearnColumn::Description
                ]
            );
        }

        #[test]
        fn config_learn_matches_object_identifier_not_name() {
            let candidate = BacnetObjectIdentity {
                object_type: 17,
                object_instance: 4,
            };
            assert!(config_is_existing(true, candidate, candidate));
            assert!(!config_is_existing(false, candidate, candidate));
            assert!(!config_is_existing(
                true,
                candidate,
                BacnetObjectIdentity {
                    object_instance: 5,
                    ..candidate
                }
            ));
        }

        #[test]
        fn config_type_specs_preserve_order_and_drop_empty_entries() {
            assert_eq!(
                config_type_specs("bacnet:BacnetSchedule; ;bacnet:BacnetCalendar;"),
                ["bacnet:BacnetSchedule", "bacnet:BacnetCalendar"]
            );
        }

        #[test]
        fn slot_path_escape_matches_niagara_utf16_rules() {
            assert_eq!(
                slot_path_escape("AHU-1/Supply Fan"),
                "AHU$2d1$2fSupply$20Fan"
            );
            assert_eq!(slot_path_escape("1st floor"), "$31st$20floor");
            assert_eq!(slot_path_escape(""), "");
            assert_eq!(slot_path_escape("Pump_2"), "Pump_2");
        }
    }
}

#[cfg(test)]
mod niagara_schedule_reference_catalog_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ordered_worker_reference_sequence_resolves_through_niagara_property_info() {
        let values = json!({
            "value_type":"sequence",
            "value":[
                {"value_type":"device_object_property_reference","value":{"object_type":999,"property_id":85}},
                {"value_type":"device_object_property_reference","value":{"object_type":3,"property_id":85}}
            ]
        });
        assert_eq!(
            bacnet_schedule_reference_property_asn_types(&values),
            vec![None, Some(9)]
        );
    }

    #[test]
    fn first_resolvable_reference_controls_schedule_kind_in_original_list_order() {
        let references = json!([
            {"value_type":"device_object_property_reference","value":{"object_type":0,"property_id":85}},
            {"value_type":"device_object_property_reference","value":{"object_type":3,"property_id":85}}
        ]);
        let asn = bacnet_schedule_reference_property_asn_types(&references);
        assert_eq!(asn, vec![Some(4), Some(9)]);
        let inferred =
            infer_bacnet_schedule_value_kind_with_references(None, None, &asn, None, None, true);
        assert_eq!(inferred.value_kind, BacnetScheduleValueKind::Numeric);
        assert_eq!(
            inferred.evidence,
            BacnetScheduleTypeEvidence::ReferencedObjectProperty
        );
    }

    #[test]
    fn scalar_reference_envelope_and_unknown_shape_are_handled_without_network_reads() {
        let value = json!({"value_type":"device_object_property_reference","value":{"object_type":0,"property_id":85}});
        assert_eq!(
            bacnet_schedule_reference_property_asn_types(&value),
            vec![Some(4)]
        );
        assert!(bacnet_schedule_reference_property_asn_types(
            &json!({"value_type":"unsigned","value":1})
        )
        .is_empty());
    }

    #[test]
    fn present_but_unresolved_reference_list_remains_reference_list_evidence() {
        let inference =
            infer_bacnet_schedule_value_kind_with_references(None, None, &[], None, None, true);
        assert_eq!(inference.value_kind, BacnetScheduleValueKind::Unknown);
        assert_eq!(
            inference.evidence,
            BacnetScheduleTypeEvidence::ReferenceList
        );
    }

    #[test]
    fn resolved_reference_asn_precedes_weekly_schedule_fallback() {
        let references = json!([
            {"value_type":"device_object_property_reference","value":{"object_type":3,"property_id":85}}
        ]);
        let asn = bacnet_schedule_reference_property_asn_types(&references);
        let weekly =
            json!({"value_type":"weekly_schedule","value":[{"value_type":"boolean","value":true}]});
        let inferred = infer_bacnet_schedule_value_kind_with_references(
            None,
            None,
            &asn,
            Some(&weekly),
            None,
            true,
        );
        assert_eq!(inferred.value_kind, BacnetScheduleValueKind::Enumerated);
        assert_eq!(
            inferred.evidence,
            BacnetScheduleTypeEvidence::ReferencedObjectProperty
        );
    }
}

/// Niagara Device Manager time synchronization target. Time synchronization is
/// never implicit: callers must choose local-network or global broadcast scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetTimeSyncMode {
    Local,
    Utc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetTimeSyncScope {
    LocalNetworkPorts,
    GlobalBroadcast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTimeSyncRequest {
    pub mode: BacnetTimeSyncMode,
    pub scope: BacnetTimeSyncScope,
}

/// Niagara Who-Has accepts exactly one object selector and an optional
/// inclusive device-instance range. It is a read-only diagnostic query.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetWhoHasRequest {
    pub object_identifier: Option<niagara_device_config_manager_parity::BacnetObjectIdentity>,
    pub object_name: Option<String>,
    pub low_device_instance: Option<u32>,
    pub high_device_instance: Option<u32>,
    pub response_window_ms: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetDeviceManagerRequestError {
    EmptyBatch,
    BatchLengthMismatch,
    InvalidDeviceInstance,
    DuplicateTargetInstance,
    TargetInstanceAlreadyInUse,
    InvalidWhoHasSelector,
    InvalidWhoHasName,
    InvalidDeviceRange,
    InvalidResponseWindow,
}

/// Niagara Change Device ID performs a batch-wide validation before any
/// network write. The caller must still resolve every current ID, check local
/// Station collisions and perform remote Who-Is collision checks before write.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetChangeDeviceIdsRequest {
    pub current_device_instances: Vec<u32>,
    pub new_device_instances: Vec<u32>,
}

impl BacnetChangeDeviceIdsRequest {
    pub fn validate(&self) -> Result<(), BacnetDeviceManagerRequestError> {
        if self.current_device_instances.is_empty() || self.new_device_instances.is_empty() {
            return Err(BacnetDeviceManagerRequestError::EmptyBatch);
        }
        if self.current_device_instances.len() != self.new_device_instances.len() {
            return Err(BacnetDeviceManagerRequestError::BatchLengthMismatch);
        }
        let mut current = std::collections::BTreeSet::new();
        for instance in &self.current_device_instances {
            if *instance > 4_194_302 {
                return Err(BacnetDeviceManagerRequestError::InvalidDeviceInstance);
            }
            current.insert(*instance);
        }
        let mut targets = std::collections::BTreeSet::new();
        for instance in &self.new_device_instances {
            if *instance > 4_194_302 {
                return Err(BacnetDeviceManagerRequestError::InvalidDeviceInstance);
            }
            if !targets.insert(*instance) {
                return Err(BacnetDeviceManagerRequestError::DuplicateTargetInstance);
            }
            // Niagara's local doLookupDeviceById preflight rejects a target
            // already assigned to any configured device, including a no-op
            // or an in-batch swap. Do this before remote Who-Is or any write.
            if current.contains(instance) {
                return Err(BacnetDeviceManagerRequestError::TargetInstanceAlreadyInUse);
            }
        }
        Ok(())
    }

    /// Also reject targets already assigned to any other Device in the
    /// Station's configured BACnet network, not just IDs in this batch.
    pub fn validate_against_station_devices(
        &self,
        station_device_instances: &std::collections::BTreeSet<u32>,
    ) -> Result<(), BacnetDeviceManagerRequestError> {
        self.validate()?;
        if self
            .new_device_instances
            .iter()
            .any(|instance| station_device_instances.contains(instance))
        {
            return Err(BacnetDeviceManagerRequestError::TargetInstanceAlreadyInUse);
        }
        Ok(())
    }
}

impl BacnetWhoHasRequest {
    pub fn validate(&self) -> Result<(), BacnetDeviceManagerRequestError> {
        if self.object_identifier.is_some() == self.object_name.is_some() {
            return Err(BacnetDeviceManagerRequestError::InvalidWhoHasSelector);
        }
        if self.object_name.as_ref().is_some_and(|name| {
            name.trim().is_empty() || name.len() > 255 || name.chars().any(char::is_control)
        }) {
            return Err(BacnetDeviceManagerRequestError::InvalidWhoHasName);
        }
        match (self.low_device_instance, self.high_device_instance) {
            (None, None) => {}
            (Some(low), Some(high)) if low <= high && high <= 4_194_302 => {}
            _ => return Err(BacnetDeviceManagerRequestError::InvalidDeviceRange),
        }
        if !(100..=30_000).contains(&self.response_window_ms) {
            return Err(BacnetDeviceManagerRequestError::InvalidResponseWindow);
        }
        if let Some(identity) = self.object_identifier {
            if identity.object_type > 1023 || identity.object_instance > 4_194_302 {
                return Err(BacnetDeviceManagerRequestError::InvalidWhoHasSelector);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod niagara_device_manager_job_contract_tests {
    use super::*;
    use crate::bacnet_manager_contract::niagara_device_config_manager_parity::BacnetObjectIdentity;

    #[test]
    fn bbmd_table_operations_are_station_owned_not_worker_ipc() {
        assert_eq!(
            station_operation_for_manager_operation(BacnetManagerOperation::ReadBdt),
            Some(BacnetStationManagerOperation::ReadBdt)
        );
        assert_eq!(
            station_operation_for_manager_operation(BacnetManagerOperation::WriteBdt),
            Some(BacnetStationManagerOperation::WriteBdt)
        );
        assert_eq!(
            station_operation_for_manager_operation(BacnetManagerOperation::ReadFdt),
            Some(BacnetStationManagerOperation::ReadFdt)
        );
        assert_eq!(
            station_operation_for_manager_operation(BacnetManagerOperation::WriteFdt),
            Some(BacnetStationManagerOperation::WriteFdt)
        );
        assert_eq!(
            station_operation_for_manager_operation(BacnetManagerOperation::DiscoverDevices),
            None
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::ReadBdt),
            None
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::WriteFdt),
            None
        );
    }

    #[test]
    fn change_device_id_validates_the_entire_batch_before_network_work() {
        let valid = BacnetChangeDeviceIdsRequest {
            current_device_instances: vec![10, 11],
            new_device_instances: vec![20, 21],
        };
        assert_eq!(valid.validate(), Ok(()));
        assert_eq!(
            BacnetChangeDeviceIdsRequest {
                new_device_instances: vec![20],
                ..valid.clone()
            }
            .validate(),
            Err(BacnetDeviceManagerRequestError::BatchLengthMismatch)
        );
        assert_eq!(
            BacnetChangeDeviceIdsRequest {
                new_device_instances: vec![20, 20],
                ..valid.clone()
            }
            .validate(),
            Err(BacnetDeviceManagerRequestError::DuplicateTargetInstance)
        );
        assert_eq!(
            BacnetChangeDeviceIdsRequest {
                current_device_instances: vec![10, 11],
                new_device_instances: vec![11, 20],
            }
            .validate(),
            Err(BacnetDeviceManagerRequestError::TargetInstanceAlreadyInUse)
        );
        assert_eq!(
            BacnetChangeDeviceIdsRequest {
                current_device_instances: vec![10, 11],
                new_device_instances: vec![11, 10],
            }
            .validate(),
            Err(BacnetDeviceManagerRequestError::TargetInstanceAlreadyInUse)
        );
        let station_devices = [10, 11, 20, 99].into_iter().collect();
        assert_eq!(
            BacnetChangeDeviceIdsRequest {
                current_device_instances: vec![10, 11],
                new_device_instances: vec![20, 21],
            }
            .validate_against_station_devices(&station_devices),
            Err(BacnetDeviceManagerRequestError::TargetInstanceAlreadyInUse)
        );
        assert_eq!(
            BacnetChangeDeviceIdsRequest {
                new_device_instances: vec![20, 4_194_303],
                ..valid
            }
            .validate(),
            Err(BacnetDeviceManagerRequestError::InvalidDeviceInstance)
        );
    }

    #[test]
    fn who_has_routes_to_the_c_worker_read_only_discovery_command() {
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::WhoHas),
            Some("who_has")
        );
        assert_eq!(
            job_for_operation(BacnetManagerOperation::WhoHas),
            Some(BacnetDiscoveryJob::WhoHas)
        );
    }

    #[test]
    fn who_has_requires_one_selector_and_a_bounded_response_window() {
        let by_name = BacnetWhoHasRequest {
            object_identifier: None,
            object_name: Some("AHU Supply Fan".into()),
            low_device_instance: Some(100),
            high_device_instance: Some(200),
            response_window_ms: 5_000,
        };
        assert_eq!(by_name.validate(), Ok(()));
        assert_eq!(
            BacnetWhoHasRequest {
                object_identifier: Some(BacnetObjectIdentity {
                    object_type: 0,
                    object_instance: 1
                }),
                ..by_name.clone()
            }
            .validate(),
            Err(BacnetDeviceManagerRequestError::InvalidWhoHasSelector)
        );
        assert_eq!(
            BacnetWhoHasRequest {
                object_name: Some("  ".into()),
                ..by_name.clone()
            }
            .validate(),
            Err(BacnetDeviceManagerRequestError::InvalidWhoHasName)
        );
        assert_eq!(
            BacnetWhoHasRequest {
                low_device_instance: Some(200),
                high_device_instance: Some(100),
                ..by_name.clone()
            }
            .validate(),
            Err(BacnetDeviceManagerRequestError::InvalidDeviceRange)
        );
        assert_eq!(
            BacnetWhoHasRequest {
                response_window_ms: 30_001,
                ..by_name
            }
            .validate(),
            Err(BacnetDeviceManagerRequestError::InvalidResponseWindow)
        );
    }

    #[test]
    fn niagara_rpm_reject_decodes_bacnet_reject_reason_octet() {
        assert_eq!(
            NiagaraRpmReject::from_bacnet_reason(1),
            NiagaraRpmReject::BufferOverflow
        );
        assert_eq!(
            NiagaraRpmReject::from_bacnet_reason(9),
            NiagaraRpmReject::UnrecognizedService
        );
        for reason in [0, 2, 3, 4, 5, 6, 7, 8, 10, 255] {
            let decoded = NiagaraRpmReject::from_bacnet_reason(reason);
            assert_eq!(decoded, NiagaraRpmReject::Other(reason));
            assert_eq!(decoded.bacnet_reason(), reason);
        }
    }

    #[test]
    fn device_manager_jobs_are_catalogued_but_not_falsely_claimed_as_worker_ready() {
        for operation in [
            BacnetManagerOperation::ChangeDeviceIds,
            BacnetManagerOperation::TimeSynchronize,
            BacnetManagerOperation::WhoHas,
        ] {
            assert!(job_for_operation(operation).is_some());
            assert_eq!(
                worker_ipc_kind_for_operation(operation),
                match operation {
                    BacnetManagerOperation::WhoHas => Some("who_has"),
                    BacnetManagerOperation::TimeSynchronize => Some("time_synchronize"),
                    _ => None,
                }
            );
            assert!(BACNET_MANAGER_CATALOG
                .iter()
                .find(|entry| entry.id == BacnetManagerId::Device
                    && entry.is_attached_to(BacnetManagerOwner::BacnetNetwork))
                .is_some_and(|entry| entry.supports(operation)));
        }
    }

    #[test]
    fn time_sync_requires_an_explicit_mode_and_scope_in_the_wire_contract() {
        let request: BacnetTimeSyncRequest = serde_json::from_value(serde_json::json!({
            "mode": "utc",
            "scope": "local_network_ports"
        }))
        .unwrap();
        assert_eq!(request.mode, BacnetTimeSyncMode::Utc);
        assert_eq!(request.scope, BacnetTimeSyncScope::LocalNetworkPorts);
        assert!(
            serde_json::from_value::<BacnetTimeSyncRequest>(serde_json::json!({
                "mode": "utc"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<BacnetTimeSyncRequest>(serde_json::json!({
                "mode": "utc",
                "scope": "global_broadcast",
                "force": true
            }))
            .is_err()
        );
    }
}

#[cfg(test)]
mod niagara_manager_permission_parity_tests {
    use super::*;

    #[test]
    fn write_permissions_match_bacnet_wb_agent_descriptors() {
        for class_name in [
            "BBacnetPointManager",
            "BBacnetHistoryImportManager",
            "BBacnetScheduleExportManager",
            "BBacnetScheduleImportManager",
            "BBdtManager",
            "BFdtManager",
        ] {
            let descriptor = BACNET_MANAGER_CATALOG
                .iter()
                .find(|entry| entry.niagara_reference_class == class_name)
                .expect("Niagara manager descriptor must be registered");
            assert_eq!(
                descriptor.required_permission(),
                Some(BacnetManagerPermission::Write),
                "{class_name}"
            );
        }
    }

    #[test]
    fn managers_without_niagara_write_declaration_do_not_gain_it() {
        let descriptor = BACNET_MANAGER_CATALOG
            .iter()
            .find(|entry| entry.niagara_reference_class == "BBacnetDeviceManager")
            .expect("device manager descriptor must be registered");
        assert_eq!(descriptor.required_permission(), None);
    }
}

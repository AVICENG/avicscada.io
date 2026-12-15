//! Native Rust contracts for Niagara-compatible BACnet Workbench managers.
//!
//! Niagara XML/JAR class names are reference identifiers only. This module
//! does not embed Java code or protocol I/O. C workers perform BACnet transport
//! operations; Rust owns manager routing, authorization, durable engineering
//! commands, and promotion of accepted discovery results into the Station model.

use serde::{Deserialize, Serialize};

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
    BacnetFileFolder,
    BacnetExportFolder,
}

/// Commands exposed by a manager. Authorization is evaluated by the
/// Engineering command service; this enum is not an authorization grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetManagerOperation {
    DiscoverDevices,
    AcceptDiscoveredDevice,
    LearnPoints,
    DiscoverPoints,
    DiscoverPointFacets,
    DiscoverPointArrayElements,
    CheckPriorityArray,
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
}

/// BACnet manager jobs whose protocol work is executed by the C Worker. Rust
/// owns lifecycle, authorization and result promotion; this enum is not a grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDiscoveryJob {
    Devices,
    PointLearn,
    PointDiscover,
    PointFacets,
    PointArrayElements,
    PriorityArray,
    Configuration,
    Schedules,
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

impl BacnetManagerDescriptor {
    pub fn is_attached_to(&self, owner: BacnetManagerOwner) -> bool {
        self.owners.contains(&owner)
    }

    pub fn supports(&self, operation: BacnetManagerOperation) -> bool {
        self.operations.contains(&operation)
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
const FILE_OWNER: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetFileFolder];
const EXPORT_OWNER: &[BacnetManagerOwner] = &[BacnetManagerOwner::BacnetExportFolder];

const DEVICE_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::DiscoverDevices,
    BacnetManagerOperation::AcceptDiscoveredDevice,
];
const POINT_OPS: &[BacnetManagerOperation] = &[
    BacnetManagerOperation::LearnPoints,
    BacnetManagerOperation::DiscoverPoints,
    BacnetManagerOperation::DiscoverPointFacets,
    BacnetManagerOperation::DiscoverPointArrayElements,
    BacnetManagerOperation::CheckPriorityArray,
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
const SCHEDULE_EXPORT_OPS: &[BacnetManagerOperation] = &[BacnetManagerOperation::ExportSchedules];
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
const LOG_OPS: &[BacnetManagerOperation] = &[BacnetManagerOperation::ExportLogs];
const FILE_OPS: &[BacnetManagerOperation] = &[BacnetManagerOperation::ExportFiles];
const EXPORT_OPS: &[BacnetManagerOperation] = &[BacnetManagerOperation::ExportObjects];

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
        owners: FILE_OWNER,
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

pub fn manager_descriptors_for(owner: BacnetManagerOwner) -> Vec<&'static BacnetManagerDescriptor> {
    BACNET_MANAGER_CATALOG
        .iter()
        .filter(|descriptor| descriptor.is_attached_to(owner))
        .collect()
}

/// Existing C BACnet/IP Worker v1 IPC command kind for a supported manager operation.
/// The Supervisor owns framing and lifecycle; this is only the worker command name.
pub fn worker_ipc_kind_for_operation(operation: BacnetManagerOperation) -> Option<&'static str> {
    match job_for_operation(operation)? {
        BacnetDiscoveryJob::Devices => Some("discover"),
        BacnetDiscoveryJob::PointLearn => Some("enumerate_point_objects"),
        BacnetDiscoveryJob::PointDiscover => Some("discover_point_properties"),
        BacnetDiscoveryJob::PointFacets => Some("discover_point_facets"),
        BacnetDiscoveryJob::PointArrayElements => Some("discover_point_array_elements"),
        BacnetDiscoveryJob::PriorityArray => Some("check_point_priority_array"),
        BacnetDiscoveryJob::Configuration
        | BacnetDiscoveryJob::Schedules
        | BacnetDiscoveryJob::TrendLogs => None,
    }
}

pub fn job_for_operation(operation: BacnetManagerOperation) -> Option<BacnetDiscoveryJob> {
    match operation {
        BacnetManagerOperation::DiscoverDevices => Some(BacnetDiscoveryJob::Devices),
        BacnetManagerOperation::LearnPoints => Some(BacnetDiscoveryJob::PointLearn),
        BacnetManagerOperation::DiscoverPoints => Some(BacnetDiscoveryJob::PointDiscover),
        BacnetManagerOperation::DiscoverPointFacets => Some(BacnetDiscoveryJob::PointFacets),
        BacnetManagerOperation::DiscoverPointArrayElements => {
            Some(BacnetDiscoveryJob::PointArrayElements)
        }
        BacnetManagerOperation::CheckPriorityArray => Some(BacnetDiscoveryJob::PriorityArray),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            Some("discover_point_array_elements")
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
            Some("enumerate_point_objects")
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::DiscoverPoints),
            Some("discover_point_properties")
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::DiscoverPointFacets),
            Some("discover_point_facets")
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::CheckPriorityArray),
            Some("check_point_priority_array")
        );
        assert_eq!(
            worker_ipc_kind_for_operation(BacnetManagerOperation::DiscoverConfiguration),
            None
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

//! Niagara bacnet-wb Point Manager row contract, ported to the Rust Station model.
//! The HTML table is only a projection; object identity, quality and write
//! eligibility are derived from the canonical Station point and live sample.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPointManagerColumn {
    Path, Name, Type, Out, Enabled, ObjectId, PropertyId, ArrayIndex,
    TuningPolicy, DataType, ReadStatus, WriteStatus, DeviceFacets, Facets,
    Conversion, ReadValue, WriteValue, FaultCause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetPointManagerColumnSpec {
    pub id: BacnetPointManagerColumn,
    pub label: &'static str,
    pub visible: bool,
}

pub const BACNET_POINT_MANAGER_COLUMNS: [BacnetPointManagerColumnSpec; 18] = [
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::Path, label: "Path", visible: false },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::Name, label: "Name", visible: true },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::Type, label: "Type", visible: false },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::Out, label: "Out", visible: true },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::Enabled, label: "Enabled", visible: false },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::ObjectId, label: "Object ID", visible: true },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::PropertyId, label: "Property", visible: true },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::ArrayIndex, label: "Index", visible: true },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::TuningPolicy, label: "Tuning Policy", visible: false },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::DataType, label: "Data Type (ASN)", visible: false },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::ReadStatus, label: "Read Status", visible: true },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::WriteStatus, label: "Write Status", visible: true },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::DeviceFacets, label: "Device Facets", visible: false },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::Facets, label: "Facets", visible: false },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::Conversion, label: "Conversion", visible: false },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::ReadValue, label: "Read Value", visible: false },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::WriteValue, label: "Write Value", visible: false },
    BacnetPointManagerColumnSpec { id: BacnetPointManagerColumn::FaultCause, label: "Fault Cause", visible: false },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPriorityArrayState { Unknown, Present, Absent }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPointWriteStatus { ReadOnly, WritablePriorityArrayManaged, WritablePriorityArrayAbsent }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointManagerIdentity {
    pub object_type: u16,
    pub object_instance: u32,
    pub property_id: u32,
    pub array_index: Option<u32>,
}

impl BacnetPointManagerIdentity {
    pub fn validate(&self) -> Result<(), BacnetPointManagerError> {
        if self.object_type >= 64 || self.object_instance > 4_194_302 {
            return Err(BacnetPointManagerError::InvalidObjectIdentity);
        }
        if self.property_id > 4_194_302 || self.array_index.is_some_and(|index| index > 4_194_302) {
            return Err(BacnetPointManagerError::InvalidPropertyAddress);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointManagerPoint {
    pub path: String,
    pub name: String,
    pub niagara_type: Option<String>,
    pub enabled: Option<bool>,
    pub identity: BacnetPointManagerIdentity,
    pub access: BacnetPointAccess,
    pub tuning_policy_name: Option<String>,
    pub asn_type: Option<i16>,
    pub device_facets: Option<Value>,
    pub facets: Option<Value>,
    pub conversion: Option<Value>,
    pub priority_array_state: BacnetPriorityArrayState,
    pub priority_array_checked: bool,
    pub fault_cause: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPointAccess { ReadOnly, ReadWrite }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointManagerSample {
    pub value: Option<Value>,
    pub quality: String,
    pub status_flags: u8,
    pub last_write_value: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPointManagerError {
    InvalidObjectIdentity,
    InvalidPropertyAddress,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointManagerRow {
    pub path: String,
    pub name: String,
    pub niagara_type: String,
    pub out: Option<Value>,
    pub enabled: Option<bool>,
    pub object_id: String,
    pub property_id: String,
    pub array_index: Option<u32>,
    pub tuning_policy: String,
    pub data_type: String,
    pub read_status: String,
    pub write_status: BacnetPointWriteStatus,
    pub device_facets: Option<Value>,
    pub facets: Option<Value>,
    pub conversion: Option<Value>,
    pub read_value: Option<Value>,
    pub write_value: Option<Value>,
    pub fault_cause: Option<String>,
}

impl BacnetPointManagerPoint {
    pub fn write_status(&self) -> BacnetPointWriteStatus {
        if self.access != BacnetPointAccess::ReadWrite
            || self.identity.property_id != 85
            || self.identity.array_index.is_some()
        {
            return BacnetPointWriteStatus::ReadOnly;
        }
        if [1, 4, 14].contains(&self.identity.object_type) {
            return BacnetPointWriteStatus::WritablePriorityArrayManaged;
        }
        if [2, 5, 19].contains(&self.identity.object_type) && self.priority_array_checked {
            return match self.priority_array_state {
                BacnetPriorityArrayState::Present => BacnetPointWriteStatus::WritablePriorityArrayManaged,
                BacnetPriorityArrayState::Absent => BacnetPointWriteStatus::WritablePriorityArrayAbsent,
                BacnetPriorityArrayState::Unknown => BacnetPointWriteStatus::ReadOnly,
            };
        }
        BacnetPointWriteStatus::ReadOnly
    }

    pub fn row(&self, sample: Option<&BacnetPointManagerSample>) -> Result<BacnetPointManagerRow, BacnetPointManagerError> {
        self.identity.validate()?;
        let (value, quality, write_value, status_flags) = match sample {
            Some(sample) => (sample.value.clone(), sample.quality.clone(), sample.last_write_value.clone(), sample.status_flags),
            None => (None, "no-runtime-sample".to_owned(), None, 0),
        };
        let fault_cause = self.fault_cause.clone().or_else(|| {
            if status_flags & 0x02 != 0 { Some("BACnet Status_Flags.FAULT".to_owned()) }
            else if quality == "bad" { Some("Bad quality; specific cause not supplied".to_owned()) }
            else if quality == "comm_lost" { Some("Communication lost".to_owned()) }
            else { None }
        });
        let object_name = bacnet_object_type_name(self.identity.object_type)
            .map(str::to_owned).unwrap_or_else(|| format!("ObjectType {}", self.identity.object_type));
        let asn_name = self.asn_type.map(bacnet_asn_type_name)
            .unwrap_or_else(|| "Not modeled".to_owned());
        Ok(BacnetPointManagerRow {
            path: self.path.clone(),
            name: self.name.clone(),
            niagara_type: self.niagara_type.clone().unwrap_or_else(|| "Not modeled".to_owned()),
            out: value.clone(),
            enabled: self.enabled,
            object_id: format!("{} {}:{}", object_name, self.identity.object_type, self.identity.object_instance),
            property_id: self.identity.property_id.to_string(),
            array_index: self.identity.array_index,
            tuning_policy: self.tuning_policy_name.clone().unwrap_or_else(|| "None".to_owned()),
            data_type: asn_name,
            read_status: quality,
            write_status: self.write_status(),
            device_facets: self.device_facets.clone(),
            facets: self.facets.clone(),
            conversion: self.conversion.clone(),
            read_value: value,
            write_value,
            fault_cause,
        })
    }
}

fn bacnet_object_type_name(object_type: u16) -> Option<&'static str> {
    const NAMES: [&str; 60] = [
        "Analog Input", "Analog Output", "Analog Value", "Binary Input",
        "Binary Output", "Binary Value", "Calendar", "Command", "Device",
        "Event Enrollment", "File", "Group", "Loop", "Multi-state Input",
        "Multi-state Output", "Notification Class", "Program", "Schedule",
        "Averaging", "Multi-state Value", "Trend Log", "Life Safety Point",
        "Life Safety Zone", "Accumulator", "Pulse Converter", "Event Log",
        "Global Group", "Trend Log Multiple", "Load Control", "Structured View",
        "Access Door", "Timer", "Access Credential", "Access Point", "Access Rights",
        "Access User", "Access Zone", "Credential Data Input", "Network Security",
        "Bitstring Value", "Characterstring Value", "Date Pattern Value",
        "Date Value", "DateTime Pattern Value", "DateTime Value", "Integer Value",
        "Large Analog Value", "Octetstring Value", "Positive Integer Value",
        "Time Pattern Value", "Time Value", "Notification Forwarder", "Alert Enrollment",
        "Channel", "Lighting Output", "Binary Lighting Output", "Network Port",
        "Elevator Group", "Escalator", "Lift",
    ];
    NAMES.get(object_type as usize).copied()
}

fn bacnet_asn_type_name(asn_type: i16) -> String {
    match asn_type {
        0 => "Null (0)".into(), 1 => "Boolean (1)".into(), 2 => "Unsigned (2)".into(),
        3 => "Signed (3)".into(), 4 => "Real (4)".into(), 5 => "Double (5)".into(),
        6 => "Octet String (6)".into(), 7 => "Character String (7)".into(),
        8 => "Bit String (8)".into(), 9 => "Enumerated (9)".into(),
        10 => "Date (10)".into(), 11 => "Time (11)".into(),
        12 => "Object Identifier (12)".into(), -2 => "Array".into(),
        -6 => "Unknown Proprietary".into(), other => format!("ASN {}", other),
    }
}


/// Row-level actions exposed by Niagara's BBacnetPointManager. This is a
/// capability projection only: the API/Host still performs RBAC, signed
/// binding checks, command admission and durable audit before any mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPointManagerAction {
    Read,
    Poll,
    DiscoverFacets,
    DiscoverArrayElements,
    CheckPriorityArray,
    Write,
    Relinquish,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointManagerActionState {
    pub action: BacnetPointManagerAction,
    pub available: bool,
    /// Stable machine-readable reason for disabled Workbench menu entries.
    pub reason: Option<String>,
}

impl BacnetPointManagerPoint {
    /// Niagara row-action availability, derived from the canonical point
    /// identity and current runtime eligibility. A visible action is not an
    /// authorization grant and never bypasses the Station command pipeline.
    pub fn row_actions(&self) -> Result<Vec<BacnetPointManagerActionState>, BacnetPointManagerError> {
        self.identity.validate()?;
        let enabled = self.enabled != Some(false);
        let is_present_value = self.identity.property_id == 85 && self.identity.array_index.is_none();
        let commandable_object = [1, 2, 4, 5, 14, 19].contains(&self.identity.object_type);
        let write_status = self.write_status();
        let writable = matches!(
            write_status,
            BacnetPointWriteStatus::WritablePriorityArrayManaged
                | BacnetPointWriteStatus::WritablePriorityArrayAbsent
        );
        let states = [
            (BacnetPointManagerAction::Read, true, None),
            (
                BacnetPointManagerAction::Poll,
                enabled,
                if enabled { None } else { Some("point_disabled") },
            ),
            (
                BacnetPointManagerAction::DiscoverFacets,
                true,
                None,
            ),
            (
                BacnetPointManagerAction::DiscoverArrayElements,
                true,
                None,
            ),
            (
                BacnetPointManagerAction::CheckPriorityArray,
                commandable_object && is_present_value,
                if commandable_object && is_present_value {
                    None
                } else {
                    Some("not_commandable_present_value")
                },
            ),
            (
                BacnetPointManagerAction::Write,
                writable && enabled,
                if !enabled {
                    Some("point_disabled")
                } else if writable {
                    None
                } else {
                    Some("write_not_verified")
                },
            ),
            (
                BacnetPointManagerAction::Relinquish,
                write_status == BacnetPointWriteStatus::WritablePriorityArrayManaged && enabled,
                if !enabled {
                    Some("point_disabled")
                } else if write_status == BacnetPointWriteStatus::WritablePriorityArrayManaged {
                    None
                } else {
                    Some("priority_array_ownership_not_verified")
                },
            ),
        ];
        Ok(states
            .into_iter()
            .map(|(action, available, reason)| BacnetPointManagerActionState {
                action,
                available,
                reason: reason.map(str::to_owned),
            })
            .collect())
    }
}

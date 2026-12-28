//! Niagara bacnet-wb Point Manager row contract, ported to the Rust Station model.
//! The HTML table is only a projection; object identity, quality and write
//! eligibility are derived from the canonical Station point and live sample.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPointManagerColumn {
    Path,
    Name,
    Type,
    Out,
    Enabled,
    ObjectId,
    PropertyId,
    ArrayIndex,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetPointManagerColumnSpec {
    pub id: BacnetPointManagerColumn,
    pub label: &'static str,
    pub visible: bool,
}

pub const BACNET_POINT_MANAGER_COLUMNS: [BacnetPointManagerColumnSpec; 18] = [
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::Path,
        label: "Path",
        visible: false,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::Name,
        label: "Name",
        visible: true,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::Type,
        label: "Type",
        visible: false,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::Out,
        label: "Out",
        visible: true,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::Enabled,
        label: "Enabled",
        visible: false,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::ObjectId,
        label: "Object ID",
        visible: true,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::PropertyId,
        label: "Property",
        visible: true,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::ArrayIndex,
        label: "Index",
        visible: true,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::TuningPolicy,
        label: "Tuning Policy",
        visible: false,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::DataType,
        label: "Data Type (ASN)",
        visible: false,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::ReadStatus,
        label: "Read Status",
        visible: true,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::WriteStatus,
        label: "Write Status",
        visible: true,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::DeviceFacets,
        label: "Device Facets",
        visible: false,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::Facets,
        label: "Facets",
        visible: false,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::Conversion,
        label: "Conversion",
        visible: false,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::ReadValue,
        label: "Read Value",
        visible: false,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::WriteValue,
        label: "Write Value",
        visible: false,
    },
    BacnetPointManagerColumnSpec {
        id: BacnetPointManagerColumn::FaultCause,
        label: "Fault Cause",
        visible: false,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPriorityArrayState {
    Unknown,
    Present,
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPointWriteStatus {
    ReadOnly,
    WritablePriorityArrayManaged,
    WritablePriorityArrayAbsent,
}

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
pub enum BacnetPointAccess {
    ReadOnly,
    ReadWrite,
}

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
    InvalidStationBinding,
    InvalidWritePriority,
    InvalidPointName,
    InvalidArrayLength,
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
                BacnetPriorityArrayState::Present => {
                    BacnetPointWriteStatus::WritablePriorityArrayManaged
                }
                BacnetPriorityArrayState::Absent => {
                    BacnetPointWriteStatus::WritablePriorityArrayAbsent
                }
                BacnetPriorityArrayState::Unknown => BacnetPointWriteStatus::ReadOnly,
            };
        }
        BacnetPointWriteStatus::ReadOnly
    }

    pub fn row(
        &self,
        sample: Option<&BacnetPointManagerSample>,
    ) -> Result<BacnetPointManagerRow, BacnetPointManagerError> {
        self.identity.validate()?;
        let (value, quality, write_value, status_flags) = match sample {
            Some(sample) => (
                sample.value.clone(),
                sample.quality.clone(),
                sample.last_write_value.clone(),
                sample.status_flags,
            ),
            None => (None, "no-runtime-sample".to_owned(), None, 0),
        };
        let fault_cause = self.fault_cause.clone().or_else(|| {
            if status_flags & 0x02 != 0 {
                Some("BACnet Status_Flags.FAULT".to_owned())
            } else if quality == "bad" {
                Some("Bad quality; specific cause not supplied".to_owned())
            } else if quality == "comm_lost" {
                Some("Communication lost".to_owned())
            } else {
                None
            }
        });
        let object_name = bacnet_object_type_name(self.identity.object_type)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("ObjectType {}", self.identity.object_type));
        let asn_name = self
            .asn_type
            .map(bacnet_asn_type_name)
            .unwrap_or_else(|| "Not modeled".to_owned());
        Ok(BacnetPointManagerRow {
            path: self.path.clone(),
            name: self.name.clone(),
            niagara_type: self
                .niagara_type
                .clone()
                .unwrap_or_else(|| "Not modeled".to_owned()),
            out: value.clone(),
            enabled: self.enabled,
            object_id: format!(
                "{} {}:{}",
                object_name, self.identity.object_type, self.identity.object_instance
            ),
            property_id: self.identity.property_id.to_string(),
            array_index: self.identity.array_index,
            tuning_policy: self
                .tuning_policy_name
                .clone()
                .unwrap_or_else(|| "None".to_owned()),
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
        "Analog Input",
        "Analog Output",
        "Analog Value",
        "Binary Input",
        "Binary Output",
        "Binary Value",
        "Calendar",
        "Command",
        "Device",
        "Event Enrollment",
        "File",
        "Group",
        "Loop",
        "Multi-state Input",
        "Multi-state Output",
        "Notification Class",
        "Program",
        "Schedule",
        "Averaging",
        "Multi-state Value",
        "Trend Log",
        "Life Safety Point",
        "Life Safety Zone",
        "Accumulator",
        "Pulse Converter",
        "Event Log",
        "Global Group",
        "Trend Log Multiple",
        "Load Control",
        "Structured View",
        "Access Door",
        "Timer",
        "Access Credential",
        "Access Point",
        "Access Rights",
        "Access User",
        "Access Zone",
        "Credential Data Input",
        "Network Security",
        "Bitstring Value",
        "Characterstring Value",
        "Date Pattern Value",
        "Date Value",
        "DateTime Pattern Value",
        "DateTime Value",
        "Integer Value",
        "Large Analog Value",
        "Octetstring Value",
        "Positive Integer Value",
        "Time Pattern Value",
        "Time Value",
        "Notification Forwarder",
        "Alert Enrollment",
        "Channel",
        "Lighting Output",
        "Binary Lighting Output",
        "Network Port",
        "Elevator Group",
        "Escalator",
        "Lift",
    ];
    NAMES.get(object_type as usize).copied()
}

fn bacnet_asn_type_name(asn_type: i16) -> String {
    match asn_type {
        0 => "Null (0)".into(),
        1 => "Boolean (1)".into(),
        2 => "Unsigned (2)".into(),
        3 => "Signed (3)".into(),
        4 => "Real (4)".into(),
        5 => "Double (5)".into(),
        6 => "Octet String (6)".into(),
        7 => "Character String (7)".into(),
        8 => "Bit String (8)".into(),
        9 => "Enumerated (9)".into(),
        10 => "Date (10)".into(),
        11 => "Time (11)".into(),
        12 => "Object Identifier (12)".into(),
        -2 => "Array".into(),
        -6 => "Unknown Proprietary".into(),
        other => format!("ASN {}", other),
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    pub fn row_actions(
        &self,
    ) -> Result<Vec<BacnetPointManagerActionState>, BacnetPointManagerError> {
        self.identity.validate()?;
        let enabled = self.enabled != Some(false);
        let is_present_value =
            self.identity.property_id == 85 && self.identity.array_index.is_none();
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
                if enabled {
                    None
                } else {
                    Some("point_disabled")
                },
            ),
            (BacnetPointManagerAction::DiscoverFacets, true, None),
            (BacnetPointManagerAction::DiscoverArrayElements, true, None),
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
            .map(
                |(action, available, reason)| BacnetPointManagerActionState {
                    action,
                    available,
                    reason: reason.map(str::to_owned),
                },
            )
            .collect())
    }
}

/// Niagara PointLearn.toTypes() candidate set. These are engineering choices,
/// not evidence that the remote property is writable. Actual writes remain
/// gated by the signed Station ProxyExt binding and runtime priority proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetLearnPointType {
    NumericPoint,
    NumericWritable,
    BooleanPoint,
    BooleanWritable,
    EnumPoint,
    EnumWritable,
    StringPoint,
    StringWritable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnPropertyDescriptor {
    pub object_type: u16,
    /// BACnet application-data type: NULL=0, BOOLEAN=1, UNSIGNED=2,
    /// INTEGER=3, REAL=4, DOUBLE=5, ENUMERATED=9, ARRAY=-2.
    pub asn_type: i16,
    /// Niagara PropertyInfo type name, when the catalog provides one.
    pub property_info_type: Option<String>,
    /// ARRAY element index. Index zero is the array-length read, not a point.
    pub array_index: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnCandidate {
    pub point_type: BacnetLearnPointType,
    pub writable_first: bool,
}

impl BacnetLearnPropertyDescriptor {
    /// Expand a BACnet ARRAY property after its index-zero length has been
    /// read. BACnet array elements are addressed from index 1; index 0 is
    /// metadata and is never emitted as a Station point candidate.
    ///
    /// The caller passes the value returned by the remote index-zero read.
    /// Expansion is bounded so a malformed peer cannot cause unbounded Learn
    /// allocation.
    pub fn array_elements(&self, array_length: u32) -> Result<Vec<Self>, BacnetPointManagerError> {
        const MAX_LEARN_ARRAY_ELEMENTS: u32 = 4096;
        if self.asn_type != -2
            || self.array_index.is_some()
            || array_length > MAX_LEARN_ARRAY_ELEMENTS
        {
            return Err(BacnetPointManagerError::InvalidArrayLength);
        }
        Ok((1..=array_length)
            .map(|index| Self {
                object_type: self.object_type,
                asn_type: self.asn_type,
                property_info_type: self.property_info_type.clone(),
                array_index: Some(index),
            })
            .collect())
    }

    pub fn candidates(&self) -> Vec<BacnetLearnCandidate> {
        // The Niagara Java implementation returns no point types for NULL,
        // BACnet list, constructed values, or an ARRAY length (index zero).
        if matches!(self.asn_type, 0 | -1 | -3)
            || (self.asn_type == -2 && !self.array_index.is_some_and(|index| index > 0))
        {
            return Vec::new();
        }

        let array = self.asn_type == -2;
        let writable_first = if array {
            // Niagara's array-element branch always offers writable types first.
            true
        } else {
            matches!(self.object_type, 1 | 4 | 14)
        };

        let ordered_groups: &[LearnCandidateGroup] = if array {
            match self.object_type {
                // AnalogOutput / AnalogValue
                1 | 2 => &[
                    LearnCandidateGroup::Numeric,
                    LearnCandidateGroup::Boolean,
                    LearnCandidateGroup::Enum,
                ],
                // BinaryOutput / BinaryValue
                4 | 5 => &[
                    LearnCandidateGroup::Boolean,
                    LearnCandidateGroup::Enum,
                    LearnCandidateGroup::Numeric,
                ],
                // MultiStateOutput / MultiStateValue
                14 | 19 => &[
                    LearnCandidateGroup::Enum,
                    LearnCandidateGroup::Numeric,
                    LearnCandidateGroup::Boolean,
                ],
                _ => &[
                    LearnCandidateGroup::Numeric,
                    LearnCandidateGroup::Boolean,
                    LearnCandidateGroup::Enum,
                ],
            }
        } else {
            match self.asn_type {
                1 => &[LearnCandidateGroup::Boolean],
                2 | 3 => &[LearnCandidateGroup::Enum, LearnCandidateGroup::Boolean],
                4 | 5 => &[LearnCandidateGroup::Numeric],
                9 if self.property_info_type.as_deref() == Some("bacnet:BacnetBinaryPv") => {
                    &[LearnCandidateGroup::Enum, LearnCandidateGroup::Boolean]
                }
                9 => &[LearnCandidateGroup::Enum],
                // Unsupported application-data choices do not create numeric,
                // boolean or enum point candidates.
                _ => &[],
            }
        };

        let mut result = Vec::with_capacity(8);
        for group in ordered_groups {
            append_learn_candidate_pair(&mut result, *group, writable_first);
        }

        // Niagara appends the String pair for every remaining ASN choice,
        // including octet/character/bit strings, dates, times, object IDs,
        // ANY, CHOICE and unknown proprietary values. NULL, LIST and
        // constructed values were returned early above.
        append_learn_candidate_pair(&mut result, LearnCandidateGroup::String, false);
        result
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LearnCandidateGroup {
    Numeric,
    Boolean,
    Enum,
    String,
}

fn append_learn_candidate_pair(
    output: &mut Vec<BacnetLearnCandidate>,
    group: LearnCandidateGroup,
    writable_first: bool,
) {
    let (read_only, writable) = match group {
        LearnCandidateGroup::Numeric => (
            BacnetLearnPointType::NumericPoint,
            BacnetLearnPointType::NumericWritable,
        ),
        LearnCandidateGroup::Boolean => (
            BacnetLearnPointType::BooleanPoint,
            BacnetLearnPointType::BooleanWritable,
        ),
        LearnCandidateGroup::Enum => (
            BacnetLearnPointType::EnumPoint,
            BacnetLearnPointType::EnumWritable,
        ),
        LearnCandidateGroup::String => (
            BacnetLearnPointType::StringPoint,
            BacnetLearnPointType::StringWritable,
        ),
    };
    let ordered = if writable_first {
        [writable, read_only]
    } else {
        [read_only, writable]
    };
    output.extend(ordered.into_iter().map(|point_type| BacnetLearnCandidate {
        point_type,
        writable_first,
    }));
}

/// Result of Niagara BacnetPointUxManager.getProposedValuesFromDiscovery().
/// This is a draft Station point only; persistence still goes through the
/// revision-fenced Station Manager transaction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnProposalInput {
    pub device_instance: u32,
    pub object_type: u16,
    pub object_instance: u32,
    pub object_name: Option<String>,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub asn_type: Option<i16>,
    pub selected_type: BacnetLearnPointType,
    pub device_facets: Option<Value>,
    pub property_facets: Option<Value>,
    pub priority_array_state: BacnetPriorityArrayState,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnPointProposal {
    pub device_instance: u32,
    pub name: String,
    pub identity: BacnetPointManagerIdentity,
    pub niagara_type: String,
    pub read_status: String,
    pub write_status: BacnetPointWriteStatus,
    pub enabled: bool,
    pub asn_type: Option<i16>,
    pub device_facets: Option<Value>,
    pub facets: Option<Value>,
    pub priority_array_state: BacnetPriorityArrayState,
    pub priority_array_checked: bool,
}

impl BacnetLearnProposalInput {
    /// Port Niagara BacnetPointUxManager.setPointFacetsFromDiscovery().
    /// default_point_facets comes from newInstance(); property_facets is the
    /// remote discovery result; enum_range is resolved from the Station
    /// EnumerationList for extensible BACnet enum types.
    pub fn propose_with_niagara_facets(
        &self,
        default_point_facets: Option<Value>,
        property_info: Option<&crate::bacnet_manager_contract::BacnetPropertyInfo>,
        enum_range: Option<Value>,
    ) -> Result<BacnetLearnPointProposal, BacnetPointManagerError> {
        let mut proposal = self.propose()?;
        let mut selected =
            default_point_facets.unwrap_or_else(|| Value::Object(Default::default()));
        let mut discovered = self.property_facets.clone();

        if property_info.is_some_and(|info| {
            info.value_type() == crate::bacnet_manager_contract::BacnetPropertyValueType::Enumerated
        }) {
            if let Some(range) = enum_range {
                let mut facets = discovered
                    .take()
                    .and_then(|value| value.as_object().cloned())
                    .unwrap_or_default();
                facets.insert("range".to_owned(), range);
                discovered = Some(Value::Object(facets));
            }
        }

        if let Some(info) = property_info {
            match info.facet_control.as_str() {
                "all" => {
                    selected = discovered
                        .clone()
                        .unwrap_or_else(|| Value::Object(Default::default()));
                }
                "units" => {
                    let mut units = serde_json::Map::new();
                    if let Some(value) = discovered
                        .as_ref()
                        .and_then(Value::as_object)
                        .and_then(|facets| facets.get("units"))
                    {
                        units.insert("units".to_owned(), value.clone());
                    }
                    selected = Value::Object(units);
                }
                "no" => {}
                _ if discovered.as_ref().is_some_and(|facets| {
                    facets.as_object().is_some_and(|object| !object.is_empty())
                }) =>
                {
                    selected = discovered.clone().unwrap_or(Value::Null);
                }
                _ => {}
            }
        }

        let mut point_facets = selected.clone();
        if let Some(object) = point_facets.as_object_mut() {
            if object.get("priPV").is_some_and(|value| {
                !value.is_null()
                    && value != &Value::Bool(false)
                    && value != &Value::Number(0.into())
                    && value != &Value::String(String::new())
            }) {
                object.remove("priPV");
            }
        }
        proposal.device_facets = Some(selected);
        proposal.facets = Some(point_facets);
        Ok(proposal)
    }

    pub fn propose(&self) -> Result<BacnetLearnPointProposal, BacnetPointManagerError> {
        if self.device_instance > 4_194_302 {
            return Err(BacnetPointManagerError::InvalidObjectIdentity);
        }
        let identity = BacnetPointManagerIdentity {
            object_type: self.object_type,
            object_instance: self.object_instance,
            property_id: self.property_id,
            array_index: self.array_index,
        };
        identity.validate()?;

        let mut name = self
            .object_name
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{}:{}", self.object_type, self.object_instance));
        if self.property_id != 85 {
            name.push('_');
            name.push_str(&self.property_id.to_string());
        }
        if let Some(index) = self.array_index {
            if index == 0 {
                return Err(BacnetPointManagerError::InvalidPropertyAddress);
            }
            name.push('_');
            name.push_str(&index.to_string());
        }
        name = name.replace('/', ".");

        let writable = matches!(
            self.selected_type,
            BacnetLearnPointType::NumericWritable
                | BacnetLearnPointType::BooleanWritable
                | BacnetLearnPointType::EnumWritable
                | BacnetLearnPointType::StringWritable
        );
        let priority_array_managed = match self.object_type {
            // Niagara treats output objects as intrinsically prioritized.
            1 | 4 | 14 => true,
            // Value objects require an explicit successful index-zero probe.
            2 | 5 | 19 => self.priority_array_state == BacnetPriorityArrayState::Present,
            _ => false,
        };
        let priority_array_checked = matches!(
            self.priority_array_state,
            BacnetPriorityArrayState::Present | BacnetPriorityArrayState::Absent
        ) || matches!(self.object_type, 1 | 4 | 14);
        let enabled = !(writable && priority_array_managed);

        let facets = self.property_facets.as_ref().map(|value| {
            let mut projected = value.clone();
            if let Some(object) = projected.as_object_mut() {
                if object.get("priPV").is_some_and(|value| {
                    !value.is_null()
                        && value != &Value::Bool(false)
                        && value != &Value::Number(0.into())
                        && value != &Value::String(String::new())
                }) {
                    object.remove("priPV");
                }
            }
            projected
        });

        Ok(BacnetLearnPointProposal {
            device_instance: self.device_instance,
            name,
            identity,
            niagara_type: match self.selected_type {
                BacnetLearnPointType::NumericPoint => "NumericPoint",
                BacnetLearnPointType::NumericWritable => "NumericWritable",
                BacnetLearnPointType::BooleanPoint => "BooleanPoint",
                BacnetLearnPointType::BooleanWritable => "BooleanWritable",
                BacnetLearnPointType::EnumPoint => "EnumPoint",
                BacnetLearnPointType::EnumWritable => "EnumWritable",
                BacnetLearnPointType::StringPoint => "StringPoint",
                BacnetLearnPointType::StringWritable => "StringWritable",
            }
            .to_owned(),
            read_status: "unsubscribed".to_owned(),
            write_status: if !writable {
                BacnetPointWriteStatus::ReadOnly
            } else {
                match self.object_type {
                    1 | 4 | 14 => BacnetPointWriteStatus::WritablePriorityArrayManaged,
                    2 | 5 | 19 => match self.priority_array_state {
                        BacnetPriorityArrayState::Present => {
                            BacnetPointWriteStatus::WritablePriorityArrayManaged
                        }
                        BacnetPriorityArrayState::Absent => {
                            BacnetPointWriteStatus::WritablePriorityArrayAbsent
                        }
                        BacnetPriorityArrayState::Unknown => BacnetPointWriteStatus::ReadOnly,
                    },
                    _ => BacnetPointWriteStatus::ReadOnly,
                }
            },
            enabled,
            asn_type: self.asn_type,
            device_facets: self.device_facets.clone(),
            facets,
            priority_array_state: self.priority_array_state,
            priority_array_checked,
        })
    }
}

/// Materialize the Niagara PointLearn proposal as the canonical Station Point.
/// The caller still commits it through the existing revision-fenced Station
/// document transaction; this helper does not create a parallel point store.
impl BacnetLearnPointProposal {
    pub fn to_station_point(
        &self,
        point_id: impl Into<String>,
        point_revision: u64,
        network_id: impl Into<String>,
        driver_id: impl Into<String>,
        device_id: impl Into<String>,
        write_priority: u8,
    ) -> Result<crate::station_model::Point, BacnetPointManagerError> {
        use crate::station_model::{
            BacnetProxyExt, Point, PointAccess, PointDirection, PointOwner, PointValueType,
            QualitySemantics, ScalarType, UnitDimension,
        };

        let point_id = point_id.into();
        let network_id = network_id.into();
        let driver_id = driver_id.into();
        let device_id = device_id.into();
        let valid_id = |value: &str| {
            !value.is_empty()
                && value.len() <= 128
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
        };
        if !valid_id(&point_id)
            || !valid_id(&network_id)
            || !valid_id(&driver_id)
            || !valid_id(&device_id)
            || point_revision == 0
        {
            return Err(BacnetPointManagerError::InvalidStationBinding);
        }
        if !(1..=16).contains(&write_priority) {
            return Err(BacnetPointManagerError::InvalidWritePriority);
        }
        if self.name.trim().is_empty() || self.name.len() > 256 {
            return Err(BacnetPointManagerError::InvalidPointName);
        }

        let (scalar, writable) = match self.niagara_type.as_str() {
            "NumericPoint" => (ScalarType::F64, false),
            "NumericWritable" => (ScalarType::F64, true),
            "BooleanPoint" => (ScalarType::Bool, false),
            "BooleanWritable" => (ScalarType::Bool, true),
            "EnumPoint" => (ScalarType::U32, false),
            "EnumWritable" => (ScalarType::U32, true),
            "StringPoint" => (ScalarType::String, false),
            "StringWritable" => (ScalarType::String, true),
            _ => return Err(BacnetPointManagerError::InvalidPointName),
        };

        let proxy = BacnetProxyExt {
            device_instance: self.device_instance,
            object_type: u32::from(self.identity.object_type),
            object_instance: self.identity.object_instance,
            property_id: self.identity.property_id,
            array_index: self.identity.array_index,
            write_priority,
            enabled: self.enabled,
            tuning_policy_name: None,
            asn_type: self.asn_type.map(i32::from),
            facets: self.facets.clone(),
            device_facets: self.device_facets.clone(),
            conversion: None,
            description: None,
            niagara_type: Some(self.niagara_type.clone()),
            property_name: None,
        };
        if !proxy.is_valid() {
            return Err(BacnetPointManagerError::InvalidObjectIdentity);
        }

        let array_suffix = self
            .identity
            .array_index
            .map(|index| format!("/array/{index}"))
            .unwrap_or_default();
        let source_binding = format!(
            "bacnet://device/{}/object/{}/instance/{}/property/{}{}",
            self.device_instance,
            self.identity.object_type,
            self.identity.object_instance,
            self.identity.property_id,
            array_suffix,
        );

        Ok(Point {
            id: point_id,
            name: self.name.clone(),
            revision: point_revision,
            value_type: PointValueType {
                scalar,
                dimension: UnitDimension::Dimensionless,
                unit_code: "none".to_owned(),
            },
            direction: if writable {
                PointDirection::Bidirectional
            } else {
                PointDirection::Input
            },
            access: if writable {
                PointAccess::ReadWrite
            } else {
                PointAccess::ReadOnly
            },
            owner: PointOwner::Physical {
                network_id,
                driver_id,
                device_id,
                source_binding,
            },
            quality_semantics: QualitySemantics::ReportedBySource,
            bacnet_proxy: Some(proxy),
        })
    }
}

/// One selected Niagara Learn row prepared for a single Station document
/// transaction. The caller supplies canonical Station IDs and the expected
/// point revision; no network or Worker identity is accepted from the browser.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnImportItem {
    pub proposal: BacnetLearnProposalInput,
    pub point_id: String,
    pub point_revision: u64,
    pub network_id: String,
    pub driver_id: String,
    pub device_id: String,
    pub write_priority: u8,
}

/// Fully materialized Learn batch. It is intentionally just a value object:
/// persistence must be performed once by the existing revision-fenced
/// Engineering/Station document transaction, never by a second point store.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnImportBatch {
    pub device_instance: u32,
    pub points: Vec<crate::station_model::Point>,
}

impl BacnetLearnImportBatch {
    pub fn prepare(items: &[BacnetLearnImportItem]) -> Result<Self, BacnetPointManagerError> {
        if items.is_empty() {
            return Err(BacnetPointManagerError::InvalidStationBinding);
        }

        let device_instance = items[0].proposal.device_instance;
        if device_instance > 4_194_302 {
            return Err(BacnetPointManagerError::InvalidObjectIdentity);
        }

        let mut point_ids = std::collections::BTreeSet::new();
        let mut names = std::collections::BTreeSet::new();
        let mut remote_bindings = std::collections::BTreeSet::new();
        let mut points = Vec::with_capacity(items.len());

        for item in items {
            if item.proposal.device_instance != device_instance
                || !point_ids.insert(item.point_id.as_str())
                || !names.insert(item.proposal.propose()?.name)
            {
                return Err(BacnetPointManagerError::InvalidStationBinding);
            }
            let identity = &item.proposal;
            let remote_key = (
                identity.device_instance,
                identity.object_type,
                identity.object_instance,
                identity.property_id,
                identity.array_index,
            );
            if !remote_bindings.insert(remote_key) {
                return Err(BacnetPointManagerError::InvalidStationBinding);
            }

            let proposal = item.proposal.propose()?;
            points.push(proposal.to_station_point(
                item.point_id.clone(),
                item.point_revision,
                item.network_id.clone(),
                item.driver_id.clone(),
                item.device_id.clone(),
                item.write_priority,
            )?);
        }

        Ok(Self {
            device_instance,
            points,
        })
    }

    /// Append the entire batch to a cloned canonical model. Any duplicate
    /// Station point ID or BACnet ProxyExt binding aborts before the caller
    /// swaps the candidate model into the document transaction.
    pub fn append_to_station(
        &self,
        station: &mut crate::station_model::Station,
    ) -> Result<(), BacnetPointManagerError> {
        let mut next = station.clone();
        let mut ids = next
            .points
            .iter()
            .map(|point| point.id.clone())
            .collect::<std::collections::BTreeSet<_>>();
        let mut bindings = next
            .points
            .iter()
            .filter_map(|point| {
                point.bacnet_proxy.as_ref().map(|proxy| {
                    (
                        proxy.device_instance,
                        proxy.object_type,
                        proxy.object_instance,
                        proxy.property_id,
                        proxy.array_index,
                    )
                })
            })
            .collect::<std::collections::BTreeSet<_>>();

        for point in &self.points {
            if !ids.insert(point.id.clone()) {
                return Err(BacnetPointManagerError::InvalidStationBinding);
            }
            let proxy = point
                .bacnet_proxy
                .as_ref()
                .ok_or(BacnetPointManagerError::InvalidStationBinding)?;
            let binding = (
                proxy.device_instance,
                proxy.object_type,
                proxy.object_instance,
                proxy.property_id,
                proxy.array_index,
            );
            if !bindings.insert(binding) {
                return Err(BacnetPointManagerError::InvalidStationBinding);
            }
            next.points.push(point.clone());
        }

        *station = next;
        Ok(())
    }
}

#[cfg(test)]
mod niagara_point_learn_tests {
    use super::*;

    #[test]
    fn point_learn_offers_string_pair_for_all_non_null_non_list_asn_choices() {
        for asn_type in [6, 7, 8, 10, 11, 12, -4, -5, -6, 99] {
            let descriptor = BacnetLearnPropertyDescriptor {
                object_type: 0,
                asn_type,
                property_info_type: None,
                array_index: None,
            };
            let candidates = descriptor.candidates();
            assert_eq!(candidates.len(), 2, "ASN type {asn_type}");
            assert_eq!(candidates[0].point_type, BacnetLearnPointType::StringPoint);
            assert_eq!(
                candidates[1].point_type,
                BacnetLearnPointType::StringWritable
            );
            assert!(!candidates[0].writable_first);
            assert!(!candidates[1].writable_first);
        }
        for asn_type in [0, -1, -3] {
            let descriptor = BacnetLearnPropertyDescriptor {
                object_type: 0,
                asn_type,
                property_info_type: None,
                array_index: None,
            };
            assert!(descriptor.candidates().is_empty());
        }
    }
}

#[cfg(test)]
mod niagara_facet_projection_tests {
    use super::*;
    use crate::bacnet_manager_contract::BacnetPropertyInfo;

    fn input(property_facets: Option<Value>) -> BacnetLearnProposalInput {
        BacnetLearnProposalInput {
            device_instance: 10,
            object_type: 0,
            object_instance: 1,
            object_name: Some("AI/1".into()),
            property_id: 85,
            array_index: None,
            asn_type: Some(4),
            selected_type: BacnetLearnPointType::NumericPoint,
            device_facets: None,
            property_facets,
            priority_array_state: BacnetPriorityArrayState::Unknown,
        }
    }

    fn info(facet_control: &str, asn_type: i32) -> BacnetPropertyInfo {
        BacnetPropertyInfo {
            property_id: 85,
            name: "Present_Value".into(),
            asn_type,
            required: false,
            extensible: false,
            facet: true,
            declared_type: None,
            bit_string_name: None,
            fixed_array_size: None,
            facet_control: facet_control.into(),
            priority: 8,
        }
    }

    #[test]
    fn niagara_facet_control_all_preserves_device_facets_and_removes_pripv_from_point() {
        let discovered = serde_json::json!({
            "units": "degrees_celsius",
            "precision": 2,
            "priPV": true
        });
        let proposal = input(Some(discovered.clone()))
            .propose_with_niagara_facets(
                Some(serde_json::json!({"precision": 1})),
                Some(&info("all", 4)),
                None,
            )
            .unwrap();
        assert_eq!(proposal.device_facets, Some(discovered));
        assert_eq!(
            proposal.facets,
            Some(serde_json::json!({"units":"degrees_celsius","precision":2}))
        );
    }

    #[test]
    fn niagara_facet_control_units_keeps_only_units_and_no_keeps_point_defaults() {
        let discovered = serde_json::json!({
            "units": "kilowatts",
            "precision": 3,
            "priPV": true
        });
        let units = input(Some(discovered.clone()))
            .propose_with_niagara_facets(
                Some(serde_json::json!({"precision": 1})),
                Some(&info("units", 4)),
                None,
            )
            .unwrap();
        assert_eq!(
            units.device_facets,
            Some(serde_json::json!({"units":"kilowatts"}))
        );
        let defaults = input(Some(discovered))
            .propose_with_niagara_facets(
                Some(serde_json::json!({"precision": 1, "priPV": true})),
                Some(&info("no", 4)),
                None,
            )
            .unwrap();
        assert_eq!(
            defaults.device_facets,
            Some(serde_json::json!({"precision":1,"priPV":true}))
        );
        assert_eq!(defaults.facets, Some(serde_json::json!({"precision":1})));
    }

    #[test]
    fn niagara_enum_range_is_added_to_discovered_facets_before_control_selection() {
        let property_info = info("all", 9);
        let range = serde_json::json!({"ordinals":[0,1],"tags":["off","on"]});
        let proposal = input(Some(serde_json::json!({"units":"none"})))
            .propose_with_niagara_facets(
                Some(serde_json::json!({})),
                Some(&property_info),
                Some(range.clone()),
            )
            .unwrap();
        assert_eq!(
            proposal.device_facets,
            Some(serde_json::json!({"units":"none","range":range}))
        );
    }
}

//! Typed BACnet schedule and history export resources.
//!
//! Niagara extraction identifies BacnetScheduleDescriptor,
//! BBacnetScheduleExportManager, BBacnetNiagaraLogExportManager,
//! BBacnetHistoryImportManager, BBacnetTrendMultipleView and the
//! TrendLog/TrendLogMultiple runtime object family. This module models the
//! AVIC-side resource bindings and lifecycle separately from point exports.
//! Schedule ReadProperty/ReadPropertyMultiple wire encoding is Station-owned
//! in bacnet_schedule_wire_encode; history services remain a separate runtime path.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const BACNET_RESOURCE_SCHEMA_VERSION: u16 = 1;
pub const BACNET_MAX_OBJECT_INSTANCE: u32 = 4_194_302;

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetScheduleSourceMode {
    /// Export a Niagara/AVIC Station schedule component.
    StationSchedule,
    /// Bind a schedule object discovered/configured on a remote BACnet device.
    DeviceSchedule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetScheduleDataType {
    Null,
    Boolean,
    Unsigned,
    Signed,
    Real,
    Enumerated,
    /// Niagara BStringSchedule / BACnet CharacterString schedule values.
    String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleBinding {
    pub station_id: String,
    pub schedule_id: String,
    pub generation: u64,
}

impl BacnetScheduleBinding {
    fn validate(&self) -> Result<(), BacnetResourceError> {
        if !valid_id(&self.station_id) || !valid_id(&self.schedule_id) || self.generation == 0 {
            return Err(BacnetResourceError::InvalidBinding);
        }
        Ok(())
    }
}

/// AVIC descriptor corresponding to Niagara's BacnetScheduleDescriptor.
/// The source mode is explicit; a remote device schedule is never silently
/// treated as a locally-owned Station schedule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleExportDescriptor {
    pub object_instance: u32,
    pub object_name: String,
    pub description: String,
    pub source_mode: BacnetScheduleSourceMode,
    pub data_type: BacnetScheduleDataType,
    pub binding: BacnetScheduleBinding,
    pub folder_id: Option<String>,
    pub property_revision: u64,
    /// Optional BACnet Schedule program; absent for descriptor-only imports.
    #[serde(default)]
    pub program: Option<crate::bacnet_server_schedule::BacnetScheduleProgram>,
    /// Lossless Niagara BACnet TimeValue schedule; preserves seconds and hundredths.
    #[serde(default)]
    pub wire_program: Option<crate::bacnet_server_schedule::BacnetScheduleWireProgram>,
}

impl BacnetScheduleExportDescriptor {
    pub fn object_type_id(&self) -> u16 {
        17
    }

    pub fn descriptor_slot_name(&self) -> String {
        format!("schedule_{}", self.object_instance)
    }

    pub fn validate(&self) -> Result<(), BacnetResourceError> {
        if self.object_instance > BACNET_MAX_OBJECT_INSTANCE {
            return Err(BacnetResourceError::ObjectInstanceOutOfRange);
        }
        if self.object_name.trim().is_empty() || self.object_name.len() > 255 {
            return Err(BacnetResourceError::InvalidObjectName);
        }
        if self.property_revision == 0 {
            return Err(BacnetResourceError::InvalidRevision);
        }
        if self.folder_id.as_deref().is_some_and(|id| !valid_id(id)) {
            return Err(BacnetResourceError::InvalidFolderId);
        }
        self.binding.validate()?;
        if let Some(program) = &self.program {
            program
                .validate()
                .map_err(|_| BacnetResourceError::InvalidScheduleProgram)?;
            let expected = match self.data_type {
                BacnetScheduleDataType::Boolean => {
                    crate::bacnet_server_schedule::ScheduleValueType::Boolean
                }
                BacnetScheduleDataType::Unsigned => {
                    crate::bacnet_server_schedule::ScheduleValueType::Unsigned
                }
                BacnetScheduleDataType::Signed => {
                    crate::bacnet_server_schedule::ScheduleValueType::Signed
                }
                BacnetScheduleDataType::Real => {
                    crate::bacnet_server_schedule::ScheduleValueType::Real
                }
                BacnetScheduleDataType::Enumerated => {
                    crate::bacnet_server_schedule::ScheduleValueType::Enumerated
                }
                BacnetScheduleDataType::String => {
                    crate::bacnet_server_schedule::ScheduleValueType::String
                }
                BacnetScheduleDataType::Null => {
                    return Err(BacnetResourceError::InvalidScheduleDataType)
                }
            };
            if program.value_type != expected {
                return Err(BacnetResourceError::InvalidScheduleDataType);
            }
        }
        if self.program.is_some() && self.wire_program.is_some() {
            return Err(BacnetResourceError::InvalidScheduleProgram);
        }
        if let Some(program) = &self.wire_program {
            program
                .validate()
                .map_err(|_| BacnetResourceError::InvalidScheduleProgram)?;
            let expected = match self.data_type {
                BacnetScheduleDataType::Boolean => {
                    crate::bacnet_server_schedule::ScheduleValueType::Boolean
                }
                BacnetScheduleDataType::Unsigned => {
                    crate::bacnet_server_schedule::ScheduleValueType::Unsigned
                }
                BacnetScheduleDataType::Signed => {
                    crate::bacnet_server_schedule::ScheduleValueType::Signed
                }
                BacnetScheduleDataType::Real => {
                    crate::bacnet_server_schedule::ScheduleValueType::Real
                }
                BacnetScheduleDataType::Enumerated => {
                    crate::bacnet_server_schedule::ScheduleValueType::Enumerated
                }
                BacnetScheduleDataType::String => {
                    crate::bacnet_server_schedule::ScheduleValueType::String
                }
                BacnetScheduleDataType::Null => {
                    return Err(BacnetResourceError::InvalidScheduleDataType)
                }
            };
            if program.value_type != expected {
                return Err(BacnetResourceError::InvalidScheduleDataType);
            }
        }
        if self.source_mode == BacnetScheduleSourceMode::StationSchedule
            && self.data_type == BacnetScheduleDataType::Null
        {
            return Err(BacnetResourceError::InvalidScheduleDataType);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetHistoryBinding {
    pub station_id: String,
    pub history_id: String,
    pub generation: u64,
}

impl BacnetHistoryBinding {
    fn validate(&self) -> Result<(), BacnetResourceError> {
        if !valid_id(&self.station_id) || !valid_id(&self.history_id) || self.generation == 0 {
            return Err(BacnetResourceError::InvalidBinding);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetTrendLogKind {
    TrendLog,
    TrendLogMultiple,
}

impl BacnetTrendLogKind {
    pub const fn object_type_id(self) -> u16 {
        match self {
            Self::TrendLog => 20,
            Self::TrendLogMultiple => 27,
        }
    }

    const fn slot_prefix(self) -> &'static str {
        match self {
            Self::TrendLog => "trendLog",
            Self::TrendLogMultiple => "trendLogMultiple",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetHistoryRecordMode {
    /// Records contain timestamp, value and BACnet status flags.
    TimestampedValue,
    /// A multiple-log descriptor exports a set of independently bound histories.
    TimestampedMultiValue,
}

/// Niagara Log Export is not the same resource as a BACnet File export.
/// This descriptor binds Station history identities; the Station history
/// service remains the authority for records and retention.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetHistoryExportDescriptor {
    pub object_instance: u32,
    pub object_name: String,
    pub description: String,
    pub log_kind: BacnetTrendLogKind,
    pub record_mode: BacnetHistoryRecordMode,
    pub histories: Vec<BacnetHistoryBinding>,
    pub buffer_size: u32,
    pub stop_when_full: bool,
    pub enable: bool,
    pub folder_id: Option<String>,
    pub property_revision: u64,
    #[serde(default)]
    pub creator_initial_properties: BTreeMap<u32, Vec<u8>>,
}

impl BacnetHistoryExportDescriptor {
    pub fn descriptor_slot_name(&self) -> String {
        format!("{}{}", self.log_kind.slot_prefix(), self.object_instance)
    }

    pub fn validate(&self) -> Result<(), BacnetResourceError> {
        if self.object_instance > BACNET_MAX_OBJECT_INSTANCE {
            return Err(BacnetResourceError::ObjectInstanceOutOfRange);
        }
        if self.object_name.trim().is_empty() || self.object_name.len() > 255 {
            return Err(BacnetResourceError::InvalidObjectName);
        }
        if self.property_revision == 0 {
            return Err(BacnetResourceError::InvalidRevision);
        }
        if self.buffer_size == 0 || self.buffer_size > 1_000_000 {
            return Err(BacnetResourceError::InvalidBufferSize);
        }
        if self.folder_id.as_deref().is_some_and(|id| !valid_id(id)) {
            return Err(BacnetResourceError::InvalidFolderId);
        }
        if self.creator_initial_properties.len() > 64
            || self
                .creator_initial_properties
                .iter()
                .any(|(id, bytes)| *id > 4_194_303 || bytes.is_empty() || bytes.len() > 65_536)
        {
            return Err(BacnetResourceError::InvalidHistoryBindings);
        }
        if self.histories.is_empty() || self.histories.len() > 256 {
            return Err(BacnetResourceError::InvalidHistoryBindings);
        }
        if self.log_kind == BacnetTrendLogKind::TrendLog
            && (self.histories.len() != 1
                || self.record_mode != BacnetHistoryRecordMode::TimestampedValue)
        {
            return Err(BacnetResourceError::HistoryShapeMismatch);
        }
        if self.log_kind == BacnetTrendLogKind::TrendLogMultiple
            && self.record_mode != BacnetHistoryRecordMode::TimestampedMultiValue
        {
            return Err(BacnetResourceError::HistoryShapeMismatch);
        }
        let mut identities = std::collections::BTreeSet::new();
        for binding in &self.histories {
            binding.validate()?;
            if !identities.insert((binding.station_id.as_str(), binding.history_id.as_str())) {
                return Err(BacnetResourceError::DuplicateHistoryBinding);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleExportTable {
    pub schema_version: u16,
    pub descriptors: BTreeMap<u32, BacnetScheduleExportDescriptor>,
}

impl Default for BacnetScheduleExportTable {
    fn default() -> Self {
        Self {
            schema_version: BACNET_RESOURCE_SCHEMA_VERSION,
            descriptors: BTreeMap::new(),
        }
    }
}

impl BacnetScheduleExportTable {
    fn data_type_for(
        value_type: crate::bacnet_server_schedule::ScheduleValueType,
    ) -> BacnetScheduleDataType {
        use crate::bacnet_server_schedule::ScheduleValueType;
        match value_type {
            ScheduleValueType::Boolean => BacnetScheduleDataType::Boolean,
            ScheduleValueType::Unsigned => BacnetScheduleDataType::Unsigned,
            ScheduleValueType::Signed => BacnetScheduleDataType::Signed,
            ScheduleValueType::Real => BacnetScheduleDataType::Real,
            ScheduleValueType::Enumerated => BacnetScheduleDataType::Enumerated,
            ScheduleValueType::String => BacnetScheduleDataType::String,
        }
    }

    /// Niagara BBacnetScheduleExport.changeType equivalent: replace the typed
    /// program atomically, update its declared data type, and advance revision.
    pub fn replace_wire_program(
        &mut self,
        instance: u32,
        program: crate::bacnet_server_schedule::BacnetScheduleWireProgram,
    ) -> Result<u64, BacnetResourceError> {
        program
            .validate()
            .map_err(|_| BacnetResourceError::InvalidScheduleProgram)?;
        let mut candidate = self
            .descriptors
            .get(&instance)
            .cloned()
            .ok_or(BacnetResourceError::UnknownObject)?;
        if candidate.source_mode != BacnetScheduleSourceMode::StationSchedule {
            return Err(BacnetResourceError::InvalidBinding);
        }
        candidate.data_type = Self::data_type_for(program.value_type);
        candidate.program = None;
        candidate.wire_program = Some(program);
        candidate.property_revision = candidate
            .property_revision
            .checked_add(1)
            .ok_or(BacnetResourceError::InvalidRevision)?;
        candidate.validate()?;
        let revision = candidate.property_revision;
        self.descriptors.insert(instance, candidate);
        Ok(revision)
    }

    /// Replace the minute-resolution compatibility program atomically.
    pub fn replace_program(
        &mut self,
        instance: u32,
        program: crate::bacnet_server_schedule::BacnetScheduleProgram,
    ) -> Result<u64, BacnetResourceError> {
        program
            .validate()
            .map_err(|_| BacnetResourceError::InvalidScheduleProgram)?;
        let mut candidate = self
            .descriptors
            .get(&instance)
            .cloned()
            .ok_or(BacnetResourceError::UnknownObject)?;
        if candidate.source_mode != BacnetScheduleSourceMode::StationSchedule {
            return Err(BacnetResourceError::InvalidBinding);
        }
        candidate.data_type = Self::data_type_for(program.value_type);
        candidate.wire_program = None;
        candidate.program = Some(program);
        candidate.property_revision = candidate
            .property_revision
            .checked_add(1)
            .ok_or(BacnetResourceError::InvalidRevision)?;
        candidate.validate()?;
        let revision = candidate.property_revision;
        self.descriptors.insert(instance, candidate);
        Ok(revision)
    }

    /// Niagara priorityForWriting property update with descriptor revision fencing.
    pub fn set_priority_for_writing(
        &mut self,
        instance: u32,
        priority: u8,
    ) -> Result<u64, BacnetResourceError> {
        if !(1..=16).contains(&priority) {
            return Err(BacnetResourceError::InvalidScheduleProgram);
        }
        let mut candidate = self
            .descriptors
            .get(&instance)
            .cloned()
            .ok_or(BacnetResourceError::UnknownObject)?;
        if let Some(program) = candidate.wire_program.as_mut() {
            program.priority_for_writing = priority;
        } else if let Some(program) = candidate.program.as_mut() {
            program.priority_for_writing = priority;
        } else {
            return Err(BacnetResourceError::InvalidScheduleProgram);
        }
        candidate.property_revision = candidate
            .property_revision
            .checked_add(1)
            .ok_or(BacnetResourceError::InvalidRevision)?;
        candidate.validate()?;
        let revision = candidate.property_revision;
        self.descriptors.insert(instance, candidate);
        Ok(revision)
    }

    pub fn insert(
        &mut self,
        descriptor: BacnetScheduleExportDescriptor,
    ) -> Result<(), BacnetResourceError> {
        descriptor.validate()?;
        if self.descriptors.contains_key(&descriptor.object_instance) {
            return Err(BacnetResourceError::DuplicateObjectInstance);
        }
        if self
            .descriptors
            .values()
            .any(|existing| existing.object_name == descriptor.object_name)
        {
            return Err(BacnetResourceError::DuplicateObjectName);
        }
        self.descriptors
            .insert(descriptor.object_instance, descriptor);
        Ok(())
    }

    pub fn remove(
        &mut self,
        instance: u32,
    ) -> Result<BacnetScheduleExportDescriptor, BacnetResourceError> {
        self.descriptors
            .remove(&instance)
            .ok_or(BacnetResourceError::UnknownObject)
    }

    pub fn validate(&self) -> Result<(), BacnetResourceError> {
        if self.schema_version != BACNET_RESOURCE_SCHEMA_VERSION {
            return Err(BacnetResourceError::UnsupportedSchemaVersion);
        }
        let mut names = std::collections::BTreeSet::new();
        for (instance, descriptor) in &self.descriptors {
            descriptor.validate()?;
            if *instance != descriptor.object_instance {
                return Err(BacnetResourceError::ObjectKeyMismatch);
            }
            if !names.insert(descriptor.object_name.as_str()) {
                return Err(BacnetResourceError::DuplicateObjectName);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetHistoryExportTable {
    pub schema_version: u16,
    pub descriptors: BTreeMap<String, BacnetHistoryExportDescriptor>,
}

impl Default for BacnetHistoryExportTable {
    fn default() -> Self {
        Self {
            schema_version: BACNET_RESOURCE_SCHEMA_VERSION,
            descriptors: BTreeMap::new(),
        }
    }
}

impl BacnetHistoryExportTable {
    pub fn insert(
        &mut self,
        descriptor: BacnetHistoryExportDescriptor,
    ) -> Result<(), BacnetResourceError> {
        descriptor.validate()?;
        // Niagara's BACnet server Log Export path exposes TrendLog (20).
        // TrendLogMultiple (27) exists in the Niagara runtime/type inventory,
        // but the server ReadRange implementation does not publish it as an
        // exportable log object; reject it instead of advertising a dead object.
        if descriptor.log_kind != BacnetTrendLogKind::TrendLog {
            return Err(BacnetResourceError::UnsupportedHistoryKind);
        }
        let key = format!(
            "{}:{}",
            descriptor.log_kind.object_type_id(),
            descriptor.object_instance
        );
        if self.descriptors.contains_key(&key) {
            return Err(BacnetResourceError::DuplicateObjectInstance);
        }
        if self
            .descriptors
            .values()
            .any(|existing| existing.object_name == descriptor.object_name)
        {
            return Err(BacnetResourceError::DuplicateObjectName);
        }
        self.descriptors.insert(key, descriptor);
        Ok(())
    }

    pub fn remove(
        &mut self,
        kind: BacnetTrendLogKind,
        instance: u32,
    ) -> Result<BacnetHistoryExportDescriptor, BacnetResourceError> {
        self.descriptors
            .remove(&format!("{}:{}", kind.object_type_id(), instance))
            .ok_or(BacnetResourceError::UnknownObject)
    }

    pub fn validate(&self) -> Result<(), BacnetResourceError> {
        if self.schema_version != BACNET_RESOURCE_SCHEMA_VERSION {
            return Err(BacnetResourceError::UnsupportedSchemaVersion);
        }
        let mut names = std::collections::BTreeSet::new();
        for (key, descriptor) in &self.descriptors {
            descriptor.validate()?;
            if descriptor.log_kind != BacnetTrendLogKind::TrendLog {
                return Err(BacnetResourceError::UnsupportedHistoryKind);
            }
            if key
                != &format!(
                    "{}:{}",
                    descriptor.log_kind.object_type_id(),
                    descriptor.object_instance
                )
            {
                return Err(BacnetResourceError::ObjectKeyMismatch);
            }
            if !names.insert(descriptor.object_name.as_str()) {
                return Err(BacnetResourceError::DuplicateObjectName);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetResourceError {
    InvalidBinding,
    InvalidObjectName,
    InvalidFolderId,
    InvalidRevision,
    InvalidScheduleDataType,
    InvalidScheduleProgram,
    InvalidBufferSize,
    InvalidHistoryBindings,
    HistoryShapeMismatch,
    UnsupportedHistoryKind,
    DuplicateHistoryBinding,
    ObjectInstanceOutOfRange,
    DuplicateObjectInstance,
    DuplicateObjectName,
    ObjectKeyMismatch,
    UnknownObject,
    UnsupportedSchemaVersion,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(instance: u32, name: &str) -> BacnetScheduleExportDescriptor {
        BacnetScheduleExportDescriptor {
            object_instance: instance,
            object_name: name.into(),
            description: String::new(),
            source_mode: BacnetScheduleSourceMode::StationSchedule,
            data_type: BacnetScheduleDataType::Boolean,
            binding: BacnetScheduleBinding {
                station_id: "station".into(),
                schedule_id: "weekly".into(),
                generation: 1,
            },
            folder_id: None,
            property_revision: 1,
            program: None,
            wire_program: None,
        }
    }

    fn history(kind: BacnetTrendLogKind, instance: u32, id: &str) -> BacnetHistoryExportDescriptor {
        BacnetHistoryExportDescriptor {
            object_instance: instance,
            object_name: format!("log-{instance}"),
            description: String::new(),
            log_kind: kind,
            record_mode: if kind == BacnetTrendLogKind::TrendLog {
                BacnetHistoryRecordMode::TimestampedValue
            } else {
                BacnetHistoryRecordMode::TimestampedMultiValue
            },
            histories: vec![BacnetHistoryBinding {
                station_id: "station".into(),
                history_id: id.into(),
                generation: 2,
            }],
            buffer_size: 1000,
            stop_when_full: false,
            enable: true,
            folder_id: None,
            property_revision: 1,
            creator_initial_properties: BTreeMap::new(),
        }
    }

    #[test]
    fn schedule_program_replacement_and_priority_change_are_atomic_revisioned_updates() {
        let mut table = BacnetScheduleExportTable::default();
        table.insert(schedule(9, "office")).unwrap();
        let program = crate::bacnet_server_schedule::BacnetScheduleWireProgram {
            value_type: crate::bacnet_server_schedule::ScheduleValueType::Boolean,
            present_value: crate::bacnet_server_schedule::ScheduleValue::Boolean(false),
            out_of_service: false,
            effective_period: crate::bacnet_server_schedule::ScheduleDateRange {
                start: crate::bacnet_server_schedule::ScheduleDate {
                    year: 2026,
                    month: 1,
                    day: 1,
                },
                end: crate::bacnet_server_schedule::ScheduleDate {
                    year: 2026,
                    month: 12,
                    day: 31,
                },
            },
            weekly_schedule: crate::bacnet_server_schedule::BacnetScheduleWireWeeklyProgram {
                days: std::array::from_fn(|_| {
                    crate::bacnet_server_schedule::BacnetScheduleWireDailyProgram {
                        entries: vec![],
                    }
                }),
            },
            exception_schedule: vec![],
            schedule_default: crate::bacnet_server_schedule::ScheduleValue::Boolean(false),
            list_of_object_property_references: vec![
                crate::bacnet_server_schedule::ScheduleObjectPropertyReference {
                    object_type: 0,
                    object_instance: 1,
                    property_id: 85,
                    array_index: None,
                },
            ],
            priority_for_writing: 8,
            calendar_reference: None,
        };
        assert_eq!(table.replace_wire_program(9, program).unwrap(), 2);
        assert_eq!(table.set_priority_for_writing(9, 4).unwrap(), 3);
        let current = table.descriptors.get(&9).unwrap();
        assert_eq!(current.property_revision, 3);
        assert_eq!(current.data_type, BacnetScheduleDataType::Boolean);
        assert_eq!(
            current.wire_program.as_ref().unwrap().priority_for_writing,
            4
        );
        assert!(table.set_priority_for_writing(9, 0).is_err());
    }

    #[test]
    fn schedule_exports_have_explicit_source_and_stable_descriptor_slot() {
        let mut table = BacnetScheduleExportTable::default();
        let descriptor = schedule(7, "AHU Occupancy");
        assert_eq!(descriptor.object_type_id(), 17);
        assert_eq!(descriptor.descriptor_slot_name(), "schedule_7");
        table.insert(descriptor).unwrap();
        assert_eq!(table.validate(), Ok(()));
        assert_eq!(table.remove(7).unwrap().object_name, "AHU Occupancy");
    }

    #[test]
    fn station_schedule_rejects_null_datatype_and_stale_generation() {
        let mut descriptor = schedule(1, "schedule");
        descriptor.data_type = BacnetScheduleDataType::Null;
        assert_eq!(
            descriptor.validate(),
            Err(BacnetResourceError::InvalidScheduleDataType)
        );
        descriptor.data_type = BacnetScheduleDataType::Boolean;
        descriptor.binding.generation = 0;
        assert_eq!(
            descriptor.validate(),
            Err(BacnetResourceError::InvalidBinding)
        );
    }

    #[test]
    fn station_schedule_accepts_niagara_string_schedule_datatype() {
        let mut descriptor = schedule(2, "string-schedule");
        descriptor.data_type = BacnetScheduleDataType::String;
        assert_eq!(descriptor.validate(), Ok(()));
    }

    #[test]
    fn station_schedule_descriptor_preserves_niagara_hundredth_second_wire_program() {
        use crate::bacnet_server_schedule::{
            BacnetScheduleTime, BacnetScheduleWireDailyProgram, BacnetScheduleWireProgram,
            BacnetScheduleWireTimeValue, BacnetScheduleWireWeeklyProgram, ScheduleDate,
            ScheduleDateRange, ScheduleObjectPropertyReference, ScheduleValue, ScheduleValueType,
        };

        let mut descriptor = schedule(9, "sub-minute-schedule");
        descriptor.data_type = BacnetScheduleDataType::Real;
        descriptor.wire_program = Some(BacnetScheduleWireProgram {
            value_type: ScheduleValueType::Real,
            present_value: ScheduleValue::Real(18.0),
            out_of_service: false,
            effective_period: ScheduleDateRange {
                start: ScheduleDate {
                    year: 2026,
                    month: 1,
                    day: 1,
                },
                end: ScheduleDate {
                    year: 2154,
                    month: 12,
                    day: 31,
                },
            },
            weekly_schedule: BacnetScheduleWireWeeklyProgram {
                days: std::array::from_fn(|_| BacnetScheduleWireDailyProgram {
                    entries: vec![BacnetScheduleWireTimeValue {
                        time: BacnetScheduleTime {
                            hour: 6,
                            minute: 0,
                            second: 0,
                            hundredths: 1,
                            unspecified: false,
                        },
                        value: ScheduleValue::Real(21.5),
                    }],
                }),
            },
            exception_schedule: vec![],
            schedule_default: ScheduleValue::Real(18.0),
            list_of_object_property_references: vec![ScheduleObjectPropertyReference {
                object_type: 2,
                object_instance: 2,
                property_id: 85,
                array_index: None,
            }],
            priority_for_writing: 16,
            calendar_reference: None,
        });

        assert_eq!(descriptor.validate(), Ok(()));
        let encoded = serde_json::to_vec(&descriptor).unwrap();
        let decoded: BacnetScheduleExportDescriptor = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, descriptor);
        assert_eq!(
            decoded.wire_program.as_ref().unwrap().weekly_schedule.days[0].entries[0]
                .time
                .hundredths_since_midnight()
                .unwrap(),
            Some(2_160_001)
        );
    }

    #[test]
    fn trend_log_and_multiple_log_are_distinct_bacnet_object_families() {
        let single = history(BacnetTrendLogKind::TrendLog, 3, "zone-temp");
        let multiple = history(BacnetTrendLogKind::TrendLogMultiple, 3, "zone-temp");
        assert_eq!(single.log_kind.object_type_id(), 20);
        assert_eq!(multiple.log_kind.object_type_id(), 27);
        assert_eq!(single.descriptor_slot_name(), "trendLog3");
        assert_eq!(multiple.descriptor_slot_name(), "trendLogMultiple3");
        assert_eq!(single.validate(), Ok(()));
        assert_eq!(multiple.validate(), Ok(()));
    }

    #[test]
    fn trend_log_multiple_requires_multiple_record_shape() {
        let mut descriptor = history(BacnetTrendLogKind::TrendLogMultiple, 4, "zone-temp");
        descriptor.record_mode = BacnetHistoryRecordMode::TimestampedValue;
        assert_eq!(
            descriptor.validate(),
            Err(BacnetResourceError::HistoryShapeMismatch)
        );
    }

    #[test]
    fn history_exports_reject_duplicate_sources_and_invalid_capacity() {
        let mut descriptor = history(BacnetTrendLogKind::TrendLogMultiple, 4, "zone-temp");
        descriptor.histories.push(descriptor.histories[0].clone());
        assert_eq!(
            descriptor.validate(),
            Err(BacnetResourceError::DuplicateHistoryBinding)
        );
        descriptor.histories.pop();
        descriptor.buffer_size = 0;
        assert_eq!(
            descriptor.validate(),
            Err(BacnetResourceError::InvalidBufferSize)
        );
    }

    #[test]
    fn schedule_and_history_tables_reject_duplicate_ids_and_names() {
        let mut schedules = BacnetScheduleExportTable::default();
        schedules.insert(schedule(1, "same")).unwrap();
        assert_eq!(
            schedules.insert(schedule(1, "other")),
            Err(BacnetResourceError::DuplicateObjectInstance)
        );
        assert_eq!(
            schedules.insert(schedule(2, "same")),
            Err(BacnetResourceError::DuplicateObjectName)
        );

        let mut histories = BacnetHistoryExportTable::default();
        histories
            .insert(history(BacnetTrendLogKind::TrendLog, 1, "h1"))
            .unwrap();
        assert_eq!(
            histories.insert(history(BacnetTrendLogKind::TrendLog, 1, "h2")),
            Err(BacnetResourceError::DuplicateObjectInstance)
        );
        assert_eq!(
            histories.insert(history(BacnetTrendLogKind::TrendLogMultiple, 2, "h3")),
            Err(BacnetResourceError::UnsupportedHistoryKind)
        );
        assert_eq!(histories.validate(), Ok(()));
    }

    #[test]
    fn descriptors_round_trip_through_json_without_collapsing_resource_types() {
        let mut schedules = BacnetScheduleExportTable::default();
        schedules.insert(schedule(5, "schedule")).unwrap();
        let encoded = serde_json::to_string(&schedules).unwrap();
        let decoded: BacnetScheduleExportTable = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, schedules);

        let mut histories = BacnetHistoryExportTable::default();
        histories
            .insert(history(BacnetTrendLogKind::TrendLog, 9, "history"))
            .unwrap();
        let encoded = serde_json::to_string(&histories).unwrap();
        let decoded: BacnetHistoryExportTable = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, histories);
    }
}

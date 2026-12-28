//! Niagara BACnet Schedule Import/Export extension semantics.
//!
//! Ported from BBacnetScheduleImportExt, BBacnetScheduleExport,
//! BBacnetScheduleDeviceExt and ScheduleSupport0/4. This is the Station-owned
//! job/policy layer; APDU encoding remains in the BACnet C Worker and schedule
//! value encoding/decoding remains in the adjacent Rust schedule codecs.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const BACNET_SCHEDULE_PRIORITY_MIN: u8 = 1;
pub const BACNET_SCHEDULE_PRIORITY_MAX: u8 = 16;
pub const BACNET_PROP_OBJECT_NAME: u32 = 77;
pub const BACNET_PROP_PRESENT_VALUE: u32 = 85;
pub const BACNET_PROP_WEEKLY_SCHEDULE: u32 = 123;
pub const BACNET_PROP_EXCEPTION_SCHEDULE: u32 = 38;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NiagaraScheduleSupportVersion {
    Revision0,
    Revision4,
}

impl NiagaraScheduleSupportVersion {
    /// Niagara selects ScheduleSupport4 for protocol revision >= 4 and the
    /// legacy ScheduleSupport0 codec otherwise.
    pub const fn for_protocol_revision(revision: u16) -> Self {
        if revision >= 4 {
            Self::Revision4
        } else {
            Self::Revision0
        }
    }

    pub const fn preserves_subsecond_time(self) -> bool {
        matches!(self, Self::Revision4)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraScheduleImportExtension {
    pub station_schedule_id: String,
    pub supervisor_id: String,
    pub object_type: u16,
    pub object_instance: u32,
    pub priority_for_writing: u8,
    pub enabled: bool,
    pub revision: u64,
}

impl NiagaraScheduleImportExtension {
    pub fn validate(&self) -> Result<(), ScheduleManagerError> {
        valid_id(&self.station_schedule_id)?;
        valid_supervisor_ordinal(&self.supervisor_id)?;
        validate_import_object(self.object_type, self.object_instance)?;
        validate_priority(self.priority_for_writing)?;
        if self.revision == 0 {
            return Err(ScheduleManagerError::InvalidRevision);
        }
        Ok(())
    }

    pub fn set_priority(
        &mut self,
        expected_revision: u64,
        priority: u8,
    ) -> Result<u64, ScheduleManagerError> {
        validate_priority(priority)?;
        bump_revision(&mut self.revision, expected_revision)?;
        self.priority_for_writing = priority;
        Ok(self.revision)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NiagaraScheduleEnumWriteMode {
    Enumerated,
    Unsigned,
    Signed,
    CharacterString,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraScheduleExportExtension {
    pub station_schedule_id: String,
    pub supervisor_ordinary: String,
    pub object_type: u16,
    pub object_instance: u32,
    pub data_type: crate::bacnet_server_schedule::ScheduleValueType,
    pub priority_for_writing: u8,
    /// BACnet property identifiers skipped by the Niagara SkipWrites facets.
    pub skip_write_properties: BTreeSet<u32>,
    pub write_enum_as: NiagaraScheduleEnumWriteMode,
    pub skip_writes_on_error: bool,
    pub out_of_service: bool,
    pub revision: u64,
}

impl NiagaraScheduleExportExtension {
    pub fn validate(&self) -> Result<(), ScheduleManagerError> {
        valid_id(&self.station_schedule_id)?;
        if self.supervisor_ordinary.trim().is_empty() || self.supervisor_ordinary.len() > 512 {
            return Err(ScheduleManagerError::InvalidSupervisorOrd);
        }
        validate_object(self.object_type, self.object_instance)?;
        validate_priority(self.priority_for_writing)?;
        if self.revision == 0 || self.skip_write_properties.len() > 256 {
            return Err(ScheduleManagerError::InvalidRevision);
        }
        if self.skip_write_properties.iter().any(|id| *id > 4_194_303) {
            return Err(ScheduleManagerError::InvalidProperty);
        }
        Ok(())
    }

    pub fn should_skip_write(&self, property_id: u32) -> bool {
        self.out_of_service || self.skip_write_properties.contains(&property_id)
    }

    pub fn change_write_policy(
        &mut self,
        expected_revision: u64,
        priority: u8,
        skip_write_properties: BTreeSet<u32>,
        write_enum_as: NiagaraScheduleEnumWriteMode,
        out_of_service: bool,
    ) -> Result<u64, ScheduleManagerError> {
        validate_priority(priority)?;
        if skip_write_properties.len() > 256
            || skip_write_properties.iter().any(|id| *id > 4_194_303)
        {
            return Err(ScheduleManagerError::InvalidProperty);
        }
        bump_revision(&mut self.revision, expected_revision)?;
        self.priority_for_writing = priority;
        self.skip_write_properties = skip_write_properties;
        self.write_enum_as = write_enum_as;
        self.out_of_service = out_of_service;
        Ok(self.revision)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleJobPhase {
    Created,
    ReadingObjectName,
    ReadingPresentValue,
    ReadingScheduleDefault,
    ReadingWeeklySchedule,
    ReadingExceptionSchedule,
    ResolvingCalendarReferences,
    Validating,
    ReadyToCommit,
    Committed,
    WritingScheduleDefault,
    WritingWeeklySchedule,
    WritingExceptionSchedule,
    VerifyingReadback,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchedulePropertyResult {
    pub property_id: u32,
    pub acknowledged: bool,
    pub error_class: Option<u16>,
    pub error_code: Option<u16>,
    pub skipped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraScheduleJob {
    pub job_id: String,
    pub station_id: String,
    pub generation: u64,
    pub object_type: u16,
    pub object_instance: u32,
    pub phase: ScheduleJobPhase,
    pub property_results: Vec<SchedulePropertyResult>,
    pub candidate_digest: Option<String>,
    pub failure: Option<String>,
    pub revision: u64,
}

impl NiagaraScheduleJob {
    pub fn new(
        job_id: impl Into<String>,
        station_id: impl Into<String>,
        generation: u64,
        object_type: u16,
        object_instance: u32,
    ) -> Result<Self, ScheduleManagerError> {
        let job_id = job_id.into();
        let station_id = station_id.into();
        valid_id(&job_id)?;
        valid_id(&station_id)?;
        if generation == 0 {
            return Err(ScheduleManagerError::InvalidGeneration);
        }
        validate_object(object_type, object_instance)?;
        Ok(Self {
            job_id,
            station_id,
            generation,
            object_type,
            object_instance,
            phase: ScheduleJobPhase::Created,
            property_results: Vec::new(),
            candidate_digest: None,
            failure: None,
            revision: 1,
        })
    }

    pub fn begin_import(&mut self) -> Result<(), ScheduleManagerError> {
        self.transition(
            ScheduleJobPhase::Created,
            ScheduleJobPhase::ReadingObjectName,
        )
    }

    pub fn advance_import(&mut self, next: ScheduleJobPhase) -> Result<(), ScheduleManagerError> {
        let valid = matches!(
            (self.phase, next),
            (
                ScheduleJobPhase::ReadingObjectName,
                ScheduleJobPhase::ReadingPresentValue
            ) | (
                ScheduleJobPhase::ReadingPresentValue,
                ScheduleJobPhase::ReadingScheduleDefault
            ) | (
                ScheduleJobPhase::ReadingScheduleDefault,
                ScheduleJobPhase::ReadingWeeklySchedule
            ) | (
                ScheduleJobPhase::ReadingWeeklySchedule,
                ScheduleJobPhase::ReadingExceptionSchedule
            ) | (
                ScheduleJobPhase::ReadingExceptionSchedule,
                ScheduleJobPhase::ResolvingCalendarReferences
            ) | (
                ScheduleJobPhase::ReadingExceptionSchedule,
                ScheduleJobPhase::Validating
            ) | (
                ScheduleJobPhase::ResolvingCalendarReferences,
                ScheduleJobPhase::Validating
            ) | (
                ScheduleJobPhase::Validating,
                ScheduleJobPhase::ReadyToCommit
            ) | (ScheduleJobPhase::ReadyToCommit, ScheduleJobPhase::Committed)
        );
        if !valid {
            return Err(ScheduleManagerError::InvalidTransition);
        }
        self.set_phase(next)
    }

    pub fn begin_export(&mut self) -> Result<(), ScheduleManagerError> {
        self.transition(
            ScheduleJobPhase::Created,
            ScheduleJobPhase::WritingScheduleDefault,
        )
    }

    /// Start a Niagara ScheduleExport using its complete property policy.
    /// Properties disabled by SkipWrites are recorded as explicit skipped
    /// outcomes and advance the same ordered state machine without Worker I/O.
    pub fn begin_export_with_policy(
        &mut self,
        active_generation: u64,
        extension: &NiagaraScheduleExportExtension,
    ) -> Result<(), ScheduleManagerError> {
        self.fence_generation(active_generation)?;
        extension.validate()?;
        if self.object_type != extension.object_type
            || self.object_instance != extension.object_instance
        {
            return Err(ScheduleManagerError::InvalidObject);
        }
        self.begin_export()?;
        for property_id in [
            174,
            BACNET_PROP_WEEKLY_SCHEDULE,
            BACNET_PROP_EXCEPTION_SCHEDULE,
        ] {
            if extension.should_skip_write(property_id) {
                self.settle_export_property(
                    active_generation,
                    SchedulePropertyResult {
                        property_id,
                        acknowledged: false,
                        error_class: None,
                        error_code: None,
                        skipped: true,
                    },
                    extension.skip_writes_on_error,
                )?;
            }
        }
        Ok(())
    }

    pub fn advance_export(&mut self, next: ScheduleJobPhase) -> Result<(), ScheduleManagerError> {
        let valid = matches!(
            (self.phase, next),
            (
                ScheduleJobPhase::WritingScheduleDefault,
                ScheduleJobPhase::WritingWeeklySchedule
            ) | (
                ScheduleJobPhase::WritingScheduleDefault,
                ScheduleJobPhase::WritingExceptionSchedule
            ) | (
                ScheduleJobPhase::WritingScheduleDefault,
                ScheduleJobPhase::VerifyingReadback
            ) | (
                ScheduleJobPhase::WritingWeeklySchedule,
                ScheduleJobPhase::WritingExceptionSchedule
            ) | (
                ScheduleJobPhase::WritingWeeklySchedule,
                ScheduleJobPhase::VerifyingReadback
            ) | (
                ScheduleJobPhase::WritingExceptionSchedule,
                ScheduleJobPhase::VerifyingReadback
            ) | (
                ScheduleJobPhase::VerifyingReadback,
                ScheduleJobPhase::Committed
            )
        );
        if !valid {
            return Err(ScheduleManagerError::InvalidTransition);
        }
        self.set_phase(next)
    }

    pub fn record_property_result(
        &mut self,
        result: SchedulePropertyResult,
    ) -> Result<(), ScheduleManagerError> {
        if self.phase == ScheduleJobPhase::Committed || self.phase == ScheduleJobPhase::Failed {
            return Err(ScheduleManagerError::TerminalJob);
        }
        if self
            .property_results
            .iter()
            .any(|r| r.property_id == result.property_id)
        {
            return Err(ScheduleManagerError::DuplicatePropertyResult);
        }
        let next_revision = self.next_revision()?;
        self.property_results.push(result);
        self.revision = next_revision;
        Ok(())
    }

    /// Niagara's skipWriteOnError is applied at property granularity. Without
    /// that option the first failed property terminates the export job.
    pub fn settle_property_write(
        &mut self,
        result: SchedulePropertyResult,
        skip_write_on_error: bool,
    ) -> Result<bool, ScheduleManagerError> {
        if result.acknowledged || result.skipped || skip_write_on_error {
            self.record_property_result(result)?;
            return Ok(true);
        }
        if self.phase == ScheduleJobPhase::Committed || self.phase == ScheduleJobPhase::Failed {
            return Err(ScheduleManagerError::TerminalJob);
        }
        if self
            .property_results
            .iter()
            .any(|existing| existing.property_id == result.property_id)
        {
            return Err(ScheduleManagerError::DuplicatePropertyResult);
        }
        let next_revision = self
            .revision
            .checked_add(2)
            .ok_or(ScheduleManagerError::CounterOverflow)?;
        let property_id = result.property_id;
        self.property_results.push(result);
        self.failure = Some(format!(
            "BACnet schedule property {property_id} write failed"
        ));
        self.phase = ScheduleJobPhase::Failed;
        self.revision = next_revision;
        Ok(false)
    }

    /// Settle exactly the property currently being exported, fence it against
    /// the active Station generation, persist its ACK/error outcome in the job,
    /// and advance the Niagara property sequence. A failed write terminates
    /// immediately unless the caller explicitly enables skipWriteOnError.
    pub fn settle_export_property(
        &mut self,
        active_generation: u64,
        result: SchedulePropertyResult,
        skip_write_on_error: bool,
    ) -> Result<bool, ScheduleManagerError> {
        self.fence_generation(active_generation)?;
        let (expected_property, next_phase) = match self.phase {
            ScheduleJobPhase::WritingScheduleDefault => {
                (174, ScheduleJobPhase::WritingWeeklySchedule)
            }
            ScheduleJobPhase::WritingWeeklySchedule => (
                BACNET_PROP_WEEKLY_SCHEDULE,
                ScheduleJobPhase::WritingExceptionSchedule,
            ),
            ScheduleJobPhase::WritingExceptionSchedule => (
                BACNET_PROP_EXCEPTION_SCHEDULE,
                ScheduleJobPhase::VerifyingReadback,
            ),
            _ => return Err(ScheduleManagerError::InvalidTransition),
        };
        if result.property_id != expected_property {
            return Err(ScheduleManagerError::InvalidProperty);
        }
        if result.skipped
            && (result.acknowledged || result.error_class.is_some() || result.error_code.is_some())
        {
            return Err(ScheduleManagerError::InvalidManagerState);
        }
        if !result.acknowledged
            && !result.skipped
            && (result.error_class.is_none() || result.error_code.is_none())
        {
            return Err(ScheduleManagerError::InvalidManagerState);
        }
        let may_continue = self.settle_property_write(result, skip_write_on_error)?;
        if may_continue {
            self.advance_export(next_phase)?;
        }
        Ok(may_continue)
    }

    pub fn fail(&mut self, reason: impl Into<String>) -> Result<(), ScheduleManagerError> {
        if matches!(
            self.phase,
            ScheduleJobPhase::Committed | ScheduleJobPhase::Failed
        ) {
            return Err(ScheduleManagerError::TerminalJob);
        }
        let reason = reason.into();
        if reason.is_empty() || reason.len() > 1024 {
            return Err(ScheduleManagerError::InvalidFailure);
        }
        let next_revision = self.next_revision()?;
        self.failure = Some(reason);
        self.phase = ScheduleJobPhase::Failed;
        self.revision = next_revision;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), ScheduleManagerError> {
        valid_id(&self.job_id)?;
        valid_id(&self.station_id)?;
        validate_object(self.object_type, self.object_instance)?;
        if self.generation == 0
            || self.revision == 0
            || self.property_results.len() > 64
            || self
                .candidate_digest
                .as_ref()
                .is_some_and(|value| value.is_empty() || value.len() > 256)
            || self
                .failure
                .as_ref()
                .is_some_and(|value| value.is_empty() || value.len() > 1024)
            || (self.phase == ScheduleJobPhase::Failed) != self.failure.is_some()
        {
            return Err(ScheduleManagerError::InvalidManagerState);
        }
        let mut properties = BTreeSet::new();
        for result in &self.property_results {
            if result.property_id > 4_194_303
                || !properties.insert(result.property_id)
                || (result.acknowledged
                    && (result.error_class.is_some() || result.error_code.is_some()))
                || (result.error_class.is_some() != result.error_code.is_some())
            {
                return Err(ScheduleManagerError::InvalidManagerState);
            }
        }
        Ok(())
    }

    pub fn fence_generation(&self, active_generation: u64) -> Result<(), ScheduleManagerError> {
        if self.generation != active_generation {
            Err(ScheduleManagerError::StaleGeneration)
        } else {
            Ok(())
        }
    }

    fn transition(
        &mut self,
        expected: ScheduleJobPhase,
        next: ScheduleJobPhase,
    ) -> Result<(), ScheduleManagerError> {
        if self.phase != expected {
            return Err(ScheduleManagerError::InvalidTransition);
        }
        self.set_phase(next)
    }

    fn set_phase(&mut self, phase: ScheduleJobPhase) -> Result<(), ScheduleManagerError> {
        let next_revision = self.next_revision()?;
        self.phase = phase;
        self.revision = next_revision;
        Ok(())
    }

    fn next_revision(&self) -> Result<u64, ScheduleManagerError> {
        self.revision
            .checked_add(1)
            .ok_or(ScheduleManagerError::CounterOverflow)
    }
}

/// The ordered BACnet property write plan produced by Niagara's ScheduleExport.
/// Device I/O is executed later by the authenticated Worker command channel.
pub fn export_property_plan(
    extension: &NiagaraScheduleExportExtension,
) -> Result<Vec<u32>, ScheduleManagerError> {
    extension.validate()?;
    let mut properties = vec![
        174,
        BACNET_PROP_WEEKLY_SCHEDULE,
        BACNET_PROP_EXCEPTION_SCHEDULE,
    ];
    properties.retain(|property| !extension.should_skip_write(*property));
    Ok(properties)
}

/// One fully encoded property in Niagara ScheduleExport order. The payload is
/// the BACnet application/constructed value bytes produced by the Rust codec;
/// the C Worker is responsible only for wrapping it in the WriteProperty APDU.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraScheduleEncodedProperty {
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub encoded_value: Vec<u8>,
}

/// Build the complete typed write batch for BBacnetScheduleExport. Validation
/// and all encoding happen before a job can submit any physical write, so a
/// malformed Weekly/Exception schedule cannot leave a partially written
/// remote object. The caller still must fence the job generation and persist
/// each per-property ACK before advancing the job.
fn encode_enum_value_as(
    value: &mut crate::bacnet_server_schedule::ScheduleValue,
    mode: NiagaraScheduleEnumWriteMode,
) -> Result<(), ScheduleManagerError> {
    use crate::bacnet_server_schedule::ScheduleValue;
    let converted = match (value.clone(), mode) {
        (ScheduleValue::Null, _) => return Ok(()),
        (ScheduleValue::Enumerated(value), NiagaraScheduleEnumWriteMode::Enumerated)
        | (ScheduleValue::Unsigned(value), NiagaraScheduleEnumWriteMode::Enumerated) => {
            ScheduleValue::Enumerated(value)
        }
        (ScheduleValue::Signed(value), NiagaraScheduleEnumWriteMode::Enumerated) if value >= 0 => {
            ScheduleValue::Enumerated(value as u32)
        }
        (ScheduleValue::Enumerated(value), NiagaraScheduleEnumWriteMode::Unsigned)
        | (ScheduleValue::Unsigned(value), NiagaraScheduleEnumWriteMode::Unsigned) => {
            ScheduleValue::Unsigned(value)
        }
        (ScheduleValue::Enumerated(value), NiagaraScheduleEnumWriteMode::Signed)
        | (ScheduleValue::Unsigned(value), NiagaraScheduleEnumWriteMode::Signed) => {
            ScheduleValue::Signed(
                i32::try_from(value).map_err(|_| ScheduleManagerError::InvalidProperty)?,
            )
        }
        (ScheduleValue::Signed(value), NiagaraScheduleEnumWriteMode::Signed) => {
            ScheduleValue::Signed(value)
        }
        (ScheduleValue::Enumerated(value), NiagaraScheduleEnumWriteMode::CharacterString)
        | (ScheduleValue::Unsigned(value), NiagaraScheduleEnumWriteMode::CharacterString) => {
            ScheduleValue::String(value.to_string())
        }
        (ScheduleValue::Signed(value), NiagaraScheduleEnumWriteMode::CharacterString) => {
            ScheduleValue::String(value.to_string())
        }
        _ => return Err(ScheduleManagerError::InvalidProperty),
    };
    *value = converted;
    Ok(())
}

/// Apply Niagara's WriteEnumAs facet consistently to every schedule value,
/// including Present_Value, Schedule_Default, all seven weekly days and every
/// exception event. Conversion is fail-closed (notably for unsigned values
/// that cannot be represented by a BACnet signed integer).
fn apply_enum_write_mode(
    program: &mut crate::bacnet_server_schedule::BacnetScheduleWireProgram,
    mode: NiagaraScheduleEnumWriteMode,
) -> Result<(), ScheduleManagerError> {
    use crate::bacnet_server_schedule::ScheduleValueType;
    if program.value_type != ScheduleValueType::Enumerated {
        return Ok(());
    }
    let target_type = match mode {
        NiagaraScheduleEnumWriteMode::Enumerated => ScheduleValueType::Enumerated,
        NiagaraScheduleEnumWriteMode::Unsigned => ScheduleValueType::Unsigned,
        NiagaraScheduleEnumWriteMode::Signed => ScheduleValueType::Signed,
        NiagaraScheduleEnumWriteMode::CharacterString => ScheduleValueType::String,
    };
    encode_enum_value_as(&mut program.present_value, mode)?;
    encode_enum_value_as(&mut program.schedule_default, mode)?;
    for day in &mut program.weekly_schedule.days {
        for entry in &mut day.entries {
            encode_enum_value_as(&mut entry.value, mode)?;
        }
    }
    for exception in &mut program.exception_schedule {
        for entry in &mut exception.daily_program.entries {
            encode_enum_value_as(&mut entry.value, mode)?;
        }
    }
    program.value_type = target_type;
    program
        .validate()
        .map_err(|_| ScheduleManagerError::InvalidProperty)
}

/// Build the complete typed write batch for BBacnetScheduleExport. Validation
/// and all encoding happen before a job can submit any physical write, so a
/// malformed Weekly/Exception schedule cannot leave a partially written
/// remote object. The caller still must fence the job generation and persist
/// each per-property ACK before advancing the job.
pub fn encode_schedule_export_batch(
    extension: &NiagaraScheduleExportExtension,
    program: &crate::bacnet_server_schedule::BacnetScheduleWireProgram,
) -> Result<Vec<NiagaraScheduleEncodedProperty>, ScheduleManagerError> {
    extension.validate()?;
    program
        .validate()
        .map_err(|_| ScheduleManagerError::InvalidManagerState)?;
    if extension.data_type != program.value_type {
        return Err(ScheduleManagerError::InvalidProperty);
    }
    let mut export_program = program.clone();
    apply_enum_write_mode(&mut export_program, extension.write_enum_as)?;
    let mut encoded = Vec::with_capacity(3);
    for property_id in export_property_plan(extension)? {
        let encoded_value = match property_id {
            174 => crate::bacnet_schedule_wire_encode::encode_schedule_scalar_property(
                &export_program,
                property_id,
            ),
            BACNET_PROP_WEEKLY_SCHEDULE => {
                crate::bacnet_schedule_wire_encode::encode_weekly_schedule(&export_program)
            }
            BACNET_PROP_EXCEPTION_SCHEDULE => {
                crate::bacnet_schedule_wire_encode::encode_exception_schedule(&export_program)
            }
            _ => return Err(ScheduleManagerError::InvalidProperty),
        }
        .map_err(|_| ScheduleManagerError::InvalidManagerState)?;
        encoded.push(NiagaraScheduleEncodedProperty {
            property_id,
            array_index: None,
            encoded_value,
        });
    }
    Ok(encoded)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraScheduleTypeChangePlan {
    pub old_type: crate::bacnet_server_schedule::ScheduleValueType,
    pub new_type: crate::bacnet_server_schedule::ScheduleValueType,
    pub properties_to_write: Vec<u32>,
    pub properties_to_read_back: Vec<u32>,
    pub revision: u64,
}

impl NiagaraScheduleTypeChangePlan {
    /// Niagara BBacnetScheduleTypeChangeJob writes the new schedule default,
    /// weekly schedule and exception schedule, then updates the local
    /// SupervisorOrd/DataType only after every remote write is acknowledged.
    pub fn build(
        old_type: crate::bacnet_server_schedule::ScheduleValueType,
        new_type: crate::bacnet_server_schedule::ScheduleValueType,
        revision: u64,
    ) -> Result<Self, ScheduleManagerError> {
        if revision == 0 {
            return Err(ScheduleManagerError::InvalidRevision);
        }
        if old_type == new_type {
            return Err(ScheduleManagerError::NoTypeChange);
        }
        Ok(Self {
            old_type,
            new_type,
            properties_to_write: vec![
                174,
                BACNET_PROP_WEEKLY_SCHEDULE,
                BACNET_PROP_EXCEPTION_SCHEDULE,
            ],
            properties_to_read_back: vec![
                174,
                BACNET_PROP_WEEKLY_SCHEDULE,
                BACNET_PROP_EXCEPTION_SCHEDULE,
            ],
            revision,
        })
    }

    pub fn confirm_remote_writes(
        &self,
        results: &[SchedulePropertyResult],
    ) -> Result<(), ScheduleManagerError> {
        for property in &self.properties_to_write {
            let result = results
                .iter()
                .find(|result| result.property_id == *property)
                .ok_or(ScheduleManagerError::MissingPropertyResult)?;
            if !result.acknowledged || result.skipped {
                return Err(ScheduleManagerError::RemoteWriteFailed(*property));
            }
        }
        Ok(())
    }

    pub fn confirm_readback(
        &self,
        readback_properties: &BTreeSet<u32>,
    ) -> Result<(), ScheduleManagerError> {
        if self
            .properties_to_read_back
            .iter()
            .all(|id| readback_properties.contains(id))
        {
            Ok(())
        } else {
            Err(ScheduleManagerError::ReadbackIncomplete)
        }
    }

    /// Confirm a Niagara ScheduleTypeChange against independently decoded
    /// BACnet ReadProperty values. Property presence alone is insufficient:
    /// each value must byte-match the canonical Rust encoding that was ACKed.
    /// The caller obtains these values through a fresh Worker read, not by
    /// echoing the submitted command payload.
    pub fn confirm_readback_values(
        &self,
        expected: &[NiagaraScheduleEncodedProperty],
        actual: &BTreeMap<u32, Vec<u8>>,
    ) -> Result<(), ScheduleManagerError> {
        for property_id in &self.properties_to_read_back {
            let expected_value = expected
                .iter()
                .find(|property| property.property_id == *property_id)
                .ok_or(ScheduleManagerError::MissingPropertyResult)?;
            let actual_value = actual
                .get(property_id)
                .ok_or(ScheduleManagerError::ReadbackIncomplete)?;
            if expected_value.encoded_value != *actual_value {
                return Err(ScheduleManagerError::ReadbackMismatch(*property_id));
            }
        }
        Ok(())
    }
}

/// Durable lifecycle for Niagara BBacnetScheduleTypeChangeJob. The Station
/// commits the new local data type only after all three remote writes are
/// acknowledged and a separate ReadProperty pass matches their exact wire
/// values. The caller must persist each transition in the Schedule Manager CAS
/// snapshot before issuing the next Worker operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NiagaraScheduleTypeChangePhase {
    Created,
    WritingScheduleDefault,
    WritingWeeklySchedule,
    WritingExceptionSchedule,
    VerifyingReadback,
    Committed,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraScheduleTypeChangeJob {
    pub job_id: String,
    pub generation: u64,
    pub plan: NiagaraScheduleTypeChangePlan,
    pub expected_values: Vec<NiagaraScheduleEncodedProperty>,
    pub phase: NiagaraScheduleTypeChangePhase,
    pub write_results: Vec<SchedulePropertyResult>,
    pub revision: u64,
    pub failure: Option<String>,
}

impl NiagaraScheduleTypeChangeJob {
    pub fn new(
        job_id: String,
        generation: u64,
        plan: NiagaraScheduleTypeChangePlan,
        expected_values: Vec<NiagaraScheduleEncodedProperty>,
    ) -> Result<Self, ScheduleManagerError> {
        valid_id(&job_id)?;
        if generation == 0 || plan.revision == 0 || expected_values.len() != 3 {
            return Err(ScheduleManagerError::InvalidGeneration);
        }
        let expected_ids = [
            174,
            BACNET_PROP_WEEKLY_SCHEDULE,
            BACNET_PROP_EXCEPTION_SCHEDULE,
        ];
        if expected_values
            .iter()
            .map(|value| value.property_id)
            .collect::<Vec<_>>()
            != expected_ids
            || expected_values
                .iter()
                .any(|value| value.array_index.is_some() || value.encoded_value.is_empty())
            || plan.properties_to_write.as_slice() != expected_ids.as_slice()
            || plan.properties_to_read_back.as_slice() != expected_ids.as_slice()
        {
            return Err(ScheduleManagerError::InvalidProperty);
        }
        Ok(Self {
            job_id,
            generation,
            plan,
            expected_values,
            phase: NiagaraScheduleTypeChangePhase::Created,
            write_results: Vec::new(),
            revision: 1,
            failure: None,
        })
    }

    pub fn begin(&mut self, active_generation: u64) -> Result<(), ScheduleManagerError> {
        self.fence_generation(active_generation)?;
        if self.phase != NiagaraScheduleTypeChangePhase::Created {
            return Err(ScheduleManagerError::InvalidTransition);
        }
        self.phase = NiagaraScheduleTypeChangePhase::WritingScheduleDefault;
        self.bump_revision()
    }

    /// Return the sole property eligible for dispatch in the current phase.
    /// None means the job is not currently waiting for a write.
    pub fn next_write_property(
        &self,
        active_generation: u64,
    ) -> Result<Option<u32>, ScheduleManagerError> {
        self.fence_generation(active_generation)?;
        Ok(match self.phase {
            NiagaraScheduleTypeChangePhase::WritingScheduleDefault => Some(174),
            NiagaraScheduleTypeChangePhase::WritingWeeklySchedule => {
                Some(BACNET_PROP_WEEKLY_SCHEDULE)
            }
            NiagaraScheduleTypeChangePhase::WritingExceptionSchedule => {
                Some(BACNET_PROP_EXCEPTION_SCHEDULE)
            }
            _ => None,
        })
    }

    /// Settle only the currently outstanding property. A negative device ACK
    /// fails the type change; no later property is submitted.
    pub fn settle_write(
        &mut self,
        active_generation: u64,
        property_id: u32,
        acknowledged: bool,
    ) -> Result<NiagaraScheduleTypeChangePhase, ScheduleManagerError> {
        self.fence_generation(active_generation)?;
        let (expected, next) = match self.phase {
            NiagaraScheduleTypeChangePhase::WritingScheduleDefault => {
                (174, NiagaraScheduleTypeChangePhase::WritingWeeklySchedule)
            }
            NiagaraScheduleTypeChangePhase::WritingWeeklySchedule => (
                BACNET_PROP_WEEKLY_SCHEDULE,
                NiagaraScheduleTypeChangePhase::WritingExceptionSchedule,
            ),
            NiagaraScheduleTypeChangePhase::WritingExceptionSchedule => (
                BACNET_PROP_EXCEPTION_SCHEDULE,
                NiagaraScheduleTypeChangePhase::VerifyingReadback,
            ),
            _ => return Err(ScheduleManagerError::InvalidTransition),
        };
        if property_id != expected {
            return Err(ScheduleManagerError::InvalidProperty);
        }
        self.write_results.push(SchedulePropertyResult {
            property_id,
            acknowledged,
            error_class: None,
            error_code: None,
            skipped: false,
        });
        if !acknowledged {
            self.phase = NiagaraScheduleTypeChangePhase::Failed;
            self.failure = Some(format!(
                "BACnet schedule type-change write failed for property {property_id}"
            ));
        } else {
            self.phase = next;
        }
        self.bump_revision()?;
        Ok(self.phase)
    }

    /// Independent readback must contain the exact bytes returned by fresh
    /// device reads. Only this method completes the type change.
    pub fn confirm_readback(
        &mut self,
        active_generation: u64,
        actual: &BTreeMap<u32, Vec<u8>>,
    ) -> Result<(), ScheduleManagerError> {
        self.fence_generation(active_generation)?;
        if self.phase != NiagaraScheduleTypeChangePhase::VerifyingReadback {
            return Err(ScheduleManagerError::InvalidTransition);
        }
        self.plan.confirm_remote_writes(&self.write_results)?;
        self.plan
            .confirm_readback_values(&self.expected_values, actual)?;
        self.phase = NiagaraScheduleTypeChangePhase::Committed;
        self.bump_revision()
    }

    pub fn fence_generation(&self, active_generation: u64) -> Result<(), ScheduleManagerError> {
        if self.generation == 0 || self.generation != active_generation {
            Err(ScheduleManagerError::StaleGeneration)
        } else {
            Ok(())
        }
    }

    fn bump_revision(&mut self) -> Result<(), ScheduleManagerError> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(ScheduleManagerError::CounterOverflow)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), ScheduleManagerError> {
        valid_id(&self.job_id)?;
        if self.generation == 0
            || self.revision == 0
            || self.plan.revision == 0
            || self.expected_values.len() != 3
            || self.write_results.len() > 3
        {
            return Err(ScheduleManagerError::InvalidManagerState);
        }
        let expected_ids = [
            174,
            BACNET_PROP_WEEKLY_SCHEDULE,
            BACNET_PROP_EXCEPTION_SCHEDULE,
        ];
        if self.plan.properties_to_write.as_slice() != expected_ids.as_slice()
            || self.plan.properties_to_read_back.as_slice() != expected_ids.as_slice()
            || self
                .expected_values
                .iter()
                .map(|value| value.property_id)
                .collect::<Vec<_>>()
                != expected_ids
            || self
                .expected_values
                .iter()
                .any(|value| value.array_index.is_some() || value.encoded_value.is_empty())
            || self
                .write_results
                .iter()
                .enumerate()
                .any(|(index, result)| result.property_id != expected_ids[index] || result.skipped)
        {
            return Err(ScheduleManagerError::InvalidManagerState);
        }
        let expected_results = match self.phase {
            NiagaraScheduleTypeChangePhase::Created
            | NiagaraScheduleTypeChangePhase::WritingScheduleDefault => 0,
            NiagaraScheduleTypeChangePhase::WritingWeeklySchedule => 1,
            NiagaraScheduleTypeChangePhase::WritingExceptionSchedule => 2,
            NiagaraScheduleTypeChangePhase::VerifyingReadback
            | NiagaraScheduleTypeChangePhase::Committed => 3,
            NiagaraScheduleTypeChangePhase::Failed => self.write_results.len(),
        };
        if self.write_results.len() != expected_results
            || (self.phase == NiagaraScheduleTypeChangePhase::Committed
                && self.write_results.iter().any(|result| !result.acknowledged))
            || (self.phase == NiagaraScheduleTypeChangePhase::Failed && self.failure.is_none())
            || (self.phase != NiagaraScheduleTypeChangePhase::Failed && self.failure.is_some())
        {
            return Err(ScheduleManagerError::InvalidManagerState);
        }
        Ok(())
    }
}

/// Niagara sorts SpecialEvents by priority before presenting/writing them.
/// Equal priorities retain source order, making export deterministic.
pub fn sort_special_events_by_priority<T>(events: &mut [T], priority: impl Fn(&T) -> u8) {
    events.sort_by_key(|event| priority(event));
}

/// Assign priorities in source order using Niagara's 1..=16 range. Niagara
/// saturates at priority 16 when more than sixteen SpecialEvents are present.
pub fn assign_special_event_priorities<T>(
    events: &mut [T],
    mut set_priority: impl FnMut(&mut T, u8),
) -> Result<(), ScheduleManagerError> {
    for (index, event) in events.iter_mut().enumerate() {
        set_priority(
            event,
            ((index + 1).min(usize::from(BACNET_SCHEDULE_PRIORITY_MAX))) as u8,
        );
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraScheduleManagerState {
    pub schema_version: u16,
    pub support_version: NiagaraScheduleSupportVersion,
    pub skip_write_on_error: bool,
    pub imports: BTreeMap<String, NiagaraScheduleImportExtension>,
    pub exports: BTreeMap<String, NiagaraScheduleExportExtension>,
    pub jobs: BTreeMap<String, NiagaraScheduleJob>,
    #[serde(default)]
    pub type_change_jobs: BTreeMap<String, NiagaraScheduleTypeChangeJob>,
    pub revision: u64,
}

impl Default for NiagaraScheduleManagerState {
    fn default() -> Self {
        Self {
            schema_version: 1,
            support_version: NiagaraScheduleSupportVersion::Revision0,
            skip_write_on_error: false,
            imports: BTreeMap::new(),
            exports: BTreeMap::new(),
            jobs: BTreeMap::new(),
            type_change_jobs: BTreeMap::new(),
            revision: 1,
        }
    }
}

/// One row selected in Niagara Schedule Import Manager Learn.
/// The decoded record is validated before its Station binding is admitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NiagaraScheduleImportLearnSelection {
    pub record: crate::bacnet_schedule_import::BacnetScheduleImportRecord,
    pub supervisor_id: String,
    pub priority_for_writing: u8,
}

impl NiagaraScheduleManagerState {
    /// Replace the Niagara Schedule Import/Export extension catalogs as one
    /// manager transaction. Every descriptor is validated before either live
    /// map is changed; running jobs and type-change jobs are retained.
    pub fn replace_extensions(
        &mut self,
        expected_manager_revision: u64,
        imports: Vec<NiagaraScheduleImportExtension>,
        exports: Vec<NiagaraScheduleExportExtension>,
    ) -> Result<u64, ScheduleManagerError> {
        if self.revision != expected_manager_revision {
            return Err(ScheduleManagerError::StaleManagerRevision);
        }
        let mut next_imports = BTreeMap::new();
        for extension in imports {
            extension.validate()?;
            let id = extension.station_schedule_id.clone();
            if next_imports.insert(id, extension).is_some() {
                return Err(ScheduleManagerError::DuplicateExtension);
            }
        }
        let mut next_exports = BTreeMap::new();
        for extension in exports {
            extension.validate()?;
            let id = extension.station_schedule_id.clone();
            if next_exports.insert(id, extension).is_some() {
                return Err(ScheduleManagerError::DuplicateExtension);
            }
        }
        if next_imports == self.imports && next_exports == self.exports {
            return Ok(self.revision);
        }
        let next_revision = self.next_revision()?;
        self.imports = next_imports;
        self.exports = next_exports;
        self.revision = next_revision;
        Ok(self.revision)
    }

    /// Niagara Schedule Manager multi-select removal. Both extension catalogs
    /// are staged together and committed with one manager revision; unknown
    /// IDs, duplicate selections, or a stale editor revision leave both maps
    /// untouched.
    pub fn remove_extensions(
        &mut self,
        expected_manager_revision: u64,
        import_ids: &[String],
        export_ids: &[String],
    ) -> Result<
        (
            Vec<NiagaraScheduleImportExtension>,
            Vec<NiagaraScheduleExportExtension>,
            u64,
        ),
        ScheduleManagerError,
    > {
        self.check_revision(expected_manager_revision)?;
        let mut seen_imports = BTreeSet::new();
        for id in import_ids {
            valid_id(id)?;
            if !seen_imports.insert(id.as_str()) {
                return Err(ScheduleManagerError::DuplicateExtension);
            }
            if !self.imports.contains_key(id) {
                return Err(ScheduleManagerError::UnknownExtension);
            }
        }
        let mut seen_exports = BTreeSet::new();
        for id in export_ids {
            valid_id(id)?;
            if !seen_exports.insert(id.as_str()) {
                return Err(ScheduleManagerError::DuplicateExtension);
            }
            if !self.exports.contains_key(id) {
                return Err(ScheduleManagerError::UnknownExtension);
            }
        }
        if import_ids.is_empty() && export_ids.is_empty() {
            return Err(ScheduleManagerError::EmptyBatch);
        }

        let next_revision = self.next_revision()?;
        let mut next_imports = self.imports.clone();
        let mut next_exports = self.exports.clone();
        let removed_imports = import_ids
            .iter()
            .map(|id| {
                next_imports
                    .remove(id)
                    .ok_or(ScheduleManagerError::UnknownExtension)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let removed_exports = export_ids
            .iter()
            .map(|id| {
                next_exports
                    .remove(id)
                    .ok_or(ScheduleManagerError::UnknownExtension)
            })
            .collect::<Result<Vec<_>, _>>()?;

        self.imports = next_imports;
        self.exports = next_exports;
        self.revision = next_revision;
        Ok((removed_imports, removed_exports, self.revision))
    }

    /// Niagara Schedule Manager multi-row Add/Learn commit. New import and
    /// export extensions are validated against both the existing catalog and
    /// the complete incoming batch before a single manager revision is
    /// published. Existing jobs and extension rows are retained.
    pub fn insert_extensions(
        &mut self,
        expected_manager_revision: u64,
        imports: Vec<NiagaraScheduleImportExtension>,
        exports: Vec<NiagaraScheduleExportExtension>,
    ) -> Result<u64, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        if imports.is_empty() && exports.is_empty() {
            return Err(ScheduleManagerError::EmptyBatch);
        }
        let mut next_imports = self.imports.clone();
        let mut next_exports = self.exports.clone();
        for extension in imports {
            extension.validate()?;
            let id = extension.station_schedule_id.clone();
            if next_imports.insert(id, extension).is_some() {
                return Err(ScheduleManagerError::DuplicateExtension);
            }
        }
        for extension in exports {
            extension.validate()?;
            let id = extension.station_schedule_id.clone();
            if next_exports.insert(id, extension).is_some() {
                return Err(ScheduleManagerError::DuplicateExtension);
            }
        }
        let next_revision = self.next_revision()?;
        self.imports = next_imports;
        self.exports = next_exports;
        self.revision = next_revision;
        Ok(self.revision)
    }

    /// Convert selected Niagara Learn rows into Station Import extensions
    /// and publish them as one revision-fenced manager transaction. Calendar
    /// (object type 6) and Schedule (object type 17) imports share the manager,
    /// while duplicate BACnet object bindings are rejected across the catalog.
    pub fn insert_learned_imports(
        &mut self,
        expected_manager_revision: u64,
        selections: Vec<NiagaraScheduleImportLearnSelection>,
    ) -> Result<u64, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        if selections.is_empty() {
            return Err(ScheduleManagerError::EmptyBatch);
        }
        let mut next_imports = self.imports.clone();
        let mut object_bindings: BTreeSet<(u16, u32)> = next_imports
            .values()
            .map(|extension| (extension.object_type, extension.object_instance))
            .collect();
        for selection in selections {
            selection
                .record
                .validate()
                .map_err(|_| ScheduleManagerError::InvalidImportRecord)?;
            let object_type = u16::try_from(selection.record.binding.object_type)
                .map_err(|_| ScheduleManagerError::InvalidObject)?;
            validate_import_object(object_type, selection.record.binding.object_instance)?;
            validate_priority(selection.priority_for_writing)?;
            valid_id(&selection.record.id)?;
            valid_id(&selection.supervisor_id)?;
            if !object_bindings.insert((object_type, selection.record.binding.object_instance)) {
                return Err(ScheduleManagerError::DuplicateExtension);
            }
            let extension = NiagaraScheduleImportExtension {
                station_schedule_id: selection.record.id,
                supervisor_id: selection.supervisor_id,
                object_type,
                object_instance: selection.record.binding.object_instance,
                priority_for_writing: selection.priority_for_writing,
                enabled: true,
                revision: 1,
            };
            extension.validate()?;
            let id = extension.station_schedule_id.clone();
            if next_imports.insert(id, extension).is_some() {
                return Err(ScheduleManagerError::DuplicateExtension);
            }
        }
        let next_revision = self.next_revision()?;
        self.imports = next_imports;
        self.revision = next_revision;
        Ok(self.revision)
    }

    pub fn insert_import(
        &mut self,
        extension: NiagaraScheduleImportExtension,
    ) -> Result<(), ScheduleManagerError> {
        extension.validate()?;
        if self.imports.contains_key(&extension.station_schedule_id) {
            return Err(ScheduleManagerError::DuplicateExtension);
        }
        let next = self.next_revision()?;
        self.imports
            .insert(extension.station_schedule_id.clone(), extension);
        self.revision = next;
        Ok(())
    }

    pub fn insert_export(
        &mut self,
        extension: NiagaraScheduleExportExtension,
    ) -> Result<(), ScheduleManagerError> {
        extension.validate()?;
        if self.exports.contains_key(&extension.station_schedule_id) {
            return Err(ScheduleManagerError::DuplicateExtension);
        }
        let next = self.next_revision()?;
        self.exports
            .insert(extension.station_schedule_id.clone(), extension);
        self.revision = next;
        Ok(())
    }

    pub fn insert_job(&mut self, job: NiagaraScheduleJob) -> Result<(), ScheduleManagerError> {
        job.validate()?;
        if self.jobs.contains_key(&job.job_id) {
            return Err(ScheduleManagerError::DuplicateJob);
        }
        let next = self.next_revision()?;
        self.jobs.insert(job.job_id.clone(), job);
        self.revision = next;
        Ok(())
    }

    pub fn set_support_version(
        &mut self,
        version: NiagaraScheduleSupportVersion,
    ) -> Result<(), ScheduleManagerError> {
        let next = self.next_revision()?;
        self.support_version = version;
        self.revision = next;
        Ok(())
    }

    fn next_revision(&self) -> Result<u64, ScheduleManagerError> {
        self.revision
            .checked_add(1)
            .ok_or(ScheduleManagerError::CounterOverflow)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleManagerError {
    InvalidIdentity,
    InvalidObject,
    InvalidPriority,
    InvalidRevision,
    InvalidGeneration,
    InvalidSupervisorOrd,
    InvalidProperty,
    InvalidFailure,
    InvalidTransition,
    TerminalJob,
    DuplicateExtension,
    DuplicateJob,
    DuplicatePropertyResult,
    MissingPropertyResult,
    ReadbackIncomplete,
    ReadbackMismatch(u32),
    RemoteWriteFailed(u32),
    NoTypeChange,
    StaleGeneration,
    CounterOverflow,
    StaleManagerRevision,
    UnknownExtension,
    JobNotTerminal,
    InvalidManagerState,
    EmptyBatch,
    InvalidImportRecord,
}

fn valid_id(value: &str) -> Result<(), ScheduleManagerError> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-/".contains(&b))
    {
        Err(ScheduleManagerError::InvalidIdentity)
    } else {
        Ok(())
    }
}

fn valid_supervisor_ordinal(value: &str) -> Result<(), ScheduleManagerError> {
    if value.is_empty()
        || value.len() > 1024
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/|".contains(&byte))
    {
        Err(ScheduleManagerError::InvalidIdentity)
    } else {
        Ok(())
    }
}

fn validate_import_object(object_type: u16, instance: u32) -> Result<(), ScheduleManagerError> {
    if !matches!(object_type, 6 | 17) || instance > 4_194_302 {
        Err(ScheduleManagerError::InvalidObject)
    } else {
        Ok(())
    }
}

fn validate_object(object_type: u16, instance: u32) -> Result<(), ScheduleManagerError> {
    if object_type != 17 || instance > 4_194_302 {
        Err(ScheduleManagerError::InvalidObject)
    } else {
        Ok(())
    }
}

fn validate_priority(priority: u8) -> Result<(), ScheduleManagerError> {
    if (BACNET_SCHEDULE_PRIORITY_MIN..=BACNET_SCHEDULE_PRIORITY_MAX).contains(&priority) {
        Ok(())
    } else {
        Err(ScheduleManagerError::InvalidPriority)
    }
}

fn bump_revision(revision: &mut u64, expected: u64) -> Result<(), ScheduleManagerError> {
    if *revision != expected {
        return Err(ScheduleManagerError::InvalidRevision);
    }
    *revision = revision
        .checked_add(1)
        .ok_or(ScheduleManagerError::CounterOverflow)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_schedule::ScheduleValueType;

    fn export() -> NiagaraScheduleExportExtension {
        NiagaraScheduleExportExtension {
            station_schedule_id: "schedule-1".into(),
            supervisor_ordinary: "station:|slot:/Schedules/Office".into(),
            object_type: 17,
            object_instance: 10,
            data_type: ScheduleValueType::Boolean,
            priority_for_writing: 8,
            skip_write_properties: BTreeSet::new(),
            write_enum_as: NiagaraScheduleEnumWriteMode::Enumerated,
            skip_writes_on_error: false,
            out_of_service: false,
            revision: 1,
        }
    }

    #[test]
    fn schedule_extension_bulk_replace_is_atomic_and_revision_fenced() {
        let mut state = NiagaraScheduleManagerState::default();
        let original = export();
        state.insert_export(original.clone()).unwrap();
        let before = state.clone();

        let mut invalid = original.clone();
        invalid.station_schedule_id = "bad id".into();
        assert_eq!(
            state.replace_extensions(2, vec![], vec![invalid]),
            Err(ScheduleManagerError::InvalidIdentity)
        );
        assert_eq!(state, before);

        assert_eq!(
            state.replace_extensions(1, vec![], vec![]),
            Err(ScheduleManagerError::StaleManagerRevision)
        );
        assert_eq!(state, before);

        let replacement = export();
        let revision = state
            .replace_extensions(2, vec![], vec![replacement.clone()])
            .unwrap();
        assert_eq!(revision, 3);
        assert_eq!(state.exports.get("schedule-1"), Some(&replacement));
        assert!(state.imports.is_empty());

        // Re-applying the exact catalog is a no-op and does not churn revisions.
        assert_eq!(
            state
                .replace_extensions(3, vec![], vec![replacement])
                .unwrap(),
            3
        );
    }

    #[test]
    fn learned_calendar_import_rows_become_atomic_station_extensions() {
        let mut state = NiagaraScheduleManagerState::default();
        let record = crate::bacnet_schedule_import::BacnetScheduleImportRecord {
            id: "calendar-holidays".into(),
            binding: crate::bacnet_schedule_import::BacnetScheduleImportBinding {
                device_instance: 100,
                object_type: 6,
                object_instance: 9,
            },
            component_kind: crate::bacnet_schedule_import::BacnetScheduleComponentKind::Calendar,
            name: "Holidays".into(),
            description: None,
            effective_period: None,
            calendar_entries: vec![crate::bacnet_schedule_import::BacnetCalendarEntry::Date(
                crate::bacnet_schedule_import::BacnetDate {
                    year: 126,
                    month: 12,
                    day: 25,
                    weekday: 5,
                },
            )],
            weekly_schedule: None,
            exception_schedule_count: 0,
            exception_events: vec![],
        };
        let selection = NiagaraScheduleImportLearnSelection {
            record,
            supervisor_id: "station:|slot:/Calendars/Holidays".into(),
            priority_for_writing: 8,
        };
        assert_eq!(state.insert_learned_imports(1, vec![selection]), Ok(2));
        let imported = state.imports.get("calendar-holidays").unwrap();
        assert_eq!(imported.object_type, 6);
        assert_eq!(imported.object_instance, 9);
        assert!(imported.enabled);
    }

    #[test]
    fn learned_import_batch_rejects_duplicate_bacnet_binding_without_partial_commit() {
        let mut state = NiagaraScheduleManagerState::default();
        let make = |id: &str| NiagaraScheduleImportLearnSelection {
            record: crate::bacnet_schedule_import::BacnetScheduleImportRecord {
                id: id.into(),
                binding: crate::bacnet_schedule_import::BacnetScheduleImportBinding {
                    device_instance: 100,
                    object_type: 6,
                    object_instance: 9,
                },
                component_kind:
                    crate::bacnet_schedule_import::BacnetScheduleComponentKind::Calendar,
                name: id.into(),
                description: None,
                effective_period: None,
                calendar_entries: vec![],
                weekly_schedule: None,
                exception_schedule_count: 0,
                exception_events: vec![],
            },
            supervisor_id: format!("station:|slot:/Calendars/{id}"),
            priority_for_writing: 8,
        };
        assert_eq!(
            state.insert_learned_imports(1, vec![make("calendar-a"), make("calendar-b")]),
            Err(ScheduleManagerError::DuplicateExtension)
        );
        assert!(state.imports.is_empty());
        assert_eq!(state.revision, 1);
    }

    #[test]
    fn schedule_manager_multi_row_insert_preserves_catalog_and_is_atomic() {
        let mut state = NiagaraScheduleManagerState::default();
        let first = export();
        state.insert_export(first.clone()).unwrap();
        let mut imported = NiagaraScheduleImportExtension {
            station_schedule_id: "import-new".into(),
            supervisor_id: "station:|slot:/Schedules/New".into(),
            object_type: 17,
            object_instance: 21,
            priority_for_writing: 8,
            enabled: true,
            revision: 1,
        };
        imported.validate().unwrap();
        let before = state.clone();

        assert_eq!(
            state.insert_extensions(2, vec![imported.clone()], vec![first.clone()]),
            Err(ScheduleManagerError::DuplicateExtension)
        );
        assert_eq!(state, before);

        assert_eq!(
            state.insert_extensions(1, vec![imported.clone()], vec![]),
            Err(ScheduleManagerError::StaleManagerRevision)
        );
        assert_eq!(state, before);

        assert_eq!(
            state.insert_extensions(2, vec![imported.clone()], vec![]),
            Ok(3)
        );
        assert_eq!(state.imports.get("import-new"), Some(&imported));
        assert_eq!(state.exports.get("schedule-1"), Some(&first));
    }

    #[test]
    fn schedule_manager_multi_select_remove_is_atomic_and_single_revision() {
        let mut state = NiagaraScheduleManagerState::default();
        let mut imported = NiagaraScheduleImportExtension {
            station_schedule_id: "import-1".into(),
            supervisor_id: "station:|slot:/Schedules/In".into(),
            object_type: 17,
            object_instance: 20,
            priority_for_writing: 8,
            enabled: true,
            revision: 1,
        };
        imported.validate().unwrap();
        let mut exported = export();
        exported.station_schedule_id = "export-1".into();
        state.insert_import(imported.clone()).unwrap();
        state.insert_export(exported.clone()).unwrap();
        let before = state.clone();

        assert_eq!(
            state.remove_extensions(3, &["import-1".into()], &["missing".into()]),
            Err(ScheduleManagerError::UnknownExtension)
        );
        assert_eq!(state, before);

        assert_eq!(
            state.remove_extensions(2, &["import-1".into(), "import-1".into()], &[]),
            Err(ScheduleManagerError::DuplicateExtension)
        );
        assert_eq!(state, before);

        let (removed_imports, removed_exports, revision) = state
            .remove_extensions(3, &["import-1".into()], &["export-1".into()])
            .unwrap();
        assert_eq!(removed_imports, vec![imported]);
        assert_eq!(removed_exports, vec![exported]);
        assert_eq!(revision, 4);
        assert!(state.imports.is_empty());
        assert!(state.exports.is_empty());
    }

    #[test]
    fn protocol_revision_selects_niagara_schedule_support() {
        assert_eq!(
            NiagaraScheduleSupportVersion::for_protocol_revision(3),
            NiagaraScheduleSupportVersion::Revision0
        );
        assert_eq!(
            NiagaraScheduleSupportVersion::for_protocol_revision(4),
            NiagaraScheduleSupportVersion::Revision4
        );
    }

    #[test]
    fn export_plan_respects_skip_write_facets_and_out_of_service() {
        let mut descriptor = export();
        descriptor
            .skip_write_properties
            .insert(BACNET_PROP_WEEKLY_SCHEDULE);
        assert_eq!(
            export_property_plan(&descriptor).unwrap(),
            vec![174, BACNET_PROP_EXCEPTION_SCHEDULE]
        );
        descriptor.out_of_service = true;
        assert!(export_property_plan(&descriptor).unwrap().is_empty());
    }

    #[test]
    fn type_change_requires_all_property_acks_and_readback() {
        let plan = NiagaraScheduleTypeChangePlan::build(
            ScheduleValueType::Boolean,
            ScheduleValueType::Real,
            1,
        )
        .unwrap();
        let results = plan
            .properties_to_write
            .iter()
            .map(|id| SchedulePropertyResult {
                property_id: *id,
                acknowledged: true,
                error_class: None,
                error_code: None,
                skipped: false,
            })
            .collect::<Vec<_>>();
        plan.confirm_remote_writes(&results).unwrap();
        assert!(plan
            .confirm_readback(&plan.properties_to_read_back.iter().copied().collect())
            .is_ok());
    }

    #[test]
    fn import_job_is_generation_scoped_and_ordered() {
        let mut job = NiagaraScheduleJob::new("job-1", "station-1", 7, 17, 3).unwrap();
        job.begin_import().unwrap();
        job.advance_import(ScheduleJobPhase::ReadingPresentValue)
            .unwrap();
        job.fence_generation(7).unwrap();
        assert_eq!(
            job.fence_generation(8),
            Err(ScheduleManagerError::StaleGeneration)
        );
    }

    #[test]
    fn priorities_are_assigned_without_exceeding_bacnet_range() {
        let mut events = vec![0u8; 3];
        assign_special_event_priorities(&mut events, |event, priority| *event = priority).unwrap();
        assert_eq!(events, vec![1, 2, 3]);
    }
}

/// Niagara Schedule Manager slot lifecycle. All edits use a manager-level
/// compare-and-swap revision so Workbench edits cannot silently overwrite a
/// concurrent import/export configuration change.
impl NiagaraScheduleManagerState {
    pub fn validate(&self) -> Result<(), ScheduleManagerError> {
        if self.schema_version != 1 || self.revision == 0 {
            return Err(ScheduleManagerError::InvalidManagerState);
        }
        for (id, extension) in &self.imports {
            extension.validate()?;
            if id != &extension.station_schedule_id {
                return Err(ScheduleManagerError::InvalidManagerState);
            }
        }
        for (id, extension) in &self.exports {
            extension.validate()?;
            if id != &extension.station_schedule_id {
                return Err(ScheduleManagerError::InvalidManagerState);
            }
        }
        for (id, job) in &self.jobs {
            valid_id(id)?;
            valid_id(&job.job_id)?;
            valid_id(&job.station_id)?;
            validate_object(job.object_type, job.object_instance)?;
            if id != &job.job_id {
                return Err(ScheduleManagerError::InvalidManagerState);
            }
            job.validate()?;
        }
        for (id, job) in &self.type_change_jobs {
            if id != &job.job_id {
                return Err(ScheduleManagerError::InvalidManagerState);
            }
            job.validate()?;
        }
        Ok(())
    }

    pub fn insert_type_change_job(
        &mut self,
        expected_manager_revision: u64,
        job: NiagaraScheduleTypeChangeJob,
    ) -> Result<u64, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        job.validate()?;
        if self.type_change_jobs.contains_key(&job.job_id) {
            return Err(ScheduleManagerError::DuplicateJob);
        }
        let next = self.next_revision()?;
        self.type_change_jobs.insert(job.job_id.clone(), job);
        self.revision = next;
        Ok(self.revision)
    }

    pub fn update_type_change_job(
        &mut self,
        expected_manager_revision: u64,
        job: NiagaraScheduleTypeChangeJob,
    ) -> Result<u64, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        job.validate()?;
        let current = self
            .type_change_jobs
            .get(&job.job_id)
            .ok_or(ScheduleManagerError::UnknownExtension)?;
        if job.revision
            != current
                .revision
                .checked_add(1)
                .ok_or(ScheduleManagerError::CounterOverflow)?
            || job.generation != current.generation
            || job.plan != current.plan
            || job.expected_values != current.expected_values
        {
            return Err(ScheduleManagerError::StaleManagerRevision);
        }
        let next = self.next_revision()?;
        self.type_change_jobs.insert(job.job_id.clone(), job);
        self.revision = next;
        Ok(self.revision)
    }

    pub fn update_import(
        &mut self,
        expected_manager_revision: u64,
        extension: NiagaraScheduleImportExtension,
    ) -> Result<u64, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        extension.validate()?;
        let id = extension.station_schedule_id.clone();
        let current = self
            .imports
            .get(&id)
            .ok_or(ScheduleManagerError::UnknownExtension)?;
        if extension.revision
            != current
                .revision
                .checked_add(1)
                .ok_or(ScheduleManagerError::CounterOverflow)?
        {
            return Err(ScheduleManagerError::StaleManagerRevision);
        }
        let next = self.next_revision()?;
        self.imports.insert(id, extension);
        self.revision = next;
        Ok(self.revision)
    }

    pub fn update_export(
        &mut self,
        expected_manager_revision: u64,
        extension: NiagaraScheduleExportExtension,
    ) -> Result<u64, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        extension.validate()?;
        let id = extension.station_schedule_id.clone();
        let current = self
            .exports
            .get(&id)
            .ok_or(ScheduleManagerError::UnknownExtension)?;
        if extension.revision
            != current
                .revision
                .checked_add(1)
                .ok_or(ScheduleManagerError::CounterOverflow)?
        {
            return Err(ScheduleManagerError::StaleManagerRevision);
        }
        let next = self.next_revision()?;
        self.exports.insert(id, extension);
        self.revision = next;
        Ok(self.revision)
    }

    pub fn remove_import(
        &mut self,
        expected_manager_revision: u64,
        station_schedule_id: &str,
    ) -> Result<NiagaraScheduleImportExtension, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        if !self.imports.contains_key(station_schedule_id) {
            return Err(ScheduleManagerError::UnknownExtension);
        }
        let next = self.next_revision()?;
        let removed = self
            .imports
            .remove(station_schedule_id)
            .ok_or(ScheduleManagerError::UnknownExtension)?;
        self.revision = next;
        Ok(removed)
    }

    pub fn remove_export(
        &mut self,
        expected_manager_revision: u64,
        station_schedule_id: &str,
    ) -> Result<NiagaraScheduleExportExtension, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        if !self.exports.contains_key(station_schedule_id) {
            return Err(ScheduleManagerError::UnknownExtension);
        }
        let next = self.next_revision()?;
        let removed = self
            .exports
            .remove(station_schedule_id)
            .ok_or(ScheduleManagerError::UnknownExtension)?;
        self.revision = next;
        Ok(removed)
    }

    /// A running schedule job cannot be deleted from the Station model.
    /// Terminal jobs are retained until an explicit, revision-fenced cleanup.
    pub fn update_job(
        &mut self,
        expected_manager_revision: u64,
        job: NiagaraScheduleJob,
    ) -> Result<u64, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        job.validate()?;
        let current = self
            .jobs
            .get(&job.job_id)
            .ok_or(ScheduleManagerError::UnknownExtension)?;
        if job.station_id != current.station_id
            || job.generation != current.generation
            || job.revision <= current.revision
        {
            return Err(ScheduleManagerError::StaleManagerRevision);
        }
        let next = self.next_revision()?;
        self.jobs.insert(job.job_id.clone(), job);
        self.revision = next;
        Ok(self.revision)
    }

    pub fn job(&self, job_id: &str) -> Option<&NiagaraScheduleJob> {
        self.jobs.get(job_id)
    }

    pub fn remove_terminal_job(
        &mut self,
        expected_manager_revision: u64,
        job_id: &str,
    ) -> Result<NiagaraScheduleJob, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        let job = self
            .jobs
            .get(job_id)
            .ok_or(ScheduleManagerError::UnknownExtension)?;
        if !matches!(
            job.phase,
            ScheduleJobPhase::Committed | ScheduleJobPhase::Failed
        ) {
            return Err(ScheduleManagerError::JobNotTerminal);
        }
        let next = self.next_revision()?;
        let removed = self
            .jobs
            .remove(job_id)
            .ok_or(ScheduleManagerError::UnknownExtension)?;
        self.revision = next;
        Ok(removed)
    }

    pub fn set_skip_write_on_error(
        &mut self,
        expected_manager_revision: u64,
        enabled: bool,
    ) -> Result<u64, ScheduleManagerError> {
        self.check_revision(expected_manager_revision)?;
        let next = self.next_revision()?;
        self.skip_write_on_error = enabled;
        self.revision = next;
        Ok(self.revision)
    }

    fn check_revision(&self, expected: u64) -> Result<(), ScheduleManagerError> {
        if self.revision != expected {
            Err(ScheduleManagerError::StaleManagerRevision)
        } else {
            Ok(())
        }
    }
}

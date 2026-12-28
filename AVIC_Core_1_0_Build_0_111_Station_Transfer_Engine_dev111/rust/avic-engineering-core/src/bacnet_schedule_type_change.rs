//! Port of Niagara BBacnetScheduleTypeChangeJob and BBacnetChangeTypeParm.
//!
//! The bytecode writes List_Of_Object_Property_References (54), then
//! Schedule_Default (174), updates local export metadata, then writes
//! Weekly_Schedule (123) and Exception_Schedule (38). Each property write
//! catches/logs its own exception and processing continues.

use serde::{Deserialize, Serialize};

pub const PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES: u32 = 54;
pub const PROP_SCHEDULE_DEFAULT: u32 = 174;
pub const PROP_WEEKLY_SCHEDULE: u32 = 123;
pub const PROP_EXCEPTION_SCHEDULE: u32 = 38;
pub const MAX_ENCODED_VALUE: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleTypeChangeProperty {
    ObjectPropertyReferences,
    ScheduleDefault,
    WeeklySchedule,
    ExceptionSchedule,
}
impl ScheduleTypeChangeProperty {
    pub const fn property_id(self) -> u32 {
        match self {
            Self::ObjectPropertyReferences => PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES,
            Self::ScheduleDefault => PROP_SCHEDULE_DEFAULT,
            Self::WeeklySchedule => PROP_WEEKLY_SCHEDULE,
            Self::ExceptionSchedule => PROP_EXCEPTION_SCHEDULE,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleTypeChangeTarget {
    pub device_instance: u32,
    pub device_generation: u64,
    pub schedule_instance: u32,
    pub export_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleTypeChangeParameters {
    pub target: ScheduleTypeChangeTarget,
    pub data_type: String,
    pub supervisor_ordinal: Option<String>,
    pub object_property_references_changed: bool,
    pub object_property_references_asn: Option<Vec<u8>>,
    pub schedule_default_changed: bool,
    pub schedule_default_asn: Option<Vec<u8>>,
    pub supervisor_changed: bool,
    pub weekly_schedule_present: bool,
    pub weekly_schedule_changed: bool,
    pub weekly_schedule_asn: Option<Vec<u8>>,
    pub exception_schedule_present: bool,
    pub exception_schedule_changed: bool,
    pub exception_schedule_asn: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleTypeChangeWriteResult {
    Acknowledged,
    Rejected { error_class: u16, error_code: u16 },
    TimedOut,
    TransportFailed { code: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleTypeChangeWrite {
    pub property: ScheduleTypeChangeProperty,
    pub property_id: u32,
    pub encoded_value: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleTypeChangePlan {
    pub target: ScheduleTypeChangeTarget,
    pub expected_export_revision: u64,
    pub data_type: String,
    pub supervisor_ordinal: Option<String>,
    pub update_supervisor: bool,
    /// The ordered list is bytecode-compatible; failures are per-property and
    /// do not suppress later writes.
    pub writes: Vec<ScheduleTypeChangeWrite>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleTypeChangeError {
    InvalidTarget,
    StaleDeviceGeneration,
    StaleExportRevision,
    InvalidDataType,
    MissingChangedValue(ScheduleTypeChangeProperty),
    UnexpectedAbsentSchedule(ScheduleTypeChangeProperty),
    ValueTooLarge(ScheduleTypeChangeProperty),
    EmptyChange,
    UnexpectedResult,
    DuplicateResult,
    MissingResult,
    DefaultPhaseNotAttempted,
}

fn add_write(
    writes: &mut Vec<ScheduleTypeChangeWrite>,
    property: ScheduleTypeChangeProperty,
    changed: bool,
    present: bool,
    value: &Option<Vec<u8>>,
) -> Result<(), ScheduleTypeChangeError> {
    if !changed {
        return Ok(());
    }
    if !present {
        return Err(ScheduleTypeChangeError::UnexpectedAbsentSchedule(property));
    }
    let bytes = value
        .as_ref()
        .ok_or(ScheduleTypeChangeError::MissingChangedValue(property))?;
    if bytes.is_empty() {
        return Err(ScheduleTypeChangeError::MissingChangedValue(property));
    }
    if bytes.len() > MAX_ENCODED_VALUE {
        return Err(ScheduleTypeChangeError::ValueTooLarge(property));
    }
    writes.push(ScheduleTypeChangeWrite {
        property,
        property_id: property.property_id(),
        encoded_value: bytes.clone(),
    });
    Ok(())
}

impl ScheduleTypeChangeParameters {
    pub fn build_plan(
        &self,
        current_device_generation: u64,
        current_export_revision: u64,
    ) -> Result<ScheduleTypeChangePlan, ScheduleTypeChangeError> {
        if self.target.device_instance > 4_194_302
            || self.target.schedule_instance > 4_194_302
            || self.target.device_generation == 0
            || self.target.export_revision == 0
        {
            return Err(ScheduleTypeChangeError::InvalidTarget);
        }
        if self.target.device_generation != current_device_generation {
            return Err(ScheduleTypeChangeError::StaleDeviceGeneration);
        }
        if self.target.export_revision != current_export_revision {
            return Err(ScheduleTypeChangeError::StaleExportRevision);
        }
        if self.data_type.is_empty() || self.data_type.len() > 128 {
            return Err(ScheduleTypeChangeError::InvalidDataType);
        }

        let mut writes = Vec::with_capacity(4);
        // Exact order observed in BBacnetScheduleTypeChangeJob.run().
        add_write(
            &mut writes,
            ScheduleTypeChangeProperty::ObjectPropertyReferences,
            self.object_property_references_changed,
            true,
            &self.object_property_references_asn,
        )?;
        add_write(
            &mut writes,
            ScheduleTypeChangeProperty::ScheduleDefault,
            self.schedule_default_changed,
            true,
            &self.schedule_default_asn,
        )?;
        add_write(
            &mut writes,
            ScheduleTypeChangeProperty::WeeklySchedule,
            self.weekly_schedule_changed,
            self.weekly_schedule_present,
            &self.weekly_schedule_asn,
        )?;
        add_write(
            &mut writes,
            ScheduleTypeChangeProperty::ExceptionSchedule,
            self.exception_schedule_changed,
            self.exception_schedule_present,
            &self.exception_schedule_asn,
        )?;
        if writes.is_empty() && !self.supervisor_changed {
            return Err(ScheduleTypeChangeError::EmptyChange);
        }
        if self.supervisor_changed
            && self
                .supervisor_ordinal
                .as_ref()
                .is_some_and(|v| v.is_empty() || v.len() > 1024)
        {
            return Err(ScheduleTypeChangeError::InvalidDataType);
        }
        Ok(ScheduleTypeChangePlan {
            target: self.target.clone(),
            expected_export_revision: current_export_revision,
            data_type: self.data_type.clone(),
            supervisor_ordinal: self.supervisor_ordinal.clone(),
            update_supervisor: self.supervisor_changed,
            writes,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleTypeChangeExecution {
    pub plan: ScheduleTypeChangePlan,
    pub outcomes: Vec<(ScheduleTypeChangeProperty, ScheduleTypeChangeWriteResult)>,
    pub local_supervisor_updated: bool,
    pub local_data_type_updated: bool,
}

impl ScheduleTypeChangeExecution {
    pub fn new(plan: ScheduleTypeChangePlan) -> Self {
        Self {
            plan,
            outcomes: Vec::new(),
            local_supervisor_updated: false,
            local_data_type_updated: false,
        }
    }

    /// Mirror Niagara's ordering: local SupervisorOrd/DataType are updated
    /// after the first two optional wire writes have each been attempted,
    /// before Weekly/Exception. The bytecode catches/logs each write failure
    /// independently; a rejected or timed-out first-phase write must not skip
    /// the local metadata update or suppress later schedule writes.
    pub fn apply_local_metadata_after_default_phase(
        &mut self,
    ) -> Result<(), ScheduleTypeChangeError> {
        for property in [
            ScheduleTypeChangeProperty::ObjectPropertyReferences,
            ScheduleTypeChangeProperty::ScheduleDefault,
        ] {
            if self
                .plan
                .writes
                .iter()
                .any(|write| write.property == property)
                && !self
                    .outcomes
                    .iter()
                    .any(|(candidate, _)| *candidate == property)
            {
                return Err(ScheduleTypeChangeError::DefaultPhaseNotAttempted);
            }
        }
        self.local_supervisor_updated = self.plan.update_supervisor;
        self.local_data_type_updated = true;
        Ok(())
    }

    pub fn record_result(
        &mut self,
        property: ScheduleTypeChangeProperty,
        result: ScheduleTypeChangeWriteResult,
        current_generation: u64,
        current_revision: u64,
    ) -> Result<(), ScheduleTypeChangeError> {
        if current_generation != self.plan.target.device_generation {
            return Err(ScheduleTypeChangeError::StaleDeviceGeneration);
        }
        if current_revision != self.plan.expected_export_revision {
            return Err(ScheduleTypeChangeError::StaleExportRevision);
        }
        if !self.plan.writes.iter().any(|w| w.property == property) {
            return Err(ScheduleTypeChangeError::UnexpectedResult);
        }
        if self.outcomes.iter().any(|(p, _)| *p == property) {
            return Err(ScheduleTypeChangeError::DuplicateResult);
        }
        self.outcomes.push((property, result));
        Ok(())
    }

    pub fn missing_results(&self) -> Vec<ScheduleTypeChangeProperty> {
        self.plan
            .writes
            .iter()
            .filter(|w| !self.outcomes.iter().any(|(p, _)| *p == w.property))
            .map(|w| w.property)
            .collect()
    }

    pub fn ensure_all_attempted(&self) -> Result<(), ScheduleTypeChangeError> {
        if self.missing_results().is_empty() {
            Ok(())
        } else {
            Err(ScheduleTypeChangeError::MissingResult)
        }
    }

    pub fn all_wire_writes_acknowledged(&self) -> bool {
        self.ensure_all_attempted().is_ok()
            && self
                .outcomes
                .iter()
                .all(|(_, r)| *r == ScheduleTypeChangeWriteResult::Acknowledged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn params() -> ScheduleTypeChangeParameters {
        ScheduleTypeChangeParameters {
            target: ScheduleTypeChangeTarget {
                device_instance: 100,
                device_generation: 7,
                schedule_instance: 3,
                export_revision: 9,
            },
            data_type: "numeric".into(),
            supervisor_ordinal: Some("station:schedules/ahu".into()),
            object_property_references_changed: true,
            object_property_references_asn: Some(vec![1]),
            schedule_default_changed: true,
            schedule_default_asn: Some(vec![2]),
            supervisor_changed: true,
            weekly_schedule_present: true,
            weekly_schedule_changed: true,
            weekly_schedule_asn: Some(vec![3]),
            exception_schedule_present: true,
            exception_schedule_changed: true,
            exception_schedule_asn: Some(vec![4]),
        }
    }
    #[test]
    fn exact_niagara_wire_property_order() {
        let p = params().build_plan(7, 9).unwrap();
        assert_eq!(
            p.writes.iter().map(|w| w.property_id).collect::<Vec<_>>(),
            vec![54, 174, 123, 38]
        );
    }
    #[test]
    fn stale_generation_and_revision_are_rejected() {
        assert_eq!(
            params().build_plan(8, 9),
            Err(ScheduleTypeChangeError::StaleDeviceGeneration)
        );
        assert_eq!(
            params().build_plan(7, 10),
            Err(ScheduleTypeChangeError::StaleExportRevision)
        );
    }
    #[test]
    fn niagara_updates_local_metadata_after_failed_default_phase_attempts() {
        let plan = params().build_plan(7, 9).unwrap();
        let mut execution = ScheduleTypeChangeExecution::new(plan);
        execution
            .record_result(
                ScheduleTypeChangeProperty::ObjectPropertyReferences,
                ScheduleTypeChangeWriteResult::Rejected {
                    error_class: 2,
                    error_code: 32,
                },
                7,
                9,
            )
            .unwrap();
        assert_eq!(
            execution.apply_local_metadata_after_default_phase(),
            Err(ScheduleTypeChangeError::DefaultPhaseNotAttempted)
        );
        execution
            .record_result(
                ScheduleTypeChangeProperty::ScheduleDefault,
                ScheduleTypeChangeWriteResult::TimedOut,
                7,
                9,
            )
            .unwrap();
        execution
            .apply_local_metadata_after_default_phase()
            .unwrap();
        assert!(execution.local_supervisor_updated);
        assert!(execution.local_data_type_updated);
        assert_eq!(
            execution.missing_results(),
            vec![
                ScheduleTypeChangeProperty::WeeklySchedule,
                ScheduleTypeChangeProperty::ExceptionSchedule,
            ]
        );
        execution
            .record_result(
                ScheduleTypeChangeProperty::WeeklySchedule,
                ScheduleTypeChangeWriteResult::Acknowledged,
                7,
                9,
            )
            .unwrap();
        execution
            .record_result(
                ScheduleTypeChangeProperty::ExceptionSchedule,
                ScheduleTypeChangeWriteResult::Acknowledged,
                7,
                9,
            )
            .unwrap();
        assert!(execution.ensure_all_attempted().is_ok());
        assert!(!execution.all_wire_writes_acknowledged());
    }

    #[test]
    fn per_property_failures_do_not_suppress_later_attempts() {
        let plan = params().build_plan(7, 9).unwrap();
        let mut exec = ScheduleTypeChangeExecution::new(plan);
        for (p, r) in [
            (
                ScheduleTypeChangeProperty::ObjectPropertyReferences,
                ScheduleTypeChangeWriteResult::Acknowledged,
            ),
            (
                ScheduleTypeChangeProperty::ScheduleDefault,
                ScheduleTypeChangeWriteResult::TimedOut,
            ),
            (
                ScheduleTypeChangeProperty::WeeklySchedule,
                ScheduleTypeChangeWriteResult::Acknowledged,
            ),
            (
                ScheduleTypeChangeProperty::ExceptionSchedule,
                ScheduleTypeChangeWriteResult::Acknowledged,
            ),
        ] {
            exec.record_result(p, r, 7, 9).unwrap();
        }
        assert_eq!(
            exec.apply_local_metadata_after_default_phase(),
            Err(ScheduleTypeChangeError::DefaultPhaseNotAcknowledged)
        );
        assert!(exec.ensure_all_attempted().is_ok());
        assert!(!exec.all_wire_writes_acknowledged());
        assert!(!exec.local_data_type_updated);
    }
}

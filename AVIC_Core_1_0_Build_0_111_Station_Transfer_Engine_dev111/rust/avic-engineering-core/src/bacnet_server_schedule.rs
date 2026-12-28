//! Niagara-derived BACnet Schedule program semantics.
//!
//! The supplied archive proves the BacnetScheduleDescriptor,
//! BacnetDynamicScheduleDescriptor, ScheduleCreator and ScheduleDeletor
//! type families. It does not expose complete slot metadata in the inventory.
//! This module implements BACnet Schedule object semantics as a native AVIC
//! contract; it does not claim Niagara bytecode equivalence.
use crate::bacnet_server_calendar::{BacnetCalendarDate, BacnetCalendarEntry, BacnetCalendarTable};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const BACNET_SCHEDULE_OBJECT_TYPE: u16 = 17;
pub const BACNET_SCHEDULE_MAX_INSTANCE: u32 = 4_194_302;
pub const BACNET_SCHEDULE_MAX_DAILY_ENTRIES: usize = 48;
pub const BACNET_SCHEDULE_MAX_EXCEPTION_ENTRIES: usize = 256;

/// Exact BScheduleCreator.getSupportedInitialValue() property sequence
/// extracted from bacnet-rt.jar (Niagara 4.7.110.26).
pub const NIAGARA_SCHEDULE_CREATOR_INITIAL_PROPERTIES: [u32; 10] =
    [77, 32, 123, 38, 54, 88, 81, 28, 85, 174];

/// Exact BScheduleCreator.getSupportedProperty() property sequence.
/// This is intentionally distinct from the initial-value allowlist.
pub const NIAGARA_SCHEDULE_CREATOR_SUPPORTED_PROPERTIES: [u32; 15] = [
    75, 79, 371, 77, 32, 123, 38, 54, 88, 111, 103, 81, 28, 85, 174,
];

/// BBacnetScheduleDescriptor.REQUIRED_PROPS from bacnet-rt.jar.
/// These are descriptor completeness requirements, not CreateObject's
/// getSupportedInitialValue() list.
pub const NIAGARA_SCHEDULE_DESCRIPTOR_REQUIRED_PROPERTIES: [u32; 11] =
    [75, 77, 79, 85, 32, 174, 54, 88, 111, 103, 81];

/// BBacnetScheduleDescriptor.OPTIONAL_PROPS from bacnet-rt.jar.
pub const NIAGARA_SCHEDULE_DESCRIPTOR_OPTIONAL_PROPERTIES: [u32; 3] = [28, 123, 38];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleValueType {
    Boolean,
    Unsigned,
    Signed,
    Real,
    Enumerated,
    /// Niagara's BStringSchedule / BBacnetStringScheduleDescriptor.
    String,
}

/// Niagara BScheduleCreator/ScheduleSupport0 type inference from BACnet
/// application tags. Extracted from bacnet-rt.jar bytecode:
/// getScheduleTypeFromPvSd (properties 85/174), getScheduleTypeFromWeeklySched
/// (property 123), and getScheduleTypeFromExceptionSched (property 38).
///
/// Niagara maps REAL/DOUBLE to NumericSchedule, BOOLEAN to BooleanSchedule,
/// UNSIGNED/SIGNED/ENUMERATED to EnumSchedule, and all other application tags
/// (including NULL) to StringSchedule. Weekly/exception inference skips NULL
/// TimeValue entries and continues until it finds a typed value.
pub fn niagara_schedule_value_type_from_application_tag(tag: u32) -> Option<ScheduleValueType> {
    match tag {
        1 => Some(ScheduleValueType::Boolean),
        2 | 3 | 9 => Some(ScheduleValueType::Enumerated),
        4 | 5 => Some(ScheduleValueType::Real),
        0 | 6 | 7 | 8 | 10 | 11 | 12 => Some(ScheduleValueType::String),
        _ => None,
    }
}

/// Niagara BacObjCreatorDeletorUtil.scheduleTypeFromRef parity.
/// The caller resolves the referenced local object/property to its BACnet
/// ASN.1 application tag (Niagara PropertyInfo.getAsnType()).
pub fn niagara_schedule_value_type_from_reference<Resolve>(
    reference: ScheduleObjectPropertyReference,
    resolve_property_asn_type: Resolve,
) -> Option<ScheduleValueType>
where
    Resolve: FnOnce(u16, u32) -> Option<u32>,
{
    let application_tag = resolve_property_asn_type(reference.object_type, reference.property_id)?;
    niagara_schedule_value_type_from_application_tag(application_tag)
}

/// Decode the first BACnet DeviceObjectPropertyReference in CreateObject's
/// List_Of_Object_Property_References property (context tags 0/1/2/3).
pub fn decode_niagara_schedule_object_property_reference(
    values: &[crate::bacnet_application_value::BacnetApplicationValue],
) -> Option<ScheduleObjectPropertyReference> {
    use crate::bacnet_application_value::BacnetApplicationValue as Value;
    fn unsigned(bytes: &[u8]) -> Option<u32> {
        if bytes.is_empty() || bytes.len() > 4 {
            return None;
        }
        Some(
            bytes
                .iter()
                .fold(0u32, |value, byte| (value << 8) | u32::from(*byte)),
        )
    }
    let mut object = None;
    let mut property = None;
    let mut array_index = None;
    for value in values {
        if let Value::ContextPrimitive { tag_number, bytes } = value {
            match *tag_number {
                0 if bytes.len() == 4 => {
                    let identifier = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                    object = Some(((identifier >> 22) as u16, identifier & 0x003f_ffff));
                }
                1 => property = unsigned(bytes),
                2 => array_index = unsigned(bytes),
                3 if bytes.len() == 4 => { /* optional device identifier; Station-local lookup is object/property based */
                }
                _ => {}
            }
        }
    }
    let (object_type, object_instance) = object?;
    Some(ScheduleObjectPropertyReference {
        object_type,
        object_instance,
        property_id: property?,
        array_index,
    })
}

/// Full Niagara BScheduleCreator inference order, including property 54's
/// local PropertyInfo lookup. The resolver returns PropertyInfo.getAsnType().
pub fn infer_niagara_schedule_value_type_with_reference_lookup<Resolve>(
    properties: &[(
        u32,
        Vec<crate::bacnet_application_value::BacnetApplicationValue>,
    )],
    mut resolve_property_asn_type: Resolve,
) -> Option<ScheduleValueType>
where
    Resolve: FnMut(u16, u32) -> Option<u32>,
{
    let mut inferred = None;
    for (property_id, values) in properties {
        let candidate = if *property_id == 54 {
            decode_niagara_schedule_object_property_reference(values).and_then(|reference| {
                let tag = resolve_property_asn_type(reference.object_type, reference.property_id)?;
                niagara_schedule_value_type_from_application_tag(tag)
            })
        } else {
            infer_niagara_schedule_value_type(&[(*property_id, values.clone())])
        };
        if candidate.is_some() {
            inferred = candidate;
        }
    }
    inferred
}

/// Infer the schedule value type from the Creator properties in their original
/// BACnet order. Property 85 (Present_Value) and 174 (Schedule_Default) infer
/// directly from their first application tag. Property 123 (Weekly_Schedule)
/// and 38 (Exception_Schedule) infer from the first non-NULL TimeValue.
/// Property 54 needs the local device/property catalog lookup performed by
/// Niagara's BacObjCreatorDeletorUtil.scheduleTypeFromRef and is intentionally
/// not guessed here.
pub fn infer_niagara_schedule_value_type(
    properties: &[(
        u32,
        Vec<crate::bacnet_application_value::BacnetApplicationValue>,
    )],
) -> Option<ScheduleValueType> {
    use crate::bacnet_application_value::BacnetApplicationValue as Value;

    fn tag(value: &Value) -> Option<u32> {
        match value {
            Value::Null => Some(0),
            Value::Boolean(_) => Some(1),
            Value::Unsigned(_) => Some(2),
            Value::Signed(_) => Some(3),
            Value::Real(_) => Some(4),
            Value::Double(_) => Some(5),
            Value::OctetString(_) => Some(6),
            Value::CharacterString { .. } => Some(7),
            Value::BitString { .. } => Some(8),
            Value::Enumerated(_) => Some(9),
            Value::Date(_) => Some(10),
            Value::Time(_) => Some(11),
            Value::ObjectIdentifier { .. } => Some(12),
            Value::UnsupportedApplication { tag_number, .. } => Some(*tag_number),
            Value::ContextPrimitive { .. } | Value::OpeningTag(_) | Value::ClosingTag(_) => None,
        }
    }

    fn first_typed_time_value(
        values: &[Value],
        exception_schedule: bool,
    ) -> Option<ScheduleValueType> {
        let mut in_daily_schedule = !exception_schedule;
        let mut expecting_value = false;
        for value in values {
            match value {
                Value::OpeningTag(2) if exception_schedule => {
                    in_daily_schedule = true;
                    expecting_value = false;
                }
                Value::ClosingTag(2) if exception_schedule => {
                    in_daily_schedule = false;
                    expecting_value = false;
                }
                Value::Time(_) if in_daily_schedule => expecting_value = true,
                _ if expecting_value => {
                    expecting_value = false;
                    if let Some(application_tag) = tag(value) {
                        if application_tag != 0 {
                            if let Some(value_type) =
                                niagara_schedule_value_type_from_application_tag(application_tag)
                            {
                                return Some(value_type);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        None
    }

    let mut inferred = None;
    for (property_id, values) in properties {
        let candidate = match *property_id {
            85 | 174 => values
                .iter()
                .find_map(tag)
                .and_then(niagara_schedule_value_type_from_application_tag),
            123 => first_typed_time_value(values, false),
            38 => first_typed_time_value(values, true),
            _ => None,
        };
        if candidate.is_some() {
            inferred = candidate;
        }
    }
    inferred
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ScheduleValue {
    /// BACnet NULL TimeValue accepted by Niagara's typed Schedule decoders.
    #[default]
    Null,
    Boolean(bool),
    Unsigned(u32),
    Signed(i32),
    Real(f64),
    Enumerated(u32),
    String(String),
}

impl PartialEq for ScheduleValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Boolean(a), Self::Boolean(b)) => a == b,
            (Self::Unsigned(a), Self::Unsigned(b)) => a == b,
            (Self::Signed(a), Self::Signed(b)) => a == b,
            (Self::Real(a), Self::Real(b)) => a.to_bits() == b.to_bits(),
            (Self::Enumerated(a), Self::Enumerated(b)) => a == b,
            (Self::String(a), Self::String(b)) => a == b,
            _ => false,
        }
    }
}
impl Eq for ScheduleValue {}

impl ScheduleValue {
    pub fn matches(&self, expected: ScheduleValueType) -> bool {
        match (self, expected) {
            (Self::Null, _) => true,
            (Self::Boolean(_), ScheduleValueType::Boolean)
            | (Self::Unsigned(_), ScheduleValueType::Unsigned)
            | (Self::Signed(_), ScheduleValueType::Signed)
            | (Self::Real(_), ScheduleValueType::Real)
            | (Self::Unsigned(_), ScheduleValueType::Enumerated)
            | (Self::Signed(_), ScheduleValueType::Enumerated)
            | (Self::Enumerated(_), ScheduleValueType::Enumerated)
            | (Self::String(_), ScheduleValueType::String) => self.valid(),
            _ => false,
        }
    }
    fn valid(&self) -> bool {
        !matches!(self, Self::Real(v) if !v.is_finite())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl ScheduleDate {
    /// BACnet Date all-255 sentinel used by Niagara for an open Effective_Period
    /// boundary. It is not a calendar date and is only valid in a date range.
    const UNSPECIFIED: Self = Self {
        year: 2155,
        month: u8::MAX,
        day: u8::MAX,
    };

    fn is_unspecified(self) -> bool {
        self == Self::UNSPECIFIED
    }

    pub fn validate(self) -> Result<(), ScheduleError> {
        if self.is_unspecified() {
            return Ok(());
        }
        if !(1900..=2154).contains(&self.year) || !(1..=12).contains(&self.month) {
            return Err(ScheduleError::InvalidDate);
        }
        let leap = self.year.is_multiple_of(4)
            && (!self.year.is_multiple_of(100) || self.year.is_multiple_of(400));
        let days = match self.month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        if self.day == 0 || self.day > days {
            return Err(ScheduleError::InvalidDate);
        }
        Ok(())
    }
}

/// Lossless BACnet Time carried by a Schedule's TimeValue.
///
/// The wire decoder emits all four BACnet fields plus the all-255
/// unspecified sentinel. Keep this representation separate from the
/// minute-resolution evaluator model: conversion must never silently discard
/// seconds or hundredths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleTime {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub hundredths: u8,
    pub unspecified: bool,
}

impl BacnetScheduleTime {
    pub fn validate(self) -> Result<(), ScheduleError> {
        if self.unspecified {
            return if self.hour == u8::MAX
                && self.minute == u8::MAX
                && self.second == u8::MAX
                && self.hundredths == u8::MAX
            {
                Ok(())
            } else {
                Err(ScheduleError::InvalidTime)
            };
        }
        if self.hour > 23 || self.minute > 59 || self.second > 59 || self.hundredths > 99 {
            return Err(ScheduleError::InvalidTime);
        }
        Ok(())
    }

    /// Convert only when the legacy Station evaluator can represent the exact
    /// BACnet time. Sub-minute precision is rejected, never rounded/truncated.
    pub fn exact_minute_of_day(self) -> Result<u16, ScheduleError> {
        self.validate()?;
        if self.unspecified {
            return Err(ScheduleError::InvalidTime);
        }
        if self.second != 0 || self.hundredths != 0 {
            return Err(ScheduleError::TimePrecisionNotRepresentable);
        }
        Ok(u16::from(self.hour) * 60 + u16::from(self.minute))
    }

    /// Hundredths since midnight; None represents BACnet's all-255
    /// unspecified Time sentinel.
    pub fn hundredths_since_midnight(self) -> Result<Option<u32>, ScheduleError> {
        self.validate()?;
        if self.unspecified {
            return Ok(None);
        }
        let seconds =
            u32::from(self.hour) * 3600 + u32::from(self.minute) * 60 + u32::from(self.second);
        Ok(Some(seconds * 100 + u32::from(self.hundredths)))
    }
}

/// Full-precision wire-level Schedule TimeValue. This is kept distinct
/// from the legacy minute-resolution Station projection until the Station
/// evaluator and persistence schema can store hundredths without loss.
/// Niagara ScheduleSupport4's BTimeSchedule interval representation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraScheduleInterval {
    pub start: BacnetScheduleTime,
    pub finish: BacnetScheduleTime,
    pub value: ScheduleValue,
}

/// Port of ScheduleSupport4.makeDay(BDaySchedule, Object). Emits a value at
/// each interval start, NULL at gaps and at the final non-midnight finish.
/// TreeSet ordering/deduplication is by time only; the first equal-time value
/// wins, matching Niagara's comparator.
pub fn niagara_schedule_support4_make_day(
    intervals: &[NiagaraScheduleInterval],
    expected: ScheduleValueType,
) -> Result<BacnetScheduleWireDailyProgram, ScheduleError> {
    if intervals.len() > BACNET_SCHEDULE_MAX_DAILY_ENTRIES {
        return Err(ScheduleError::TooManyDailyEntries);
    }
    let mut transitions = Vec::with_capacity(intervals.len() * 2);
    let mut previous_finish: Option<BacnetScheduleTime> = None;
    for interval in intervals {
        interval.start.validate()?;
        interval.finish.validate()?;
        if interval.start.unspecified || interval.finish.unspecified {
            return Err(ScheduleError::InvalidTime);
        }
        if !interval.value.valid() || !interval.value.matches(expected) {
            return Err(ScheduleError::ValueTypeMismatch);
        }
        if let Some(finish) = previous_finish {
            if finish.hundredths_since_midnight()? != interval.start.hundredths_since_midnight()? {
                transitions.push(BacnetScheduleWireTimeValue {
                    time: finish,
                    value: ScheduleValue::Null,
                });
            }
        }
        transitions.push(BacnetScheduleWireTimeValue {
            time: interval.start,
            value: interval.value.clone(),
        });
        previous_finish = Some(interval.finish);
    }
    if let Some(finish) = previous_finish {
        if finish
            .hundredths_since_midnight()?
            .is_some_and(|time| time > 0)
        {
            transitions.push(BacnetScheduleWireTimeValue {
                time: finish,
                value: ScheduleValue::Null,
            });
        }
    }
    transitions.sort_by_key(|entry| entry.time.hundredths_since_midnight().unwrap_or(None));
    let mut deduplicated = Vec::with_capacity(transitions.len());
    let mut previous_time = None;
    for entry in transitions {
        let time = entry
            .time
            .hundredths_since_midnight()?
            .ok_or(ScheduleError::InvalidTime)?;
        if previous_time != Some(time) {
            previous_time = Some(time);
            deduplicated.push(entry);
        }
    }
    let day = BacnetScheduleWireDailyProgram {
        entries: deduplicated,
    };
    day.validate(expected)?;
    Ok(day)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleWireTimeValue {
    pub time: BacnetScheduleTime,
    pub value: ScheduleValue,
}

impl BacnetScheduleWireTimeValue {
    pub fn hundredths_since_midnight(&self) -> Result<u32, ScheduleError> {
        self.time
            .hundredths_since_midnight()?
            .ok_or(ScheduleError::InvalidTime)
    }

    pub fn validate(&self, expected: ScheduleValueType) -> Result<(), ScheduleError> {
        self.time.validate()?;
        if self.time.unspecified {
            return Err(ScheduleError::InvalidTime);
        }
        if !self.value.valid() {
            return Err(ScheduleError::NonFiniteReal);
        }
        if !self.value.matches(expected) {
            return Err(ScheduleError::ValueTypeMismatch);
        }
        Ok(())
    }
}

/// A DailySchedule retaining BACnet's 1/100-second time resolution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleWireDailyProgram {
    pub entries: Vec<BacnetScheduleWireTimeValue>,
}

impl BacnetScheduleWireDailyProgram {
    pub fn validate(&self, expected: ScheduleValueType) -> Result<(), ScheduleError> {
        if self.entries.len() > BACNET_SCHEDULE_MAX_DAILY_ENTRIES {
            return Err(ScheduleError::TooManyDailyEntries);
        }
        let mut previous = None;
        for entry in &self.entries {
            entry.validate(expected)?;
            let current = entry.hundredths_since_midnight()?;
            if previous.is_some_and(|prior| current <= prior) {
                return Err(ScheduleError::TimesNotStrictlyIncreasing);
            }
            previous = Some(current);
        }
        Ok(())
    }

    /// Legacy projection is allowed only if every time is exactly minute
    /// aligned. This prevents a CreateObject/import path from silently
    /// rounding BACnet seconds or hundredths.
    pub fn exact_minute_projection(
        &self,
        expected: ScheduleValueType,
    ) -> Result<ScheduleDailyProgram, ScheduleError> {
        self.validate(expected)?;
        let entries = self
            .entries
            .iter()
            .map(|entry| {
                Ok(ScheduleTimeValue {
                    minute_of_day: entry.time.exact_minute_of_day()?,
                    value: entry.value.clone(),
                })
            })
            .collect::<Result<Vec<_>, ScheduleError>>()?;
        Ok(ScheduleDailyProgram { entries })
    }
}

/// Full-precision weekly program as received from BACnet Weekly_Schedule.
/// The array order is Monday through Sunday, matching BACnet's day indexes 1..7.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleWireWeeklyProgram {
    pub days: [BacnetScheduleWireDailyProgram; 7],
}

impl BacnetScheduleWireWeeklyProgram {
    pub fn validate(&self, expected: ScheduleValueType) -> Result<(), ScheduleError> {
        for day in &self.days {
            day.validate(expected)?;
        }
        Ok(())
    }

    /// Build the Station's minute-resolution projection only if every
    /// TimeValue in all seven days is exactly representable.
    pub fn exact_minute_projection(
        &self,
        expected: ScheduleValueType,
    ) -> Result<[ScheduleDailyProgram; 7], ScheduleError> {
        self.validate(expected)?;
        let mut projected = Vec::with_capacity(7);
        for day in &self.days {
            projected.push(day.exact_minute_projection(expected)?);
        }
        projected.try_into().map_err(|_| ScheduleError::InvalidTime)
    }
}

/// Full-precision exception event. Calendar date choice and event priority
/// are preserved independently of its DailySchedule payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleWireException {
    pub dates: Vec<ScheduleExceptionDate>,
    pub daily_program: BacnetScheduleWireDailyProgram,
    pub event_priority: u8,
}

impl BacnetScheduleWireException {
    fn validate(&self, expected: ScheduleValueType) -> Result<(), ScheduleError> {
        if self.dates.is_empty() || self.dates.len() > 256 {
            return Err(ScheduleError::InvalidExceptionDates);
        }
        if !(1..=16).contains(&self.event_priority) {
            return Err(ScheduleError::InvalidPriority);
        }
        for date in &self.dates {
            date.validate()?;
        }
        self.daily_program.validate(expected)
    }
}

/// Lossless Schedule Creator payload. This type intentionally keeps BACnet
/// TimeValue precision until a Station schema capable of persisting it is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleWireProgram {
    pub value_type: ScheduleValueType,
    /// Present_Value supplied by Niagara's Schedule Creator. Station runtime
    /// may subsequently replace it with the evaluated active value.
    #[serde(default)]
    pub present_value: ScheduleValue,
    /// BACnet Out_Of_Service as supplied by CreateObject.
    #[serde(default)]
    pub out_of_service: bool,
    pub effective_period: ScheduleDateRange,
    pub weekly_schedule: BacnetScheduleWireWeeklyProgram,
    pub exception_schedule: Vec<BacnetScheduleWireException>,
    pub schedule_default: ScheduleValue,
    pub list_of_object_property_references: Vec<ScheduleObjectPropertyReference>,
    pub priority_for_writing: u8,
    pub calendar_reference: Option<u32>,
}

impl BacnetScheduleWireProgram {
    pub fn validate(&self) -> Result<(), ScheduleError> {
        self.effective_period.validate()?;
        if !self.present_value.valid() || !self.schedule_default.valid() {
            return Err(ScheduleError::NonFiniteReal);
        }
        if !self.present_value.matches(self.value_type)
            || !self.schedule_default.matches(self.value_type)
        {
            return Err(ScheduleError::ValueTypeMismatch);
        }
        self.weekly_schedule.validate(self.value_type)?;
        if self.exception_schedule.len() > BACNET_SCHEDULE_MAX_EXCEPTION_ENTRIES {
            return Err(ScheduleError::TooManyExceptions);
        }
        for exception in &self.exception_schedule {
            exception.validate(self.value_type)?;
        }
        if !(1..=16).contains(&self.priority_for_writing) {
            return Err(ScheduleError::InvalidPriority);
        }
        if self.list_of_object_property_references.is_empty()
            || self.list_of_object_property_references.len() > 256
        {
            return Err(ScheduleError::InvalidTargetReferences);
        }
        let mut references = BTreeSet::new();
        for reference in &self.list_of_object_property_references {
            reference.validate()?;
            if !references.insert(*reference) {
                return Err(ScheduleError::DuplicateTargetReference);
            }
        }
        if self
            .calendar_reference
            .is_some_and(|instance| instance > BACNET_SCHEDULE_MAX_INSTANCE)
        {
            return Err(ScheduleError::ObjectInstanceOutOfRange);
        }
        Ok(())
    }

    /// Evaluate the lossless wire program at BACnet hundredths since midnight.
    /// The caller supplies Station-local date/weekday after timezone and DST
    /// resolution; no precision is discarded in this path.
    pub fn evaluate_at_hundredths(
        &self,
        date: ScheduleDate,
        weekday: u8,
        hundredths_since_midnight: u32,
        calendars: &BacnetCalendarTable,
    ) -> Result<ScheduleValue, ScheduleError> {
        self.validate()?;
        date.validate()?;
        if !(1..=7).contains(&weekday) || hundredths_since_midnight >= 8_640_000 {
            return Err(ScheduleError::InvalidEvaluationTime);
        }
        if !self.effective_period.includes(date) {
            return Ok(self.schedule_default.clone());
        }

        let calendar_date = BacnetCalendarDate {
            year: u8::try_from(date.year - 1900)
                .map_err(|_| ScheduleError::InvalidEvaluationTime)?,
            month: date.month,
            day: date.day,
            weekday,
        };
        let mut selected: Option<(u8, &BacnetScheduleWireDailyProgram)> = None;
        for exception in &self.exception_schedule {
            let mut matches = false;
            for period in &exception.dates {
                match period {
                    ScheduleExceptionDate::CalendarEntry { entry } => {
                        matches |= entry.matches(calendar_date);
                    }
                    ScheduleExceptionDate::DateRange { range } => {
                        matches |= range.includes(date);
                    }
                    ScheduleExceptionDate::CalendarReference { instance } => {
                        let key = format!("6:{instance}");
                        let calendar = calendars
                            .descriptors
                            .get(&key)
                            .ok_or(ScheduleError::UnknownCalendarReference)?;
                        matches |= calendar
                            .includes(calendar_date)
                            .map_err(|_| ScheduleError::InvalidEvaluationTime)?;
                    }
                    ScheduleExceptionDate::DateRange { range } => {
                        matches |= range.includes(date);
                    }
                }
            }
            if matches
                && selected
                    .as_ref()
                    .is_none_or(|(priority, _)| exception.event_priority < *priority)
            {
                selected = Some((exception.event_priority, &exception.daily_program));
            }
        }

        let daily = selected
            .map(|(_, program)| program)
            .unwrap_or(&self.weekly_schedule.days[usize::from(weekday - 1)]);
        for entry in daily.entries.iter().rev() {
            if entry.hundredths_since_midnight()? <= hundredths_since_midnight {
                return Ok(entry.value.clone());
            }
        }
        Ok(self.schedule_default.clone())
    }

    /// Legacy Station projection is deliberately explicit and rejects any
    /// seconds/hundredths that the existing evaluator cannot persist.
    pub fn exact_minute_projection(&self) -> Result<BacnetScheduleProgram, ScheduleError> {
        self.validate()?;
        let weekly_schedule = self
            .weekly_schedule
            .exact_minute_projection(self.value_type)?;
        let mut exceptions = Vec::with_capacity(self.exception_schedule.len());
        for exception in &self.exception_schedule {
            exceptions.push(ScheduleException {
                dates: exception.dates.clone(),
                daily_program: exception
                    .daily_program
                    .exact_minute_projection(self.value_type)?,
                event_priority: exception.event_priority,
            });
        }
        let projected = BacnetScheduleProgram {
            value_type: self.value_type,
            effective_period: self.effective_period.clone(),
            weekly_schedule,
            exception_schedule: exceptions,
            schedule_default: self.schedule_default.clone(),
            list_of_object_property_references: self.list_of_object_property_references.clone(),
            priority_for_writing: self.priority_for_writing,
            calendar_reference: self.calendar_reference,
        };
        projected.validate()?;
        Ok(projected)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleTimeValue {
    pub minute_of_day: u16,
    pub value: ScheduleValue,
}

impl ScheduleTimeValue {
    fn validate(&self, expected: ScheduleValueType) -> Result<(), ScheduleError> {
        if self.minute_of_day > 1439 {
            return Err(ScheduleError::InvalidTime);
        }
        if !self.value.valid() {
            return Err(ScheduleError::NonFiniteReal);
        }
        if !self.value.matches(expected) {
            return Err(ScheduleError::ValueTypeMismatch);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleDailyProgram {
    pub entries: Vec<ScheduleTimeValue>,
}

impl ScheduleDailyProgram {
    pub fn validate(&self, expected: ScheduleValueType) -> Result<(), ScheduleError> {
        if self.entries.len() > BACNET_SCHEDULE_MAX_DAILY_ENTRIES {
            return Err(ScheduleError::TooManyDailyEntries);
        }
        let mut previous = None;
        for entry in &self.entries {
            entry.validate(expected)?;
            if previous.is_some_and(|minute| entry.minute_of_day <= minute) {
                return Err(ScheduleError::TimesNotStrictlyIncreasing);
            }
            previous = Some(entry.minute_of_day);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleDateRange {
    pub start: ScheduleDate,
    pub end: ScheduleDate,
}

impl ScheduleDateRange {
    fn validate(&self) -> Result<(), ScheduleError> {
        self.start.validate()?;
        self.end.validate()?;
        // Niagara accepts a fully unspecified start, end, or both. Any
        // partially-special date remains invalid (ScheduleSupport0 parity).
        if !self.start.is_unspecified() && !self.end.is_unspecified() && self.start > self.end {
            return Err(ScheduleError::InvalidDateRange);
        }
        Ok(())
    }

    fn includes(&self, date: ScheduleDate) -> bool {
        (self.start.is_unspecified() || date >= self.start)
            && (self.end.is_unspecified() || date <= self.end)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleExceptionDate {
    CalendarEntry { entry: BacnetCalendarEntry },
    CalendarReference { instance: u32 },
    DateRange { range: ScheduleDateRange },
}

impl ScheduleExceptionDate {
    fn validate(&self) -> Result<(), ScheduleError> {
        match self {
            Self::CalendarEntry { entry } => entry
                .validate()
                .map_err(|_| ScheduleError::InvalidCalendarEntry),
            Self::CalendarReference { instance } => {
                if *instance > BACNET_SCHEDULE_MAX_INSTANCE {
                    return Err(ScheduleError::ObjectInstanceOutOfRange);
                }
                Ok(())
            }
            Self::DateRange { range } => range.validate(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleException {
    pub dates: Vec<ScheduleExceptionDate>,
    pub daily_program: ScheduleDailyProgram,
    pub event_priority: u8,
}

impl ScheduleException {
    fn validate(&self, expected: ScheduleValueType) -> Result<(), ScheduleError> {
        if self.dates.is_empty() || self.dates.len() > 256 {
            return Err(ScheduleError::InvalidExceptionDates);
        }
        if !(1..=16).contains(&self.event_priority) {
            return Err(ScheduleError::InvalidPriority);
        }
        for date in &self.dates {
            date.validate()?;
        }
        self.daily_program.validate(expected)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleObjectPropertyReference {
    pub object_type: u16,
    pub object_instance: u32,
    pub property_id: u32,
    pub array_index: Option<u32>,
}

impl ScheduleObjectPropertyReference {
    fn validate(&self) -> Result<(), ScheduleError> {
        if self.object_instance > BACNET_SCHEDULE_MAX_INSTANCE {
            return Err(ScheduleError::ObjectInstanceOutOfRange);
        }
        if self.object_type == BACNET_SCHEDULE_OBJECT_TYPE {
            return Err(ScheduleError::SelfReference);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleProgram {
    pub value_type: ScheduleValueType,
    pub effective_period: ScheduleDateRange,
    pub weekly_schedule: [ScheduleDailyProgram; 7],
    pub exception_schedule: Vec<ScheduleException>,
    pub schedule_default: ScheduleValue,
    pub list_of_object_property_references: Vec<ScheduleObjectPropertyReference>,
    pub priority_for_writing: u8,
    pub calendar_reference: Option<u32>,
}

impl BacnetScheduleProgram {
    pub fn validate(&self) -> Result<(), ScheduleError> {
        self.effective_period.validate()?;
        if !self.schedule_default.valid() {
            return Err(ScheduleError::NonFiniteReal);
        }
        if !self.schedule_default.matches(self.value_type) {
            return Err(ScheduleError::ValueTypeMismatch);
        }
        for day in &self.weekly_schedule {
            day.validate(self.value_type)?;
        }
        if self.exception_schedule.len() > BACNET_SCHEDULE_MAX_EXCEPTION_ENTRIES {
            return Err(ScheduleError::TooManyExceptions);
        }
        for exception in &self.exception_schedule {
            exception.validate(self.value_type)?;
        }
        if !(1..=16).contains(&self.priority_for_writing) {
            return Err(ScheduleError::InvalidPriority);
        }
        if self.list_of_object_property_references.is_empty()
            || self.list_of_object_property_references.len() > 256
        {
            return Err(ScheduleError::InvalidTargetReferences);
        }
        let mut refs = BTreeSet::new();
        for reference in &self.list_of_object_property_references {
            reference.validate()?;
            if !refs.insert((
                reference.object_type,
                reference.object_instance,
                reference.property_id,
                reference.array_index,
            )) {
                return Err(ScheduleError::DuplicateTargetReference);
            }
        }
        if self
            .calendar_reference
            .is_some_and(|instance| instance > BACNET_SCHEDULE_MAX_INSTANCE)
        {
            return Err(ScheduleError::ObjectInstanceOutOfRange);
        }
        Ok(())
    }

    /// Evaluate using a caller-resolved local Station date/time. Timezone and
    /// DST conversion are deliberately performed by the Station clock service.
    pub fn evaluate_at(
        &self,
        date: ScheduleDate,
        weekday: u8,
        minute_of_day: u16,
        calendars: &BacnetCalendarTable,
    ) -> Result<ScheduleValue, ScheduleError> {
        self.validate()?;
        date.validate()?;
        if !(1..=7).contains(&weekday) || minute_of_day > 1439 {
            return Err(ScheduleError::InvalidEvaluationTime);
        }
        if !self.effective_period.includes(date) {
            return Ok(self.schedule_default.clone());
        }
        let calendar_date = BacnetCalendarDate {
            year: u8::try_from(date.year - 1900)
                .map_err(|_| ScheduleError::InvalidEvaluationTime)?,
            month: date.month,
            day: date.day,
            weekday,
        };
        let mut selected: Option<(u8, &ScheduleDailyProgram)> = None;
        for exception in &self.exception_schedule {
            let mut matches = false;
            for period in &exception.dates {
                match period {
                    ScheduleExceptionDate::CalendarEntry { entry } => {
                        matches |= entry.matches(calendar_date);
                    }
                    ScheduleExceptionDate::CalendarReference { instance } => {
                        let key = format!("6:{instance}");
                        let calendar = calendars
                            .descriptors
                            .get(&key)
                            .ok_or(ScheduleError::UnknownCalendarReference)?;
                        matches |= calendar
                            .includes(calendar_date)
                            .map_err(|_| ScheduleError::InvalidEvaluationTime)?;
                    }
                }
            }
            if matches
                && selected
                    .as_ref()
                    .is_none_or(|(priority, _)| exception.event_priority < *priority)
            {
                selected = Some((exception.event_priority, &exception.daily_program));
            }
        }
        let daily = selected
            .map(|(_, program)| program)
            .unwrap_or(&self.weekly_schedule[usize::from(weekday - 1)]);
        Ok(daily
            .entries
            .iter()
            .rev()
            .find(|entry| entry.minute_of_day <= minute_of_day)
            .map(|entry| entry.value.clone())
            .unwrap_or_else(|| self.schedule_default.clone()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleError {
    InvalidDate,
    InvalidDateRange,
    InvalidWeekNDay,
    InvalidTime,
    TimePrecisionNotRepresentable,
    ValueTypeMismatch,
    NonFiniteReal,
    TooManyDailyEntries,
    TimesNotStrictlyIncreasing,
    InvalidExceptionDates,
    TooManyExceptions,
    InvalidPriority,
    InvalidTargetReferences,
    DuplicateTargetReference,
    ObjectInstanceOutOfRange,
    SelfReference,
    InvalidEvaluationTime,
    UnknownCalendarReference,
    InvalidCalendarEntry,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn empty_day() -> ScheduleDailyProgram {
        ScheduleDailyProgram { entries: vec![] }
    }
    fn program() -> BacnetScheduleProgram {
        BacnetScheduleProgram {
            value_type: ScheduleValueType::Boolean,
            effective_period: ScheduleDateRange {
                start: ScheduleDate {
                    year: 2026,
                    month: 1,
                    day: 1,
                },
                end: ScheduleDate {
                    year: 2026,
                    month: 12,
                    day: 31,
                },
            },
            weekly_schedule: std::array::from_fn(|_| empty_day()),
            exception_schedule: vec![],
            schedule_default: ScheduleValue::Boolean(false),
            list_of_object_property_references: vec![ScheduleObjectPropertyReference {
                object_type: 2,
                object_instance: 10,
                property_id: 85,
                array_index: None,
            }],
            priority_for_writing: 16,
            calendar_reference: None,
        }
    }
    #[test]
    fn niagara_schedule_null_and_enumerated_values_preserve_wire_types() {
        assert!(ScheduleValue::Null.matches(ScheduleValueType::Boolean));
        assert!(ScheduleValue::Null.matches(ScheduleValueType::Real));
        assert!(ScheduleValue::Unsigned(3).matches(ScheduleValueType::Enumerated));
        assert!(ScheduleValue::Signed(-2).matches(ScheduleValueType::Enumerated));
        assert!(ScheduleValue::Enumerated(4).matches(ScheduleValueType::Enumerated));
        assert!(!ScheduleValue::String("x".into()).matches(ScheduleValueType::Enumerated));
    }

    #[test]
    fn bacnet_time_preserves_hundredths_and_refuses_lossy_minute_projection() {
        let time = BacnetScheduleTime {
            hour: 6,
            minute: 30,
            second: 12,
            hundredths: 34,
            unspecified: false,
        };
        assert_eq!(time.validate(), Ok(()));
        assert_eq!(time.hundredths_since_midnight(), Ok(Some(2_341_234)));
        assert_eq!(
            time.exact_minute_of_day(),
            Err(ScheduleError::TimePrecisionNotRepresentable)
        );
        let encoded = serde_json::to_string(&time).unwrap();
        assert_eq!(
            serde_json::from_str::<BacnetScheduleTime>(&encoded).unwrap(),
            time
        );
    }

    #[test]
    fn bacnet_time_unspecified_sentinel_is_lossless_and_strict() {
        let unspecified = BacnetScheduleTime {
            hour: u8::MAX,
            minute: u8::MAX,
            second: u8::MAX,
            hundredths: u8::MAX,
            unspecified: true,
        };
        assert_eq!(unspecified.validate(), Ok(()));
        assert_eq!(unspecified.hundredths_since_midnight(), Ok(None));
        assert_eq!(
            unspecified.exact_minute_of_day(),
            Err(ScheduleError::InvalidTime)
        );

        let malformed = BacnetScheduleTime {
            second: 0,
            ..unspecified
        };
        assert_eq!(malformed.validate(), Err(ScheduleError::InvalidTime));
    }

    #[test]
    fn niagara_schedule_support4_emits_gap_and_final_null_transitions() {
        let interval = |start_hour, finish_hour, value| NiagaraScheduleInterval {
            start: BacnetScheduleTime {
                hour: start_hour,
                minute: 0,
                second: 0,
                hundredths: 0,
                unspecified: false,
            },
            finish: BacnetScheduleTime {
                hour: finish_hour,
                minute: 0,
                second: 0,
                hundredths: 0,
                unspecified: false,
            },
            value,
        };
        let day = niagara_schedule_support4_make_day(
            &[
                interval(6, 8, ScheduleValue::Boolean(true)),
                interval(9, 11, ScheduleValue::Boolean(false)),
            ],
            ScheduleValueType::Boolean,
        )
        .unwrap();
        assert_eq!(day.entries.len(), 4);
        assert_eq!(day.entries[0].time.hour, 6);
        assert_eq!(day.entries[1].time.hour, 8);
        assert!(matches!(day.entries[1].value, ScheduleValue::Null));
        assert_eq!(day.entries[2].time.hour, 9);
        assert_eq!(day.entries[3].time.hour, 11);
        assert!(matches!(day.entries[3].value, ScheduleValue::Null));
    }

    #[test]
    fn wire_daily_program_orders_at_hundredth_second_precision() {
        let entry = |hundredths| BacnetScheduleWireTimeValue {
            time: BacnetScheduleTime {
                hour: 6,
                minute: 0,
                second: 0,
                hundredths,
                unspecified: false,
            },
            value: ScheduleValue::Boolean(true),
        };
        let program = BacnetScheduleWireDailyProgram {
            entries: vec![entry(0), entry(1)],
        };
        assert_eq!(program.validate(ScheduleValueType::Boolean), Ok(()));
        assert_eq!(
            program.exact_minute_projection(ScheduleValueType::Boolean),
            Err(ScheduleError::TimePrecisionNotRepresentable)
        );

        let duplicate = BacnetScheduleWireDailyProgram {
            entries: vec![entry(1), entry(1)],
        };
        assert_eq!(
            duplicate.validate(ScheduleValueType::Boolean),
            Err(ScheduleError::TimesNotStrictlyIncreasing)
        );
    }

    #[test]
    fn wire_daily_program_rejects_unspecified_time_and_preserves_exact_minutes() {
        let exact = BacnetScheduleWireDailyProgram {
            entries: vec![BacnetScheduleWireTimeValue {
                time: BacnetScheduleTime {
                    hour: 6,
                    minute: 30,
                    second: 0,
                    hundredths: 0,
                    unspecified: false,
                },
                value: ScheduleValue::Boolean(true),
            }],
        };
        assert_eq!(
            exact
                .exact_minute_projection(ScheduleValueType::Boolean)
                .unwrap()
                .entries[0]
                .minute_of_day,
            390
        );

        let unspecified = BacnetScheduleWireDailyProgram {
            entries: vec![BacnetScheduleWireTimeValue {
                time: BacnetScheduleTime {
                    hour: u8::MAX,
                    minute: u8::MAX,
                    second: u8::MAX,
                    hundredths: u8::MAX,
                    unspecified: true,
                },
                value: ScheduleValue::Boolean(false),
            }],
        };
        assert_eq!(
            unspecified.validate(ScheduleValueType::Boolean),
            Err(ScheduleError::InvalidTime)
        );
    }

    fn wire_day(hour: u8, second: u8, hundredths: u8) -> BacnetScheduleWireDailyProgram {
        BacnetScheduleWireDailyProgram {
            entries: vec![BacnetScheduleWireTimeValue {
                time: BacnetScheduleTime {
                    hour,
                    minute: 0,
                    second,
                    hundredths,
                    unspecified: false,
                },
                value: ScheduleValue::Boolean(true),
            }],
        }
    }

    #[test]
    fn wire_schedule_evaluator_switches_at_exact_hundredth_second() {
        let mut days = std::array::from_fn(|_| BacnetScheduleWireDailyProgram { entries: vec![] });
        days[0] = BacnetScheduleWireDailyProgram {
            entries: vec![
                BacnetScheduleWireTimeValue {
                    time: BacnetScheduleTime {
                        hour: 6,
                        minute: 0,
                        second: 0,
                        hundredths: 0,
                        unspecified: false,
                    },
                    value: ScheduleValue::Boolean(true),
                },
                BacnetScheduleWireTimeValue {
                    time: BacnetScheduleTime {
                        hour: 6,
                        minute: 0,
                        second: 0,
                        hundredths: 1,
                        unspecified: false,
                    },
                    value: ScheduleValue::Boolean(false),
                },
            ],
        };
        let wire = BacnetScheduleWireProgram {
            value_type: ScheduleValueType::Boolean,
            present_value: ScheduleValue::Boolean(false),
            out_of_service: false,
            effective_period: ScheduleDateRange {
                start: ScheduleDate {
                    year: 2026,
                    month: 1,
                    day: 1,
                },
                end: ScheduleDate {
                    year: 2026,
                    month: 12,
                    day: 31,
                },
            },
            weekly_schedule: BacnetScheduleWireWeeklyProgram { days },
            exception_schedule: vec![],
            schedule_default: ScheduleValue::Boolean(false),
            list_of_object_property_references: vec![ScheduleObjectPropertyReference {
                object_type: 2,
                object_instance: 10,
                property_id: 85,
                array_index: None,
            }],
            priority_for_writing: 16,
            calendar_reference: None,
        };
        let date = ScheduleDate {
            year: 2026,
            month: 1,
            day: 5,
        };
        let calendars = BacnetCalendarTable::default();
        assert_eq!(
            wire.evaluate_at_hundredths(date, 1, 2_159_999, &calendars),
            Ok(ScheduleValue::Boolean(false))
        );
        assert_eq!(
            wire.evaluate_at_hundredths(date, 1, 2_160_000, &calendars),
            Ok(ScheduleValue::Boolean(true))
        );
        assert_eq!(
            wire.evaluate_at_hundredths(date, 1, 2_160_001, &calendars),
            Ok(ScheduleValue::Boolean(false))
        );
    }

    #[test]
    fn wire_weekly_program_keeps_all_seven_days_and_exact_precision() {
        let wire = BacnetScheduleWireWeeklyProgram {
            days: std::array::from_fn(|day| wire_day(6 + day as u8, 1, 25)),
        };
        assert_eq!(wire.validate(ScheduleValueType::Boolean), Ok(()));
        assert_eq!(
            wire.exact_minute_projection(ScheduleValueType::Boolean),
            Err(ScheduleError::TimePrecisionNotRepresentable)
        );

        let minute_aligned = BacnetScheduleWireWeeklyProgram {
            days: std::array::from_fn(|day| wire_day(6 + day as u8, 0, 0)),
        };
        let projected = minute_aligned
            .exact_minute_projection(ScheduleValueType::Boolean)
            .unwrap();
        assert_eq!(projected.len(), 7);
        assert_eq!(projected[6].entries[0].minute_of_day, 12 * 60);
    }

    #[test]
    fn wire_schedule_program_validates_exception_and_reference_as_one_descriptor() {
        let program = BacnetScheduleWireProgram {
            value_type: ScheduleValueType::Boolean,
            present_value: ScheduleValue::Boolean(false),
            out_of_service: false,
            effective_period: ScheduleDateRange {
                start: ScheduleDate {
                    year: 2026,
                    month: 1,
                    day: 1,
                },
                end: ScheduleDate {
                    year: 2026,
                    month: 12,
                    day: 31,
                },
            },
            weekly_schedule: BacnetScheduleWireWeeklyProgram {
                days: std::array::from_fn(|day| wire_day(6 + day as u8, 0, 0)),
            },
            exception_schedule: vec![BacnetScheduleWireException {
                dates: vec![ScheduleExceptionDate::CalendarReference { instance: 42 }],
                daily_program: wire_day(7, 0, 0),
                event_priority: 2,
            }],
            schedule_default: ScheduleValue::Boolean(false),
            list_of_object_property_references: vec![ScheduleObjectPropertyReference {
                object_type: 2,
                object_instance: 10,
                property_id: 85,
                array_index: None,
            }],
            priority_for_writing: 16,
            calendar_reference: Some(42),
        };
        assert_eq!(program.validate(), Ok(()));
        let projected = program.exact_minute_projection().unwrap();
        assert_eq!(projected.exception_schedule[0].event_priority, 2);
        assert_eq!(projected.weekly_schedule.len(), 7);

        let mut invalid = program;
        invalid.exception_schedule[0].event_priority = 17;
        assert_eq!(invalid.validate(), Err(ScheduleError::InvalidPriority));
    }

    #[test]
    fn weekly_entries_are_typed_and_strictly_ordered() {
        let mut p = program();
        p.weekly_schedule[0].entries = vec![
            ScheduleTimeValue {
                minute_of_day: 360,
                value: ScheduleValue::Boolean(true),
            },
            ScheduleTimeValue {
                minute_of_day: 1080,
                value: ScheduleValue::Boolean(false),
            },
        ];
        assert_eq!(p.validate(), Ok(()));
        p.weekly_schedule[0].entries[1].minute_of_day = 360;
        assert_eq!(p.validate(), Err(ScheduleError::TimesNotStrictlyIncreasing));
    }
    #[test]
    fn exceptions_validate_calendar_dates_and_priority() {
        let mut p = program();
        p.exception_schedule.push(ScheduleException {
            dates: vec![ScheduleExceptionDate::CalendarEntry {
                entry: BacnetCalendarEntry::Date {
                    date: BacnetCalendarDate {
                        year: 128,
                        month: 2,
                        day: 29,
                        weekday: 255,
                    },
                },
            }],
            daily_program: empty_day(),
            event_priority: 2,
        });
        assert_eq!(p.validate(), Ok(()));
        p.exception_schedule[0].event_priority = 0;
        assert_eq!(p.validate(), Err(ScheduleError::InvalidPriority));
    }
    #[test]
    fn string_schedule_values_preserve_niagara_string_schedule_type() {
        let mut p = program();
        p.value_type = ScheduleValueType::String;
        p.schedule_default = ScheduleValue::String("occupied".to_owned());
        p.weekly_schedule[0].entries.push(ScheduleTimeValue {
            minute_of_day: 420,
            value: ScheduleValue::String("unoccupied".to_owned()),
        });
        assert_eq!(p.validate(), Ok(()));
        assert_eq!(
            p.evaluate_at(
                ScheduleDate {
                    year: 2026,
                    month: 1,
                    day: 5
                },
                1,
                430,
                &BacnetCalendarTable::default(),
            ),
            Ok(ScheduleValue::String("unoccupied".to_owned()))
        );
        p.weekly_schedule[0].entries[0].value = ScheduleValue::Boolean(true);
        assert_eq!(p.validate(), Err(ScheduleError::ValueTypeMismatch));
    }

    #[test]
    fn rejects_wrong_value_type_and_non_finite_real() {
        let mut p = program();
        p.weekly_schedule[0].entries.push(ScheduleTimeValue {
            minute_of_day: 10,
            value: ScheduleValue::Unsigned(1),
        });
        assert_eq!(p.validate(), Err(ScheduleError::ValueTypeMismatch));
        p.value_type = ScheduleValueType::Real;
        p.schedule_default = ScheduleValue::Real(f64::NAN);
        assert_eq!(p.validate(), Err(ScheduleError::NonFiniteReal));
    }
    #[test]
    fn evaluates_weekly_and_exception_programs_with_calendar_reference() {
        let mut p = program();
        p.weekly_schedule[0].entries.push(ScheduleTimeValue {
            minute_of_day: 360,
            value: ScheduleValue::Boolean(true),
        });
        let date = ScheduleDate {
            year: 2026,
            month: 1,
            day: 5,
        };
        let mut calendars = BacnetCalendarTable::default();
        assert_eq!(
            p.evaluate_at(date, 1, 400, &calendars),
            Ok(ScheduleValue::Boolean(true))
        );
        assert_eq!(
            p.evaluate_at(date, 1, 300, &calendars),
            Ok(ScheduleValue::Boolean(false))
        );

        p.exception_schedule.push(ScheduleException {
            dates: vec![ScheduleExceptionDate::CalendarReference { instance: 12 }],
            daily_program: ScheduleDailyProgram {
                entries: vec![
                    ScheduleTimeValue {
                        minute_of_day: 0,
                        value: ScheduleValue::Boolean(false),
                    },
                    ScheduleTimeValue {
                        minute_of_day: 300,
                        value: ScheduleValue::Boolean(true),
                    },
                ],
            },
            event_priority: 1,
        });
        assert_eq!(
            p.evaluate_at(date, 1, 400, &calendars),
            Err(ScheduleError::UnknownCalendarReference)
        );
        calendars
            .insert(crate::bacnet_server_calendar::BacnetCalendarDescriptor {
                id: crate::bacnet_server_contract::BacnetObjectId {
                    object_type: 6,
                    instance: 12,
                },
                object_name: "MondayHoliday".into(),
                description: String::new(),
                component: crate::bacnet_server_contract::BacnetServerComponentBinding {
                    station_id: "station".into(),
                    component_id: "calendar.holiday".into(),
                    generation: 1,
                },
                date_list: vec![crate::bacnet_server_calendar::BacnetCalendarEntry::Date {
                    date: BacnetCalendarDate {
                        year: 126,
                        month: 1,
                        day: 5,
                        weekday: 1,
                    },
                }],
                folder_id: None,
                revision: 1,
            })
            .unwrap();
        // At minute 350 the weekly entry (06:00) has not fired, while the
        // Calendar exception's 05:00 entry has; this proves exception selection.
        assert_eq!(
            p.evaluate_at(date, 1, 350, &calendars),
            Ok(ScheduleValue::Boolean(true))
        );
    }

    #[test]
    fn exception_priority_selects_lowest_numeric_priority() {
        let mut p = program();
        let date = ScheduleDate {
            year: 2026,
            month: 1,
            day: 5,
        };
        for (priority, value) in [(8, false), (2, true)] {
            p.exception_schedule.push(ScheduleException {
                dates: vec![ScheduleExceptionDate::CalendarEntry {
                    entry: BacnetCalendarEntry::Date {
                        date: BacnetCalendarDate {
                            year: 126,
                            month: 1,
                            day: 5,
                            weekday: 1,
                        },
                    },
                }],
                daily_program: ScheduleDailyProgram {
                    entries: vec![ScheduleTimeValue {
                        minute_of_day: 0,
                        value: ScheduleValue::Boolean(value),
                    }],
                },
                event_priority: priority,
            });
        }
        assert_eq!(
            p.evaluate_at(date, 1, 60, &BacnetCalendarTable::default()),
            Ok(ScheduleValue::Boolean(true))
        );
    }

    #[test]
    fn niagara_effective_period_accepts_open_ended_all_unspecified_dates() {
        let start = ScheduleDate::UNSPECIFIED;
        let concrete = ScheduleDate {
            year: 2026,
            month: 1,
            day: 1,
        };
        let later = ScheduleDate {
            year: 2154,
            month: 12,
            day: 31,
        };
        let open_start = ScheduleDateRange {
            start,
            end: concrete,
        };
        let open_end = ScheduleDateRange {
            start: concrete,
            end: start,
        };
        let unbounded = ScheduleDateRange { start, end: start };
        assert!(open_start.validate().is_ok());
        assert!(open_end.validate().is_ok());
        assert!(unbounded.validate().is_ok());
        assert!(open_start.includes(concrete));
        assert!(open_end.includes(later));
        assert!(unbounded.includes(later));

        // Exercise the same open-boundary semantics through the Station
        // evaluator, not only the date-range predicate.
        let mut schedule = program();
        schedule.effective_period = open_start;
        schedule.weekly_schedule[0].entries.push(ScheduleTimeValue {
            minute_of_day: 0,
            value: ScheduleValue::Boolean(true),
        });
        assert_eq!(
            schedule.evaluate_at(
                ScheduleDate {
                    year: 1900,
                    month: 1,
                    day: 1,
                },
                1,
                0,
                &BacnetCalendarTable::default(),
            ),
            Ok(ScheduleValue::Boolean(true))
        );

        let partial_special = ScheduleDate {
            year: 2155,
            month: 1,
            day: 1,
        };
        assert_eq!(partial_special.validate(), Err(ScheduleError::InvalidDate));
    }

    #[test]
    fn niagara_schedule_creator_property_contract_matches_extracted_bytecode() {
        assert_eq!(
            NIAGARA_SCHEDULE_CREATOR_INITIAL_PROPERTIES,
            [77, 32, 123, 38, 54, 88, 81, 28, 85, 174]
        );
        assert_eq!(
            NIAGARA_SCHEDULE_CREATOR_SUPPORTED_PROPERTIES,
            [75, 79, 371, 77, 32, 123, 38, 54, 88, 111, 103, 81, 28, 85, 174]
        );
        for property in NIAGARA_SCHEDULE_CREATOR_INITIAL_PROPERTIES {
            assert!(NIAGARA_SCHEDULE_CREATOR_SUPPORTED_PROPERTIES.contains(&property));
        }
    }

    #[test]
    fn niagara_schedule_descriptor_required_and_optional_properties_are_distinct() {
        assert_eq!(
            NIAGARA_SCHEDULE_DESCRIPTOR_REQUIRED_PROPERTIES,
            [75, 77, 79, 85, 32, 174, 54, 88, 111, 103, 81]
        );
        assert_eq!(
            NIAGARA_SCHEDULE_DESCRIPTOR_OPTIONAL_PROPERTIES,
            [28, 123, 38]
        );
        assert!(NIAGARA_SCHEDULE_CREATOR_INITIAL_PROPERTIES.contains(&123));
        assert!(NIAGARA_SCHEDULE_CREATOR_INITIAL_PROPERTIES.contains(&38));
        assert!(!NIAGARA_SCHEDULE_DESCRIPTOR_REQUIRED_PROPERTIES.contains(&123));
        assert!(!NIAGARA_SCHEDULE_DESCRIPTOR_REQUIRED_PROPERTIES.contains(&38));
    }

    #[test]
    fn niagara_creator_decodes_list_of_object_property_references_for_type_inference() {
        use crate::bacnet_application_value::BacnetApplicationValue as Value;
        let values = vec![
            Value::ContextPrimitive {
                tag_number: 0,
                bytes: ((0u32 << 22) | 17).to_be_bytes().to_vec(),
            },
            Value::ContextPrimitive {
                tag_number: 1,
                bytes: vec![85],
            },
            Value::ContextPrimitive {
                tag_number: 2,
                bytes: vec![3],
            },
        ];
        let reference = decode_niagara_schedule_object_property_reference(&values).unwrap();
        assert_eq!(reference.object_type, 0);
        assert_eq!(reference.object_instance, 17);
        assert_eq!(reference.property_id, 85);
        assert_eq!(reference.array_index, Some(3));

        let properties = vec![(54, values)];
        assert_eq!(
            infer_niagara_schedule_value_type_with_reference_lookup(
                &properties,
                |object_type, property_id| {
                    assert_eq!((object_type, property_id), (0, 85));
                    Some(4)
                },
            ),
            Some(ScheduleValueType::Real)
        );
    }

    #[test]
    fn niagara_creator_infers_type_from_referenced_local_property_metadata() {
        let reference = ScheduleObjectPropertyReference {
            object_type: 0,
            object_instance: 17,
            property_id: 85,
            array_index: None,
        };
        assert_eq!(
            niagara_schedule_value_type_from_reference(reference, |object_type, property_id| {
                assert_eq!((object_type, property_id), (0, 85));
                Some(4)
            }),
            Some(ScheduleValueType::Real)
        );
        assert_eq!(
            niagara_schedule_value_type_from_reference(reference, |_, _| None),
            None
        );
    }

    #[test]
    fn niagara_creator_maps_application_tags_to_schedule_descriptor_types() {
        use super::niagara_schedule_value_type_from_application_tag as infer;
        assert_eq!(infer(1), Some(ScheduleValueType::Boolean));
        assert_eq!(infer(2), Some(ScheduleValueType::Enumerated));
        assert_eq!(infer(3), Some(ScheduleValueType::Enumerated));
        assert_eq!(infer(9), Some(ScheduleValueType::Enumerated));
        assert_eq!(infer(4), Some(ScheduleValueType::Real));
        assert_eq!(infer(5), Some(ScheduleValueType::Real));
        assert_eq!(infer(7), Some(ScheduleValueType::String));
        assert_eq!(infer(0), Some(ScheduleValueType::String));
        assert_eq!(infer(13), None);
    }

    #[test]
    fn niagara_creator_weekly_and_exception_inference_skip_null_values() {
        use crate::bacnet_application_value::BacnetApplicationValue as V;
        let weekly = vec![
            V::OpeningTag(0),
            V::Time([6, 0, 0, 0]),
            V::Null,
            V::Time([7, 0, 0, 0]),
            V::Real(21.5),
            V::ClosingTag(0),
        ];
        assert_eq!(
            infer_niagara_schedule_value_type(&[(123, weekly)]),
            Some(ScheduleValueType::Real)
        );

        let exception = vec![
            V::OpeningTag(2),
            V::Time([8, 0, 0, 0]),
            V::Null,
            V::Time([9, 0, 0, 0]),
            V::Boolean(true),
            V::ClosingTag(2),
        ];
        assert_eq!(
            infer_niagara_schedule_value_type(&[(38, exception)]),
            Some(ScheduleValueType::Boolean)
        );
    }

    #[test]
    fn rejects_bad_targets_and_round_trips_json() {
        let mut p = program();
        p.list_of_object_property_references[0].object_type = BACNET_SCHEDULE_OBJECT_TYPE;
        assert_eq!(p.validate(), Err(ScheduleError::SelfReference));
        let p = program();
        let bytes = serde_json::to_string(&p).unwrap();
        assert_eq!(
            serde_json::from_str::<BacnetScheduleProgram>(&bytes).unwrap(),
            p
        );
    }
}

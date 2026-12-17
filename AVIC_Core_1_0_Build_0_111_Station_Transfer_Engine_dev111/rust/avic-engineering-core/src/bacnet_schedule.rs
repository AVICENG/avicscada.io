//! Rust-owned canonical representation of a Niagara-compatible BACnet Schedule import.
//!
//! The C Worker decodes BACnet ASN.1 only. This module validates the wire
//! evidence, applies Niagara ordering rules, and produces the engineering model.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetScheduleKind {
    Boolean,
    Numeric,
    Enum,
    String,
}

impl BacnetScheduleKind {
    fn parse(value: &str) -> Result<Self, BacnetScheduleImportError> {
        match value {
            "boolean" => Ok(Self::Boolean),
            "numeric" => Ok(Self::Numeric),
            "enum" => Ok(Self::Enum),
            "string" => Ok(Self::String),
            _ => Err(BacnetScheduleImportError::InvalidScheduleKind),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Numeric => "numeric",
            Self::Enum => "enum",
            Self::String => "string",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BacnetScheduleValue {
    Boolean(bool),
    Numeric(f64),
    Enum(i64),
    String(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BacnetScheduleWireValue {
    pub value_type: String,
    pub value: Value,
    pub raw_hex: String,
    #[serde(flatten)]
    pub metadata: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BacnetScheduleScalar {
    pub value: Option<BacnetScheduleValue>,
    pub wire: BacnetScheduleWireValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetScheduleTime {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub hundredths: u8,
    pub unspecified: bool,
}

impl BacnetScheduleTime {
    fn validate(self) -> Result<(), BacnetScheduleImportError> {
        let all_unspecified = self.hour == u8::MAX
            && self.minute == u8::MAX
            && self.second == u8::MAX
            && self.hundredths == u8::MAX;
        if self.unspecified {
            return if all_unspecified {
                Ok(())
            } else {
                Err(BacnetScheduleImportError::InvalidTime)
            };
        }
        if all_unspecified
            || self.hour > 23
            || self.minute > 59
            || self.second > 59
            || self.hundredths > 99
        {
            return Err(BacnetScheduleImportError::InvalidTime);
        }
        Ok(())
    }

    fn sort_key(self) -> (u8, u8, u8, u8) {
        (self.hour, self.minute, self.second, self.hundredths)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BacnetScheduleTimeValue {
    pub time: BacnetScheduleTime,
    pub value: Option<BacnetScheduleValue>,
    pub wire: BacnetScheduleWireValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BacnetScheduleDay {
    pub day_index: u8,
    pub time_values: Vec<BacnetScheduleTimeValue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetCalendarDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub weekday: u8,
}

impl BacnetCalendarDate {
    fn validate(self) -> Result<(), BacnetScheduleImportError> {
        let year_valid = (1900..=2154).contains(&self.year) || self.year == u16::MAX;
        let month_valid = (1..=14).contains(&self.month) || self.month == u8::MAX;
        let day_valid = (1..=32).contains(&self.day) || self.day == u8::MAX;
        let weekday_valid = (1..=7).contains(&self.weekday) || self.weekday == u8::MAX;
        if year_valid && month_valid && day_valid && weekday_valid {
            Ok(())
        } else {
            Err(BacnetScheduleImportError::InvalidCalendarEntry)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BacnetCalendarEntry {
    Date {
        date: BacnetCalendarDate,
    },
    DateRange {
        start: BacnetCalendarDate,
        end: BacnetCalendarDate,
    },
    WeekNDay {
        month: u8,
        week_of_month: u8,
        day_of_week: u8,
    },
}

impl BacnetCalendarEntry {
    fn validate(&self) -> Result<(), BacnetScheduleImportError> {
        match self {
            Self::Date { date } => date.validate(),
            Self::DateRange { start, end } => {
                start.validate()?;
                end.validate()
            }
            Self::WeekNDay {
                month,
                week_of_month,
                day_of_week,
            } => {
                let month_valid = (1..=14).contains(month) || *month == u8::MAX;
                let week_valid = (1..=6).contains(week_of_month) || *week_of_month == u8::MAX;
                let day_valid = (1..=7).contains(day_of_week) || *day_of_week == u8::MAX;
                if month_valid && week_valid && day_valid {
                    Ok(())
                } else {
                    Err(BacnetScheduleImportError::InvalidCalendarEntry)
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BacnetExceptionPeriod {
    CalendarEntry { entry: BacnetCalendarEntry },
    CalendarReference { object_type: u8, instance: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BacnetSpecialEvent {
    pub source_index: u16,
    pub period: BacnetExceptionPeriod,
    pub time_values: Vec<BacnetScheduleTimeValue>,
    pub priority: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BacnetScheduleCalendar {
    pub object_type: u8,
    pub instance: u32,
    pub entries: Vec<BacnetCalendarEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetScheduleDateRange {
    pub start: BacnetCalendarDate,
    pub end: BacnetCalendarDate,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BacnetScheduleImportSnapshot {
    pub device_instance: u32,
    pub object_type: u8,
    pub object_instance: u32,
    pub protocol_revision: u8,
    pub schedule_kind: BacnetScheduleKind,
    pub present_value: BacnetScheduleScalar,
    pub status_flags: Option<BacnetScheduleWireValue>,
    pub schedule_default: Option<BacnetScheduleScalar>,
    pub weekly_schedule: Vec<BacnetScheduleDay>,
    pub exception_schedule: Vec<BacnetSpecialEvent>,
    pub calendars: Vec<BacnetScheduleCalendar>,
    pub effective_period: Option<BacnetScheduleDateRange>,
    pub warnings: Vec<Value>,
    pub complete: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetScheduleImportError {
    InvalidShape,
    InvalidIdentity,
    InvalidScheduleKind,
    InvalidValueType,
    InvalidTime,
    InvalidCalendarEntry,
    InvalidCalendarReference,
    InvalidCount,
    IncompleteFlagMismatch,
}

impl BacnetScheduleImportSnapshot {
    /// Validate the untrusted C Worker response and convert it into Rust-owned
    /// engineering data. Exception events are stably ordered by BACnet priority.
    pub fn from_worker_value(value: Value) -> Result<Self, BacnetScheduleImportError> {
        let raw: RawScheduleImport =
            serde_json::from_value(value).map_err(|_| BacnetScheduleImportError::InvalidShape)?;
        let schedule_kind = BacnetScheduleKind::parse(&raw.schedule_kind)?;
        if raw.object_type != 17
            || raw.device_instance > 4_194_303
            || raw.object_instance > 4_194_302
            || !(1..=255).contains(&raw.protocol_revision)
        {
            return Err(BacnetScheduleImportError::InvalidIdentity);
        }
        if raw.complete != raw.warnings.is_empty() {
            return Err(BacnetScheduleImportError::IncompleteFlagMismatch);
        }
        if raw.exception_schedule_count as usize != raw.exception_schedule.len()
            || raw.exception_schedule.len() > 128
            || raw.weekly_schedule.len() != 7
            || raw.calendars.len() > 128
        {
            return Err(BacnetScheduleImportError::InvalidCount);
        }

        let present_value = decode_scalar(
            schedule_kind,
            raw.present_value.clone(),
            &raw.present_value.value,
        )?;
        let schedule_default = raw
            .schedule_default
            .clone()
            .map(|wire| decode_scalar(schedule_kind, wire.clone(), &wire.value))
            .transpose()?;
        if let Some(status_flags) = raw.status_flags.as_ref() {
            validate_wire_value(status_flags)?;
            if status_flags.value_type != "bit_string" {
                return Err(BacnetScheduleImportError::InvalidValueType);
            }
        }

        let mut weekly_schedule = Vec::with_capacity(7);
        let mut total_time_values = 0usize;
        for (index, day) in raw.weekly_schedule.into_iter().enumerate() {
            if day.day_index as usize != index + 1
                || day.schedule_kind != schedule_kind.name()
                || day.time_value_count as usize != day.time_values.len()
                || day.time_values.len() > 512
                || day.first_wire_value_tag.is_some_and(|tag| {
                    !matches!(
                        (schedule_kind, tag),
                        (BacnetScheduleKind::Boolean, 1)
                            | (BacnetScheduleKind::Numeric, 4)
                            | (BacnetScheduleKind::String, 7)
                            | (BacnetScheduleKind::Enum, 9)
                    )
                })
            {
                return Err(BacnetScheduleImportError::InvalidCount);
            }
            let mut time_values = decode_time_values(schedule_kind, day.time_values)?;
            total_time_values = total_time_values
                .checked_add(time_values.len())
                .ok_or(BacnetScheduleImportError::InvalidCount)?;
            if total_time_values > 512 {
                return Err(BacnetScheduleImportError::InvalidCount);
            }
            if raw.protocol_revision >= 4 {
                time_values.sort_by_key(|item| item.time.sort_key());
                time_values.dedup_by(|left, right| left.time == right.time);
            }
            weekly_schedule.push(BacnetScheduleDay {
                day_index: day.day_index,
                time_values,
            });
        }

        let mut exception_schedule = Vec::with_capacity(raw.exception_schedule.len());
        for (index, event) in raw.exception_schedule.into_iter().enumerate() {
            if event.source_index as usize != index || !(1..=16).contains(&event.priority) {
                return Err(BacnetScheduleImportError::InvalidCount);
            }
            let period = match event.period_kind.as_str() {
                "calendar_entry" => {
                    let entry: BacnetCalendarEntry = serde_json::from_value(event.period)
                        .map_err(|_| BacnetScheduleImportError::InvalidCalendarEntry)?;
                    entry.validate()?;
                    BacnetExceptionPeriod::CalendarEntry { entry }
                }
                "calendar_reference" => {
                    let reference: CalendarReferenceWire = serde_json::from_value(event.period)
                        .map_err(|_| BacnetScheduleImportError::InvalidCalendarReference)?;
                    if reference.object_type != 6 || reference.instance > 4_194_302 {
                        return Err(BacnetScheduleImportError::InvalidCalendarReference);
                    }
                    BacnetExceptionPeriod::CalendarReference {
                        object_type: reference.object_type,
                        instance: reference.instance,
                    }
                }
                _ => return Err(BacnetScheduleImportError::InvalidCalendarReference),
            };
            let time_values = decode_time_values(schedule_kind, event.time_values)?;
            total_time_values = total_time_values
                .checked_add(time_values.len())
                .ok_or(BacnetScheduleImportError::InvalidCount)?;
            if total_time_values > 512 {
                return Err(BacnetScheduleImportError::InvalidCount);
            }
            exception_schedule.push(BacnetSpecialEvent {
                source_index: event.source_index,
                period,
                time_values,
                priority: event.priority,
            });
        }
        exception_schedule.sort_by_key(|event| (event.priority, event.source_index));

        let mut calendars = Vec::with_capacity(raw.calendars.len());
        let mut calendar_instances = BTreeSet::new();
        let mut total_calendar_entries = 0usize;
        for calendar in raw.calendars {
            if calendar.object_type != 6
                || calendar.instance > 4_194_302
                || !calendar_instances.insert(calendar.instance)
                || calendar.date_list.entry_count as usize != calendar.date_list.entries.len()
            {
                return Err(BacnetScheduleImportError::InvalidCalendarReference);
            }
            total_calendar_entries = total_calendar_entries
                .checked_add(calendar.date_list.entries.len())
                .ok_or(BacnetScheduleImportError::InvalidCount)?;
            if total_calendar_entries > 1024 {
                return Err(BacnetScheduleImportError::InvalidCount);
            }
            for entry in &calendar.date_list.entries {
                entry.validate()?;
            }
            calendars.push(BacnetScheduleCalendar {
                object_type: calendar.object_type,
                instance: calendar.instance,
                entries: calendar.date_list.entries,
            });
        }

        if raw.complete {
            for event in &exception_schedule {
                if let BacnetExceptionPeriod::CalendarReference { instance, .. } = event.period {
                    if !calendar_instances.contains(&instance) {
                        return Err(BacnetScheduleImportError::InvalidCalendarReference);
                    }
                }
            }
        }

        let effective_period = raw
            .effective_period
            .map(|range| {
                range.start.validate()?;
                range.end.validate()?;
                Ok(BacnetScheduleDateRange {
                    start: range.start,
                    end: range.end,
                })
            })
            .transpose()?;

        Ok(Self {
            device_instance: raw.device_instance,
            object_type: raw.object_type,
            object_instance: raw.object_instance,
            protocol_revision: raw.protocol_revision,
            schedule_kind,
            present_value,
            status_flags: raw.status_flags,
            schedule_default,
            weekly_schedule,
            exception_schedule,
            calendars,
            effective_period,
            warnings: raw.warnings,
            complete: raw.complete,
        })
    }
}

fn decode_time_values(
    schedule_kind: BacnetScheduleKind,
    values: Vec<RawTimeValue>,
) -> Result<Vec<BacnetScheduleTimeValue>, BacnetScheduleImportError> {
    let mut result = Vec::with_capacity(values.len());
    for item in values {
        item.time.validate()?;
        let value = decode_scalar(schedule_kind, item.typed_value.clone(), &item.value)?;
        result.push(BacnetScheduleTimeValue {
            time: item.time,
            value: value.value,
            wire: value.wire,
        });
    }
    Ok(result)
}

fn decode_scalar(
    schedule_kind: BacnetScheduleKind,
    wire: BacnetScheduleWireValue,
    canonical_value: &Value,
) -> Result<BacnetScheduleScalar, BacnetScheduleImportError> {
    validate_wire_value(&wire)?;
    let value = if wire.value_type == "null" {
        if !canonical_value.is_null() || !wire.value.is_null() {
            return Err(BacnetScheduleImportError::InvalidValueType);
        }
        None
    } else {
        let canonical = match schedule_kind {
            BacnetScheduleKind::Boolean => {
                if !matches!(wire.value_type.as_str(), "boolean" | "enumerated") {
                    return Err(BacnetScheduleImportError::InvalidValueType);
                }
                if wire.value_type == "enumerated" && !matches!(wire.value.as_u64(), Some(0 | 1)) {
                    return Err(BacnetScheduleImportError::InvalidValueType);
                }
                BacnetScheduleValue::Boolean(
                    canonical_value
                        .as_bool()
                        .ok_or(BacnetScheduleImportError::InvalidValueType)?,
                )
            }
            BacnetScheduleKind::Numeric => {
                if wire.value_type != "real" {
                    return Err(BacnetScheduleImportError::InvalidValueType);
                }
                let number = canonical_value
                    .as_f64()
                    .filter(|number| number.is_finite())
                    .ok_or(BacnetScheduleImportError::InvalidValueType)?;
                BacnetScheduleValue::Numeric(number)
            }
            BacnetScheduleKind::Enum => {
                if !matches!(
                    wire.value_type.as_str(),
                    "unsigned" | "signed" | "enumerated"
                ) {
                    return Err(BacnetScheduleImportError::InvalidValueType);
                }
                let number = canonical_value
                    .as_i64()
                    .or_else(|| {
                        canonical_value
                            .as_u64()
                            .and_then(|value| i64::try_from(value).ok())
                    })
                    .ok_or(BacnetScheduleImportError::InvalidValueType)?;
                BacnetScheduleValue::Enum(number)
            }
            BacnetScheduleKind::String => {
                if wire.value_type != "character_string" {
                    return Err(BacnetScheduleImportError::InvalidValueType);
                }
                BacnetScheduleValue::String(
                    canonical_value
                        .as_str()
                        .ok_or(BacnetScheduleImportError::InvalidValueType)?
                        .to_owned(),
                )
            }
        };
        Some(canonical)
    };
    Ok(BacnetScheduleScalar { value, wire })
}

fn validate_wire_value(value: &BacnetScheduleWireValue) -> Result<(), BacnetScheduleImportError> {
    if value.raw_hex.len() > 2048
        || !value.raw_hex.len().is_multiple_of(2)
        || !value.raw_hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(BacnetScheduleImportError::InvalidValueType);
    }
    Ok(())
}

#[derive(Deserialize)]
struct RawScheduleImport {
    device_instance: u32,
    object_type: u8,
    object_instance: u32,
    protocol_revision: u8,
    schedule_kind: String,
    present_value: BacnetScheduleWireValue,
    status_flags: Option<BacnetScheduleWireValue>,
    schedule_default: Option<BacnetScheduleWireValue>,
    weekly_schedule: Vec<RawDay>,
    exception_schedule: Vec<RawEvent>,
    exception_schedule_count: u64,
    calendars: Vec<RawCalendar>,
    effective_period: Option<BacnetScheduleDateRange>,
    warnings: Vec<Value>,
    complete: bool,
}

#[derive(Deserialize)]
struct RawDay {
    day_index: u8,
    schedule_kind: String,
    time_values: Vec<RawTimeValue>,
    time_value_count: u64,
    #[serde(default)]
    first_wire_value_tag: Option<u8>,
}

#[derive(Deserialize)]
struct RawTimeValue {
    time: BacnetScheduleTime,
    value: Value,
    typed_value: BacnetScheduleWireValue,
}

#[derive(Deserialize)]
struct RawEvent {
    source_index: u16,
    period_kind: String,
    period: Value,
    time_values: Vec<RawTimeValue>,
    priority: u8,
}

#[derive(Deserialize)]
struct CalendarReferenceWire {
    object_type: u8,
    instance: u32,
}

#[derive(Deserialize)]
struct RawCalendar {
    object_type: u8,
    instance: u32,
    date_list: RawDateList,
}

#[derive(Deserialize)]
struct RawDateList {
    entries: Vec<BacnetCalendarEntry>,
    entry_count: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_date_preserves_bacnet_odd_even_last_day_and_unspecified_values() {
        let date = BacnetCalendarDate {
            year: u16::MAX,
            month: 14,
            day: 32,
            weekday: u8::MAX,
        };
        assert!(date.validate().is_ok());
    }

    #[test]
    fn week_n_day_accepts_even_month_and_last_week() {
        let entry = BacnetCalendarEntry::WeekNDay {
            month: 14,
            week_of_month: 6,
            day_of_week: 7,
        };
        assert!(entry.validate().is_ok());
    }

    #[test]
    fn calendar_entries_reject_values_outside_bacnet_special_ranges() {
        let date = BacnetCalendarDate {
            year: 2155,
            month: 15,
            day: 33,
            weekday: 8,
        };
        assert_eq!(
            date.validate(),
            Err(BacnetScheduleImportError::InvalidCalendarEntry)
        );
    }
}


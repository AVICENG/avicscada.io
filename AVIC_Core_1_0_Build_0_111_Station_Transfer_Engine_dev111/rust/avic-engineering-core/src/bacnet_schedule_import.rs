//! Native Rust model for Niagara-compatible BACnet Schedule/Calendar import.
//!
//! The C Worker decodes BACnet ASN.1 into a typed JSON envelope. This module
//! validates and normalizes that envelope into immutable engineering values;
//! it performs no protocol I/O and grants no write authority.

use crate::station_model::{
    bacnet_device_instance_from_address, validate_station_document, validate_station_write,
    StationCalendar, StationDomainDocument, StationSchedule, StationScheduleKind,
    StationWritePrecondition,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_CALENDAR_ENTRIES: usize = 512;
pub const BACNET_WILDCARD: u8 = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDate {
    pub year: u8,
    pub month: u8,
    pub day: u8,
    pub weekday: u8,
}

impl BacnetDate {
    /// BACnetDate permits wildcard and pattern values in addition to
    /// Gregorian values: month 13/14, day 32/33/34, weekday 1..=7.
    pub fn is_valid(&self) -> bool {
        (self.year <= 254 || self.year == BACNET_WILDCARD)
            && (matches!(self.month, 1..=14) || self.month == BACNET_WILDCARD)
            && (matches!(self.day, 1..=34) || self.day == BACNET_WILDCARD)
            && (matches!(self.weekday, 1..=7) || self.weekday == BACNET_WILDCARD)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BacnetCalendarEntry {
    Date(BacnetDate),
    DateRange {
        start: BacnetDate,
        end: BacnetDate,
    },
    WeekNDay {
        month: u8,
        week_of_month: u8,
        day_of_week: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalendarEntryError {
    WrongEnvelope,
    MissingValue,
    UnknownChoice,
    InvalidDate,
    InvalidWeekNDay,
    InvalidScheduleValue,
    TooManyEntries,
    InvalidCalendarIdentity,
    DuplicateCalendarIdentity,
    CandidateNotMatchable,
}

impl BacnetCalendarEntry {
    /// Decode the exact value_codec.c representation:
    /// { value_type: "calendar_entry", value: { kind, value } }.
    /// The Niagara choices are Date, DateRange, and WeekNDay only.
    pub fn from_worker_typed_value(value: &Value) -> Result<Self, CalendarEntryError> {
        if value.get("value_type").and_then(Value::as_str) != Some("calendar_entry") {
            return Err(CalendarEntryError::WrongEnvelope);
        }
        let choice = value.get("value").ok_or(CalendarEntryError::MissingValue)?;
        let kind = choice
            .get("kind")
            .and_then(Value::as_str)
            .ok_or(CalendarEntryError::UnknownChoice)?;
        let payload = choice
            .get("value")
            .ok_or(CalendarEntryError::MissingValue)?;
        let date = |value: &Value| -> Result<BacnetDate, CalendarEntryError> {
            let parsed: BacnetDate = serde_json::from_value(value.clone())
                .map_err(|_| CalendarEntryError::InvalidDate)?;
            if parsed.is_valid() {
                Ok(parsed)
            } else {
                Err(CalendarEntryError::InvalidDate)
            }
        };
        match kind {
            "date" => Ok(Self::Date(date(payload)?)),
            "date_range" => {
                let start = date(
                    payload
                        .get("start")
                        .ok_or(CalendarEntryError::MissingValue)?,
                )?;
                let end = date(payload.get("end").ok_or(CalendarEntryError::MissingValue)?)?;
                Ok(Self::DateRange { start, end })
            }
            "week_n_day" => {
                let month = payload
                    .get("month")
                    .and_then(Value::as_u64)
                    .and_then(|v| u8::try_from(v).ok())
                    .ok_or(CalendarEntryError::InvalidWeekNDay)?;
                let week_of_month = payload
                    .get("week_of_month")
                    .and_then(Value::as_u64)
                    .and_then(|v| u8::try_from(v).ok())
                    .ok_or(CalendarEntryError::InvalidWeekNDay)?;
                let day_of_week = payload
                    .get("day_of_week")
                    .and_then(Value::as_u64)
                    .and_then(|v| u8::try_from(v).ok())
                    .ok_or(CalendarEntryError::InvalidWeekNDay)?;
                if !(matches!(month, 1..=14) || month == BACNET_WILDCARD)
                    || !(matches!(week_of_month, 1..=6) || week_of_month == BACNET_WILDCARD)
                    || !(matches!(day_of_week, 1..=7) || day_of_week == BACNET_WILDCARD)
                {
                    return Err(CalendarEntryError::InvalidWeekNDay);
                }
                Ok(Self::WeekNDay {
                    month,
                    week_of_month,
                    day_of_week,
                })
            }
            _ => Err(CalendarEntryError::UnknownChoice),
        }
    }

    pub fn is_valid(&self) -> bool {
        match self {
            Self::Date(date) => date.is_valid(),
            Self::DateRange { start, end } => start.is_valid() && end.is_valid(),
            Self::WeekNDay {
                month,
                week_of_month,
                day_of_week,
            } => {
                (matches!(*month, 1..=14) || *month == BACNET_WILDCARD)
                    && (matches!(*week_of_month, 1..=6) || *week_of_month == BACNET_WILDCARD)
                    && (matches!(*day_of_week, 1..=7) || *day_of_week == BACNET_WILDCARD)
            }
        }
    }

    /// Convert to the C Worker codec's canonical payload for later
    /// serialization. Actual BACnet writes remain gated by the Supervisor.
    pub fn to_worker_value(&self) -> Value {
        match self {
            Self::Date(date) => serde_json::json!({
                "kind": "date",
                "value": date
            }),
            Self::DateRange { start, end } => serde_json::json!({
                "kind": "date_range",
                "value": { "start": start, "end": end }
            }),
            Self::WeekNDay {
                month,
                week_of_month,
                day_of_week,
            } => serde_json::json!({
                "kind": "week_n_day",
                "value": {
                    "month": month,
                    "week_of_month": week_of_month,
                    "day_of_week": day_of_week
                }
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "value_type", content = "value", rename_all = "snake_case")]
pub enum BacnetSchedulePrimitiveValue {
    Null,
    Boolean(bool),
    Unsigned(u64),
    Signed(i64),
    Real(String),
    Double(String),
    Enumerated(u32),
    CharacterString(String),
}

impl BacnetSchedulePrimitiveValue {
    pub fn from_worker_value(value: &Value) -> Result<Self, CalendarEntryError> {
        let kind = value
            .get("value_type")
            .and_then(Value::as_str)
            .ok_or(CalendarEntryError::WrongEnvelope)?;
        let raw = value.get("value").ok_or(CalendarEntryError::MissingValue)?;
        match kind {
            "null" if raw.is_null() => Ok(Self::Null),
            "boolean" => raw
                .as_bool()
                .map(Self::Boolean)
                .ok_or(CalendarEntryError::WrongEnvelope),
            "unsigned" => raw
                .as_u64()
                .map(Self::Unsigned)
                .ok_or(CalendarEntryError::WrongEnvelope),
            "signed" => raw
                .as_i64()
                .map(Self::Signed)
                .ok_or(CalendarEntryError::WrongEnvelope),
            "real" | "double" => {
                let number = raw
                    .as_f64()
                    .filter(|number| number.is_finite())
                    .ok_or(CalendarEntryError::WrongEnvelope)?;
                let text = number.to_string();
                if kind == "real" {
                    Ok(Self::Real(text))
                } else {
                    Ok(Self::Double(text))
                }
            }
            "enumerated" => raw
                .as_u64()
                .and_then(|number| u32::try_from(number).ok())
                .map(Self::Enumerated)
                .ok_or(CalendarEntryError::WrongEnvelope),
            "character_string" => raw
                .as_str()
                .map(|value| Self::CharacterString(value.to_owned()))
                .ok_or(CalendarEntryError::WrongEnvelope),
            _ => Err(CalendarEntryError::WrongEnvelope),
        }
    }

    pub fn is_valid(&self) -> bool {
        match self {
            Self::Real(value) | Self::Double(value) => {
                value.parse::<f64>().is_ok_and(f64::is_finite)
            }
            _ => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleTime {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub hundredths: u8,
}

impl BacnetScheduleTime {
    pub fn is_valid(&self) -> bool {
        self.hour <= 23 && self.minute <= 59 && self.second <= 59 && self.hundredths <= 99
    }

    fn key(&self) -> u32 {
        (((u32::from(self.hour) * 60 + u32::from(self.minute)) * 60 + u32::from(self.second)) * 100)
            + u32::from(self.hundredths)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleTimeValue {
    pub time: BacnetScheduleTime,
    pub value: BacnetSchedulePrimitiveValue,
}

impl BacnetScheduleTimeValue {
    fn from_worker_value(value: &Value) -> Result<Self, CalendarEntryError> {
        let time: BacnetScheduleTime = serde_json::from_value(
            value
                .get("time")
                .cloned()
                .ok_or(CalendarEntryError::MissingValue)?,
        )
        .map_err(|_| CalendarEntryError::InvalidScheduleValue)?;
        let primitive = BacnetSchedulePrimitiveValue::from_worker_value(
            value.get("value").ok_or(CalendarEntryError::MissingValue)?,
        )?;
        let parsed = Self {
            time,
            value: primitive,
        };
        if !parsed.is_valid() {
            return Err(CalendarEntryError::InvalidScheduleValue);
        }
        Ok(parsed)
    }

    pub fn is_valid(&self) -> bool {
        self.time.is_valid() && self.value.is_valid()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetWeeklySchedule {
    /// BACnet Weekly_Schedule order: Monday through Sunday, exactly seven days.
    pub days: Vec<Vec<BacnetScheduleTimeValue>>,
}

impl BacnetWeeklySchedule {
    pub fn from_worker_typed_value(value: &Value) -> Result<Self, CalendarEntryError> {
        if value.get("value_type").and_then(Value::as_str) != Some("weekly_schedule") {
            return Err(CalendarEntryError::WrongEnvelope);
        }
        let days = value
            .get("value")
            .and_then(Value::as_array)
            .ok_or(CalendarEntryError::MissingValue)?;
        if days.len() != 7 {
            return Err(CalendarEntryError::InvalidScheduleValue);
        }
        let mut parsed_days = Vec::with_capacity(7);
        for day in days {
            let values = day
                .as_array()
                .ok_or(CalendarEntryError::InvalidScheduleValue)?;
            if values.len() > 64 {
                return Err(CalendarEntryError::TooManyEntries);
            }
            let mut parsed = Vec::with_capacity(values.len());
            for value in values {
                parsed.push(BacnetScheduleTimeValue::from_worker_value(value)?);
            }
            if parsed
                .windows(2)
                .any(|pair| pair[0].time.key() >= pair[1].time.key())
            {
                return Err(CalendarEntryError::InvalidScheduleValue);
            }
            parsed_days.push(parsed);
        }
        Ok(Self { days: parsed_days })
    }

    pub fn is_valid(&self) -> bool {
        self.days.len() == 7
            && self.days.iter().all(|day| {
                day.len() <= 64
                    && day.iter().all(BacnetScheduleTimeValue::is_valid)
                    && !day
                        .windows(2)
                        .any(|pair| pair[0].time.key() >= pair[1].time.key())
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BacnetExceptionPeriod {
    CalendarEntry(BacnetCalendarEntry),
    CalendarReference { object_type: u32, instance: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetSpecialEvent {
    pub period: BacnetExceptionPeriod,
    pub time_values: Vec<BacnetScheduleTimeValue>,
    pub priority: u8,
}

impl BacnetSpecialEvent {
    pub fn from_worker_typed_value(value: &Value) -> Result<Self, CalendarEntryError> {
        if value.get("value_type").and_then(Value::as_str) != Some("special_event") {
            return Err(CalendarEntryError::WrongEnvelope);
        }
        let body = value.get("value").ok_or(CalendarEntryError::MissingValue)?;
        let period = body.get("period").ok_or(CalendarEntryError::MissingValue)?;
        let kind = period
            .get("kind")
            .and_then(Value::as_str)
            .ok_or(CalendarEntryError::UnknownChoice)?;
        let period_value = period
            .get("value")
            .ok_or(CalendarEntryError::MissingValue)?;
        let period = match kind {
            "calendar_reference" => {
                let object_type = period_value
                    .get("object_type")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or(CalendarEntryError::InvalidScheduleValue)?;
                let instance = period_value
                    .get("instance")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or(CalendarEntryError::InvalidScheduleValue)?;
                if object_type != 6 || instance > 4_194_302 {
                    return Err(CalendarEntryError::InvalidScheduleValue);
                }
                BacnetExceptionPeriod::CalendarReference {
                    object_type,
                    instance,
                }
            }
            "date" | "date_range" | "week_n_day" => {
                let envelope = serde_json::json!({
                    "value_type": "calendar_entry",
                    "value": { "kind": kind, "value": period_value }
                });
                BacnetExceptionPeriod::CalendarEntry(BacnetCalendarEntry::from_worker_typed_value(
                    &envelope,
                )?)
            }
            _ => return Err(CalendarEntryError::UnknownChoice),
        };
        let rows = body
            .get("time_values")
            .and_then(Value::as_array)
            .ok_or(CalendarEntryError::MissingValue)?;
        if rows.len() > 64 {
            return Err(CalendarEntryError::TooManyEntries);
        }
        let mut time_values = Vec::with_capacity(rows.len());
        for row in rows {
            time_values.push(BacnetScheduleTimeValue::from_worker_value(row)?);
        }
        let priority = body
            .get("priority")
            .and_then(Value::as_u64)
            .and_then(|v| u8::try_from(v).ok())
            .ok_or(CalendarEntryError::InvalidScheduleValue)?;
        let event = Self {
            period,
            time_values,
            priority,
        };
        if !event.is_valid() {
            return Err(CalendarEntryError::InvalidScheduleValue);
        }
        Ok(event)
    }

    pub fn is_valid(&self) -> bool {
        let period_valid = match &self.period {
            BacnetExceptionPeriod::CalendarEntry(entry) => entry.is_valid(),
            BacnetExceptionPeriod::CalendarReference {
                object_type,
                instance,
            } => *object_type == 6 && *instance <= 4_194_302,
        };
        period_valid
            && (1..=16).contains(&self.priority)
            && self.time_values.len() <= 64
            && self
                .time_values
                .iter()
                .all(BacnetScheduleTimeValue::is_valid)
            && !self
                .time_values
                .windows(2)
                .any(|pair| pair[0].time.key() >= pair[1].time.key())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetScheduleDetailsAccumulator {
    binding: BacnetScheduleImportBinding,
    id: String,
    component_kind: BacnetScheduleComponentKind,
    name: String,
    description: Option<String>,
    weekly_schedule: Option<BacnetWeeklySchedule>,
    exception_count: Option<usize>,
    next_offset: usize,
    exception_events: Vec<BacnetSpecialEvent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetScheduleComponentKind {
    BooleanSchedule,
    NumericSchedule,
    EnumSchedule,
    StringSchedule,
    Calendar,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleImportBinding {
    pub device_instance: u32,
    pub object_type: u32,
    pub object_instance: u32,
}

impl BacnetScheduleImportBinding {
    pub fn is_valid(&self) -> bool {
        self.device_instance <= 4_194_302
            && matches!(self.object_type, 6 | 17)
            && self.object_instance <= 4_194_302
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCalendarImportCandidate {
    pub binding: BacnetScheduleImportBinding,
    pub object_name: String,
    pub description: Option<String>,
    pub entries: Vec<BacnetCalendarEntry>,
}

impl BacnetCalendarImportCandidate {
    pub fn validate(&self) -> Result<(), CalendarEntryError> {
        if !self.binding.is_valid() || self.binding.object_type != 6 {
            return Err(CalendarEntryError::InvalidCalendarIdentity);
        }
        if self.object_name.trim().is_empty() || self.object_name.len() > 256 {
            return Err(CalendarEntryError::InvalidCalendarIdentity);
        }
        if self.entries.len() > MAX_CALENDAR_ENTRIES {
            return Err(CalendarEntryError::TooManyEntries);
        }
        if self
            .description
            .as_ref()
            .is_some_and(|value| value.len() > 4096)
            || self.entries.iter().any(|entry| !entry.is_valid())
        {
            return Err(CalendarEntryError::InvalidCalendarIdentity);
        }
        Ok(())
    }
}

pub fn schedule_value_matches_component(
    component_kind: BacnetScheduleComponentKind,
    value: &BacnetSchedulePrimitiveValue,
) -> bool {
    match value {
        BacnetSchedulePrimitiveValue::Null => true,
        BacnetSchedulePrimitiveValue::Boolean(_) => {
            component_kind == BacnetScheduleComponentKind::BooleanSchedule
        }
        BacnetSchedulePrimitiveValue::Real(_) | BacnetSchedulePrimitiveValue::Double(_) => {
            component_kind == BacnetScheduleComponentKind::NumericSchedule
        }
        BacnetSchedulePrimitiveValue::Unsigned(_)
        | BacnetSchedulePrimitiveValue::Signed(_)
        | BacnetSchedulePrimitiveValue::Enumerated(_) => {
            component_kind == BacnetScheduleComponentKind::EnumSchedule
        }
        BacnetSchedulePrimitiveValue::CharacterString(_) => {
            component_kind == BacnetScheduleComponentKind::StringSchedule
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleImportRecord {
    pub id: String,
    pub binding: BacnetScheduleImportBinding,
    pub component_kind: BacnetScheduleComponentKind,
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub calendar_entries: Vec<BacnetCalendarEntry>,
    #[serde(default)]
    pub weekly_schedule: Option<BacnetWeeklySchedule>,
    #[serde(default)]
    pub exception_schedule_count: u32,
    #[serde(default)]
    pub exception_events: Vec<BacnetSpecialEvent>,
}

impl BacnetScheduleDetailsAccumulator {
    pub fn new(
        binding: BacnetScheduleImportBinding,
        id: String,
        component_kind: BacnetScheduleComponentKind,
        name: String,
        description: Option<String>,
    ) -> Result<Self, CalendarEntryError> {
        if !binding.is_valid()
            || binding.object_type != 17
            || id.trim().is_empty()
            || id.len() > 128
            || name.trim().is_empty()
            || name.len() > 256
            || description.as_ref().is_some_and(|value| value.len() > 4096)
            || component_kind == BacnetScheduleComponentKind::Calendar
        {
            return Err(CalendarEntryError::InvalidCalendarIdentity);
        }
        Ok(Self {
            binding,
            id,
            component_kind,
            name,
            description,
            weekly_schedule: None,
            exception_count: None,
            next_offset: 0,
            exception_events: Vec::new(),
        })
    }

    /// Consume one exact C Worker read_schedule_details response page.
    /// Weekly_Schedule is repeated on each page; it must remain identical.
    pub fn push_worker_page(&mut self, payload: &Value) -> Result<bool, CalendarEntryError> {
        if payload.get("device_instance").and_then(Value::as_u64)
            != Some(u64::from(self.binding.device_instance))
            || payload.get("object_instance").and_then(Value::as_u64)
                != Some(u64::from(self.binding.object_instance))
        {
            return Err(CalendarEntryError::InvalidCalendarIdentity);
        }
        let weekly = payload
            .get("weekly_schedule")
            .ok_or(CalendarEntryError::MissingValue)?;
        if weekly.get("property_id").and_then(Value::as_u64) != Some(123)
            || weekly.get("status").and_then(Value::as_str) != Some("success")
        {
            return Err(CalendarEntryError::MissingValue);
        }
        let parsed_weekly = BacnetWeeklySchedule::from_worker_typed_value(
            weekly
                .get("typed_value")
                .ok_or(CalendarEntryError::MissingValue)?,
        )?;
        if self
            .weekly_schedule
            .as_ref()
            .is_some_and(|existing| existing != &parsed_weekly)
        {
            return Err(CalendarEntryError::InvalidScheduleValue);
        }

        let count = payload
            .get("exception_count")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .filter(|value| *value <= MAX_CALENDAR_ENTRIES)
            .ok_or(CalendarEntryError::TooManyEntries)?;
        let offset = payload
            .get("exception_offset")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or(CalendarEntryError::InvalidCalendarIdentity)?;
        let next = payload
            .get("exception_next_offset")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or(CalendarEntryError::InvalidCalendarIdentity)?;
        let complete = payload
            .get("exception_complete")
            .and_then(Value::as_bool)
            .ok_or(CalendarEntryError::InvalidCalendarIdentity)?;
        let rows = payload
            .get("exception_events")
            .and_then(Value::as_array)
            .ok_or(CalendarEntryError::MissingValue)?;
        if self.exception_count.is_some_and(|known| known != count)
            || offset != self.next_offset
            || rows.len() > 16
            || next != offset.saturating_add(rows.len())
            || next > count
            || complete != (next >= count)
        {
            return Err(CalendarEntryError::InvalidCalendarIdentity);
        }
        for (index, row) in rows.iter().enumerate() {
            if row.get("array_index").and_then(Value::as_u64) != Some((offset + index + 1) as u64) {
                return Err(CalendarEntryError::InvalidCalendarIdentity);
            }
            if row.get("status").and_then(Value::as_str) != Some("success") {
                return Err(CalendarEntryError::MissingValue);
            }
            let event = BacnetSpecialEvent::from_worker_typed_value(
                row.get("typed_value")
                    .ok_or(CalendarEntryError::MissingValue)?,
            )?;
            self.exception_events.push(event);
        }
        self.weekly_schedule = Some(parsed_weekly);
        self.exception_count = Some(count);
        self.next_offset = next;
        Ok(complete)
    }

    pub fn finish(self) -> Result<BacnetScheduleImportRecord, CalendarEntryError> {
        let count = self
            .exception_count
            .ok_or(CalendarEntryError::MissingValue)?;
        if count != self.exception_events.len() || self.next_offset != count {
            return Err(CalendarEntryError::MissingValue);
        }
        let record = BacnetScheduleImportRecord {
            id: self.id,
            binding: self.binding,
            component_kind: self.component_kind,
            name: self.name,
            description: self.description,
            calendar_entries: Vec::new(),
            weekly_schedule: self.weekly_schedule,
            exception_schedule_count: count as u32,
            exception_events: self.exception_events,
        };
        record.validate()?;
        Ok(record)
    }
}

impl BacnetScheduleImportRecord {
    pub fn validate(&self) -> Result<(), CalendarEntryError> {
        if self.id.trim().is_empty()
            || self.id.len() > 128
            || self.name.trim().is_empty()
            || self.name.len() > 256
            || !self.binding.is_valid()
        {
            return Err(CalendarEntryError::InvalidCalendarIdentity);
        }
        match (self.binding.object_type, self.component_kind) {
            (6, BacnetScheduleComponentKind::Calendar) => {
                if self.calendar_entries.len() > MAX_CALENDAR_ENTRIES {
                    return Err(CalendarEntryError::TooManyEntries);
                }
            }
            (17, BacnetScheduleComponentKind::BooleanSchedule)
            | (17, BacnetScheduleComponentKind::NumericSchedule)
            | (17, BacnetScheduleComponentKind::EnumSchedule)
            | (17, BacnetScheduleComponentKind::StringSchedule) => {
                if !self.calendar_entries.is_empty()
                    || self
                        .weekly_schedule
                        .as_ref()
                        .is_none_or(|week| !week.is_valid())
                    || self.exception_schedule_count as usize != self.exception_events.len()
                    || self.exception_events.iter().any(|event| !event.is_valid())
                    || self.weekly_schedule.as_ref().is_some_and(|week| {
                        week.days.iter().flatten().any(|item| {
                            !schedule_value_matches_component(self.component_kind, &item.value)
                        })
                    })
                    || self.exception_events.iter().any(|event| {
                        event.time_values.iter().any(|item| {
                            !schedule_value_matches_component(self.component_kind, &item.value)
                        })
                    })
                {
                    return Err(CalendarEntryError::InvalidScheduleValue);
                }
            }
            (17, BacnetScheduleComponentKind::Calendar) | (6, _) => {
                return Err(CalendarEntryError::CandidateNotMatchable)
            }
            _ => return Err(CalendarEntryError::CandidateNotMatchable),
        }
        Ok(())
    }
}

/// Niagara BBacnetScheduleImportManager$Learn.isExisting(): an existing
/// extension matches by BACnet ObjectIdentifier, not display name.
pub fn schedule_import_is_existing(
    candidate: &BacnetScheduleImportBinding,
    existing: &[BacnetScheduleImportBinding],
) -> bool {
    existing.iter().any(|item| item == candidate)
}

/// Niagara isMatchable(): the target component must have the discovered
/// Schedule/Calendar component type. Calendar is not interchangeable with
/// a Boolean/Numeric/Enum/String Schedule.
pub fn schedule_import_is_matchable(
    object_type: u32,
    component_kind: BacnetScheduleComponentKind,
) -> bool {
    matches!(
        (object_type, component_kind),
        (6, BacnetScheduleComponentKind::Calendar)
            | (17, BacnetScheduleComponentKind::BooleanSchedule)
            | (17, BacnetScheduleComponentKind::NumericSchedule)
            | (17, BacnetScheduleComponentKind::EnumSchedule)
            | (17, BacnetScheduleComponentKind::StringSchedule)
    )
}

/// Niagara Learn row names are SlotPath-escaped after replacing slash with
/// dot. Keep this deterministic and independent of a UI renderer.
pub fn schedule_import_row_name(object_name: &str, _object_instance: u32) -> String {
    let source = object_name.replace('/', ".");
    let mut escaped = String::with_capacity(source.len());
    for (index, unit) in source.encode_utf16().enumerate() {
        let is_letter = (b'a' as u16..=b'z' as u16).contains(&unit)
            || (b'A' as u16..=b'Z' as u16).contains(&unit);
        let is_digit = (b'0' as u16..=b'9' as u16).contains(&unit);
        if (index == 0 && is_letter)
            || (index > 0 && (is_letter || is_digit || unit == b'_' as u16))
        {
            escaped.push(char::from_u32(u32::from(unit)).expect("ASCII slot character"));
        } else if unit < 16 {
            escaped.push_str(&format!("$0{:x}", unit));
        } else if unit < 256 {
            escaped.push_str(&format!("${:02x}", unit));
        } else if unit < 4096 {
            escaped.push_str(&format!("$u0{:03x}", unit));
        } else {
            escaped.push_str(&format!("$u{:04x}", unit));
        }
    }
    escaped
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetCalendarImportAccumulator {
    binding: BacnetScheduleImportBinding,
    object_name: String,
    description: Option<String>,
    entry_count: Option<usize>,
    next_offset: usize,
    entries: Vec<BacnetCalendarEntry>,
}

impl BacnetCalendarImportAccumulator {
    pub fn new(
        binding: BacnetScheduleImportBinding,
        object_name: String,
        description: Option<String>,
    ) -> Result<Self, CalendarEntryError> {
        if !binding.is_valid()
            || binding.object_type != 6
            || object_name.trim().is_empty()
            || object_name.len() > 256
            || description.as_ref().is_some_and(|value| value.len() > 4096)
        {
            return Err(CalendarEntryError::InvalidCalendarIdentity);
        }
        Ok(Self {
            binding,
            object_name,
            description,
            entry_count: None,
            next_offset: 0,
            entries: Vec::new(),
        })
    }

    /// Append one Host-validated Calendar Date_List page. Pages must be
    /// contiguous and in BACnet array order (index zero is the count).
    pub fn push_worker_page(&mut self, payload: &Value) -> Result<bool, CalendarEntryError> {
        if payload.get("device_instance").and_then(Value::as_u64)
            != Some(u64::from(self.binding.device_instance))
            || payload.get("object_instance").and_then(Value::as_u64)
                != Some(u64::from(self.binding.object_instance))
        {
            return Err(CalendarEntryError::InvalidCalendarIdentity);
        }
        let count = payload
            .get("entry_count")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .filter(|value| *value <= MAX_CALENDAR_ENTRIES)
            .ok_or(CalendarEntryError::TooManyEntries)?;
        let offset = payload
            .get("entry_offset")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or(CalendarEntryError::InvalidCalendarIdentity)?;
        let next = payload
            .get("entry_next_offset")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or(CalendarEntryError::InvalidCalendarIdentity)?;
        let complete = payload
            .get("entry_complete")
            .and_then(Value::as_bool)
            .ok_or(CalendarEntryError::InvalidCalendarIdentity)?;
        let rows = payload
            .get("entries")
            .and_then(Value::as_array)
            .ok_or(CalendarEntryError::MissingValue)?;
        if self.entry_count.is_some_and(|known| known != count)
            || offset != self.next_offset
            || rows.len() > 16
            || next != offset.saturating_add(rows.len())
            || next > count
            || complete != (next >= count)
        {
            return Err(CalendarEntryError::InvalidCalendarIdentity);
        }
        for (index, row) in rows.iter().enumerate() {
            if row.get("array_index").and_then(Value::as_u64) != Some((offset + index + 1) as u64) {
                return Err(CalendarEntryError::InvalidCalendarIdentity);
            }
            if row.get("status").and_then(Value::as_str) != Some("success") {
                return Err(CalendarEntryError::MissingValue);
            }
            let typed_value = row
                .get("typed_value")
                .ok_or(CalendarEntryError::MissingValue)?;
            self.entries
                .push(BacnetCalendarEntry::from_worker_typed_value(typed_value)?);
        }
        self.entry_count = Some(count);
        self.next_offset = next;
        Ok(complete)
    }

    pub fn finish(self) -> Result<BacnetCalendarImportCandidate, CalendarEntryError> {
        if self.entry_count != Some(self.entries.len()) || self.next_offset != self.entries.len() {
            return Err(CalendarEntryError::MissingValue);
        }
        let candidate = BacnetCalendarImportCandidate {
            binding: self.binding,
            object_name: self.object_name,
            description: self.description,
            entries: self.entries,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchedulePromotionError {
    InvalidCandidate(CalendarEntryError),
    StationNotFound,
    DeviceNotFound,
    AlreadyImported,
    RevisionConflict,
    InvalidStation(String),
}

fn promotion_precondition(
    document: &StationDomainDocument,
    station_id: &str,
    expected_document_revision: u64,
    expected_station_revision: u64,
) -> StationWritePrecondition {
    StationWritePrecondition {
        project_id: document.project_id.clone(),
        application_id: document.application_id.clone(),
        station_id: station_id.to_owned(),
        expected_application_revision: document.application_revision,
        expected_document_revision,
        expected_station_revision,
    }
}

fn station_has_bacnet_device(
    document: &StationDomainDocument,
    station_id: &str,
    device_instance: u32,
) -> bool {
    document
        .stations
        .iter()
        .filter(|station| station.id == station_id)
        .flat_map(|station| station.networks.iter())
        .flat_map(|network| network.drivers.iter())
        .filter(|driver| {
            document.driver_catalog.iter().any(|manifest| {
                manifest.id == driver.manifest_id
                    && manifest.version == driver.manifest_version
                    && manifest.protocol.0 == "bacnet"
            })
        })
        .flat_map(|driver| driver.devices.iter())
        .any(|device| {
            bacnet_device_instance_from_address(&device.protocol_address) == Some(device_instance)
        })
}

/// Build a revision-fenced canonical Station mutation. The caller commits the
/// returned document through DurableProjectStore::save_station_domain; no
/// Worker or UI path can write the Station resource directly.
pub fn promote_schedule_import_batch(
    current: &StationDomainDocument,
    station_id: &str,
    calendars: &[BacnetCalendarImportCandidate],
    schedules: &[BacnetScheduleImportRecord],
    expected_document_revision: u64,
    expected_station_revision: u64,
) -> Result<StationDomainDocument, SchedulePromotionError> {
    if calendars.is_empty() && schedules.is_empty() {
        return Err(SchedulePromotionError::AlreadyImported);
    }
    validate_station_document(current)
        .map_err(|error| SchedulePromotionError::InvalidStation(format!("{error:?}")))?;
    if current.revision != expected_document_revision {
        return Err(SchedulePromotionError::RevisionConflict);
    }
    let mut proposed = current.clone();
    let station = proposed
        .stations
        .iter_mut()
        .find(|item| item.id == station_id)
        .ok_or(SchedulePromotionError::StationNotFound)?;
    if station.revision != expected_station_revision {
        return Err(SchedulePromotionError::RevisionConflict);
    }

    let mut identities = std::collections::BTreeSet::new();
    for item in &station.calendars {
        identities.insert((item.device_instance, 6, item.object_instance));
    }
    for item in &station.schedules {
        identities.insert((item.device_instance, 17, item.object_instance));
    }

    for candidate in calendars {
        candidate
            .validate()
            .map_err(SchedulePromotionError::InvalidCandidate)?;
        if !station_has_bacnet_device(current, station_id, candidate.binding.device_instance) {
            return Err(SchedulePromotionError::DeviceNotFound);
        }
        let identity = (
            candidate.binding.device_instance,
            6,
            candidate.binding.object_instance,
        );
        if !identities.insert(identity) {
            return Err(SchedulePromotionError::AlreadyImported);
        }
        let id = format!(
            "bacnet-calendar-{}-{}",
            candidate.binding.device_instance, candidate.binding.object_instance
        );
        if station.calendars.iter().any(|item| item.id == id)
            || station.schedules.iter().any(|item| item.id == id)
            || station.points.iter().any(|item| item.id == id)
        {
            return Err(SchedulePromotionError::AlreadyImported);
        }
        station.calendars.push(StationCalendar {
            id,
            name: schedule_import_row_name(
                &candidate.object_name,
                candidate.binding.object_instance,
            ),
            revision: 1,
            device_instance: candidate.binding.device_instance,
            object_instance: candidate.binding.object_instance,
            description: candidate.description.clone(),
            entries: candidate.entries.clone(),
        });
    }

    for candidate in schedules {
        candidate
            .validate()
            .map_err(SchedulePromotionError::InvalidCandidate)?;
        if !station_has_bacnet_device(current, station_id, candidate.binding.device_instance) {
            return Err(SchedulePromotionError::DeviceNotFound);
        }
        let identity = (
            candidate.binding.device_instance,
            17,
            candidate.binding.object_instance,
        );
        if !identities.insert(identity) {
            return Err(SchedulePromotionError::AlreadyImported);
        }
        let kind = match candidate.component_kind {
            BacnetScheduleComponentKind::BooleanSchedule => StationScheduleKind::Boolean,
            BacnetScheduleComponentKind::NumericSchedule => StationScheduleKind::Numeric,
            BacnetScheduleComponentKind::EnumSchedule => StationScheduleKind::Enumerated,
            BacnetScheduleComponentKind::StringSchedule => StationScheduleKind::String,
            BacnetScheduleComponentKind::Calendar => {
                return Err(SchedulePromotionError::InvalidCandidate(
                    CalendarEntryError::CandidateNotMatchable,
                ));
            }
        };
        let id = format!(
            "bacnet-schedule-{}-{}",
            candidate.binding.device_instance, candidate.binding.object_instance
        );
        if station.schedules.iter().any(|item| item.id == id)
            || station.calendars.iter().any(|item| item.id == id)
            || station.points.iter().any(|item| item.id == id)
        {
            return Err(SchedulePromotionError::AlreadyImported);
        }
        station.schedules.push(StationSchedule {
            id,
            name: schedule_import_row_name(&candidate.name, candidate.binding.object_instance),
            revision: 1,
            device_instance: candidate.binding.device_instance,
            object_instance: candidate.binding.object_instance,
            kind,
            data_type: None,
            description: candidate.description.clone(),
            weekly_schedule: candidate.weekly_schedule.clone().ok_or(
                SchedulePromotionError::InvalidCandidate(CalendarEntryError::MissingValue),
            )?,
            exception_schedule_count: candidate.exception_schedule_count,
            exception_events: candidate.exception_events.clone(),
        });
    }

    station.revision = station
        .revision
        .checked_add(1)
        .ok_or(SchedulePromotionError::RevisionConflict)?;
    proposed.revision = proposed
        .revision
        .checked_add(1)
        .ok_or(SchedulePromotionError::RevisionConflict)?;
    let precondition = promotion_precondition(
        current,
        station_id,
        expected_document_revision,
        expected_station_revision,
    );
    validate_station_write(current, &proposed, station_id, &precondition)
        .map_err(|error| SchedulePromotionError::InvalidStation(format!("{error:?}")))?;
    validate_station_document(&proposed)
        .map_err(|error| SchedulePromotionError::InvalidStation(format!("{error:?}")))?;
    Ok(proposed)
}

pub fn promote_calendar_into_station(
    current: &StationDomainDocument,
    station_id: &str,
    candidate: &BacnetCalendarImportCandidate,
    expected_document_revision: u64,
    expected_station_revision: u64,
) -> Result<StationDomainDocument, SchedulePromotionError> {
    promote_schedule_import_batch(
        current,
        station_id,
        std::slice::from_ref(candidate),
        &[],
        expected_document_revision,
        expected_station_revision,
    )
}

pub fn promote_schedule_into_station(
    current: &StationDomainDocument,
    station_id: &str,
    candidate: &BacnetScheduleImportRecord,
    expected_document_revision: u64,
    expected_station_revision: u64,
) -> Result<StationDomainDocument, SchedulePromotionError> {
    promote_schedule_import_batch(
        current,
        station_id,
        &[],
        std::slice::from_ref(candidate),
        expected_document_revision,
        expected_station_revision,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: u8, month: u8, day: u8, weekday: u8) -> BacnetDate {
        BacnetDate {
            year,
            month,
            day,
            weekday,
        }
    }

    fn empty_weekly_schedule() -> BacnetWeeklySchedule {
        BacnetWeeklySchedule {
            days: vec![Vec::new(); 7],
        }
    }

    fn worker_weekly_schedule() -> Value {
        serde_json::json!({
            "value_type": "weekly_schedule",
            "value": [[], [], [], [], [], [], []]
        })
    }

    fn worker_special_event() -> Value {
        serde_json::json!({
            "value_type": "special_event",
            "value": {
                "period": {
                    "kind": "date",
                    "value": {"year":126,"month":12,"day":25,"weekday":5}
                },
                "time_values": [{
                    "time":{"hour":8,"minute":0,"second":0,"hundredths":0},
                    "value":{"value_type":"boolean","value":true}
                }],
                "priority": 5
            }
        })
    }

    fn station_document() -> StationDomainDocument {
        use crate::station_model::{
            Device, DriverInstance, DriverManifest, Network, NetworkKind, ProtocolId, Station,
            TransportBinding, TransportKind,
        };
        StationDomainDocument {
            schema_version: crate::station_model::STATION_MODEL_SCHEMA_VERSION,
            project_id: "project-a".into(),
            application_id: "application-a".into(),
            application_revision: 1,
            revision: 1,
            driver_catalog: vec![DriverManifest {
                id: "bacnet-ip".into(),
                version: 1,
                protocol: ProtocolId("bacnet".into()),
                supported_transports: vec![TransportKind::Ip],
            }],
            stations: vec![Station {
                id: "station-a".into(),
                name: "Main Station".into(),
                revision: 1,
                networks: vec![Network {
                    id: "network-a".into(),
                    name: "Building LAN".into(),
                    revision: 1,
                    kind: NetworkKind::Ip,
                    drivers: vec![DriverInstance {
                        id: "driver-a".into(),
                        name: "BACnet Driver".into(),
                        revision: 1,
                        manifest_id: "bacnet-ip".into(),
                        manifest_version: 1,
                        transport: TransportBinding::Ip {
                            host: "127.0.0.1".into(),
                            port: 47808,
                        },
                        bacnet_ports: vec![],
                        devices: vec![Device {
                            id: "device-a".into(),
                            name: "BACnet Device".into(),
                            revision: 1,
                            protocol_address: "device:10".into(),
                            port_id: None,
                            origin: Default::default(),
                            verified_identity: None,
                        }],
                    }],
                }],
                points: vec![],
                schedules: vec![],
                calendars: vec![],
            }],
            discovery_inbox: vec![],
        }
    }

    #[test]
    fn decodes_niagara_string_schedule_values() {
        let typed = serde_json::json!({
            "value_type": "character_string",
            "value": "Occupied"
        });
        let value = BacnetSchedulePrimitiveValue::from_worker_value(&typed).unwrap();
        assert_eq!(
            value,
            BacnetSchedulePrimitiveValue::CharacterString("Occupied".into())
        );
        assert!(schedule_value_matches_component(
            BacnetScheduleComponentKind::StringSchedule,
            &value
        ));
        assert!(!schedule_value_matches_component(
            BacnetScheduleComponentKind::BooleanSchedule,
            &value
        ));
    }

    #[test]
    fn decodes_niagara_weekly_schedule_and_special_event_shapes() {
        let weekly =
            BacnetWeeklySchedule::from_worker_typed_value(&worker_weekly_schedule()).unwrap();
        assert_eq!(weekly.days.len(), 7);
        let event = BacnetSpecialEvent::from_worker_typed_value(&worker_special_event()).unwrap();
        assert_eq!(event.priority, 5);
        assert_eq!(event.time_values.len(), 1);
        assert_eq!(
            event.period,
            BacnetExceptionPeriod::CalendarEntry(BacnetCalendarEntry::Date(date(126, 12, 25, 5)))
        );
    }

    #[test]
    fn schedule_details_accumulator_requires_complete_ordered_exception_pages() {
        let binding = BacnetScheduleImportBinding {
            device_instance: 10,
            object_type: 17,
            object_instance: 22,
        };
        let mut accumulator = BacnetScheduleDetailsAccumulator::new(
            binding,
            "learn-22".into(),
            BacnetScheduleComponentKind::BooleanSchedule,
            "AHU Occupancy".into(),
            None,
        )
        .unwrap();
        let first = serde_json::json!({
            "device_instance":10,"object_instance":22,
            "weekly_schedule":{"property_id":123,"status":"success","typed_value":worker_weekly_schedule()},
            "exception_count":2,"exception_offset":0,"exception_next_offset":1,
            "exception_complete":false,
            "exception_events":[{"array_index":1,"status":"success","typed_value":worker_special_event()}]
        });
        assert!(!accumulator.push_worker_page(&first).unwrap());
        let second = serde_json::json!({
            "device_instance":10,"object_instance":22,
            "weekly_schedule":{"property_id":123,"status":"success","typed_value":worker_weekly_schedule()},
            "exception_count":2,"exception_offset":1,"exception_next_offset":2,
            "exception_complete":true,
            "exception_events":[{"array_index":2,"status":"success","typed_value":worker_special_event()}]
        });
        assert!(accumulator.push_worker_page(&second).unwrap());
        let record = accumulator.finish().unwrap();
        assert_eq!(record.exception_schedule_count, 2);
        assert_eq!(record.exception_events.len(), 2);
        assert!(record.weekly_schedule.unwrap().is_valid());
    }

    #[test]
    fn schedule_details_accumulator_rejects_bad_special_event_and_partial_pages() {
        let binding = BacnetScheduleImportBinding {
            device_instance: 10,
            object_type: 17,
            object_instance: 22,
        };
        let mut accumulator = BacnetScheduleDetailsAccumulator::new(
            binding,
            "learn-22".into(),
            BacnetScheduleComponentKind::BooleanSchedule,
            "AHU Occupancy".into(),
            None,
        )
        .unwrap();
        let partial = serde_json::json!({
            "device_instance":10,"object_instance":22,
            "weekly_schedule":{"property_id":123,"status":"success","typed_value":worker_weekly_schedule()},
            "exception_count":1,"exception_offset":0,"exception_next_offset":0,
            "exception_complete":false,"exception_events":[]
        });
        assert_eq!(accumulator.push_worker_page(&partial), Ok(false));
        assert_eq!(accumulator.finish(), Err(CalendarEntryError::MissingValue));

        let mut invalid = BacnetScheduleDetailsAccumulator::new(
            BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 17,
                object_instance: 22,
            },
            "learn-22".into(),
            BacnetScheduleComponentKind::BooleanSchedule,
            "AHU Occupancy".into(),
            None,
        )
        .unwrap();
        let bad = serde_json::json!({
            "device_instance":10,"object_instance":22,
            "weekly_schedule":{"property_id":123,"status":"success","typed_value":worker_weekly_schedule()},
            "exception_count":1,"exception_offset":0,"exception_next_offset":1,
            "exception_complete":true,
            "exception_events":[{"array_index":1,"status":"success","typed_value":{
                "value_type":"special_event","value":{
                    "period":{"kind":"calendar_reference","value":{"object_type":8,"instance":4}},
                    "time_values":[],"priority":5
                }
            }}]
        });
        assert_eq!(
            invalid.push_worker_page(&bad),
            Err(CalendarEntryError::InvalidScheduleValue)
        );
    }

    #[test]
    fn promotes_calendar_and_referencing_schedule_as_one_station_revision() {
        let current = station_document();
        let calendar = BacnetCalendarImportCandidate {
            binding: BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 6,
                object_instance: 3,
            },
            object_name: "Plant Holidays".into(),
            description: None,
            entries: vec![BacnetCalendarEntry::Date(date(126, 12, 25, 5))],
        };
        let schedule = BacnetScheduleImportRecord {
            id: "learn-schedule-22".into(),
            binding: BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 17,
                object_instance: 22,
            },
            component_kind: BacnetScheduleComponentKind::BooleanSchedule,
            name: "AHU Occupancy".into(),
            description: None,
            calendar_entries: vec![],
            weekly_schedule: Some(empty_weekly_schedule()),
            exception_schedule_count: 1,
            exception_events: vec![BacnetSpecialEvent {
                period: BacnetExceptionPeriod::CalendarReference {
                    object_type: 6,
                    instance: 3,
                },
                time_values: vec![],
                priority: 5,
            }],
        };
        let proposed =
            promote_schedule_import_batch(&current, "station-a", &[calendar], &[schedule], 1, 1)
                .unwrap();
        assert_eq!(proposed.revision, 2);
        assert_eq!(proposed.stations[0].revision, 2);
        assert_eq!(proposed.stations[0].calendars.len(), 1);
        assert_eq!(proposed.stations[0].schedules.len(), 1);
        assert_eq!(
            proposed.stations[0].schedules[0].exception_events[0].period,
            BacnetExceptionPeriod::CalendarReference {
                object_type: 6,
                instance: 3
            }
        );
    }

    #[test]
    fn schedule_calendar_reference_cannot_be_promoted_without_its_calendar() {
        let current = station_document();
        let schedule = BacnetScheduleImportRecord {
            id: "learn-schedule-22".into(),
            binding: BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 17,
                object_instance: 22,
            },
            component_kind: BacnetScheduleComponentKind::BooleanSchedule,
            name: "AHU Occupancy".into(),
            description: None,
            calendar_entries: vec![],
            weekly_schedule: Some(empty_weekly_schedule()),
            exception_schedule_count: 1,
            exception_events: vec![BacnetSpecialEvent {
                period: BacnetExceptionPeriod::CalendarReference {
                    object_type: 6,
                    instance: 3,
                },
                time_values: vec![],
                priority: 5,
            }],
        };
        assert!(matches!(
            promote_schedule_into_station(&current, "station-a", &schedule, 1, 1),
            Err(SchedulePromotionError::InvalidStation(_))
        ));
    }

    #[test]
    fn promotes_calendar_into_station_with_revision_fencing_and_duplicate_protection() {
        let current = station_document();
        let candidate = BacnetCalendarImportCandidate {
            binding: BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 6,
                object_instance: 3,
            },
            object_name: "Plant Holiday Calendar".into(),
            description: Some("Plant holidays".into()),
            entries: vec![BacnetCalendarEntry::Date(date(126, 12, 25, 5))],
        };
        let proposed =
            promote_calendar_into_station(&current, "station-a", &candidate, 1, 1).unwrap();
        assert_eq!(proposed.revision, 2);
        let station = &proposed.stations[0];
        assert_eq!(station.revision, 2);
        assert_eq!(station.calendars.len(), 1);
        assert_eq!(station.calendars[0].device_instance, 10);
        assert_eq!(station.calendars[0].object_instance, 3);
        assert_eq!(station.calendars[0].entries, candidate.entries);
        assert_eq!(
            promote_calendar_into_station(&proposed, "station-a", &candidate, 2, 2),
            Err(SchedulePromotionError::AlreadyImported)
        );
        assert_eq!(
            promote_calendar_into_station(&current, "station-a", &candidate, 0, 1),
            Err(SchedulePromotionError::RevisionConflict)
        );
    }

    #[test]
    fn promotes_niagara_schedule_component_type_into_canonical_station() {
        let current = station_document();
        let candidate = BacnetScheduleImportRecord {
            id: "learn-row-1".into(),
            binding: BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 17,
                object_instance: 22,
            },
            component_kind: BacnetScheduleComponentKind::BooleanSchedule,
            name: "AHU Occupancy".into(),
            description: Some("Weekly occupancy".into()),
            calendar_entries: vec![],
            weekly_schedule: Some(empty_weekly_schedule()),
            exception_schedule_count: 0,
            exception_events: vec![],
        };
        let proposed =
            promote_schedule_into_station(&current, "station-a", &candidate, 1, 1).unwrap();
        assert_eq!(proposed.revision, 2);
        let schedule = &proposed.stations[0].schedules[0];
        assert_eq!(schedule.name, "AHU$20Occupancy");
        assert_eq!(schedule.kind, StationScheduleKind::Boolean);
        assert_eq!(schedule.device_instance, 10);
        assert_eq!(schedule.object_instance, 22);
        assert_eq!(
            promote_schedule_into_station(&proposed, "station-a", &candidate, 2, 2),
            Err(SchedulePromotionError::AlreadyImported)
        );
    }

    #[test]
    fn refuses_schedule_promotion_for_unconfigured_device_or_wrong_object_kind() {
        let current = station_document();
        let mut candidate = BacnetScheduleImportRecord {
            id: "learn-row-2".into(),
            binding: BacnetScheduleImportBinding {
                device_instance: 999,
                object_type: 17,
                object_instance: 22,
            },
            component_kind: BacnetScheduleComponentKind::NumericSchedule,
            name: "Cooling Setpoint".into(),
            description: None,
            calendar_entries: vec![],
            weekly_schedule: Some(empty_weekly_schedule()),
            exception_schedule_count: 0,
            exception_events: vec![],
        };
        assert_eq!(
            promote_schedule_into_station(&current, "station-a", &candidate, 1, 1),
            Err(SchedulePromotionError::DeviceNotFound)
        );
        candidate.binding.device_instance = 10;
        candidate.binding.object_type = 6;
        assert_eq!(
            promote_schedule_into_station(&current, "station-a", &candidate, 1, 1),
            Err(SchedulePromotionError::InvalidCandidate(
                CalendarEntryError::CandidateNotMatchable
            ))
        );
    }

    #[test]
    fn decodes_the_three_niagara_calendar_entry_choices() {
        let single = serde_json::json!({
            "value_type": "calendar_entry",
            "value": { "kind": "date", "value": {
                "year": 126, "month": 12, "day": 18, "weekday": 5
            }}
        });
        assert_eq!(
            BacnetCalendarEntry::from_worker_typed_value(&single),
            Ok(BacnetCalendarEntry::Date(date(126, 12, 18, 5)))
        );

        let range = serde_json::json!({
            "value_type": "calendar_entry",
            "value": { "kind": "date_range", "value": {
                "start": {"year":126,"month":1,"day":1,"weekday":1},
                "end": {"year":126,"month":12,"day":31,"weekday":4}
            }}
        });
        assert_eq!(
            BacnetCalendarEntry::from_worker_typed_value(&range),
            Ok(BacnetCalendarEntry::DateRange {
                start: date(126, 1, 1, 1),
                end: date(126, 12, 31, 4)
            })
        );

        let week = serde_json::json!({
            "value_type": "calendar_entry",
            "value": { "kind": "week_n_day", "value": {
                "month": 255, "week_of_month": 6, "day_of_week": 1
            }}
        });
        assert_eq!(
            BacnetCalendarEntry::from_worker_typed_value(&week),
            Ok(BacnetCalendarEntry::WeekNDay {
                month: 255,
                week_of_month: 6,
                day_of_week: 1
            })
        );
    }

    #[test]
    fn rejects_invalid_choices_and_out_of_range_bacnet_date_fields() {
        let invalid = serde_json::json!({
            "value_type": "calendar_entry",
            "value": { "kind": "date", "value": {
                "year": 126, "month": 15, "day": 18, "weekday": 5
            }}
        });
        assert_eq!(
            BacnetCalendarEntry::from_worker_typed_value(&invalid),
            Err(CalendarEntryError::InvalidDate)
        );
        let unknown = serde_json::json!({
            "value_type": "calendar_entry",
            "value": { "kind": "date_time", "value": {} }
        });
        assert_eq!(
            BacnetCalendarEntry::from_worker_typed_value(&unknown),
            Err(CalendarEntryError::UnknownChoice)
        );
    }

    #[test]
    fn round_trips_each_calendar_choice_through_worker_value_shape() {
        let entries = [
            BacnetCalendarEntry::Date(date(126, 255, 33, 255)),
            BacnetCalendarEntry::DateRange {
                start: date(126, 1, 1, 1),
                end: date(126, 12, 31, 7),
            },
            BacnetCalendarEntry::WeekNDay {
                month: 13,
                week_of_month: 6,
                day_of_week: 7,
            },
        ];
        for entry in entries {
            let envelope = serde_json::json!({
                "value_type": "calendar_entry",
                "value": entry.to_worker_value()
            });
            assert_eq!(
                BacnetCalendarEntry::from_worker_typed_value(&envelope),
                Ok(entry)
            );
        }
    }

    #[test]
    fn calendar_import_matches_by_object_identifier_not_name() {
        let binding = BacnetScheduleImportBinding {
            device_instance: 10,
            object_type: 6,
            object_instance: 3,
        };
        let same_identity = binding.clone();
        let other_name_is_irrelevant = vec![same_identity];
        assert!(schedule_import_is_existing(
            &binding,
            &other_name_is_irrelevant
        ));
        assert!(schedule_import_is_matchable(
            6,
            BacnetScheduleComponentKind::Calendar
        ));
        assert!(!schedule_import_is_matchable(
            6,
            BacnetScheduleComponentKind::BooleanSchedule
        ));
        assert!(!schedule_import_is_matchable(
            17,
            BacnetScheduleComponentKind::Calendar
        ));
    }

    #[test]
    fn calendar_import_accumulates_contiguous_pages_and_refuses_partial_import() {
        let binding = BacnetScheduleImportBinding {
            device_instance: 10,
            object_type: 6,
            object_instance: 3,
        };
        let mut import = BacnetCalendarImportAccumulator::new(
            binding,
            "Plant Calendar".into(),
            Some("Holiday dates".into()),
        )
        .unwrap();
        let first = serde_json::json!({
            "device_instance": 10, "object_instance": 3,
            "entry_count": 2, "entry_offset": 0, "entry_next_offset": 1,
            "entry_complete": false,
            "entries": [{
                "array_index": 1, "status": "success",
                "typed_value": {"value_type":"calendar_entry","value":{
                    "kind":"date","value":{"year":126,"month":12,"day":25,"weekday":5}
                }}
            }]
        });
        assert!(!import.push_worker_page(&first).unwrap());
        assert_eq!(
            import.clone().finish(),
            Err(CalendarEntryError::MissingValue)
        );
        let second = serde_json::json!({
            "device_instance": 10, "object_instance": 3,
            "entry_count": 2, "entry_offset": 1, "entry_next_offset": 2,
            "entry_complete": true,
            "entries": [{
                "array_index": 2, "status": "success",
                "typed_value": {"value_type":"calendar_entry","value":{
                    "kind":"week_n_day","value":{
                        "month":255,"week_of_month":6,"day_of_week":1
                    }
                }}
            }]
        });
        assert!(import.push_worker_page(&second).unwrap());
        let candidate = import.finish().unwrap();
        assert_eq!(candidate.entries.len(), 2);
        assert_eq!(candidate.object_name, "Plant Calendar");
    }

    #[test]
    fn calendar_import_rejects_gaps_and_failed_date_list_entries() {
        let binding = BacnetScheduleImportBinding {
            device_instance: 10,
            object_type: 6,
            object_instance: 3,
        };
        let mut import =
            BacnetCalendarImportAccumulator::new(binding.clone(), "Calendar".into(), None).unwrap();
        let gap = serde_json::json!({
            "device_instance":10,"object_instance":3,
            "entry_count":2,"entry_offset":1,"entry_next_offset":2,
            "entry_complete":true,"entries":[]
        });
        assert_eq!(
            import.push_worker_page(&gap),
            Err(CalendarEntryError::InvalidCalendarIdentity)
        );

        let mut failed =
            BacnetCalendarImportAccumulator::new(binding, "Calendar".into(), None).unwrap();
        let read_error = serde_json::json!({
            "device_instance":10,"object_instance":3,
            "entry_count":1,"entry_offset":0,"entry_next_offset":1,
            "entry_complete":true,
            "entries":[{"array_index":1,"status":"read_error"}]
        });
        assert_eq!(
            failed.push_worker_page(&read_error),
            Err(CalendarEntryError::MissingValue)
        );
    }

    #[test]
    fn slot_path_escape_matches_niagara_for_invalid_leading_and_unicode_characters() {
        assert_eq!(schedule_import_row_name("2nd/Shift", 0), "$32nd$2eShift");
        assert_eq!(schedule_import_row_name("Plant Room", 0), "Plant$20Room");
        assert_eq!(
            schedule_import_row_name("Котельная", 0),
            "$u041a$u043e$u0442$u0435$u043b$u044c$u043d$u0430$u044f"
        );
        assert_eq!(schedule_import_row_name("$literal", 0), "$24literal");
    }

    #[test]
    fn calendar_candidate_enforces_niagara_calendar_identity_and_entry_bound() {
        let candidate = BacnetCalendarImportCandidate {
            binding: BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 6,
                object_instance: 3,
            },
            object_name: "Holiday/Calendar".into(),
            description: Some("Plant holidays".into()),
            entries: vec![BacnetCalendarEntry::Date(date(126, 12, 25, 5))],
        };
        assert_eq!(candidate.validate(), Ok(()));
        assert_eq!(
            schedule_import_row_name(&candidate.object_name, 3),
            "Holiday$2eCalendar"
        );
    }
}

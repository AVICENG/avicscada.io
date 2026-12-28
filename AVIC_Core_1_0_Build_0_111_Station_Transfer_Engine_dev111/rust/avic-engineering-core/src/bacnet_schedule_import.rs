//! Native Rust model for Niagara-compatible BACnet Schedule/Calendar import.
//!
//! The C Worker transports bounded BACnet property octets. Rust decodes the
//! Schedule/Calendar ASN.1 choices and validates immutable engineering values;
//! this module performs no protocol I/O and grants no write authority.

use serde::{Deserialize, Serialize};

/// Niagara BBacnetScheduleDeviceExt.checkForCalendarReferences/addCalendarImport
/// discovery request. The client reads Calendar.Object_Name (77) first, then
/// imports Date_List (23) through BacnetCalendarImportAccumulator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NiagaraCalendarImportRequest {
    pub object_type: u16,
    pub object_instance: u32,
    pub object_name_property_id: u32,
    pub date_list_property_id: u32,
}

/// Return missing local calendar imports in first-reference order, de-duplicated.
/// Existing imports and exports are supplied as Calendar object instances.
pub fn discover_niagara_calendar_imports(
    program: &crate::bacnet_server_schedule::BacnetScheduleWireProgram,
    existing_calendar_instances: &[u32],
) -> Vec<NiagaraCalendarImportRequest> {
    use crate::bacnet_server_schedule::ScheduleExceptionDate;
    let mut seen = std::collections::BTreeSet::new();
    let mut requests = Vec::new();
    let mut add = |instance: u32| {
        if existing_calendar_instances.contains(&instance) || !seen.insert(instance) {
            return;
        }
        requests.push(NiagaraCalendarImportRequest {
            object_type: 6,
            object_instance: instance,
            object_name_property_id: 77,
            date_list_property_id: 23,
        });
    };
    if let Some(instance) = program.calendar_reference {
        add(instance);
    }
    for event in &program.exception_schedule {
        for date in &event.dates {
            if let ScheduleExceptionDate::CalendarReference { instance } = date {
                add(*instance);
            }
        }
    }
    requests
}
use serde_json::Value;

pub const MAX_CALENDAR_ENTRIES: usize = 512;
/// Bound SpecialEvent import pages before allocating Station model entries.
pub const MAX_SCHEDULE_EXCEPTION_EVENTS: usize = 256;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDateRange {
    pub start: BacnetDate,
    pub end: BacnetDate,
}

impl BacnetDateRange {
    pub fn is_valid(&self) -> bool {
        let boundary_valid = |date: &BacnetDate| {
            let open = date.year == BACNET_WILDCARD
                && date.month == BACNET_WILDCARD
                && date.day == BACNET_WILDCARD;
            open || (date.is_valid()
                && date.year != BACNET_WILDCARD
                && date.month != BACNET_WILDCARD
                && date.day != BACNET_WILDCARD)
        };
        if !boundary_valid(&self.start) || !boundary_valid(&self.end) {
            return false;
        }
        if self.start.year == BACNET_WILDCARD || self.end.year == BACNET_WILDCARD {
            return true;
        }
        (self.start.year, self.start.month, self.start.day)
            <= (self.end.year, self.end.month, self.end.day)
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
            Self::DateRange { start, end } => {
                let boundary_valid = |date: &BacnetDate| {
                    let fully_unspecified = date.year == BACNET_WILDCARD
                        && date.month == BACNET_WILDCARD
                        && date.day == BACNET_WILDCARD;
                    fully_unspecified
                        || (date.is_valid()
                            && date.year != BACNET_WILDCARD
                            && date.month != BACNET_WILDCARD
                            && date.day != BACNET_WILDCARD)
                };
                if !boundary_valid(start) || !boundary_valid(end) {
                    return false;
                }
                let start_open = start.year == BACNET_WILDCARD;
                let end_open = end.year == BACNET_WILDCARD;
                if start_open || end_open {
                    return true;
                }
                (start.year, start.month, start.day) <= (end.year, end.month, end.day)
            },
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
    #[serde(default)]
    pub unspecified: bool,
}

impl BacnetScheduleTime {
    pub fn is_valid(&self) -> bool {
        let all_unspecified = self.hour == u8::MAX
            && self.minute == u8::MAX
            && self.second == u8::MAX
            && self.hundredths == u8::MAX;
        if self.unspecified {
            return all_unspecified;
        }
        !all_unspecified
            && self.hour <= 23
            && self.minute <= 59
            && self.second <= 59
            && self.hundredths <= 99
    }

    fn key(&self) -> u32 {
        if self.unspecified {
            return u32::MAX;
        }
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

fn normalize_niagara_time_values(values: &mut Vec<BacnetScheduleTimeValue>) {
    // Niagara ScheduleSupport0.makeDay() uses a time-only TreeSet comparator:
    // sort transitions by time and retain the first inserted value for ties.
    values.sort_by_key(|value| value.time.key());
    let mut normalized = Vec::with_capacity(values.len());
    for value in values.drain(..) {
        if normalized
            .last()
            .is_some_and(|previous: &BacnetScheduleTimeValue| {
                previous.time.key() == value.time.key()
            })
        {
            continue;
        }
        normalized.push(value);
    }
    *values = normalized;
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
            normalize_niagara_time_values(&mut parsed);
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
        normalize_niagara_time_values(&mut time_values);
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
    effective_period: Option<BacnetDateRange>,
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

pub fn normalize_schedule_primitive_value(
    component_kind: BacnetScheduleComponentKind,
    value: BacnetSchedulePrimitiveValue,
) -> Result<BacnetSchedulePrimitiveValue, CalendarEntryError> {
    match (component_kind, value) {
        (
            BacnetScheduleComponentKind::BooleanSchedule,
            BacnetSchedulePrimitiveValue::Enumerated(0),
        ) => Ok(BacnetSchedulePrimitiveValue::Boolean(false)),
        (
            BacnetScheduleComponentKind::BooleanSchedule,
            BacnetSchedulePrimitiveValue::Enumerated(1),
        ) => Ok(BacnetSchedulePrimitiveValue::Boolean(true)),
        (
            BacnetScheduleComponentKind::BooleanSchedule,
            BacnetSchedulePrimitiveValue::Enumerated(_),
        ) => Err(CalendarEntryError::InvalidScheduleValue),
        (_, value) => Ok(value),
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
        // Niagara ScheduleSupport0.decodeTimeValueNumeric accepts BACnet
        // REAL (application tag 4), not DOUBLE (tag 5). Creator type
        // inference may classify tag 5 as Numeric, but value decoding rejects it.
        BacnetSchedulePrimitiveValue::Real(_) => {
            component_kind == BacnetScheduleComponentKind::NumericSchedule
        }
        BacnetSchedulePrimitiveValue::Double(_) => false,
        BacnetSchedulePrimitiveValue::Unsigned(value) => {
            component_kind == BacnetScheduleComponentKind::EnumSchedule
                && *value <= i32::MAX as u64
        }
        BacnetSchedulePrimitiveValue::Enumerated(value) => {
            component_kind == BacnetScheduleComponentKind::EnumSchedule
                && *value <= i32::MAX as u32
        }
        BacnetSchedulePrimitiveValue::Signed(_) => {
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
    pub effective_period: Option<BacnetDateRange>,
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
            effective_period: None,
            weekly_schedule: None,
            exception_count: None,
            next_offset: 0,
            exception_events: Vec::new(),
        })
    }

    /// Build a typed import page directly from generic raw BACnet ReadProperty
    /// octets. No C-side Schedule/Calendar JSON decoder is involved.
    pub fn push_raw_wire_page(
        &mut self,
        weekly_wire_hex: &str,
        effective_period_wire_hex: Option<&str>,
        exception_count: u32,
        exception_offset: u32,
        exception_wire_hexes: &[String],
    ) -> Result<bool, CalendarEntryError> {
        if exception_wire_hexes.len() > 16 {
            return Err(CalendarEntryError::TooManyEntries);
        }
        let next = exception_offset
            .checked_add(exception_wire_hexes.len() as u32)
            .ok_or(CalendarEntryError::InvalidCalendarIdentity)?;
        if next > exception_count || exception_count as usize > MAX_SCHEDULE_EXCEPTION_EVENTS {
            return Err(CalendarEntryError::TooManyEntries);
        }
        let rows = exception_wire_hexes.iter().enumerate().map(|(index, wire_hex)| {
            serde_json::json!({
                "array_index": exception_offset + index as u32 + 1,
                "status": "success",
                "typed_value": { "wire_hex": wire_hex }
            })
        }).collect::<Vec<_>>();
        let mut payload = serde_json::json!({
            "device_instance": self.binding.device_instance,
            "object_instance": self.binding.object_instance,
            "weekly_schedule": {
                "property_id": 123,
                "status": "success",
                "typed_value": { "wire_hex": weekly_wire_hex }
            },
            "exception_count": exception_count,
            "exception_offset": exception_offset,
            "exception_next_offset": next,
            "exception_complete": next >= exception_count,
            "exception_events": rows
        });
        if let Some(wire_hex) = effective_period_wire_hex {
            payload["effective_period"] = serde_json::json!({ "wire_hex": wire_hex });
        }
        self.push_worker_page(&payload)
    }

    /// Consume a Rust-assembled Schedule import page built from generic raw
    /// ReadProperty results. Weekly_Schedule is repeated on each page and must match.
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
        let weekly_value = weekly
            .get("typed_value")
            .ok_or(CalendarEntryError::MissingValue)?;
        let decoded_weekly;
        let weekly_value = if let Some(raw_hex) =
            weekly_value.get("wire_hex").and_then(Value::as_str)
        {
            decoded_weekly = wire::decode_weekly(
                raw_hex,
                self.component_kind == BacnetScheduleComponentKind::BooleanSchedule,
            )
            .map_err(|_| CalendarEntryError::InvalidScheduleValue)?;
            &decoded_weekly
        } else {
            weekly_value
        };
        let mut parsed_weekly = BacnetWeeklySchedule::from_worker_typed_value(weekly_value)?;
        for day in &mut parsed_weekly.days {
            for item in day {
                item.value =
                    normalize_schedule_primitive_value(self.component_kind, item.value.clone())?;
            }
        }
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
            .filter(|value| *value <= MAX_SCHEDULE_EXCEPTION_EVENTS)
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
        let mut page_events = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            if row.get("array_index").and_then(Value::as_u64)
                != Some((offset + index + 1) as u64)
            {
                return Err(CalendarEntryError::InvalidCalendarIdentity);
            }
            if row.get("status").and_then(Value::as_str) != Some("success") {
                return Err(CalendarEntryError::MissingValue);
            }
            let typed_event = row
                .get("typed_value")
                .ok_or(CalendarEntryError::MissingValue)?;
            let decoded_event;
            let typed_event = if let Some(raw_hex) =
                typed_event.get("wire_hex").and_then(Value::as_str)
            {
                decoded_event = wire::decode_special_event(
                    raw_hex,
                    self.component_kind == BacnetScheduleComponentKind::BooleanSchedule,
                )
                .map_err(|_| CalendarEntryError::InvalidScheduleValue)?;
                &decoded_event
            } else {
                typed_event
            };
            let mut event = BacnetSpecialEvent::from_worker_typed_value(typed_event)?;
            for item in &mut event.time_values {
                item.value =
                    normalize_schedule_primitive_value(self.component_kind, item.value.clone())?;
            }
            page_events.push(event);
        }
        let parsed_effective_period = match payload.get("effective_period") {
            Some(value) if value.is_null() => {
                return Err(CalendarEntryError::MissingValue);
            }
            Some(value) => {
                let decoded;
                let value = if let Some(raw_hex) =
                    value.get("wire_hex").and_then(Value::as_str)
                {
                    decoded = wire::decode_effective_period(raw_hex)
                        .map_err(|_| CalendarEntryError::InvalidScheduleValue)?;
                    &decoded
                } else {
                    value
                };
                let range: BacnetDateRange = serde_json::from_value(value.clone())
                    .map_err(|_| CalendarEntryError::InvalidScheduleValue)?;
                if !range.is_valid() {
                    return Err(CalendarEntryError::InvalidScheduleValue);
                }
                Some(range)
            }
            None => self.effective_period,
        };
        if self.effective_period.is_some()
            && parsed_effective_period.is_some()
            && self.effective_period != parsed_effective_period
        {
            return Err(CalendarEntryError::InvalidScheduleValue);
        }
        self.exception_events.extend(page_events);
        self.effective_period = parsed_effective_period;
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
        // Niagara ScheduleSupport0 orders SpecialEvents by ascending BACnet
        // priority (1 wins over 16). Rust's stable sort preserves wire order
        // for duplicate priorities, matching the source collection semantics.
        let mut exception_events = self.exception_events;
        exception_events.sort_by_key(|event| event.priority);
        let record = BacnetScheduleImportRecord {
            id: self.id,
            binding: self.binding,
            component_kind: self.component_kind,
            name: self.name,
            description: self.description,
            effective_period: self.effective_period,
            calendar_entries: Vec::new(),
            weekly_schedule: self.weekly_schedule,
            exception_schedule_count: count as u32,
            exception_events,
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
                if self.effective_period.as_ref().is_some_and(|period| !period.is_valid())
                    || !self.calendar_entries.is_empty()
                    || self
                        .weekly_schedule
                        .as_ref()
                        .is_none_or(|week| !week.is_valid())
                    || self.exception_schedule_count as usize != self.exception_events.len()
                    || self.exception_events.iter().any(|event| !event.is_valid())
                    || self
                        .exception_events
                        .windows(2)
                        .any(|pair| pair[0].priority > pair[1].priority)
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

    /// Build a Calendar Date_List import page from generic raw ReadProperty
    /// octets. Rust decodes each BACnet CalendarEntry choice.
    pub fn push_raw_wire_page(
        &mut self,
        entry_count: u32,
        entry_offset: u32,
        wire_hexes: &[String],
    ) -> Result<bool, CalendarEntryError> {
        if wire_hexes.len() > 32 {
            return Err(CalendarEntryError::TooManyEntries);
        }
        let next = entry_offset
            .checked_add(wire_hexes.len() as u32)
            .ok_or(CalendarEntryError::InvalidCalendarIdentity)?;
        if next > entry_count || entry_count as usize > MAX_CALENDAR_ENTRIES {
            return Err(CalendarEntryError::TooManyEntries);
        }
        let rows = wire_hexes.iter().enumerate().map(|(index, wire_hex)| {
            serde_json::json!({
                "array_index": entry_offset + index as u32 + 1,
                "status": "success",
                "typed_value": { "wire_hex": wire_hex }
            })
        }).collect::<Vec<_>>();
        let payload = serde_json::json!({
            "device_instance": self.binding.device_instance,
            "object_instance": self.binding.object_instance,
            "entry_count": entry_count,
            "entry_offset": entry_offset,
            "entry_next_offset": next,
            "entry_complete": next >= entry_count,
            "entries": rows
        });
        self.push_worker_page(&payload)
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
        let mut page_entries = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            if row.get("array_index").and_then(Value::as_u64)
                != Some((offset + index + 1) as u64)
            {
                return Err(CalendarEntryError::InvalidCalendarIdentity);
            }
            if row.get("status").and_then(Value::as_str) != Some("success") {
                return Err(CalendarEntryError::MissingValue);
            }
            let typed_value = row
                .get("typed_value")
                .ok_or(CalendarEntryError::MissingValue)?;
            let decoded_entry;
            let typed_value = if let Some(raw_hex) =
                typed_value.get("wire_hex").and_then(Value::as_str)
            {
                decoded_entry = wire::decode_calendar_entry(raw_hex)
                    .map_err(|_| CalendarEntryError::InvalidScheduleValue)?;
                &decoded_entry
            } else {
                typed_value
            };
            page_entries.push(BacnetCalendarEntry::from_worker_typed_value(typed_value)?);
        }
        self.entries.extend(page_entries);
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


/// Rust-owned BACnet Schedule wire decoder. The C worker transports property
/// octets only; Schedule/Calendar choices and typed values are interpreted here.
pub mod wire {
    use super::{BACNET_WILDCARD, MAX_CALENDAR_ENTRIES};
    use crate::bacnet_application_value::{
        decode_application_values_with_limits, BacnetApplicationValue as A,
    };
    use serde_json::{json, Value};

    const MAX_SCHEDULE_WIRE_BYTES: usize = 65_536;
    const MAX_SCHEDULE_WIRE_VALUES: usize = 4_096;
    const MAX_DAILY_SCHEDULE_VALUES: usize = 48;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ScheduleWireError {
        InvalidEncoding,
        InvalidStructure,
        InvalidTime,
        InvalidValue,
        TooManyEntries,
        UnsupportedCalendarChoice,
    }

    fn decode_values(hex: &str) -> Result<Vec<A>, ScheduleWireError> {
        let bytes = decode_hex(hex)?;
        decode_application_values_with_limits(
            &bytes,
            MAX_SCHEDULE_WIRE_BYTES,
            MAX_SCHEDULE_WIRE_VALUES,
        )
        .map_err(|_| ScheduleWireError::InvalidEncoding)
    }

    fn date(value: &A) -> Result<Value, ScheduleWireError> {
        let A::Date(raw) = value else {
            return Err(ScheduleWireError::InvalidStructure);
        };
        Ok(json!({
            "year": raw[0],
            "month": raw[1],
            "day": raw[2],
            "weekday": raw[3]
        }))
    }

    fn primitive(value: &A, boolean_schedule: bool) -> Result<Value, ScheduleWireError> {
        let (kind, raw) = match value {
            A::Null => ("null", Value::Null),
            A::Boolean(value) => ("boolean", json!(value)),
            A::Unsigned(value) => ("unsigned", json!(value)),
            A::Signed(value) => ("signed", json!(value)),
            A::Real(value) if value.is_finite() => ("real", json!(value)),
            A::Double(value) if value.is_finite() => ("double", json!(value)),
            A::Enumerated(value) if boolean_schedule && *value <= 1 => {
                ("boolean", json!(*value == 1))
            }
            A::Enumerated(value) => ("enumerated", json!(value)),
            A::CharacterString {
                encoding: 0,
                bytes,
            } => (
                "character_string",
                json!(String::from_utf8_lossy(bytes).into_owned()),
            ),
            _ => return Err(ScheduleWireError::InvalidValue),
        };
        Ok(json!({"value_type": kind, "value": raw}))
    }

    fn time_value(
        values: &[A],
        cursor: &mut usize,
        boolean_schedule: bool,
    ) -> Result<Value, ScheduleWireError> {
        let time = match values.get(*cursor) {
            Some(A::Time(raw)) => *raw,
            _ => return Err(ScheduleWireError::InvalidTime),
        };
        *cursor += 1;

        let unspecified = time == [u8::MAX; 4];
        if !unspecified
            && (time[0] > 23 || time[1] > 59 || time[2] > 59 || time[3] > 99)
        {
            return Err(ScheduleWireError::InvalidTime);
        }

        let value = values.get(*cursor).ok_or(ScheduleWireError::InvalidValue)?;
        *cursor += 1;

        Ok(json!({
            "time": {
                "hour": time[0],
                "minute": time[1],
                "second": time[2],
                "hundredths": time[3],
                "unspecified": unspecified
            },
            "value": primitive(value, boolean_schedule)?
        }))
    }

    fn opening(values: &[A], cursor: &mut usize, tag: u32) -> Result<(), ScheduleWireError> {
        match values.get(*cursor) {
            Some(A::OpeningTag(actual)) if *actual == tag => {
                *cursor += 1;
                Ok(())
            }
            _ => Err(ScheduleWireError::InvalidStructure),
        }
    }

    fn closing(values: &[A], cursor: &mut usize, tag: u32) -> Result<(), ScheduleWireError> {
        match values.get(*cursor) {
            Some(A::ClosingTag(actual)) if *actual == tag => {
                *cursor += 1;
                Ok(())
            }
            _ => Err(ScheduleWireError::InvalidStructure),
        }
    }

    fn daily(
        values: &[A],
        cursor: &mut usize,
        tag: u32,
        boolean_schedule: bool,
    ) -> Result<Vec<Value>, ScheduleWireError> {
        opening(values, cursor, tag)?;
        let mut rows = Vec::new();

        while !matches!(values.get(*cursor), Some(A::ClosingTag(actual)) if *actual == tag) {
            if rows.len() >= MAX_DAILY_SCHEDULE_VALUES {
                return Err(ScheduleWireError::TooManyEntries);
            }
            rows.push(time_value(values, cursor, boolean_schedule)?);
        }
        closing(values, cursor, tag)?;

        Ok(rows)
    }

    fn decode_hex(hex: &str) -> Result<Vec<u8>, ScheduleWireError> {
        if hex.is_empty() || hex.len() % 2 != 0 || hex.len() > MAX_SCHEDULE_WIRE_BYTES * 2 {
            return Err(ScheduleWireError::InvalidEncoding);
        }
        let digit = |value: u8| -> Option<u8> {
            match value {
                b'0'..=b'9' => Some(value - b'0'),
                b'a'..=b'f' => Some(value - b'a' + 10),
                b'A'..=b'F' => Some(value - b'A' + 10),
                _ => None,
            }
        };
        hex.as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                let high = digit(pair[0]).ok_or(ScheduleWireError::InvalidEncoding)?;
                let low = digit(pair[1]).ok_or(ScheduleWireError::InvalidEncoding)?;
                Ok((high << 4) | low)
            })
            .collect()
    }

    fn calendar_entry(values: &[A], cursor: &mut usize) -> Result<Value, ScheduleWireError> {
        match values.get(*cursor) {
            Some(A::Date(_)) => {
                let decoded = date(&values[*cursor])?;
                *cursor += 1;
                Ok(json!({"kind": "date", "value": decoded}))
            }
            Some(A::OpeningTag(1)) => {
                opening(values, cursor, 1)?;
                let start = date(
                    values
                        .get(*cursor)
                        .ok_or(ScheduleWireError::InvalidStructure)?,
                )?;
                *cursor += 1;
                let end = date(
                    values
                        .get(*cursor)
                        .ok_or(ScheduleWireError::InvalidStructure)?,
                )?;
                *cursor += 1;
                closing(values, cursor, 1)?;
                Ok(json!({"kind": "date_range", "value": {"start": start, "end": end}}))
            }
            Some(A::ContextPrimitive {
                tag_number: 2,
                bytes,
            }) if bytes.len() == 3 => {
                let month = bytes[0];
                let week = bytes[1];
                let day = bytes[2];
                if !(matches!(month, 1..=14) || month == BACNET_WILDCARD)
                    || !(matches!(week, 1..=6) || week == BACNET_WILDCARD)
                    || !(matches!(day, 1..=7) || day == BACNET_WILDCARD)
                {
                    return Err(ScheduleWireError::UnsupportedCalendarChoice);
                }
                *cursor += 1;
                Ok(json!({
                    "kind": "week_n_day",
                    "value": {
                        "month": month,
                        "week_of_month": week,
                        "day_of_week": day
                    }
                }))
            }
            _ => Err(ScheduleWireError::UnsupportedCalendarChoice),
        }
    }

    pub fn decode_weekly(hex: &str, boolean_schedule: bool) -> Result<Value, ScheduleWireError> {
        let values = decode_values(hex)?;
        let mut cursor = 0;
        let mut days = Vec::with_capacity(7);
        for _ in 0..7 {
            days.push(daily(&values, &mut cursor, 0, boolean_schedule)?);
        }
        if cursor != values.len() {
            return Err(ScheduleWireError::InvalidStructure);
        }
        Ok(json!({"value_type": "weekly_schedule", "value": days}))
    }

    pub fn decode_calendar_entry(hex: &str) -> Result<Value, ScheduleWireError> {
        let values = decode_values(hex)?;
        let mut cursor = 0;
        let entry = calendar_entry(&values, &mut cursor)?;
        if cursor != values.len() {
            return Err(ScheduleWireError::InvalidStructure);
        }
        Ok(json!({"value_type": "calendar_entry", "value": entry}))
    }

    pub fn decode_effective_period(hex: &str) -> Result<Value, ScheduleWireError> {
        let values = decode_values(hex)?;
        if values.len() != 2 {
            return Err(ScheduleWireError::InvalidStructure);
        }
        Ok(json!({
            "start": date(&values[0])?,
            "end": date(&values[1])?
        }))
    }

    pub fn decode_calendar_date_list(hex: &str) -> Result<Value, ScheduleWireError> {
        let values = decode_values(hex)?;
        let mut cursor = 0;
        let mut entries = Vec::new();
        while cursor < values.len() {
            if entries.len() >= MAX_CALENDAR_ENTRIES {
                return Err(ScheduleWireError::TooManyEntries);
            }
            entries.push(calendar_entry(&values, &mut cursor)?);
        }
        Ok(json!({"value_type": "calendar_entries", "entries": entries}))
    }

    pub fn decode_special_event(
        hex: &str,
        boolean_schedule: bool,
    ) -> Result<Value, ScheduleWireError> {
        let values = decode_values(hex)?;
        let mut cursor = 0;
        let period = match values.get(cursor) {
            Some(A::OpeningTag(0)) => {
                opening(&values, &mut cursor, 0)?;
                let entry = calendar_entry(&values, &mut cursor)?;
                closing(&values, &mut cursor, 0)?;
                entry
            }
            Some(A::ContextPrimitive {
                tag_number: 1,
                bytes,
            }) if bytes.len() == 4 => {
                let encoded = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                cursor += 1;
                let object_type = encoded >> 22;
                let instance = encoded & 0x003f_ffff;
                if object_type != 6 || instance > 4_194_302 {
                    return Err(ScheduleWireError::InvalidStructure);
                }
                json!({
                    "kind": "calendar_reference",
                    "value": {"object_type": object_type, "instance": instance}
                })
            }
            _ => return Err(ScheduleWireError::InvalidStructure),
        };

        let rows = daily(&values, &mut cursor, 2, boolean_schedule)?;
        let priority = match values.get(cursor) {
            Some(A::ContextPrimitive {
                tag_number: 3,
                bytes,
            }) if !bytes.is_empty() && bytes.len() <= 4 => bytes
                .iter()
                .fold(0u32, |value, byte| (value << 8) | u32::from(*byte)),
            _ => return Err(ScheduleWireError::InvalidStructure),
        };
        cursor += 1;
        if cursor != values.len() || !(1..=16).contains(&priority) {
            return Err(ScheduleWireError::InvalidStructure);
        }
        Ok(json!({
            "value_type": "special_event",
            "value": {
                "period": period,
                "time_values": rows,
                "priority": priority
            }
        }))
    }
}

#[cfg(test)]
mod wire_tests {
    use super::wire::*;

    #[test]
    fn rust_wire_decoder_reads_seven_weekly_days() {
        let decoded = decode_weekly("0e0f0e0f0e0f0e0f0e0f0e0f0e0f", false).unwrap();
        assert_eq!(decoded["value"].as_array().unwrap().len(), 7);
        assert!(decoded["value"]
            .as_array()
            .unwrap()
            .iter()
            .all(|day| day.as_array().unwrap().is_empty()));
    }

    #[test]
    fn rust_wire_decoder_accepts_maximum_daily_schedule_property() {
        let mut raw = Vec::new();
        for _day in 0..7 {
            raw.push(0x0e);
            for index in 0..48u8 {
                raw.extend_from_slice(&[
                    0xb4,
                    index / 2,
                    (index % 2) * 30,
                    0,
                    0,
                    0x11,
                ]);
            }
            raw.push(0x0f);
        }
        let hex = raw
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let decoded = decode_weekly(&hex, true).unwrap();
        assert_eq!(decoded["value"][0].as_array().unwrap().len(), 48);
        assert_eq!(decoded["value"][6].as_array().unwrap().len(), 48);
    }

    #[test]
    fn rust_wire_decoder_reads_effective_period_dates() {
        let decoded = decode_effective_period("a47e0c1905a47e0c1f05").unwrap();
        assert_eq!(decoded["start"]["day"], 25);
        assert_eq!(decoded["end"]["day"], 31);
    }

    #[test]
    fn effective_period_accepts_only_fully_open_niagara_date_boundaries() {
        let open_start = decode_effective_period("a4ffffffffa47e0c1f05").unwrap();
        let range: super::BacnetDateRange = serde_json::from_value(open_start).unwrap();
        assert!(range.is_valid());

        let partial_start = decode_effective_period("a47eff1905a47e0c1f05").unwrap();
        let range: super::BacnetDateRange = serde_json::from_value(partial_start).unwrap();
        assert!(!range.is_valid());
    }

    #[test]
    fn rust_wire_decoder_reads_calendar_entry_and_special_event() {
        let calendar = decode_calendar_date_list("a47e0c1905").unwrap();
        assert_eq!(calendar["entries"][0]["kind"], "date");
        let event =
            decode_special_event("0ea47e0c19050f2eb4070000000044000000002f3901", false)
                .unwrap();
        assert_eq!(event["value"]["priority"], 1);
        assert_eq!(
            event["value"]["time_values"][0]["value"]["value_type"],
            "real"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn date(year: u8, month: u8, day: u8, weekday: u8) -> BacnetDate {
        BacnetDate {
            year,
            month,
            day,
            weekday,
        }
    }

    fn worker_weekly_schedule() -> Value {
        json!({
            "value_type": "weekly_schedule",
            "value": [[], [], [], [], [], [], []]
        })
    }

    fn worker_special_event(period: Value, value: Value) -> Value {
        json!({
            "value_type": "special_event",
            "value": {
                "period": period,
                "time_values": [{
                    "time": {"hour": 8, "minute": 0, "second": 0, "hundredths": 0},
                    "value": value
                }],
                "priority": 5
            }
        })
    }

    #[test]
    fn niagara_make_day_sorts_transitions_and_keeps_first_equal_time_value() {
        let weekly = json!({
            "value_type": "weekly_schedule",
            "value": [[
                {
                    "time": {"hour": 8, "minute": 0, "second": 0, "hundredths": 0},
                    "value": {"value_type": "boolean", "value": false}
                },
                {
                    "time": {"hour": 7, "minute": 0, "second": 0, "hundredths": 0},
                    "value": {"value_type": "boolean", "value": true}
                },
                {
                    "time": {"hour": 8, "minute": 0, "second": 0, "hundredths": 0},
                    "value": {"value_type": "boolean", "value": true}
                }
            ], [], [], [], [], [], []]
        });
        let parsed = BacnetWeeklySchedule::from_worker_typed_value(&weekly).unwrap();
        assert_eq!(parsed.days[0].len(), 2);
        assert_eq!(parsed.days[0][0].time.hour, 7);
        assert_eq!(parsed.days[0][1].time.hour, 8);
        assert_eq!(parsed.days[0][1].value, BacnetSchedulePrimitiveValue::Boolean(false));

        let event = json!({
            "value_type": "special_event",
            "value": {
                "period": {
                    "kind": "date",
                    "value": {"year": 126, "month": 12, "day": 25, "weekday": 5}
                },
                "time_values": [
                    {
                        "time": {"hour": 8, "minute": 0, "second": 0, "hundredths": 0},
                        "value": {"value_type": "boolean", "value": false}
                    },
                    {
                        "time": {"hour": 7, "minute": 0, "second": 0, "hundredths": 0},
                        "value": {"value_type": "boolean", "value": true}
                    }
                ],
                "priority": 5
            }
        });
        let parsed_event = BacnetSpecialEvent::from_worker_typed_value(&event).unwrap();
        assert_eq!(parsed_event.time_values[0].time.hour, 7);
        assert_eq!(parsed_event.time_values[1].time.hour, 8);
    }

    #[test]
    fn decodes_niagara_string_schedule_values() {
        let typed = json!({"value_type":"character_string","value":"Occupied"});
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
    fn numeric_schedule_accepts_real_but_rejects_double_like_niagara_decoder() {
        assert!(schedule_value_matches_component(
            BacnetScheduleComponentKind::NumericSchedule,
            &BacnetSchedulePrimitiveValue::Real("12.5".into())
        ));
        assert!(!schedule_value_matches_component(
            BacnetScheduleComponentKind::NumericSchedule,
            &BacnetSchedulePrimitiveValue::Double("12.5".into())
        ));
    }

    #[test]
    fn normalizes_binary_enumerated_schedule_values_after_reference_inference() {
        assert_eq!(
            normalize_schedule_primitive_value(
                BacnetScheduleComponentKind::BooleanSchedule,
                BacnetSchedulePrimitiveValue::Enumerated(0),
            ),
            Ok(BacnetSchedulePrimitiveValue::Boolean(false))
        );
        assert_eq!(
            normalize_schedule_primitive_value(
                BacnetScheduleComponentKind::BooleanSchedule,
                BacnetSchedulePrimitiveValue::Enumerated(1),
            ),
            Ok(BacnetSchedulePrimitiveValue::Boolean(true))
        );
        assert_eq!(
            normalize_schedule_primitive_value(
                BacnetScheduleComponentKind::BooleanSchedule,
                BacnetSchedulePrimitiveValue::Enumerated(2),
            ),
            Err(CalendarEntryError::InvalidScheduleValue)
        );
        assert_eq!(
            normalize_schedule_primitive_value(
                BacnetScheduleComponentKind::EnumSchedule,
                BacnetSchedulePrimitiveValue::Enumerated(1),
            ),
            Ok(BacnetSchedulePrimitiveValue::Enumerated(1))
        );
    }

    #[test]
    fn niagara_date_range_rejects_partial_wildcards_and_reversed_bounds() {
        let date_range = |start, end| {
            BacnetCalendarEntry::DateRange { start, end }.is_valid()
        };
        assert!(date_range(
            date(255, 255, 255, 255),
            date(126, 12, 25, 5)
        ));
        assert!(date_range(
            date(126, 12, 25, 5),
            date(255, 255, 255, 255)
        ));
        assert!(!date_range(
            date(126, 255, 25, 255),
            date(126, 12, 25, 5)
        ));
        assert!(!date_range(
            date(127, 1, 1, 1),
            date(126, 12, 31, 7)
        ));
        assert!(date_range(
            date(126, 1, 1, 1),
            date(126, 12, 31, 7)
        ));
    }

    #[test]
    fn accepts_only_the_bacnet_unspecified_time_sentinel() {
        let valid = json!({
            "value_type": "weekly_schedule",
            "value": [[{
                "time": {
                    "hour": 255,
                    "minute": 255,
                    "second": 255,
                    "hundredths": 255,
                    "unspecified": true
                },
                "value": {"value_type": "null", "value": null}
            }], [], [], [], [], [], []]
        });
        let parsed = BacnetWeeklySchedule::from_worker_typed_value(&valid).unwrap();
        assert!(parsed.is_valid());

        let invalid = json!({
            "value_type": "weekly_schedule",
            "value": [[{
                "time": {
                    "hour": 255,
                    "minute": 255,
                    "second": 255,
                    "hundredths": 255,
                    "unspecified": false
                },
                "value": {"value_type": "null", "value": null}
            }], [], [], [], [], [], []]
        });
        assert_eq!(
            BacnetWeeklySchedule::from_worker_typed_value(&invalid),
            Err(CalendarEntryError::InvalidScheduleValue)
        );
    }

    #[test]
    fn exception_events_are_stably_ordered_by_niagara_priority() {
        let make_event = |day, priority| BacnetSpecialEvent {
            period: BacnetExceptionPeriod::CalendarEntry(BacnetCalendarEntry::Date(
                date(126, 12, day, 5),
            )),
            time_values: vec![],
            priority,
        };
        let binding = BacnetScheduleImportBinding {
            device_instance: 100,
            object_type: 17,
            object_instance: 1,
        };
        let mut accumulator = BacnetScheduleDetailsAccumulator::new(
            binding,
            "schedule-1".into(),
            BacnetScheduleComponentKind::EnumSchedule,
            "Schedule".into(),
            None,
        )
        .unwrap();
        accumulator.weekly_schedule = Some(BacnetWeeklySchedule {
            days: vec![vec![]; 7],
        });
        accumulator.exception_count = Some(4);
        accumulator.next_offset = 4;
        accumulator.exception_events = vec![
            make_event(10, 8),
            make_event(11, 2),
            make_event(12, 8),
            make_event(13, 1),
        ];
        let record = accumulator.finish().unwrap();
        assert_eq!(
            record
                .exception_events
                .iter()
                .map(|event| event.priority)
                .collect::<Vec<_>>(),
            vec![1, 2, 8, 8]
        );
        let days = record
            .exception_events
            .iter()
            .map(|event| match &event.period {
                BacnetExceptionPeriod::CalendarEntry(BacnetCalendarEntry::Date(date)) => date.day,
                _ => 0,
            })
            .collect::<Vec<_>>();
        assert_eq!(days, vec![13, 11, 10, 12]);
    }

    #[test]
    fn decodes_weekly_schedule_and_special_event_worker_shapes() {
        let weekly =
            BacnetWeeklySchedule::from_worker_typed_value(&worker_weekly_schedule()).unwrap();
        assert_eq!(weekly.days.len(), 7);
        let event = BacnetSpecialEvent::from_worker_typed_value(&worker_special_event(
            json!({"kind":"date","value":{"year":126,"month":12,"day":25,"weekday":5}}),
            json!({"value_type":"boolean","value":true}),
        ))
        .unwrap();
        assert_eq!(event.priority, 5);
        assert_eq!(event.time_values.len(), 1);
        assert_eq!(
            event.period,
            BacnetExceptionPeriod::CalendarEntry(BacnetCalendarEntry::Date(date(126, 12, 25, 5)))
        );
    }

    #[test]
    fn schedule_details_accumulator_rejects_exception_count_above_wire_limit() {
        let mut accumulator = BacnetScheduleDetailsAccumulator::new(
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
        let oversized = json!({
            "device_instance":10,"object_instance":22,
            "weekly_schedule":{"property_id":123,"status":"success","typed_value":worker_weekly_schedule()},
            "exception_count":257,"exception_offset":0,"exception_next_offset":0,
            "exception_complete":false,"exception_events":[]
        });
        assert_eq!(
            accumulator.push_worker_page(&oversized),
            Err(CalendarEntryError::TooManyEntries)
        );
    }

    #[test]
    fn schedule_details_accumulator_requires_complete_ordered_exception_pages() {
        let mut accumulator = BacnetScheduleDetailsAccumulator::new(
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
        let first = json!({
            "device_instance":10,"object_instance":22,
            "weekly_schedule":{"property_id":123,"status":"success","typed_value":worker_weekly_schedule()},
            "exception_count":2,"exception_offset":0,"exception_next_offset":1,
            "exception_complete":false,
            "exception_events":[{
                "array_index":1,"status":"success",
                "typed_value":worker_special_event(
                    json!({"kind":"date","value":{"year":126,"month":12,"day":25,"weekday":5}}),
                    json!({"value_type":"boolean","value":true})
                )
            }]
        });
        assert!(!accumulator.push_worker_page(&first).unwrap());
        let second = json!({
            "device_instance":10,"object_instance":22,
            "weekly_schedule":{"property_id":123,"status":"success","typed_value":worker_weekly_schedule()},
            "exception_count":2,"exception_offset":1,"exception_next_offset":2,
            "exception_complete":true,
            "exception_events":[{
                "array_index":2,"status":"success",
                "typed_value":worker_special_event(
                    json!({"kind":"date","value":{"year":126,"month":12,"day":31,"weekday":4}}),
                    json!({"value_type":"boolean","value":false})
                )
            }]
        });
        assert!(accumulator.push_worker_page(&second).unwrap());
        let record = accumulator.finish().unwrap();
        assert_eq!(record.exception_schedule_count, 2);
        assert_eq!(record.exception_events.len(), 2);
        assert!(record.weekly_schedule.unwrap().is_valid());
    }

    #[test]
    fn schedule_details_accumulator_imports_raw_worker_schedule_wire() {
        let mut accumulator = BacnetScheduleDetailsAccumulator::new(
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
        let page = json!({
            "device_instance":10,"object_instance":22,
            "weekly_schedule":{"property_id":123,"status":"success",
                "typed_value":{"wire_hex":"0e0f0e0f0e0f0e0f0e0f0e0f0e0f"}},
            "effective_period":{"wire_hex":"a47e0c1905a47e0c1f05"},
            "exception_count":1,"exception_offset":0,"exception_next_offset":1,
            "exception_complete":true,
            "exception_events":[{
                "array_index":1,"status":"success",
                "typed_value":{"wire_hex":"0ea47e0c19050f2eb40700000000112f3901"}
            }]
        });
        assert!(accumulator.push_worker_page(&page).unwrap());
        let record = accumulator.finish().unwrap();
        assert_eq!(record.weekly_schedule.unwrap().days.len(), 7);
        assert_eq!(record.effective_period.unwrap().start.day, 25);
        assert_eq!(record.exception_events.len(), 1);
        assert_eq!(record.exception_events[0].priority, 1);
    }

    #[test]
    fn schedule_details_accumulator_rejects_partial_and_malformed_events() {
        let binding = BacnetScheduleImportBinding {
            device_instance: 10,
            object_type: 17,
            object_instance: 22,
        };
        let mut partial = BacnetScheduleDetailsAccumulator::new(
            binding.clone(),
            "learn-22".into(),
            BacnetScheduleComponentKind::BooleanSchedule,
            "AHU Occupancy".into(),
            None,
        )
        .unwrap();
        let incomplete = json!({
            "device_instance":10,"object_instance":22,
            "weekly_schedule":{"property_id":123,"status":"success","typed_value":worker_weekly_schedule()},
            "exception_count":1,"exception_offset":0,"exception_next_offset":0,
            "exception_complete":false,"exception_events":[]
        });
        assert_eq!(partial.push_worker_page(&incomplete), Ok(false));
        assert_eq!(partial.finish(), Err(CalendarEntryError::MissingValue));

        let mut invalid = BacnetScheduleDetailsAccumulator::new(
            binding,
            "learn-22".into(),
            BacnetScheduleComponentKind::BooleanSchedule,
            "AHU Occupancy".into(),
            None,
        )
        .unwrap();
        let bad = json!({
            "device_instance":10,"object_instance":22,
            "weekly_schedule":{"property_id":123,"status":"success","typed_value":worker_weekly_schedule()},
            "exception_count":1,"exception_offset":0,"exception_next_offset":1,
            "exception_complete":true,
            "exception_events":[{
                "array_index":1,"status":"success",
                "typed_value":worker_special_event(
                    json!({"kind":"calendar_reference","value":{"object_type":8,"instance":4}}),
                    json!({"value_type":"boolean","value":true})
                )
            }]
        });
        assert_eq!(
            invalid.push_worker_page(&bad),
            Err(CalendarEntryError::InvalidScheduleValue)
        );
    }

    #[test]
    fn calendar_import_accumulator_decodes_raw_date_list_entries_in_rust() {
        let mut accumulator = BacnetCalendarImportAccumulator::new(
            BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 6,
                object_instance: 4,
            },
            "Holiday Calendar".into(),
            None,
        )
        .unwrap();
        let page = json!({
            "device_instance":10,"object_instance":4,
            "entry_count":1,"entry_offset":0,"entry_next_offset":1,
            "entry_complete":true,
            "entries":[{
                "array_index":1,"status":"success",
                "typed_value":{"wire_hex":"a47e0c1905"}
            }]
        });
        assert!(accumulator.push_worker_page(&page).unwrap());
        let candidate = accumulator.finish().unwrap();
        assert_eq!(candidate.entries, vec![
            BacnetCalendarEntry::Date(date(126, 12, 25, 5))
        ]);
    }

    #[test]
    fn decodes_all_three_niagara_calendar_entry_choices() {
        let date_entry = json!({
            "value_type":"calendar_entry",
            "value":{"kind":"date","value":{"year":255,"month":12,"day":25,"weekday":255}}
        });
        assert_eq!(
            BacnetCalendarEntry::from_worker_typed_value(&date_entry).unwrap(),
            BacnetCalendarEntry::Date(date(255, 12, 25, 255))
        );
        let range = json!({
            "value_type":"calendar_entry",
            "value":{"kind":"date_range","value":{
                "start":{"year":126,"month":12,"day":24,"weekday":4},
                "end":{"year":126,"month":12,"day":31,"weekday":4}
            }}
        });
        assert!(matches!(
            BacnetCalendarEntry::from_worker_typed_value(&range).unwrap(),
            BacnetCalendarEntry::DateRange { .. }
        ));
        let week = json!({
            "value_type":"calendar_entry",
            "value":{"kind":"week_n_day","value":{
                "month":3,"week_of_month":2,"day_of_week":1
            }}
        });
        assert!(matches!(
            BacnetCalendarEntry::from_worker_typed_value(&week).unwrap(),
            BacnetCalendarEntry::WeekNDay { .. }
        ));
    }

    #[test]
    fn niagara_calendar_reference_discovery_reads_missing_object_names_first() {
        use crate::bacnet_server_schedule::{
            BacnetScheduleWireDailyProgram, BacnetScheduleWireException,
            BacnetScheduleWireProgram, BacnetScheduleWireWeeklyProgram, ScheduleDate,
            ScheduleDateRange, ScheduleExceptionDate, ScheduleValue, ScheduleValueType,
        };
        let program = BacnetScheduleWireProgram {
            value_type: ScheduleValueType::Boolean,
            present_value: ScheduleValue::Boolean(false),
            out_of_service: false,
            effective_period: ScheduleDateRange {
                start: ScheduleDate { year: 2026, month: 1, day: 1 },
                end: ScheduleDate { year: 2026, month: 12, day: 31 },
            },
            weekly_schedule: BacnetScheduleWireWeeklyProgram {
                days: std::array::from_fn(|_| BacnetScheduleWireDailyProgram { entries: vec![] }),
            },
            exception_schedule: vec![BacnetScheduleWireException {
                dates: vec![
                    ScheduleExceptionDate::CalendarReference { instance: 9 },
                    ScheduleExceptionDate::CalendarReference { instance: 8 },
                ],
                daily_program: BacnetScheduleWireDailyProgram { entries: vec![] },
                event_priority: 2,
            }],
            schedule_default: ScheduleValue::Boolean(false),
            list_of_object_property_references: vec![],
            priority_for_writing: 8,
            calendar_reference: Some(8),
        };
        let missing = discover_niagara_calendar_imports(&program, &[9]);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].object_type, 6);
        assert_eq!(missing[0].object_instance, 8);
        assert_eq!(missing[0].object_name_property_id, 77);
        assert_eq!(missing[0].date_list_property_id, 23);
    }

    fn calendar_import_accumulates_contiguous_date_list_pages() {
        let mut accumulator = BacnetCalendarImportAccumulator::new(
            BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 6,
                object_instance: 4,
            },
            "Holiday Calendar".into(),
            Some("Site holidays".into()),
        )
        .unwrap();
        let first = json!({
            "device_instance":10,"object_instance":4,"entry_count":2,
            "entry_offset":0,"entry_next_offset":1,"entry_complete":false,
            "entries":[{
                "array_index":1,"status":"success",
                "typed_value":{"value_type":"calendar_entry","value":{
                    "kind":"date","value":{"year":255,"month":12,"day":25,"weekday":255}
                }}
            }]
        });
        assert!(!accumulator.push_worker_page(&first).unwrap());
        let second = json!({
            "device_instance":10,"object_instance":4,"entry_count":2,
            "entry_offset":1,"entry_next_offset":2,"entry_complete":true,
            "entries":[{
                "array_index":2,"status":"success",
                "typed_value":{"value_type":"calendar_entry","value":{
                    "kind":"week_n_day","value":{"month":3,"week_of_month":2,"day_of_week":1}
                }}
            }]
        });
        assert!(accumulator.push_worker_page(&second).unwrap());
        let candidate = accumulator.finish().unwrap();
        assert_eq!(candidate.entries.len(), 2);
        assert_eq!(candidate.object_name, "Holiday Calendar");
    }

    #[test]
    fn calendar_import_rejects_gaps_failed_rows_and_invalid_dates() {
        let mut gap = BacnetCalendarImportAccumulator::new(
            BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 6,
                object_instance: 4,
            },
            "Holiday Calendar".into(),
            None,
        )
        .unwrap();
        let page = json!({
            "device_instance":10,"object_instance":4,"entry_count":2,
            "entry_offset":1,"entry_next_offset":2,"entry_complete":true,
            "entries":[{
                "array_index":2,"status":"success",
                "typed_value":{"value_type":"calendar_entry","value":{
                    "kind":"date","value":{"year":255,"month":12,"day":25,"weekday":255}
                }}
            }]
        });
        assert_eq!(
            gap.push_worker_page(&page),
            Err(CalendarEntryError::InvalidCalendarIdentity)
        );

        let mut failed = BacnetCalendarImportAccumulator::new(
            BacnetScheduleImportBinding {
                device_instance: 10,
                object_type: 6,
                object_instance: 4,
            },
            "Holiday Calendar".into(),
            None,
        )
        .unwrap();
        let bad_row = json!({
            "device_instance":10,"object_instance":4,"entry_count":1,
            "entry_offset":0,"entry_next_offset":1,"entry_complete":true,
            "entries":[{"array_index":1,"status":"read_error"}]
        });
        assert_eq!(
            failed.push_worker_page(&bad_row),
            Err(CalendarEntryError::MissingValue)
        );

        assert_eq!(
            BacnetCalendarEntry::from_worker_typed_value(&json!({
                "value_type":"calendar_entry",
                "value":{"kind":"date","value":{"year":255,"month":15,"day":25,"weekday":255}}
            })),
            Err(CalendarEntryError::InvalidDate)
        );
    }

    #[test]
    fn schedule_matchability_and_row_name_follow_niagara_contract() {
        assert!(schedule_import_is_matchable(
            6,
            BacnetScheduleComponentKind::Calendar
        ));
        assert!(!schedule_import_is_matchable(
            6,
            BacnetScheduleComponentKind::BooleanSchedule
        ));
        assert!(schedule_import_is_matchable(
            17,
            BacnetScheduleComponentKind::EnumSchedule
        ));
        assert_eq!(
            schedule_import_row_name("1st/Floor – Süd", 1),
            "$31st$2eFloor$20$u2013$20S$fcd"
        );
        assert_eq!(schedule_import_row_name("2nd/Shift", 0), "$32nd$2eShift");
        assert_eq!(schedule_import_row_name("Plant Room", 0), "Plant$20Room");
        assert_eq!(
            schedule_import_row_name("Котельная", 0),
            "$u041a$u043e$u0442$u0435$u043b$u044c$u043d$u0430$u044f"
        );
        assert_eq!(schedule_import_row_name("$literal", 0), "$24literal");
    }

    #[test]
    fn calendar_candidate_enforces_niagara_identity_and_entry_bound() {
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

        let invalid_identity = BacnetCalendarImportCandidate {
            binding: BacnetScheduleImportBinding {
                object_type: 17,
                ..candidate.binding.clone()
            },
            ..candidate.clone()
        };
        assert_eq!(
            invalid_identity.validate(),
            Err(CalendarEntryError::InvalidCalendarIdentity)
        );

        let oversized = BacnetCalendarImportCandidate {
            entries: vec![
                BacnetCalendarEntry::Date(date(126, 12, 25, 5));
                MAX_CALENDAR_ENTRIES + 1
            ],
            ..candidate
        };
        assert_eq!(
            oversized.validate(),
            Err(CalendarEntryError::TooManyEntries)
        );
    }
}

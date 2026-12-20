//! Bounded Niagara-compatible BACnet Calendar Date_List import accumulator.
//!
//! The C Worker owns BACnet transport and ASN.1 decoding. This module owns
//! ordered page validation and converts complete Calendar candidates into the
//! canonical Station model; it does not perform protocol I/O or grant writes.

use crate::station_model::BacnetCalendar;
use serde_json::Value;

pub const MAX_CALENDAR_IMPORT_ENTRIES: usize = 512;
pub const CALENDAR_IMPORT_PAGE_SIZE: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetCalendarImportBinding {
    pub driver_id: String,
    pub device_id: String,
    pub device_instance: u32,
    pub object_instance: u32,
}

impl BacnetCalendarImportBinding {
    pub fn is_valid(&self) -> bool {
        !self.driver_id.trim().is_empty()
            && !self.device_id.trim().is_empty()
            && self.device_instance <= 4_194_302
            && self.object_instance <= 4_194_302
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetCalendarImportError {
    InvalidIdentity,
    WrongDevice,
    WrongObject,
    MissingField,
    InvalidPage,
    PageGap,
    PageReadFailed,
    InvalidDateChoice,
    TooManyEntries,
    Incomplete,
}

fn number(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

fn valid_date(value: &Value) -> bool {
    let get = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|number| u8::try_from(number).ok())
    };
    let (Some(year), Some(month), Some(day), Some(weekday)) =
        (get("year"), get("month"), get("day"), get("weekday"))
    else {
        return false;
    };
    (year <= 254 || year == 255)
        && ((1..=14).contains(&month) || month == 255)
        && ((1..=34).contains(&day) || day == 255)
        && ((1..=7).contains(&weekday) || weekday == 255)
}

pub fn valid_bacnet_calendar_entry(value: &Value) -> bool {
    if value.get("value_type").and_then(Value::as_str) != Some("calendar_entry") {
        return false;
    }
    let Some(choice) = value.get("value") else {
        return false;
    };
    let Some(kind) = choice.get("kind").and_then(Value::as_str) else {
        return false;
    };
    let Some(payload) = choice.get("value") else {
        return false;
    };
    match kind {
        "date" => valid_date(payload),
        "date_range" => {
            payload.get("start").is_some_and(valid_date)
                && payload.get("end").is_some_and(valid_date)
        }
        "week_n_day" => {
            let get = |key: &str| {
                payload
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|number| u8::try_from(number).ok())
            };
            let (Some(month), Some(week), Some(day)) =
                (get("month"), get("week_of_month"), get("day_of_week"))
            else {
                return false;
            };
            ((1..=14).contains(&month) || month == 255)
                && ((1..=6).contains(&week) || week == 255)
                && ((1..=7).contains(&day) || day == 255)
        }
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetCalendarImportAccumulator {
    binding: BacnetCalendarImportBinding,
    id: String,
    name: String,
    revision: u64,
    description: Option<String>,
    entry_count: Option<usize>,
    next_offset: usize,
    entries: Vec<Value>,
}

impl BacnetCalendarImportAccumulator {
    pub fn new(
        binding: BacnetCalendarImportBinding,
        id: String,
        name: String,
        revision: u64,
        description: Option<String>,
    ) -> Result<Self, BacnetCalendarImportError> {
        if !binding.is_valid()
            || id.trim().is_empty()
            || id.len() > 128
            || name.trim().is_empty()
            || name.len() > 256
            || revision == 0
            || description.as_ref().is_some_and(|value| value.len() > 4096)
        {
            return Err(BacnetCalendarImportError::InvalidIdentity);
        }
        Ok(Self {
            binding,
            id,
            name,
            revision,
            description,
            entry_count: None,
            next_offset: 0,
            entries: Vec::new(),
        })
    }

    /// Accept one C Worker read_bacnet_calendar_details page. Offsets and
    /// array indexes are BACnet Date_List indexes: zero is the count, data
    /// entries begin at one.
    pub fn push_worker_page(&mut self, payload: &Value) -> Result<bool, BacnetCalendarImportError> {
        if number(payload, "device_instance") != Some(u64::from(self.binding.device_instance)) {
            return Err(BacnetCalendarImportError::WrongDevice);
        }
        if number(payload, "object_instance") != Some(u64::from(self.binding.object_instance)) {
            return Err(BacnetCalendarImportError::WrongObject);
        }
        let count = number(payload, "entry_count")
            .and_then(|value| usize::try_from(value).ok())
            .filter(|value| *value <= MAX_CALENDAR_IMPORT_ENTRIES)
            .ok_or(BacnetCalendarImportError::TooManyEntries)?;
        let offset = number(payload, "entry_offset")
            .and_then(|value| usize::try_from(value).ok())
            .ok_or(BacnetCalendarImportError::MissingField)?;
        let next = number(payload, "entry_next_offset")
            .and_then(|value| usize::try_from(value).ok())
            .ok_or(BacnetCalendarImportError::MissingField)?;
        let complete = payload
            .get("entry_complete")
            .and_then(Value::as_bool)
            .ok_or(BacnetCalendarImportError::MissingField)?;
        let rows = payload
            .get("entries")
            .and_then(Value::as_array)
            .ok_or(BacnetCalendarImportError::MissingField)?;
        if self.entry_count.is_some_and(|known| known != count) {
            return Err(BacnetCalendarImportError::InvalidPage);
        }
        if offset != self.next_offset {
            return Err(BacnetCalendarImportError::PageGap);
        }
        if rows.len() > CALENDAR_IMPORT_PAGE_SIZE
            || next != offset.saturating_add(rows.len())
            || next > count
            || complete != (next >= count)
            || (rows.is_empty() && offset < count)
        {
            return Err(BacnetCalendarImportError::InvalidPage);
        }
        for (index, row) in rows.iter().enumerate() {
            if number(row, "array_index") != Some((offset + index + 1) as u64) {
                return Err(BacnetCalendarImportError::PageGap);
            }
            if row.get("status").and_then(Value::as_str) != Some("success") {
                return Err(BacnetCalendarImportError::PageReadFailed);
            }
            let typed = row
                .get("typed_value")
                .ok_or(BacnetCalendarImportError::MissingField)?;
            if !valid_bacnet_calendar_entry(typed) {
                return Err(BacnetCalendarImportError::InvalidDateChoice);
            }
            self.entries.push(typed.clone());
        }
        self.entry_count = Some(count);
        self.next_offset = next;
        Ok(complete)
    }

    pub fn finish(self) -> Result<BacnetCalendar, BacnetCalendarImportError> {
        let count = self
            .entry_count
            .ok_or(BacnetCalendarImportError::Incomplete)?;
        if count != self.entries.len() || self.next_offset != count {
            return Err(BacnetCalendarImportError::Incomplete);
        }
        Ok(BacnetCalendar {
            id: self.id,
            name: self.name,
            revision: self.revision,
            driver_id: self.binding.driver_id,
            device_id: self.binding.device_id,
            device_instance: self.binding.device_instance,
            object_instance: self.binding.object_instance,
            description: self.description,
            entries: self.entries,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn binding() -> BacnetCalendarImportBinding {
        BacnetCalendarImportBinding {
            driver_id: "bacnet-driver".into(),
            device_id: "device-1001".into(),
            device_instance: 1001,
            object_instance: 4,
        }
    }

    fn row(index: u64, typed_value: Value) -> Value {
        json!({"array_index": index, "status": "success", "typed_value": typed_value})
    }

    fn date(year: u64, month: u64, day: u64, weekday: u64) -> Value {
        json!({"value_type":"calendar_entry","value":{
            "kind":"date","value":{"year":year,"month":month,"day":day,"weekday":weekday}
        }})
    }

    #[test]
    fn imports_contiguous_date_list_pages_as_one_calendar() {
        let mut import = BacnetCalendarImportAccumulator::new(
            binding(),
            "calendar-holidays".into(),
            "Holiday Calendar".into(),
            1,
            Some("Site holidays".into()),
        )
        .unwrap();
        assert!(!import
            .push_worker_page(&json!({
                "device_instance":1001,"object_instance":4,"entry_count":2,
                "entry_offset":0,"entry_next_offset":1,"entry_complete":false,
                "entries":[row(1,date(255,12,25,255))]
            }))
            .unwrap());
        assert!(import
            .push_worker_page(&json!({
                "device_instance":1001,"object_instance":4,"entry_count":2,
                "entry_offset":1,"entry_next_offset":2,"entry_complete":true,
                "entries":[row(2,json!({"value_type":"calendar_entry","value":{
                    "kind":"week_n_day","value":{"month":3,"week_of_month":2,"day_of_week":1}
                }}))]
            }))
            .unwrap());
        let calendar = import.finish().unwrap();
        assert_eq!(calendar.device_instance, 1001);
        assert_eq!(calendar.object_instance, 4);
        assert_eq!(calendar.entries.len(), 2);
    }

    #[test]
    fn rejects_gaps_failed_rows_wrong_device_and_incomplete_imports() {
        let mut gap = BacnetCalendarImportAccumulator::new(
            binding(),
            "calendar-a".into(),
            "Calendar A".into(),
            1,
            None,
        )
        .unwrap();
        assert_eq!(
            gap.push_worker_page(&json!({
                "device_instance":1001,"object_instance":4,"entry_count":2,
                "entry_offset":1,"entry_next_offset":2,"entry_complete":true,
                "entries":[row(2,date(255,1,1,255))]
            })),
            Err(BacnetCalendarImportError::PageGap)
        );

        let mut failed = BacnetCalendarImportAccumulator::new(
            binding(),
            "calendar-b".into(),
            "Calendar B".into(),
            1,
            None,
        )
        .unwrap();
        assert_eq!(
            failed.push_worker_page(&json!({
                "device_instance":1001,"object_instance":4,"entry_count":1,
                "entry_offset":0,"entry_next_offset":1,"entry_complete":true,
                "entries":[{"array_index":1,"status":"read_error"}]
            })),
            Err(BacnetCalendarImportError::PageReadFailed)
        );

        let mut wrong_device = BacnetCalendarImportAccumulator::new(
            binding(),
            "calendar-c".into(),
            "Calendar C".into(),
            1,
            None,
        )
        .unwrap();
        assert_eq!(
            wrong_device.push_worker_page(&json!({
                "device_instance":1002,"object_instance":4,"entry_count":0,
                "entry_offset":0,"entry_next_offset":0,"entry_complete":true,"entries":[]
            })),
            Err(BacnetCalendarImportError::WrongDevice)
        );

        let mut partial = BacnetCalendarImportAccumulator::new(
            binding(),
            "calendar-d".into(),
            "Calendar D".into(),
            1,
            None,
        )
        .unwrap();
        partial
            .push_worker_page(&json!({
                "device_instance":1001,"object_instance":4,"entry_count":2,
                "entry_offset":0,"entry_next_offset":1,"entry_complete":false,
                "entries":[row(1,date(255,1,1,255))]
            }))
            .unwrap();
        assert_eq!(partial.finish(), Err(BacnetCalendarImportError::Incomplete));
    }

    #[test]
    fn rejects_invalid_calendar_date_choices_and_wildcard_ranges() {
        assert!(valid_bacnet_calendar_entry(&date(255, 13, 32, 255)));
        assert!(!valid_bacnet_calendar_entry(&date(255, 15, 1, 255)));
        assert!(!valid_bacnet_calendar_entry(&json!({
            "value_type":"calendar_entry","value":{"kind":"date_range","value":{
                "start":{"year":255,"month":1,"day":1,"weekday":255},
                "end":{"year":255,"month":0,"day":1,"weekday":255}
            }}
        })));
        assert!(!valid_bacnet_calendar_entry(&json!({
            "value_type":"calendar_entry","value":{"kind":"unknown","value":{}}
        })));
    }
}

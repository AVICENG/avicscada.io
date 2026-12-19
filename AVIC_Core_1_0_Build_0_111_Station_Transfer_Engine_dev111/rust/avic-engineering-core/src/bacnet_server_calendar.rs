//! Niagara-derived BACnet Calendar object model.
//!
//! ZIP evidence identifies a dedicated BacnetCalendarDescriptor plus
//! CalendarCreator/CalendarDeletor. This native Rust model keeps Calendar
//! distinct from Schedule and generic auxiliary descriptors. BACnet protocol
//! object type 6; APDU ReadProperty/Calendar service dispatch remains separate.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::bacnet_server_contract::{
    BacnetObjectId, BacnetServerComponentBinding, BACNET_MAX_OBJECT_INSTANCE,
    BACNET_SERVER_SCHEMA_VERSION,
};

pub const BACNET_CALENDAR_OBJECT_TYPE: u16 = 6;
pub const BACNET_CALENDAR_WILDCARD: u8 = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCalendarDate {
    /// BACnet year octet: years since 1900; 255 means wildcard.
    pub year: u8,
    /// Month 1..12 or 255 wildcard.
    pub month: u8,
    /// Day 1..31 or 255 wildcard.
    pub day: u8,
    /// BACnet weekday 1..7 (Monday..Sunday) or 255 wildcard.
    pub weekday: u8,
}

/// BACnet Time value; 255 represents an unspecified octet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTime {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub hundredths: u8,
}

impl BacnetTime {
    pub fn validate(self) -> Result<(), BacnetCalendarError> {
        if (self.hour != BACNET_CALENDAR_WILDCARD && self.hour > 23)
            || (self.minute != BACNET_CALENDAR_WILDCARD && self.minute > 59)
            || (self.second != BACNET_CALENDAR_WILDCARD && self.second > 59)
            || (self.hundredths != BACNET_CALENDAR_WILDCARD && self.hundredths > 99)
        {
            return Err(BacnetCalendarError::InvalidTime);
        }
        Ok(())
    }
}

impl BacnetCalendarDate {
    pub fn validate(self) -> Result<(), BacnetCalendarError> {
        if self.month != BACNET_CALENDAR_WILDCARD && !(1..=12).contains(&self.month) {
            return Err(BacnetCalendarError::InvalidDate);
        }
        if self.day != BACNET_CALENDAR_WILDCARD && !(1..=31).contains(&self.day) {
            return Err(BacnetCalendarError::InvalidDate);
        }
        if self.weekday != BACNET_CALENDAR_WILDCARD && !(1..=7).contains(&self.weekday) {
            return Err(BacnetCalendarError::InvalidDate);
        }
        if self.year != BACNET_CALENDAR_WILDCARD
            && self.month != BACNET_CALENDAR_WILDCARD
            && self.day != BACNET_CALENDAR_WILDCARD
        {
            let year = 1900_u16 + u16::from(self.year);
            if self.day > days_in_month(year, self.month) {
                return Err(BacnetCalendarError::InvalidDate);
            }
        }
        Ok(())
    }

    pub fn matches(self, candidate: Self) -> bool {
        (self.year == BACNET_CALENDAR_WILDCARD || self.year == candidate.year)
            && (self.month == BACNET_CALENDAR_WILDCARD || self.month == candidate.month)
            && (self.day == BACNET_CALENDAR_WILDCARD || self.day == candidate.day)
            && (self.weekday == BACNET_CALENDAR_WILDCARD || self.weekday == candidate.weekday)
    }
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => {
            29
        }
        2 => 28,
        _ => 0,
    }
}

/// BACnet CalendarEntry CHOICE: date, dateRange, or weekNDay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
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
        week: u8,
        weekday: u8,
    },
}

impl BacnetCalendarEntry {
    pub fn validate(self) -> Result<(), BacnetCalendarError> {
        match self {
            Self::Date { date } => date.validate(),
            Self::DateRange { start, end } => {
                start.validate()?;
                end.validate()?;
                if start.year == BACNET_CALENDAR_WILDCARD
                    || end.year == BACNET_CALENDAR_WILDCARD
                    || start.month == BACNET_CALENDAR_WILDCARD
                    || end.month == BACNET_CALENDAR_WILDCARD
                    || start.day == BACNET_CALENDAR_WILDCARD
                    || end.day == BACNET_CALENDAR_WILDCARD
                    || start.weekday != BACNET_CALENDAR_WILDCARD
                    || end.weekday != BACNET_CALENDAR_WILDCARD
                    || date_ordinal(start) > date_ordinal(end)
                {
                    return Err(BacnetCalendarError::InvalidDateRange);
                }
                Ok(())
            }
            Self::WeekNDay {
                month,
                week,
                weekday,
            } => {
                if (month != BACNET_CALENDAR_WILDCARD && !(1..=12).contains(&month))
                    || (week != BACNET_CALENDAR_WILDCARD && !(1..=6).contains(&week))
                    || (weekday != BACNET_CALENDAR_WILDCARD && !(1..=7).contains(&weekday))
                {
                    return Err(BacnetCalendarError::InvalidWeekNDay);
                }
                Ok(())
            }
        }
    }

    pub fn matches(self, date: BacnetCalendarDate) -> bool {
        if date.validate().is_err()
            || date.year == BACNET_CALENDAR_WILDCARD
            || date.month == BACNET_CALENDAR_WILDCARD
            || date.day == BACNET_CALENDAR_WILDCARD
            || date.weekday == BACNET_CALENDAR_WILDCARD
        {
            return false;
        }
        match self {
            Self::Date { date: pattern } => pattern.matches(date),
            Self::DateRange { start, end } => {
                date_ordinal(start) <= date_ordinal(date) && date_ordinal(date) <= date_ordinal(end)
            }
            Self::WeekNDay {
                month,
                week,
                weekday,
            } => {
                (month == BACNET_CALENDAR_WILDCARD || month == date.month)
                    && (weekday == BACNET_CALENDAR_WILDCARD || weekday == date.weekday)
                    && (week == BACNET_CALENDAR_WILDCARD
                        || ((date.day - 1) / 7 + 1) == week
                        || (week == 6
                            && date.day + 7
                                > days_in_month(1900 + u16::from(date.year), date.month)))
            }
        }
    }
}

fn date_ordinal(date: BacnetCalendarDate) -> u32 {
    let year = 1900 + u32::from(date.year);
    let mut days = 0_u32;
    for y in 1900..year {
        days += if y % 400 == 0 || (y % 4 == 0 && y % 100 != 0) {
            366
        } else {
            365
        };
    }
    for month in 1..date.month {
        days += u32::from(days_in_month(year as u16, month));
    }
    days + u32::from(date.day)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCalendarDescriptor {
    pub id: BacnetObjectId,
    pub object_name: String,
    pub description: String,
    pub component: BacnetServerComponentBinding,
    pub date_list: Vec<BacnetCalendarEntry>,
    #[serde(default)]
    pub folder_id: Option<String>,
    pub revision: u64,
}

impl BacnetCalendarDescriptor {
    pub fn descriptor_slot_name(&self) -> String {
        format!("calendar_{}", self.id.instance)
    }

    pub fn validate(&self) -> Result<(), BacnetCalendarError> {
        if self.id.object_type != BACNET_CALENDAR_OBJECT_TYPE
            || self.id.instance > BACNET_MAX_OBJECT_INSTANCE
            || self.object_name.trim().is_empty()
            || self.object_name.len() > 255
            || self.component.station_id.is_empty()
            || self.component.component_id.is_empty()
            || self.component.generation == 0
            || self.revision == 0
            || self.date_list.len() > 4096
            || self
                .folder_id
                .as_ref()
                .is_some_and(|id| id.is_empty() || id.len() > 128)
        {
            return Err(BacnetCalendarError::InvalidDescriptor);
        }
        let mut entries = BTreeSet::new();
        for entry in &self.date_list {
            entry.validate()?;
            if !entries.insert(*entry) {
                return Err(BacnetCalendarError::DuplicateEntry);
            }
        }
        Ok(())
    }

    pub fn includes(&self, date: BacnetCalendarDate) -> Result<bool, BacnetCalendarError> {
        date.validate()?;
        Ok(self
            .date_list
            .iter()
            .copied()
            .any(|entry| entry.matches(date)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCalendarTable {
    pub schema_version: u16,
    #[serde(default)]
    pub descriptors: BTreeMap<String, BacnetCalendarDescriptor>,
}

impl Default for BacnetCalendarTable {
    fn default() -> Self {
        Self {
            schema_version: BACNET_SERVER_SCHEMA_VERSION,
            descriptors: BTreeMap::new(),
        }
    }
}

impl BacnetCalendarTable {
    pub fn insert(
        &mut self,
        descriptor: BacnetCalendarDescriptor,
    ) -> Result<(), BacnetCalendarError> {
        descriptor.validate()?;
        let key = format!("6:{}", descriptor.id.instance);
        if self.descriptors.contains_key(&key) {
            return Err(BacnetCalendarError::DuplicateObjectId);
        }
        if self
            .descriptors
            .values()
            .any(|existing| existing.object_name == descriptor.object_name)
        {
            return Err(BacnetCalendarError::DuplicateObjectName);
        }
        self.descriptors.insert(key, descriptor);
        Ok(())
    }
    pub fn remove(
        &mut self,
        instance: u32,
    ) -> Result<BacnetCalendarDescriptor, BacnetCalendarError> {
        self.descriptors
            .remove(&format!("6:{instance}"))
            .ok_or(BacnetCalendarError::UnknownCalendar)
    }
    pub fn validate(&self) -> Result<(), BacnetCalendarError> {
        if self.schema_version != BACNET_SERVER_SCHEMA_VERSION {
            return Err(BacnetCalendarError::UnsupportedSchemaVersion);
        }
        let mut names = BTreeSet::new();
        for (key, descriptor) in &self.descriptors {
            descriptor.validate()?;
            if key != &format!("6:{}", descriptor.id.instance) {
                return Err(BacnetCalendarError::ObjectKeyMismatch);
            }
            if !names.insert(descriptor.object_name.as_str()) {
                return Err(BacnetCalendarError::DuplicateObjectName);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetCalendarError {
    InvalidDate,
    InvalidTime,
    InvalidDateRange,
    InvalidWeekNDay,
    InvalidDescriptor,
    DuplicateEntry,
    DuplicateObjectId,
    DuplicateObjectName,
    ObjectKeyMismatch,
    UnsupportedSchemaVersion,
    UnknownCalendar,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn date(year: u8, month: u8, day: u8, weekday: u8) -> BacnetCalendarDate {
        BacnetCalendarDate {
            year,
            month,
            day,
            weekday,
        }
    }
    #[test]
    fn bacnet_time_accepts_valid_and_wildcard_octets_and_rejects_invalid_fields() {
        assert!(BacnetTime {
            hour: 23,
            minute: 59,
            second: 59,
            hundredths: 99,
        }
        .validate()
        .is_ok());
        assert!(BacnetTime {
            hour: 255,
            minute: 255,
            second: 255,
            hundredths: 255,
        }
        .validate()
        .is_ok());
        assert_eq!(
            BacnetTime {
                hour: 24,
                minute: 0,
                second: 0,
                hundredths: 0,
            }
            .validate(),
            Err(BacnetCalendarError::InvalidTime)
        );
        assert_eq!(
            BacnetTime {
                hour: 0,
                minute: 0,
                second: 0,
                hundredths: 100,
            }
            .validate(),
            Err(BacnetCalendarError::InvalidTime)
        );
    }

    #[test]
    fn calendar_entry_supports_date_wildcards_ranges_and_week_n_day() {
        let wildcard = BacnetCalendarEntry::Date {
            date: date(255, 12, 25, 255),
        };
        assert!(wildcard.matches(date(126, 12, 25, 5)));
        let range = BacnetCalendarEntry::DateRange {
            start: date(126, 1, 1, 255),
            end: date(126, 12, 31, 255),
        };
        assert!(range.validate().is_ok());
        assert!(range.matches(date(126, 6, 15, 1)));
        assert!(!range.matches(date(127, 1, 1, 2)));
        let week = BacnetCalendarEntry::WeekNDay {
            month: 3,
            week: 2,
            weekday: 1,
        };
        assert!(week.validate().is_ok());
        assert!(week.matches(date(126, 3, 9, 1)));
    }
    #[test]
    fn rejects_impossible_dates_and_reversed_ranges() {
        assert_eq!(
            date(125, 2, 29, 255).validate(),
            Err(BacnetCalendarError::InvalidDate)
        );
        let reversed = BacnetCalendarEntry::DateRange {
            start: date(126, 12, 31, 255),
            end: date(126, 1, 1, 255),
        };
        assert_eq!(
            reversed.validate(),
            Err(BacnetCalendarError::InvalidDateRange)
        );
    }
    #[test]
    fn table_validates_identity_and_round_trips() {
        let mut table = BacnetCalendarTable::default();
        let descriptor = BacnetCalendarDescriptor {
            id: BacnetObjectId {
                object_type: 6,
                instance: 7,
            },
            object_name: "HolidayCalendar".into(),
            description: String::new(),
            component: BacnetServerComponentBinding {
                station_id: "station-1".into(),
                component_id: "calendar.holidays".into(),
                generation: 1,
            },
            date_list: vec![BacnetCalendarEntry::Date {
                date: date(255, 1, 1, 255),
            }],
            folder_id: None,
            revision: 1,
        };
        table.insert(descriptor).unwrap();
        let decoded: BacnetCalendarTable =
            serde_json::from_str(&serde_json::to_string(&table).unwrap()).unwrap();
        decoded.validate().unwrap();
        assert!(decoded
            .descriptors
            .values()
            .next()
            .unwrap()
            .includes(date(126, 1, 1, 4))
            .unwrap());
    }
}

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

/// Exact BCalendarCreator.getSupportedInitialValue() property sequence
/// extracted from Niagara bacnet-rt.jar (Calendar Creator).
pub const NIAGARA_CALENDAR_CREATOR_INITIAL_PROPERTIES: [u32; 3] = [77, 28, 23];

/// Exact BCalendarCreator.getSupportedProperty() property sequence.
pub const NIAGARA_CALENDAR_CREATOR_SUPPORTED_PROPERTIES: [u32; 7] = [77, 28, 23, 75, 79, 85, 371];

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
    /// Niagara CalendarCreator batch path: validate and stage every proposed
    /// Calendar before replacing the table. A duplicate object ID/name or an
    /// invalid Date_List rejects the complete batch.
    pub fn insert_many(
        &mut self,
        descriptors: &[BacnetCalendarDescriptor],
    ) -> Result<Vec<BacnetObjectId>, BacnetCalendarError> {
        if descriptors.is_empty() {
            return Err(BacnetCalendarError::EmptyBatch);
        }
        let mut candidate = self.clone();
        let mut inserted = Vec::with_capacity(descriptors.len());
        for descriptor in descriptors {
            candidate.insert(descriptor.clone())?;
            inserted.push(descriptor.id);
        }
        candidate.validate()?;
        *self = candidate;
        Ok(inserted)
    }

    /// Niagara CalendarDeletor batch path. All object revisions are checked
    /// before the cloned table is changed, so stale/missing rows cannot cause
    /// a partially deleted manager table.
    pub fn remove_many_if_revision(
        &mut self,
        selections: &[(u32, u64)],
    ) -> Result<Vec<BacnetCalendarDescriptor>, BacnetCalendarError> {
        if selections.is_empty() {
            return Err(BacnetCalendarError::EmptyBatch);
        }
        let mut instances = BTreeSet::new();
        for (instance, expected_revision) in selections {
            if !instances.insert(*instance) {
                return Err(BacnetCalendarError::DuplicateObjectId);
            }
            self.check_descriptor_revision(*instance, *expected_revision)?;
        }

        let mut candidate = self.clone();
        let mut removed = Vec::with_capacity(selections.len());
        for (instance, _) in selections {
            removed.push(candidate.remove(*instance)?);
        }
        candidate.validate()?;
        *self = candidate;
        Ok(removed)
    }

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
    /// Replace the complete Date_List as one validated descriptor revision.
    /// The caller is the Station command/audit boundary, not the C Worker.
    pub fn replace_date_list(
        &mut self,
        instance: u32,
        entries: Vec<BacnetCalendarEntry>,
    ) -> Result<u64, BacnetCalendarError> {
        if entries.len() > 4096 {
            return Err(BacnetCalendarError::TooManyEntries);
        }
        let key = format!("6:{instance}");
        let mut candidate = self
            .descriptors
            .get(&key)
            .cloned()
            .ok_or(BacnetCalendarError::UnknownCalendar)?;
        candidate.date_list = entries;
        candidate.revision = candidate
            .revision
            .checked_add(1)
            .ok_or(BacnetCalendarError::RevisionExhausted)?;
        candidate.validate()?;
        self.descriptors.insert(key, candidate.clone());
        Ok(candidate.revision)
    }

    /// Niagara AddListElement behavior: decode/validate all entries first,
    /// append only entries not already equivalent to a Date_List member.
    pub fn add_date_list_entries(
        &mut self,
        instance: u32,
        entries: &[BacnetCalendarEntry],
    ) -> Result<u64, BacnetCalendarError> {
        if entries.is_empty() {
            return Err(BacnetCalendarError::EmptyListChange);
        }
        let key = format!("6:{instance}");
        let mut candidate = self
            .descriptors
            .get(&key)
            .cloned()
            .ok_or(BacnetCalendarError::UnknownCalendar)?;
        for entry in entries {
            entry.validate()?;
        }
        let mut changed = false;
        for entry in entries {
            if !candidate.date_list.contains(entry) {
                if candidate.date_list.len() >= 4096 {
                    return Err(BacnetCalendarError::TooManyEntries);
                }
                candidate.date_list.push(*entry);
                changed = true;
            }
        }
        if !changed {
            return Ok(candidate.revision);
        }
        candidate.revision = candidate
            .revision
            .checked_add(1)
            .ok_or(BacnetCalendarError::RevisionExhausted)?;
        candidate.validate()?;
        self.descriptors.insert(key, candidate.clone());
        Ok(candidate.revision)
    }

    /// Niagara RemoveListElement validates that every requested entry exists
    /// before removing any entry; a missing member leaves Date_List unchanged.
    pub fn remove_date_list_entries(
        &mut self,
        instance: u32,
        entries: &[BacnetCalendarEntry],
    ) -> Result<u64, BacnetCalendarError> {
        if entries.is_empty() {
            return Err(BacnetCalendarError::EmptyListChange);
        }
        let key = format!("6:{instance}");
        let mut candidate = self
            .descriptors
            .get(&key)
            .cloned()
            .ok_or(BacnetCalendarError::UnknownCalendar)?;
        for entry in entries {
            entry.validate()?;
            if !candidate.date_list.contains(entry) {
                return Err(BacnetCalendarError::EntryNotFound);
            }
        }
        let removals: BTreeSet<BacnetCalendarEntry> = entries.iter().copied().collect();
        let original_len = candidate.date_list.len();
        candidate
            .date_list
            .retain(|entry| !removals.contains(entry));
        if candidate.date_list.len() == original_len {
            return Ok(candidate.revision);
        }
        candidate.revision = candidate
            .revision
            .checked_add(1)
            .ok_or(BacnetCalendarError::RevisionExhausted)?;
        candidate.validate()?;
        self.descriptors.insert(key, candidate.clone());
        Ok(candidate.revision)
    }

    /// Optimistic-concurrency variants used by Station commands. Niagara
    /// Workbench edits carry the descriptor revision observed when opened.
    pub fn replace_date_list_if_revision(
        &mut self,
        instance: u32,
        expected_revision: u64,
        entries: Vec<BacnetCalendarEntry>,
    ) -> Result<u64, BacnetCalendarError> {
        self.check_descriptor_revision(instance, expected_revision)?;
        self.replace_date_list(instance, entries)
    }

    pub fn add_date_list_entries_if_revision(
        &mut self,
        instance: u32,
        expected_revision: u64,
        entries: &[BacnetCalendarEntry],
    ) -> Result<u64, BacnetCalendarError> {
        self.check_descriptor_revision(instance, expected_revision)?;
        self.add_date_list_entries(instance, entries)
    }

    pub fn remove_date_list_entries_if_revision(
        &mut self,
        instance: u32,
        expected_revision: u64,
        entries: &[BacnetCalendarEntry],
    ) -> Result<u64, BacnetCalendarError> {
        self.check_descriptor_revision(instance, expected_revision)?;
        self.remove_date_list_entries(instance, entries)
    }

    pub fn remove_if_revision(
        &mut self,
        instance: u32,
        expected_revision: u64,
    ) -> Result<BacnetCalendarDescriptor, BacnetCalendarError> {
        self.check_descriptor_revision(instance, expected_revision)?;
        self.remove(instance)
    }

    fn check_descriptor_revision(
        &self,
        instance: u32,
        expected_revision: u64,
    ) -> Result<(), BacnetCalendarError> {
        let key = format!("6:{instance}");
        let descriptor = self
            .descriptors
            .get(&key)
            .ok_or(BacnetCalendarError::UnknownCalendar)?;
        if descriptor.revision != expected_revision {
            return Err(BacnetCalendarError::StaleRevision);
        }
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
    TooManyEntries,
    EmptyListChange,
    EntryNotFound,
    RevisionExhausted,
    DuplicateObjectId,
    DuplicateObjectName,
    ObjectKeyMismatch,
    UnsupportedSchemaVersion,
    UnknownCalendar,
    StaleRevision,
    EmptyBatch,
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
    fn niagara_calendar_creator_property_contract_matches_extracted_bytecode() {
        assert_eq!(NIAGARA_CALENDAR_CREATOR_INITIAL_PROPERTIES, [77, 28, 23]);
        assert_eq!(
            NIAGARA_CALENDAR_CREATOR_SUPPORTED_PROPERTIES,
            [77, 28, 23, 75, 79, 85, 371]
        );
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
    fn descriptor(instance: u32, entries: Vec<BacnetCalendarEntry>) -> BacnetCalendarDescriptor {
        BacnetCalendarDescriptor {
            id: BacnetObjectId {
                object_type: BACNET_CALENDAR_OBJECT_TYPE,
                instance,
            },
            object_name: format!("calendar-{instance}"),
            description: String::new(),
            component: BacnetServerComponentBinding {
                station_id: "station".into(),
                component_id: format!("calendar-{instance}"),
                generation: 1,
            },
            date_list: entries,
            folder_id: None,
            revision: 1,
        }
    }

    #[test]
    fn calendar_creator_batch_is_atomic_for_duplicate_identity_and_name() {
        let mut table = BacnetCalendarTable::default();
        let first = descriptor(10, vec![]);
        let second = descriptor(11, vec![]);
        assert_eq!(
            table.insert_many(&[first.clone(), second.clone()]),
            Ok(vec![first.id, second.id])
        );
        let before = table.clone();
        let duplicate_name = descriptor(12, vec![]);
        assert_eq!(
            table.insert_many(&[descriptor(13, vec![]), duplicate_name]),
            Err(BacnetCalendarError::DuplicateObjectName)
        );
        assert_eq!(table, before);
        assert_eq!(
            table.insert_many(&[descriptor(10, vec![])]),
            Err(BacnetCalendarError::DuplicateObjectId)
        );
        assert_eq!(table, before);
    }

    #[test]
    fn calendar_deletor_batch_checks_all_revisions_before_removal() {
        let mut table = BacnetCalendarTable::default();
        table.insert(descriptor(20, vec![])).unwrap();
        table.insert(descriptor(21, vec![])).unwrap();
        let before = table.clone();
        assert_eq!(
            table.remove_many_if_revision(&[(20, 1), (21, 2)]),
            Err(BacnetCalendarError::StaleRevision)
        );
        assert_eq!(table, before);
        let removed = table.remove_many_if_revision(&[(20, 1), (21, 1)]).unwrap();
        assert_eq!(removed.len(), 2);
        assert!(table.descriptors.is_empty());
    }

    #[test]
    fn date_list_replace_add_and_remove_follow_niagara_atomic_list_semantics() {
        let first = BacnetCalendarEntry::Date {
            date: BacnetCalendarDate {
                year: 126,
                month: 12,
                day: 25,
                weekday: BACNET_CALENDAR_WILDCARD,
            },
        };
        let second = BacnetCalendarEntry::WeekNDay {
            month: 1,
            week: 2,
            weekday: 1,
        };
        let mut table = BacnetCalendarTable::default();
        table.insert(descriptor(4, vec![first])).unwrap();

        assert_eq!(table.add_date_list_entries(4, &[first, second]), Ok(2));
        assert_eq!(table.descriptors["6:4"].date_list, vec![first, second]);
        assert_eq!(
            table.add_date_list_entries(4, &[first]),
            Ok(2),
            "Niagara add ignores an already-equivalent entry"
        );

        let missing = BacnetCalendarEntry::Date {
            date: BacnetCalendarDate {
                year: 126,
                month: 12,
                day: 31,
                weekday: BACNET_CALENDAR_WILDCARD,
            },
        };
        let before = table.clone();
        assert_eq!(
            table.remove_date_list_entries(4, &[first, missing]),
            Err(BacnetCalendarError::EntryNotFound)
        );
        assert_eq!(
            table, before,
            "remove must not partially mutate the Date_List"
        );

        assert_eq!(table.remove_date_list_entries(4, &[first]), Ok(3));
        assert_eq!(table.descriptors["6:4"].date_list, vec![second]);

        let before_replace = table.clone();
        let invalid = BacnetCalendarEntry::WeekNDay {
            month: 13,
            week: 2,
            weekday: 1,
        };
        assert_eq!(
            table.replace_date_list(4, vec![invalid]),
            Err(BacnetCalendarError::InvalidWeekNDay)
        );
        assert_eq!(table, before_replace);
        assert_eq!(table.replace_date_list(4, vec![first]), Ok(4));
        assert_eq!(table.descriptors["6:4"].date_list, vec![first]);
    }
}

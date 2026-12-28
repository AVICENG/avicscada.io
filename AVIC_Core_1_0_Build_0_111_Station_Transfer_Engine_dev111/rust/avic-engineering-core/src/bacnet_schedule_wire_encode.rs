//! Rust-owned BACnet Schedule property encoder.
//!
//! Produces BACnet application/context-tagged property payloads. The C worker
//! is intended to receive these bytes unchanged and only place them in APDUs.
use crate::bacnet_server_calendar::{BacnetCalendarDate, BacnetCalendarEntry};
use crate::bacnet_server_schedule::{
    BacnetScheduleWireDailyProgram, BacnetScheduleWireException, BacnetScheduleWireProgram,
    BacnetScheduleWireTimeValue, ScheduleExceptionDate, ScheduleValue, ScheduleValueType,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleEncodeError {
    InvalidProgram,
    InvalidValue,
    CapacityExceeded,
}

const MAX_PROPERTY_BYTES: usize = 65_536;

fn push_len(out: &mut Vec<u8>, tag: u8, len: usize) -> Result<(), ScheduleEncodeError> {
    if len <= 4 {
        out.push((tag << 4) | len as u8);
    } else {
        out.push((tag << 4) | 5);
        if len <= 253 {
            out.push(len as u8);
        } else if len <= u16::MAX as usize {
            out.push(254);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        } else if len <= 0x00ff_ffff {
            out.push(255);
            out.extend_from_slice(&[(len >> 16) as u8, (len >> 8) as u8, len as u8]);
        } else {
            return Err(ScheduleEncodeError::CapacityExceeded);
        }
    }
    Ok(())
}

fn context_open(out: &mut Vec<u8>, tag: u8) {
    out.push((tag << 4) | 0x0e);
}
fn context_close(out: &mut Vec<u8>, tag: u8) {
    out.push((tag << 4) | 0x0f);
}
fn context_primitive(out: &mut Vec<u8>, tag: u8, bytes: &[u8]) -> Result<(), ScheduleEncodeError> {
    if tag > 14 || bytes.len() > 65_536 {
        return Err(ScheduleEncodeError::CapacityExceeded);
    }
    push_len(out, tag, bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(())
}

fn unsigned_bytes(value: u32) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let first = bytes.iter().position(|b| *b != 0).unwrap_or(3);
    bytes[first..].to_vec()
}

fn signed_bytes(value: i32) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let mut first = 0;
    while first < 3
        && ((bytes[first] == 0 && bytes[first + 1] & 0x80 == 0)
            || (bytes[first] == 0xff && bytes[first + 1] & 0x80 != 0))
    {
        first += 1;
    }
    bytes[first..].to_vec()
}

fn application_value(
    value: &ScheduleValue,
    expected: ScheduleValueType,
    out: &mut Vec<u8>,
) -> Result<(), ScheduleEncodeError> {
    match value {
        ScheduleValue::Null => out.push(0x00),
        ScheduleValue::Boolean(v) if expected == ScheduleValueType::Boolean => {
            out.push(0x10 | u8::from(*v))
        }
        ScheduleValue::Unsigned(v)
            if matches!(
                expected,
                ScheduleValueType::Unsigned | ScheduleValueType::Enumerated
            ) =>
        {
            let bytes = unsigned_bytes(*v);
            push_len(out, 2, bytes.len())?;
            out.extend_from_slice(&bytes);
        }
        ScheduleValue::Signed(v)
            if matches!(
                expected,
                ScheduleValueType::Signed | ScheduleValueType::Enumerated
            ) =>
        {
            let bytes = signed_bytes(*v);
            push_len(out, 3, bytes.len())?;
            out.extend_from_slice(&bytes);
        }
        ScheduleValue::Real(v)
            if expected == ScheduleValueType::Real && v.is_finite() && (*v as f32).is_finite() =>
        {
            out.push(0x44);
            out.extend_from_slice(&(*v as f32).to_bits().to_be_bytes());
        }
        ScheduleValue::Enumerated(v) if expected == ScheduleValueType::Enumerated => {
            let bytes = unsigned_bytes(*v);
            push_len(out, 9, bytes.len())?;
            out.extend_from_slice(&bytes);
        }
        ScheduleValue::String(v)
            if expected == ScheduleValueType::String
                && v.len() <= 4096
                && !v.as_bytes().contains(&0) =>
        {
            let mut bytes = Vec::with_capacity(v.len() + 1);
            bytes.push(5); // UTF-8 character set
            bytes.extend_from_slice(v.as_bytes());
            push_len(out, 7, bytes.len())?;
            out.extend_from_slice(&bytes);
        }
        _ => return Err(ScheduleEncodeError::InvalidValue),
    }
    if out.len() > MAX_PROPERTY_BYTES {
        return Err(ScheduleEncodeError::CapacityExceeded);
    }
    Ok(())
}

fn time_value(
    value: &BacnetScheduleWireTimeValue,
    expected: ScheduleValueType,
    out: &mut Vec<u8>,
) -> Result<(), ScheduleEncodeError> {
    value
        .validate(expected)
        .map_err(|_| ScheduleEncodeError::InvalidValue)?;
    out.push(0xb4); // application TIME, four octets
    out.extend_from_slice(&[
        value.time.hour,
        value.time.minute,
        value.time.second,
        value.time.hundredths,
    ]);
    application_value(&value.value, expected, out)
}

fn daily(
    value: &BacnetScheduleWireDailyProgram,
    expected: ScheduleValueType,
    out: &mut Vec<u8>,
) -> Result<(), ScheduleEncodeError> {
    value
        .validate(expected)
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    context_open(out, 0);
    for entry in &value.entries {
        time_value(entry, expected, out)?;
    }
    context_close(out, 0);
    Ok(())
}

/// Encode Weekly_Schedule's seven Monday-through-Sunday DailySchedule values.

/// Encode one one-based Weekly_Schedule array element (a DailySchedule).
pub fn encode_weekly_schedule_day(
    program: &BacnetScheduleWireProgram,
    one_based_index: u32,
) -> Result<Vec<u8>, ScheduleEncodeError> {
    program
        .validate()
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    if !(1..=7).contains(&one_based_index) {
        return Err(ScheduleEncodeError::InvalidProgram);
    }
    let mut out = Vec::new();
    daily(
        &program.weekly_schedule.days[(one_based_index - 1) as usize],
        program.value_type,
        &mut out,
    )?;
    Ok(out)
}

pub fn encode_weekly_schedule(
    program: &BacnetScheduleWireProgram,
) -> Result<Vec<u8>, ScheduleEncodeError> {
    program
        .validate()
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    let mut out = Vec::new();
    for day in &program.weekly_schedule.days {
        daily(day, program.value_type, &mut out)?;
    }
    if out.len() > MAX_PROPERTY_BYTES {
        return Err(ScheduleEncodeError::CapacityExceeded);
    }
    Ok(out)
}

fn date_octets(date: BacnetCalendarDate) -> [u8; 4] {
    [date.year, date.month, date.day, date.weekday]
}

fn application_date_range(
    start: crate::bacnet_server_schedule::ScheduleDate,
    end: crate::bacnet_server_schedule::ScheduleDate,
    out: &mut Vec<u8>,
) -> Result<(), ScheduleEncodeError> {
    fn year_octet(year: u16) -> Result<u8, ScheduleEncodeError> {
        if year == 2155 {
            Ok(255)
        } else if (1900..=2154).contains(&year) {
            Ok((year - 1900) as u8)
        } else {
            Err(ScheduleEncodeError::InvalidProgram)
        }
    }
    // Niagara ScheduleSupport0.encodeDateRange(..., AsnOutput) writes
    // two application Date values directly (it does not emit the extended
    // application DateRange tag). CalendarEntry.DateRange uses context tag 1.
    out.push(0xa4);
    out.extend_from_slice(&[year_octet(start.year)?, start.month, start.day, 255]);
    out.push(0xa4);
    out.extend_from_slice(&[year_octet(end.year)?, end.month, end.day, 255]);
    if out.len() > MAX_PROPERTY_BYTES {
        return Err(ScheduleEncodeError::CapacityExceeded);
    }
    Ok(())
}

/// Encode Schedule.Effective_Period exactly as Niagara writes its two application Date values.
pub fn encode_effective_period(
    program: &BacnetScheduleWireProgram,
) -> Result<Vec<u8>, ScheduleEncodeError> {
    program
        .validate()
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    let mut out = Vec::with_capacity(11);
    application_date_range(
        program.effective_period.start,
        program.effective_period.end,
        &mut out,
    )?;
    Ok(out)
}

/// Encode one one-based Calendar.Date_List array element.
pub fn encode_calendar_date_list_entry(
    entries: &[BacnetCalendarEntry],
    one_based_index: u32,
) -> Result<Vec<u8>, ScheduleEncodeError> {
    if one_based_index == 0 {
        return Err(ScheduleEncodeError::InvalidProgram);
    }
    let entry = entries
        .get((one_based_index - 1) as usize)
        .copied()
        .ok_or(ScheduleEncodeError::InvalidProgram)?;
    let mut out = Vec::new();
    calendar_entry(entry, &mut out)?;
    Ok(out)
}

/// Encode Calendar.Date_List as the ordered CalendarEntry CHOICE sequence.
pub fn encode_calendar_date_list(
    entries: &[BacnetCalendarEntry],
) -> Result<Vec<u8>, ScheduleEncodeError> {
    if entries.len() > 4096 {
        return Err(ScheduleEncodeError::CapacityExceeded);
    }
    let mut out = Vec::new();
    for entry in entries {
        calendar_entry(*entry, &mut out)?;
        if out.len() > MAX_PROPERTY_BYTES {
            return Err(ScheduleEncodeError::CapacityExceeded);
        }
    }
    Ok(out)
}

fn encode_unsigned_application(
    value: u32,
    tag: u8,
    out: &mut Vec<u8>,
) -> Result<(), ScheduleEncodeError> {
    let bytes = unsigned_bytes(value);
    push_len(out, tag, bytes.len())?;
    out.extend_from_slice(&bytes);
    if out.len() > MAX_PROPERTY_BYTES {
        return Err(ScheduleEncodeError::CapacityExceeded);
    }
    Ok(())
}

/// Encode one one-based Schedule.List_Of_Object_Property_References element.
pub fn encode_object_property_reference_entry(
    references: &[crate::bacnet_server_schedule::ScheduleObjectPropertyReference],
    one_based_index: u32,
) -> Result<Vec<u8>, ScheduleEncodeError> {
    if one_based_index == 0 {
        return Err(ScheduleEncodeError::InvalidProgram);
    }
    let reference = references
        .get((one_based_index - 1) as usize)
        .ok_or(ScheduleEncodeError::InvalidProgram)?;
    encode_object_property_references(std::slice::from_ref(reference))
}

/// Encode Schedule.List_Of_Object_Property_References using BACnet context
/// fields: object identifier [0], property identifier [1], optional array [2].
pub fn encode_object_property_references(
    references: &[crate::bacnet_server_schedule::ScheduleObjectPropertyReference],
) -> Result<Vec<u8>, ScheduleEncodeError> {
    if references.is_empty() || references.len() > 4096 {
        return Err(ScheduleEncodeError::InvalidProgram);
    }
    let mut out = Vec::new();
    for reference in references {
        if reference.object_instance > 4_194_303 || reference.object_type > 1023 {
            return Err(ScheduleEncodeError::InvalidProgram);
        }
        let object_id = (u32::from(reference.object_type) << 22) | reference.object_instance;
        context_primitive(&mut out, 0, &object_id.to_be_bytes())?;
        let property = unsigned_bytes(reference.property_id);
        context_primitive(&mut out, 1, &property)?;
        if let Some(index) = reference.array_index {
            let bytes = unsigned_bytes(index);
            context_primitive(&mut out, 2, &bytes)?;
        }
        if out.len() > MAX_PROPERTY_BYTES {
            return Err(ScheduleEncodeError::CapacityExceeded);
        }
    }
    Ok(out)
}

/// Encode the scalar Schedule properties owned by the Rust Schedule model.
pub fn encode_schedule_scalar_property(
    program: &BacnetScheduleWireProgram,
    property_id: u32,
) -> Result<Vec<u8>, ScheduleEncodeError> {
    program
        .validate()
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    let mut out = Vec::new();
    match property_id {
        85 => application_value(&program.present_value, program.value_type, &mut out)?,
        174 => application_value(&program.schedule_default, program.value_type, &mut out)?,
        88 => encode_unsigned_application(u32::from(program.priority_for_writing), 2, &mut out)?,
        _ => return Err(ScheduleEncodeError::InvalidProgram),
    }
    Ok(out)
}

fn calendar_entry(
    entry: BacnetCalendarEntry,
    out: &mut Vec<u8>,
) -> Result<(), ScheduleEncodeError> {
    entry
        .validate()
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    match entry {
        BacnetCalendarEntry::Date { date } => context_primitive(out, 0, &date_octets(date))?,
        BacnetCalendarEntry::DateRange { start, end } => {
            context_open(out, 1);
            out.push(0xa4);
            out.extend_from_slice(&date_octets(start));
            out.push(0xa4);
            out.extend_from_slice(&date_octets(end));
            context_close(out, 1);
        }
        BacnetCalendarEntry::WeekNDay {
            month,
            week,
            weekday,
        } => {
            context_primitive(out, 2, &[month, week, weekday])?;
        }
    }
    Ok(())
}

fn schedule_date_octets(
    date: crate::bacnet_server_schedule::ScheduleDate,
) -> Result<[u8; 4], ScheduleEncodeError> {
    let year = if date.year == 2155 {
        255
    } else if (1900..=2154).contains(&date.year) {
        (date.year - 1900) as u8
    } else {
        return Err(ScheduleEncodeError::InvalidProgram);
    };
    Ok([year, date.month, date.day, 255])
}

fn special_event(
    event: &BacnetScheduleWireException,
    expected: ScheduleValueType,
    out: &mut Vec<u8>,
) -> Result<(), ScheduleEncodeError> {
    if event.dates.is_empty()
        || event.dates.len() > 256
        || !(1..=16).contains(&event.event_priority)
    {
        return Err(ScheduleEncodeError::InvalidProgram);
    }
    event
        .daily_program
        .validate(expected)
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    context_open(out, 0); // SpecialEvent.period
    for date in &event.dates {
        match date {
            ScheduleExceptionDate::CalendarEntry { entry } => {
                context_open(out, 0);
                calendar_entry(*entry, out)?;
                context_close(out, 0);
            }
            ScheduleExceptionDate::CalendarReference { instance } => {
                let encoded = (6u32 << 22) | *instance;
                context_primitive(out, 1, &encoded.to_be_bytes())?;
            }
            ScheduleExceptionDate::DateRange { range } => {
                context_open(out, 2);
                context_primitive(out, 0, &schedule_date_octets(range.start)?)?;
                context_primitive(out, 1, &schedule_date_octets(range.end)?)?;
                context_close(out, 2);
            }
        }
    }
    context_close(out, 0);
    context_open(out, 2); // listOfTimeValues
    daily_entries(&event.daily_program, expected, out)?;
    context_close(out, 2);
    context_primitive(out, 3, &[event.event_priority])?;
    Ok(())
}

fn daily_entries(
    value: &BacnetScheduleWireDailyProgram,
    expected: ScheduleValueType,
    out: &mut Vec<u8>,
) -> Result<(), ScheduleEncodeError> {
    value
        .validate(expected)
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    for entry in &value.entries {
        time_value(entry, expected, out)?;
    }
    Ok(())
}

/// Encode one one-based Exception_Schedule array element.
pub fn encode_exception_schedule_entry(
    program: &BacnetScheduleWireProgram,
    one_based_index: u32,
) -> Result<Vec<u8>, ScheduleEncodeError> {
    program
        .validate()
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    if one_based_index == 0 {
        return Err(ScheduleEncodeError::InvalidProgram);
    }
    let event = program
        .exception_schedule
        .get((one_based_index - 1) as usize)
        .ok_or(ScheduleEncodeError::InvalidProgram)?;
    let mut out = Vec::new();
    special_event(event, program.value_type, &mut out)?;
    Ok(out)
}

/// Encode Exception_Schedule's SpecialEvent sequence.
pub fn encode_exception_schedule(
    program: &BacnetScheduleWireProgram,
) -> Result<Vec<u8>, ScheduleEncodeError> {
    program
        .validate()
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    let mut out = Vec::new();
    for event in &program.exception_schedule {
        special_event(event, program.value_type, &mut out)?;
        if out.len() > MAX_PROPERTY_BYTES {
            return Err(ScheduleEncodeError::CapacityExceeded);
        }
    }
    Ok(out)
}

/// Port the legacy minute-resolution Schedule descriptor to the same Rust
/// wire encoder. Sub-minute precision is explicitly zero because the legacy
/// Station model cannot represent it; full-precision imports use wire_program.
pub fn encode_legacy_schedule_property(
    program: &crate::bacnet_server_schedule::BacnetScheduleProgram,
    property_id: u32,
    array_index: Option<u32>,
) -> Result<Option<Vec<u8>>, ScheduleEncodeError> {
    use crate::bacnet_server_schedule::{
        BacnetScheduleTime, BacnetScheduleWireDailyProgram, BacnetScheduleWireException,
        BacnetScheduleWireProgram, BacnetScheduleWireTimeValue,
    };
    program
        .validate()
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    if array_index == Some(0) {
        return Ok(None);
    }
    let daily = |source: &crate::bacnet_server_schedule::ScheduleDailyProgram| {
        BacnetScheduleWireDailyProgram {
            entries: source
                .entries
                .iter()
                .map(|entry| BacnetScheduleWireTimeValue {
                    time: BacnetScheduleTime {
                        hour: (entry.minute_of_day / 60) as u8,
                        minute: (entry.minute_of_day % 60) as u8,
                        second: 0,
                        hundredths: 0,
                        unspecified: false,
                    },
                    value: entry.value.clone(),
                })
                .collect(),
        }
    };
    let wire = BacnetScheduleWireProgram {
        value_type: program.value_type,
        present_value: program.schedule_default.clone(),
        out_of_service: false,
        effective_period: program.effective_period.clone(),
        weekly_schedule: crate::bacnet_server_schedule::BacnetScheduleWireWeeklyProgram {
            days: std::array::from_fn(|index| daily(&program.weekly_schedule[index])),
        },
        exception_schedule: program
            .exception_schedule
            .iter()
            .map(|event| BacnetScheduleWireException {
                dates: event.dates.clone(),
                daily_program: daily(&event.daily_program),
                event_priority: event.event_priority,
            })
            .collect(),
        schedule_default: program.schedule_default.clone(),
        list_of_object_property_references: program.list_of_object_property_references.clone(),
        priority_for_writing: program.priority_for_writing,
        calendar_reference: program.calendar_reference,
    };
    let bytes = match (property_id, array_index) {
        (32, None) => encode_effective_period(&wire)?,
        (38, None) => encode_exception_schedule(&wire)?,
        (38, Some(index)) => encode_exception_schedule_entry(&wire, index)?,
        (54, None) => encode_object_property_references(&wire.list_of_object_property_references)?,
        (54, Some(index)) => {
            encode_object_property_reference_entry(&wire.list_of_object_property_references, index)?
        }
        (88 | 174, None) => encode_schedule_scalar_property(&wire, property_id)?,
        (123, None) => encode_weekly_schedule(&wire)?,
        (123, Some(index)) => encode_weekly_schedule_day(&wire, index)?,
        // Present_Value is a live Station output and is not synthesized from
        // Schedule_Default or the engineering program.
        _ => return Ok(None),
    };
    Ok(Some(bytes))
}

/// One remote BACnet WriteProperty operation produced by Niagara's
/// BBacnetScheduleDeviceExt.sendSchedule/sendCalendar implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetScheduleRemotePropertyWrite {
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub encoded_value: Vec<u8>,
}

/// Bulk writes are attempted first. Niagara falls back to per-day
/// Weekly_Schedule writes and indexed Exception_Schedule writes on failure.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BacnetScheduleRemoteWritePlan {
    pub bulk_writes: Vec<BacnetScheduleRemotePropertyWrite>,
    pub weekly_fallback: Vec<BacnetScheduleRemotePropertyWrite>,
    pub exception_fallback: Vec<BacnetScheduleRemotePropertyWrite>,
}

/// Port of Niagara BBacnetScheduleDeviceExt.sendSchedule:
/// Schedule_Default is sent only at protocol revision 4+, then Weekly_Schedule
/// and Exception_Schedule. Skip-write flags are honored before planning.
pub fn build_niagara_schedule_remote_write_plan(
    program: &BacnetScheduleWireProgram,
    protocol_revision: u8,
    skip_write_properties: &[u32],
) -> Result<BacnetScheduleRemoteWritePlan, ScheduleEncodeError> {
    program
        .validate()
        .map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    let skipped = |property_id: u32| skip_write_properties.contains(&property_id);
    let mut plan = BacnetScheduleRemoteWritePlan::default();

    if protocol_revision >= 4 && !skipped(174) {
        plan.bulk_writes.push(BacnetScheduleRemotePropertyWrite {
            property_id: 174,
            array_index: None,
            encoded_value: encode_schedule_scalar_property(program, 174)?,
        });
    }

    if !skipped(123) {
        plan.bulk_writes.push(BacnetScheduleRemotePropertyWrite {
            property_id: 123,
            array_index: None,
            encoded_value: encode_weekly_schedule(program)?,
        });
        for index in 1..=7 {
            plan.weekly_fallback
                .push(BacnetScheduleRemotePropertyWrite {
                    property_id: 123,
                    array_index: Some(index),
                    encoded_value: encode_weekly_schedule_day(program, index)?,
                });
        }
    }

    if !skipped(38) {
        plan.bulk_writes.push(BacnetScheduleRemotePropertyWrite {
            property_id: 38,
            array_index: None,
            encoded_value: encode_exception_schedule(program)?,
        });
        let mut count = Vec::new();
        encode_unsigned_application(program.exception_schedule.len() as u32, 2, &mut count)?;
        plan.exception_fallback
            .push(BacnetScheduleRemotePropertyWrite {
                property_id: 38,
                array_index: Some(0),
                encoded_value: count,
            });
        for index in 1..=program.exception_schedule.len() as u32 {
            plan.exception_fallback
                .push(BacnetScheduleRemotePropertyWrite {
                    property_id: 38,
                    array_index: Some(index),
                    encoded_value: encode_exception_schedule_entry(program, index)?,
                });
        }
    }
    Ok(plan)
}

/// Port of Niagara BBacnetScheduleDeviceExt.sendCalendar.
pub fn build_niagara_calendar_remote_write(
    entries: &[BacnetCalendarEntry],
) -> Result<BacnetScheduleRemotePropertyWrite, ScheduleEncodeError> {
    Ok(BacnetScheduleRemotePropertyWrite {
        property_id: 23,
        array_index: None,
        encoded_value: encode_calendar_date_list(entries)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_schedule::{
        BacnetScheduleTime, BacnetScheduleWireWeeklyProgram, ScheduleDate, ScheduleDateRange,
    };

    fn sample() -> BacnetScheduleWireProgram {
        let daily = BacnetScheduleWireDailyProgram {
            entries: vec![BacnetScheduleWireTimeValue {
                time: BacnetScheduleTime {
                    hour: 6,
                    minute: 30,
                    second: 15,
                    hundredths: 25,
                    unspecified: false,
                },
                value: ScheduleValue::Boolean(true),
            }],
        };
        BacnetScheduleWireProgram {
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
                days: std::array::from_fn(|_| daily.clone()),
            },
            exception_schedule: vec![],
            schedule_default: ScheduleValue::Boolean(false),
            list_of_object_property_references: vec![
                crate::bacnet_server_schedule::ScheduleObjectPropertyReference {
                    object_type: 0,
                    object_instance: 1,
                    property_id: 85,
                    array_index: None,
                },
            ],
            priority_for_writing: 16,
            calendar_reference: None,
        }
    }

    #[test]
    fn weekly_encoder_preserves_seconds_hundredths_and_seven_days() {
        let encoded = encode_weekly_schedule(&sample()).unwrap();
        assert_eq!(encoded.len(), 7 * 8);
        assert_eq!(&encoded[..8], &[0x0e, 0xb4, 6, 30, 15, 25, 0x11, 0x0f]);
    }

    #[test]
    fn calendar_date_list_encodes_all_three_niagara_choices() {
        let entries = [
            BacnetCalendarEntry::Date {
                date: BacnetCalendarDate {
                    year: 126,
                    month: 12,
                    day: 24,
                    weekday: 4,
                },
            },
            BacnetCalendarEntry::DateRange {
                start: BacnetCalendarDate {
                    year: 126,
                    month: 12,
                    day: 24,
                    weekday: 255,
                },
                end: BacnetCalendarDate {
                    year: 126,
                    month: 12,
                    day: 26,
                    weekday: 255,
                },
            },
            BacnetCalendarEntry::WeekNDay {
                month: 12,
                week: 3,
                weekday: 5,
            },
        ];
        let encoded = encode_calendar_date_list(&entries).unwrap();
        assert_eq!(&encoded[..5], &[0x04, 126, 12, 24, 4]);
        assert_eq!(
            &encoded[5..17],
            &[0x1e, 0xa4, 126, 12, 24, 255, 0xa4, 126, 12, 26, 255, 0x1f]
        );
        assert_eq!(&encoded[17..], &[0x23, 12, 3, 5]);
    }

    #[test]
    fn effective_period_uses_application_date_range_and_open_boundary_sentinel() {
        let mut program = sample();
        program.effective_period.start = crate::bacnet_server_schedule::ScheduleDate {
            year: 2155,
            month: 255,
            day: 255,
        };
        let encoded = encode_effective_period(&program).unwrap();
        assert_eq!(
            encoded,
            vec![0xa4, 255, 255, 255, 255, 0xa4, 126, 12, 31, 255]
        );
    }

    #[test]
    fn schedule_scalar_and_target_reference_use_bacnet_application_and_context_tags() {
        let program = sample();
        assert_eq!(
            encode_schedule_scalar_property(&program, 174).unwrap(),
            vec![0x10]
        );
        let references = [
            crate::bacnet_server_schedule::ScheduleObjectPropertyReference {
                object_type: 0,
                object_instance: 3,
                property_id: 85,
                array_index: Some(2),
            },
        ];
        assert_eq!(
            encode_object_property_references(&references).unwrap(),
            vec![0x0c, 0, 0, 0, 3, 0x11, 85, 0x21, 2]
        );
    }

    #[test]
    fn exception_encoder_matches_niagara_special_event_context_sequence() {
        let mut program = sample();
        program
            .exception_schedule
            .push(BacnetScheduleWireException {
                dates: vec![ScheduleExceptionDate::CalendarEntry {
                    entry: BacnetCalendarEntry::Date {
                        date: BacnetCalendarDate {
                            year: 126,
                            month: 12,
                            day: 24,
                            weekday: 4,
                        },
                    },
                }],
                daily_program: program.weekly_schedule.days[0].clone(),
                event_priority: 2,
            });
        assert_eq!(
            encode_exception_schedule(&program).unwrap(),
            vec![0x0e, 0x04, 126, 12, 24, 4, 0x0f, 0x2e, 0xb4, 6, 30, 15, 25, 0x11, 0x2f, 0x31, 2,]
        );
    }

    #[test]
    fn niagara_remote_write_plan_has_revision_gate_and_indexed_fallbacks() {
        let program = sample();
        let plan = build_niagara_schedule_remote_write_plan(&program, 4, &[]).unwrap();
        assert_eq!(
            plan.bulk_writes
                .iter()
                .map(|write| write.property_id)
                .collect::<Vec<_>>(),
            vec![174, 123, 38]
        );
        assert_eq!(plan.weekly_fallback.len(), 7);
        assert_eq!(plan.exception_fallback.len(), 1);
        assert_eq!(plan.exception_fallback[0].array_index, Some(0));

        let old_revision = build_niagara_schedule_remote_write_plan(&program, 3, &[]).unwrap();
        assert_eq!(
            old_revision
                .bulk_writes
                .iter()
                .map(|write| write.property_id)
                .collect::<Vec<_>>(),
            vec![123, 38]
        );
        let skipped = build_niagara_schedule_remote_write_plan(&program, 4, &[123, 38]).unwrap();
        assert_eq!(
            skipped
                .bulk_writes
                .iter()
                .map(|write| write.property_id)
                .collect::<Vec<_>>(),
            vec![174]
        );
        assert!(skipped.weekly_fallback.is_empty());
        assert!(skipped.exception_fallback.is_empty());
    }

    #[test]
    fn niagara_calendar_remote_write_targets_date_list_property() {
        let entry = BacnetCalendarEntry::Date {
            date: BacnetCalendarDate {
                year: 126,
                month: 12,
                day: 24,
                weekday: 4,
            },
        };
        let write = build_niagara_calendar_remote_write(&[entry]).unwrap();
        assert_eq!(write.property_id, 23);
        assert_eq!(write.array_index, None);
        assert_eq!(write.encoded_value, vec![0x04, 126, 12, 24, 4]);
    }

    #[test]
    fn exception_encoder_rejects_invalid_priority() {
        let mut program = sample();
        program
            .exception_schedule
            .push(BacnetScheduleWireException {
                dates: vec![ScheduleExceptionDate::CalendarReference { instance: 1 }],
                daily_program: program.weekly_schedule.days[0].clone(),
                event_priority: 0,
            });
        assert_eq!(
            encode_exception_schedule(&program),
            Err(ScheduleEncodeError::InvalidProgram)
        );
    }
}

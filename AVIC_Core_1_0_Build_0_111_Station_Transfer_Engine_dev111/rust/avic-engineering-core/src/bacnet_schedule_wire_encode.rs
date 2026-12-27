//! Rust-owned BACnet Schedule property encoder.
//!
//! Produces BACnet application/context-tagged property payloads. The C worker
//! is intended to receive these bytes unchanged and only place them in APDUs.
use crate::bacnet_server_calendar::{BacnetCalendarDate, BacnetCalendarEntry};
use crate::bacnet_server_schedule::{
    BacnetScheduleWireDailyProgram, BacnetScheduleWireException,
    BacnetScheduleWireProgram, BacnetScheduleWireTimeValue, ScheduleExceptionDate,
    ScheduleValue, ScheduleValueType,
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

fn application_value(value: &ScheduleValue, expected: ScheduleValueType, out: &mut Vec<u8>) -> Result<(), ScheduleEncodeError> {
    match value {
        ScheduleValue::Null => out.push(0x00),
        ScheduleValue::Boolean(v) if expected == ScheduleValueType::Boolean => out.push(0x10 | u8::from(*v)),
        ScheduleValue::Unsigned(v) if matches!(expected, ScheduleValueType::Unsigned | ScheduleValueType::Enumerated) => {
            let bytes = unsigned_bytes(*v);
            push_len(out, 2, bytes.len())?;
            out.extend_from_slice(&bytes);
        }
        ScheduleValue::Signed(v) if matches!(expected, ScheduleValueType::Signed | ScheduleValueType::Enumerated) => {
            let bytes = signed_bytes(*v);
            push_len(out, 3, bytes.len())?;
            out.extend_from_slice(&bytes);
        }
        ScheduleValue::Real(v) if expected == ScheduleValueType::Real && v.is_finite() && (*v as f32).is_finite() => {
            out.push(0x44);
            out.extend_from_slice(&(*v as f32).to_bits().to_be_bytes());
        }
        ScheduleValue::Enumerated(v) if expected == ScheduleValueType::Enumerated => {
            let bytes = unsigned_bytes(*v);
            push_len(out, 9, bytes.len())?;
            out.extend_from_slice(&bytes);
        }
        ScheduleValue::String(v) if expected == ScheduleValueType::String && v.len() <= 4096 && !v.as_bytes().contains(&0) => {
            let mut bytes = Vec::with_capacity(v.len() + 1);
            bytes.push(5); // UTF-8 character set
            bytes.extend_from_slice(v.as_bytes());
            push_len(out, 7, bytes.len())?;
            out.extend_from_slice(&bytes);
        }
        _ => return Err(ScheduleEncodeError::InvalidValue),
    }
    if out.len() > MAX_PROPERTY_BYTES { return Err(ScheduleEncodeError::CapacityExceeded); }
    Ok(())
}

fn time_value(value: &BacnetScheduleWireTimeValue, expected: ScheduleValueType, out: &mut Vec<u8>) -> Result<(), ScheduleEncodeError> {
    value.validate(expected).map_err(|_| ScheduleEncodeError::InvalidValue)?;
    out.push(0xb4); // application TIME, four octets
    out.extend_from_slice(&[value.time.hour, value.time.minute, value.time.second, value.time.hundredths]);
    application_value(&value.value, expected, out)
}

fn daily(value: &BacnetScheduleWireDailyProgram, expected: ScheduleValueType, out: &mut Vec<u8>) -> Result<(), ScheduleEncodeError> {
    value.validate(expected).map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    context_open(out, 0);
    for entry in &value.entries { time_value(entry, expected, out)?; }
    context_close(out, 0);
    Ok(())
}

/// Encode Weekly_Schedule's seven Monday-through-Sunday DailySchedule values.
pub fn encode_weekly_schedule(program: &BacnetScheduleWireProgram) -> Result<Vec<u8>, ScheduleEncodeError> {
    program.validate().map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    let mut out = Vec::new();
    for day in &program.weekly_schedule.days { daily(day, program.value_type, &mut out)?; }
    if out.len() > MAX_PROPERTY_BYTES { return Err(ScheduleEncodeError::CapacityExceeded); }
    Ok(out)
}

fn date_octets(date: BacnetCalendarDate) -> [u8; 4] {
    [date.year, date.month, date.day, date.weekday]
}

fn calendar_entry(entry: BacnetCalendarEntry, out: &mut Vec<u8>) -> Result<(), ScheduleEncodeError> {
    entry.validate().map_err(|_| ScheduleEncodeError::InvalidProgram)?;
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
        BacnetCalendarEntry::WeekNDay { month, week, weekday } => {
            context_primitive(out, 2, &[month, week, weekday])?;
        }
    }
    Ok(())
}

fn special_event(event: &BacnetScheduleWireException, expected: ScheduleValueType, out: &mut Vec<u8>) -> Result<(), ScheduleEncodeError> {
    if event.dates.is_empty() || event.dates.len() > 256 || !(1..=16).contains(&event.event_priority) {\n        return Err(ScheduleEncodeError::InvalidProgram);\n    }\n    event.daily_program.validate(expected).map_err(|_| ScheduleEncodeError::InvalidProgram)?;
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
        }
    }
    context_close(out, 0);
    context_open(out, 2); // listOfTimeValues
    daily_entries(&event.daily_program, expected, out)?;
    context_close(out, 2);
    context_primitive(out, 3, &[event.event_priority])?;
    Ok(())
}

fn daily_entries(value: &BacnetScheduleWireDailyProgram, expected: ScheduleValueType, out: &mut Vec<u8>) -> Result<(), ScheduleEncodeError> {
    value.validate(expected).map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    for entry in &value.entries { time_value(entry, expected, out)?; }
    Ok(())
}

/// Encode Exception_Schedule's SpecialEvent sequence.
pub fn encode_exception_schedule(program: &BacnetScheduleWireProgram) -> Result<Vec<u8>, ScheduleEncodeError> {
    program.validate().map_err(|_| ScheduleEncodeError::InvalidProgram)?;
    let mut out = Vec::new();
    for event in &program.exception_schedule {
        special_event(event, program.value_type, &mut out)?;
        if out.len() > MAX_PROPERTY_BYTES { return Err(ScheduleEncodeError::CapacityExceeded); }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_schedule::{
        BacnetScheduleTime, BacnetScheduleWireWeeklyProgram, ScheduleDate, ScheduleDateRange,
    };

    fn sample() -> BacnetScheduleWireProgram {
        let daily = BacnetScheduleWireDailyProgram { entries: vec![
            BacnetScheduleWireTimeValue {
                time: BacnetScheduleTime { hour: 6, minute: 30, second: 15, hundredths: 25, unspecified: false },
                value: ScheduleValue::Boolean(true),
            }
        ]};
        BacnetScheduleWireProgram {
            value_type: ScheduleValueType::Boolean,
            present_value: ScheduleValue::Boolean(false),
            out_of_service: false,
            effective_period: ScheduleDateRange {
                start: ScheduleDate { year: 2026, month: 1, day: 1 },
                end: ScheduleDate { year: 2026, month: 12, day: 31 },
            },
            weekly_schedule: BacnetScheduleWireWeeklyProgram { days: std::array::from_fn(|_| daily.clone()) },
            exception_schedule: vec![],
            schedule_default: ScheduleValue::Boolean(false),
            list_of_object_property_references: vec![],
            priority_for_writing: 16,
            calendar_reference: None,
        }
    }

    #[test]
    fn weekly_encoder_preserves_seconds_hundredths_and_seven_days() {
        let encoded = encode_weekly_schedule(&sample()).unwrap();
        assert_eq!(encoded.len(), 7 * 9);
        assert_eq!(&encoded[..9], &[0x0e, 0xb4, 6, 30, 15, 25, 0x11, 0x0f, 0x0e][..8]);
    }

    #[test]
    fn exception_encoder_rejects_invalid_priority() {
        let mut program = sample();
        program.exception_schedule.push(BacnetScheduleWireException {
            dates: vec![ScheduleExceptionDate::CalendarReference { instance: 1 }],
            daily_program: program.weekly_schedule.days[0].clone(),
            event_priority: 0,
        });
        assert_eq!(encode_exception_schedule(&program), Err(ScheduleEncodeError::InvalidProgram));
    }
}

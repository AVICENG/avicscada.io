//! Niagara AWS BBacnetEventLogImport port: bounded ReadRange import orchestration.
//!
//! Niagara bytecode reads Event_Log.Log_Buffer (property 131) with ReadRange
//! range-by-sequence-number (choice 6), first synchronizing Total_Record_Count
//! (145) and Record_Count (141). Rust owns cursor/replay/duplicate detection and
//! archive commit plans. The C Worker owns ReadRange APDU transport and the
//! ASN.1 decoder must return typed EventLogRecord values without losing CHOICEs.

use serde::{Deserialize, Serialize};

pub const BACNET_EVENT_LOG_OBJECT_TYPE: u16 = 25;
pub const BACNET_EVENT_LOG_BUFFER_PROPERTY: u32 = 131;
pub const BACNET_EVENT_LOG_RECORD_COUNT_PROPERTY: u32 = 141;
pub const BACNET_EVENT_LOG_TOTAL_RECORD_COUNT_PROPERTY: u32 = 145;
pub const BACNET_READ_RANGE_BY_SEQUENCE_NUMBER: u8 = 6;
pub const BACNET_EVENT_LOG_MAX_PAGE_RECORDS: u16 = 100;
pub const BACNET_EVENT_LOG_DEFAULT_PAGE_RECORDS: u16 = 10;
pub const BACNET_EVENT_LOG_MAX_SEQUENCE: u32 = u32::MAX;

pub fn next_event_log_sequence(sequence: u32) -> u32 {
    if sequence == BACNET_EVENT_LOG_MAX_SEQUENCE {
        1
    } else {
        sequence + 1
    }
}

/// Niagara's retained-buffer reconciliation: when the local cursor has fallen
/// behind the remote ring buffer, resume at the oldest record still retained.
pub fn determine_next_event_log_sequence(
    last_processed: u32,
    total_record_count: u32,
    record_count: u32,
) -> Option<u32> {
    if record_count == 0 || total_record_count == 0 || last_processed == total_record_count {
        return None;
    }
    let maximum = u64::from(BACNET_EVENT_LOG_MAX_SEQUENCE);
    let total = u64::from(total_record_count);
    let retained = u64::from(record_count);
    let mut expected = u64::from(next_event_log_sequence(last_processed));
    let oldest = if retained <= total {
        total - retained + 1
    } else {
        maximum - retained + total + 1
    };
    if retained <= total {
        if expected < oldest || expected > total {
            expected = oldest;
        }
    } else if expected < oldest && expected > total {
        expected = oldest;
    }
    u32::try_from(expected).ok()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLogObject {
    pub device_instance: u32,
    pub object_instance: u32,
    pub station_generation: u64,
}

impl EventLogObject {
    pub fn validate(&self) -> Result<(), EventLogImportError> {
        if self.device_instance > 4_194_302 || self.object_instance > 4_194_302 {
            return Err(EventLogImportError::InvalidObjectIdentity);
        }
        if self.station_generation == 0 {
            return Err(EventLogImportError::InvalidGeneration);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLogDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub hundredth: u8,
}

impl EventLogDateTime {
    pub fn validate(&self) -> Result<(), EventLogImportError> {
        if !(1900..=2154).contains(&self.year)
            || !(1..=12).contains(&self.month)
            || self.day == 0
            || self.day > month_days(self.year, self.month)
            || (self.weekday != 255 && !(1..=7).contains(&self.weekday))
            || self.hour > 23
            || self.minute > 59
            || self.second > 59
            || self.hundredth > 99
        {
            return Err(EventLogImportError::InvalidTimestamp);
        }
        Ok(())
    }
}

fn month_days(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 400 == 0 || (year % 4 == 0 && year % 100 != 0) => 29,
        2 => 28,
        _ => 0,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "choice", content = "value", rename_all = "snake_case")]
pub enum EventLogDatum {
    /// BACnet LogStatus: four status bits (in-alarm, fault, overridden, OOS).
    LogStatus {
        flags: u8,
    },
    Boolean {
        value: bool,
    },
    Real {
        value: f64,
    },
    Enumerated {
        value: u32,
    },
    Unsigned {
        value: u32,
    },
    Signed {
        value: i32,
    },
    BitString {
        bits: Vec<bool>,
    },
    Null,
    Failure {
        error_class: u32,
        error_code: u32,
    },
    /// EventNotificationParameters preserved as structured event data when a
    /// device supplies a decoded notification choice.
    Notification {
        process_id: u32,
        initiating_device: Option<u32>,
        event_object_type: u16,
        event_object_instance: u32,
        notification_class: u32,
        priority: u8,
        event_type: u32,
        notify_type: u8,
        ack_required: bool,
        from_state: u32,
        to_state: u32,
        message_text: Option<String>,
        event_values: serde_json::Value,
        event_timestamp: Option<EventLogDateTime>,
    },
    /// BACnet LogTimeChange REAL (seconds).
    TimeChange {
        seconds: f64,
    },
}

impl EventLogDatum {
    fn validate(&self) -> Result<(), EventLogImportError> {
        match self {
            Self::LogStatus { flags } if flags & !0x0f != 0 => {
                Err(EventLogImportError::InvalidStatusFlags)
            }
            Self::Real { value } if !value.is_finite() => {
                Err(EventLogImportError::InvalidTimeChange)
            }
            Self::BitString { bits } if bits.len() > 2_048 => {
                Err(EventLogImportError::ValueTooLarge)
            }
            Self::Notification {
                priority,
                message_text,
                event_timestamp,
                ..
            } => {
                if !(1..=16).contains(priority) {
                    return Err(EventLogImportError::InvalidPriority);
                }
                if message_text.as_ref().is_some_and(|text| text.len() > 1024) {
                    return Err(EventLogImportError::ValueTooLarge);
                }
                if let Some(timestamp) = event_timestamp {
                    timestamp.validate()?;
                }
                Ok(())
            }
            Self::TimeChange { seconds } if !seconds.is_finite() => {
                Err(EventLogImportError::InvalidTimeChange)
            }
            _ => Ok(()),
        }
    }
}

impl EventLogRecord {
    /// Decode the lossless JSON representation emitted by the BACnet C
    /// ReadRange codec. Unsupported LogDatum ANY (tag 10) is rejected rather
    /// than silently stored as a placeholder.
    pub fn from_worker_json(value: &serde_json::Value) -> Result<Self, EventLogImportError> {
        let timestamp_value = value
            .get("timestamp")
            .ok_or(EventLogImportError::InvalidTimestamp)?;
        let number = |object: &serde_json::Value, key: &str| {
            object
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .ok_or(EventLogImportError::InvalidTimestamp)
        };
        let timestamp = EventLogDateTime {
            year: u16::try_from(number(timestamp_value, "year")?)
                .map_err(|_| EventLogImportError::InvalidTimestamp)?,
            month: u8::try_from(number(timestamp_value, "month")?)
                .map_err(|_| EventLogImportError::InvalidTimestamp)?,
            day: u8::try_from(number(timestamp_value, "day")?)
                .map_err(|_| EventLogImportError::InvalidTimestamp)?,
            weekday: u8::try_from(number(timestamp_value, "weekday")?)
                .map_err(|_| EventLogImportError::InvalidTimestamp)?,
            hour: u8::try_from(number(timestamp_value, "hour")?)
                .map_err(|_| EventLogImportError::InvalidTimestamp)?,
            minute: u8::try_from(number(timestamp_value, "minute")?)
                .map_err(|_| EventLogImportError::InvalidTimestamp)?,
            second: u8::try_from(number(timestamp_value, "second")?)
                .map_err(|_| EventLogImportError::InvalidTimestamp)?,
            hundredth: u8::try_from(number(timestamp_value, "hundredths")?)
                .map_err(|_| EventLogImportError::InvalidTimestamp)?,
        };
        let tag = value
            .get("datum_tag")
            .and_then(serde_json::Value::as_u64)
            .ok_or(EventLogImportError::InvalidMetadata)?;
        let datum_value = value
            .get("value")
            .ok_or(EventLogImportError::InvalidMetadata)?;
        let datum = match tag {
            0 => EventLogDatum::LogStatus {
                flags: u8::try_from(
                    datum_value
                        .as_u64()
                        .ok_or(EventLogImportError::InvalidStatusFlags)?,
                )
                .map_err(|_| EventLogImportError::InvalidStatusFlags)?,
            },
            1 => EventLogDatum::Boolean {
                value: datum_value
                    .as_bool()
                    .ok_or(EventLogImportError::InvalidMetadata)?,
            },
            2 => EventLogDatum::Real {
                value: datum_value
                    .as_f64()
                    .ok_or(EventLogImportError::InvalidTimeChange)?,
            },
            3 => EventLogDatum::Enumerated {
                value: u32::try_from(
                    datum_value
                        .as_u64()
                        .ok_or(EventLogImportError::InvalidMetadata)?,
                )
                .map_err(|_| EventLogImportError::InvalidMetadata)?,
            },
            4 => EventLogDatum::Unsigned {
                value: u32::try_from(
                    datum_value
                        .as_u64()
                        .ok_or(EventLogImportError::InvalidMetadata)?,
                )
                .map_err(|_| EventLogImportError::InvalidMetadata)?,
            },
            5 => EventLogDatum::Signed {
                value: i32::try_from(
                    datum_value
                        .as_i64()
                        .ok_or(EventLogImportError::InvalidMetadata)?,
                )
                .map_err(|_| EventLogImportError::InvalidMetadata)?,
            },
            6 => EventLogDatum::BitString {
                bits: datum_value
                    .as_array()
                    .ok_or(EventLogImportError::InvalidMetadata)?
                    .iter()
                    .map(|bit| bit.as_bool().ok_or(EventLogImportError::InvalidMetadata))
                    .collect::<Result<Vec<_>, _>>()?,
            },
            7 if datum_value.is_null() => EventLogDatum::Null,
            8 => EventLogDatum::Failure {
                error_class: u32::try_from(number(datum_value, "error_class")?)
                    .map_err(|_| EventLogImportError::InvalidMetadata)?,
                error_code: u32::try_from(number(datum_value, "error_code")?)
                    .map_err(|_| EventLogImportError::InvalidMetadata)?,
            },
            9 => EventLogDatum::TimeChange {
                seconds: datum_value
                    .as_f64()
                    .ok_or(EventLogImportError::InvalidTimeChange)?,
            },
            _ => return Err(EventLogImportError::UnsupportedDatum),
        };
        let record = Self { timestamp, datum };
        record.validate()?;
        Ok(record)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLogRecord {
    pub timestamp: EventLogDateTime,
    pub datum: EventLogDatum,
}

impl EventLogRecord {
    pub fn validate(&self) -> Result<(), EventLogImportError> {
        self.timestamp.validate()?;
        self.datum.validate()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLogReadRangeRequest {
    pub object: EventLogObject,
    pub property_id: u32,
    pub range_by_sequence: Option<u32>,
    pub reference_time: Option<EventLogDateTime>,
    pub count: u16,
    pub timeout_ms: u32,
}

impl EventLogReadRangeRequest {
    /// Metadata properties are ordinary ReadProperty operations. Only
    /// Log_Buffer uses ReadRange; sending properties 145/141 through
    /// ReadRange is not Niagara-compatible and fails on conforming devices.
    pub fn worker_command(&self) -> &'static str {
        if self.property_id == BACNET_EVENT_LOG_BUFFER_PROPERTY {
            "read_bacnet_history"
        } else {
            "read_bacnet_point"
        }
    }

    pub fn validate(&self) -> Result<(), EventLogImportError> {
        self.object.validate()?;
        if !(100..=30_000).contains(&self.timeout_ms) {
            return Err(EventLogImportError::InvalidTimeout);
        }
        if self.count == 0 || self.count > BACNET_EVENT_LOG_MAX_PAGE_RECORDS {
            return Err(EventLogImportError::InvalidPageSize);
        }
        match self.property_id {
            BACNET_EVENT_LOG_TOTAL_RECORD_COUNT_PROPERTY
            | BACNET_EVENT_LOG_RECORD_COUNT_PROPERTY => {
                if self.range_by_sequence.is_some()
                    || self.reference_time.is_some()
                    || self.count != 1
                {
                    return Err(EventLogImportError::InvalidMetadata);
                }
            }
            BACNET_EVENT_LOG_BUFFER_PROPERTY => {
                if self.range_by_sequence.is_none_or(|sequence| sequence == 0) {
                    return Err(EventLogImportError::InvalidSequence);
                }
            }
            _ => return Err(EventLogImportError::InvalidMetadata),
        }
        Ok(())
    }

    /// Produces the exact command payload expected by the existing BACnet
    /// point worker. Metadata reads use ReadProperty; buffer pages use the
    /// ReadRange-by-sequence-number service.
    pub fn worker_payload(&self) -> serde_json::Value {
        if self.property_id == BACNET_EVENT_LOG_BUFFER_PROPERTY {
            {
                let mut payload = serde_json::json!({
                    "device_instance": self.object.device_instance,
                    "object_type": BACNET_EVENT_LOG_OBJECT_TYPE,
                    "object_instance": self.object.object_instance,
                    "first_sequence": self.range_by_sequence,
                    "count": self.count,
                    "range_mode": if self.reference_time.is_some() { "time" } else { "sequence" },
                    "timeout_ms": self.timeout_ms
                });
                if let Some(reference_time) = &self.reference_time {
                    payload["reference_time"] = serde_json::json!({
                        "year": reference_time.year,
                        "month": reference_time.month,
                        "day": reference_time.day,
                        "hour": reference_time.hour,
                        "minute": reference_time.minute,
                        "second": reference_time.second,
                        "hundredths": reference_time.hundredth
                    });
                }
                payload
            }
        } else {
            serde_json::json!({
                "device_instance": self.object.device_instance,
                "object_type": BACNET_EVENT_LOG_OBJECT_TYPE,
                "object_instance": self.object.object_instance,
                "property_id": self.property_id,
                "array_index": u32::MAX,
                "timeout_ms": self.timeout_ms
            })
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLogReadRangePage {
    /// -1 in Niagara is represented as None and means infer from last committed sequence.
    pub first_sequence_number: Option<u32>,
    pub more_items: bool,
    pub includes_last_item: bool,
    pub records: Vec<EventLogRecord>,
    /// Stable Worker response digest; prevents replaying an identical page forever.
    pub response_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventLogImportPhase {
    ReadingMetadata,
    Ready,
    ReadingPages,
    Complete,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLogImportCursor {
    pub object: EventLogObject,
    pub phase: EventLogImportPhase,
    pub total_record_count: Option<u32>,
    pub record_count: Option<u32>,
    pub last_sequence_processed: u32,
    pub next_sequence: Option<u32>,
    pub reference_time: Option<EventLogDateTime>,
    pub page_size: u16,
    pub pages_committed: u64,
    pub records_committed: u64,
    pub last_response_digest: Option<String>,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventLogImportError {
    InvalidObjectIdentity,
    InvalidGeneration,
    InvalidTimestamp,
    InvalidStatusFlags,
    InvalidPriority,
    InvalidTimeChange,
    UnsupportedDatum,
    ValueTooLarge,
    InvalidPageSize,
    InvalidTimeout,
    WrongPhase,
    MissingMetadata,
    InvalidMetadata,
    EmptyPage,
    DuplicatePage,
    InvalidSequence,
    SequenceGap,
    StaleGeneration,
    CounterOverflow,
}

impl EventLogImportCursor {
    pub fn new(
        object: EventLogObject,
        last_sequence_processed: u32,
        page_size: u16,
    ) -> Result<Self, EventLogImportError> {
        object.validate()?;
        if page_size == 0 || page_size > BACNET_EVENT_LOG_MAX_PAGE_RECORDS {
            return Err(EventLogImportError::InvalidPageSize);
        }
        Ok(Self {
            object,
            phase: EventLogImportPhase::ReadingMetadata,
            total_record_count: None,
            record_count: None,
            last_sequence_processed,
            next_sequence: None,
            reference_time: None,
            page_size,
            pages_committed: 0,
            records_committed: 0,
            last_response_digest: None,
            revision: 1,
        })
    }

    /// Niagara first reads Total_Record_Count (145) and Record_Count (141).
    pub fn metadata_reads(
        &self,
        timeout_ms: u32,
    ) -> Result<Vec<EventLogReadRangeRequest>, EventLogImportError> {
        if self.phase != EventLogImportPhase::ReadingMetadata {
            return Err(EventLogImportError::WrongPhase);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(EventLogImportError::InvalidTimeout);
        }
        Ok([
            BACNET_EVENT_LOG_TOTAL_RECORD_COUNT_PROPERTY,
            BACNET_EVENT_LOG_RECORD_COUNT_PROPERTY,
        ]
        .into_iter()
        .map(|property_id| EventLogReadRangeRequest {
            object: self.object.clone(),
            property_id,
            range_by_sequence: None,
            reference_time: None,
            count: 1,
            timeout_ms,
        })
        .collect())
    }

    pub fn accept_metadata(
        &mut self,
        total_record_count: u32,
        record_count: u32,
    ) -> Result<(), EventLogImportError> {
        if self.phase != EventLogImportPhase::ReadingMetadata {
            return Err(EventLogImportError::WrongPhase);
        }
        if total_record_count > BACNET_EVENT_LOG_MAX_SEQUENCE
            || record_count > BACNET_EVENT_LOG_MAX_SEQUENCE
        {
            return Err(EventLogImportError::InvalidMetadata);
        }
        self.total_record_count = Some(total_record_count);
        self.record_count = Some(record_count);
        self.next_sequence = determine_next_event_log_sequence(
            self.last_sequence_processed,
            total_record_count,
            record_count,
        );
        if let Some(sequence) = self.next_sequence {
            self.phase = EventLogImportPhase::Ready;
            if sequence == 0 {
                return Err(EventLogImportError::InvalidSequence);
            }
        } else {
            self.phase = EventLogImportPhase::Complete;
        }
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(EventLogImportError::CounterOverflow)?;
        Ok(())
    }

    pub fn next_page_request(
        &mut self,
        timeout_ms: u32,
    ) -> Result<EventLogReadRangeRequest, EventLogImportError> {
        if !matches!(
            self.phase,
            EventLogImportPhase::Ready | EventLogImportPhase::ReadingPages
        ) {
            return Err(EventLogImportError::WrongPhase);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(EventLogImportError::InvalidTimeout);
        }
        let sequence = self
            .next_sequence
            .ok_or(EventLogImportError::MissingMetadata)?;
        self.phase = EventLogImportPhase::ReadingPages;
        Ok(EventLogReadRangeRequest {
            object: self.object.clone(),
            property_id: BACNET_EVENT_LOG_BUFFER_PROPERTY,
            range_by_sequence: Some(sequence),
            reference_time: self.reference_time.clone(),
            count: self.page_size,
            timeout_ms,
        })
    }

    /// Produces a durable archive batch; caller must commit the batch and cursor
    /// atomically before acknowledging page progress to the caller.
    pub fn prepare_page_commit(
        &self,
        page: &EventLogReadRangePage,
        current_generation: u64,
    ) -> Result<EventLogPageCommit, EventLogImportError> {
        if self.phase != EventLogImportPhase::ReadingPages {
            return Err(EventLogImportError::WrongPhase);
        }
        if current_generation != self.object.station_generation {
            return Err(EventLogImportError::StaleGeneration);
        }
        if page.records.is_empty() {
            return Err(EventLogImportError::EmptyPage);
        }
        if page.records.len() > self.page_size as usize {
            return Err(EventLogImportError::InvalidPageSize);
        }
        if page.response_digest.is_empty() || page.response_digest.len() > 128 {
            return Err(EventLogImportError::DuplicatePage);
        }
        if self.last_response_digest.as_ref() == Some(&page.response_digest) {
            return Err(EventLogImportError::DuplicatePage);
        }
        let first = page
            .first_sequence_number
            .unwrap_or_else(|| next_event_log_sequence(self.last_sequence_processed));
        if first == 0 {
            return Err(EventLogImportError::InvalidSequence);
        }
        let mut sequence = first;
        let mut records = Vec::with_capacity(page.records.len());
        for record in &page.records {
            record.validate()?;
            records.push(EventLogArchiveRecord {
                sequence_number: sequence,
                record: record.clone(),
            });
            sequence = next_event_log_sequence(sequence);
        }
        let last = records
            .last()
            .ok_or(EventLogImportError::EmptyPage)?
            .sequence_number;
        let expected = next_event_log_sequence(self.last_sequence_processed);
        if first != expected {
            return Err(EventLogImportError::SequenceGap);
        }
        let remote_total = self
            .total_record_count
            .ok_or(EventLogImportError::MissingMetadata)?;
        // ReadRange result flags describe whether records remain outside this
        // page. A response cannot claim both "more items" and "includes last".
        if page.more_items && page.includes_last_item {
            return Err(EventLogImportError::InvalidMetadata);
        }
        // Sequence rollover is valid: the next record after u32::MAX is 1.
        // When the page starts before the current total, it must not claim a
        // last sequence beyond that total; a page already beyond total is the
        // normal retained-buffer case after the counter has wrapped.
        if remote_total != 0 && first <= remote_total && last > remote_total {
            return Err(EventLogImportError::InvalidSequence);
        }
        let complete = !page.more_items && page.includes_last_item
            || (remote_total != 0 && last == remote_total);
        Ok(EventLogPageCommit {
            expected_revision: self.revision,
            generation: self.object.station_generation,
            first_sequence_number: first,
            last_sequence_number: last,
            records,
            response_digest: page.response_digest.clone(),
            next_reference_time: page.records.last().map(|r| r.timestamp.clone()),
            complete,
        })
    }

    /// Apply only after the matching archive transaction has committed.
    pub fn confirm_page_commit(
        &mut self,
        commit: &EventLogPageCommit,
    ) -> Result<(), EventLogImportError> {
        if commit.expected_revision != self.revision
            || commit.generation != self.object.station_generation
        {
            return Err(EventLogImportError::StaleGeneration);
        }
        self.last_sequence_processed = commit.last_sequence_number;
        self.next_sequence = if commit.complete {
            None
        } else {
            Some(next_event_log_sequence(commit.last_sequence_number))
        };
        self.reference_time = commit.next_reference_time.clone();
        self.last_response_digest = Some(commit.response_digest.clone());
        self.pages_committed = self
            .pages_committed
            .checked_add(1)
            .ok_or(EventLogImportError::CounterOverflow)?;
        self.records_committed = self
            .records_committed
            .checked_add(commit.records.len() as u64)
            .ok_or(EventLogImportError::CounterOverflow)?;
        self.phase = if commit.complete {
            EventLogImportPhase::Complete
        } else {
            EventLogImportPhase::Ready
        };
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(EventLogImportError::CounterOverflow)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLogArchiveRecord {
    pub sequence_number: u32,
    pub record: EventLogRecord,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLogPageCommit {
    pub expected_revision: u64,
    pub generation: u64,
    pub first_sequence_number: u32,
    pub last_sequence_number: u32,
    pub records: Vec<EventLogArchiveRecord>,
    pub response_digest: String,
    pub next_reference_time: Option<EventLogDateTime>,
    pub complete: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object() -> EventLogObject {
        EventLogObject {
            device_instance: 100,
            object_instance: 7,
            station_generation: 4,
        }
    }

    fn timestamp(second: u8) -> EventLogDateTime {
        EventLogDateTime {
            year: 2026,
            month: 12,
            day: 28,
            weekday: 1,
            hour: 12,
            minute: 30,
            second,
            hundredth: 0,
        }
    }

    fn page(first: u32, digest: &str) -> EventLogReadRangePage {
        EventLogReadRangePage {
            first_sequence_number: Some(first),
            more_items: false,
            includes_last_item: true,
            records: vec![EventLogRecord {
                timestamp: timestamp(1),
                datum: EventLogDatum::LogStatus { flags: 0x03 },
            }],
            response_digest: digest.to_owned(),
        }
    }

    #[test]
    fn sequence_wrap_skips_zero() {
        assert_eq!(next_event_log_sequence(u32::MAX), 1);
        assert_eq!(next_event_log_sequence(41), 42);
    }

    #[test]
    fn retained_event_log_buffer_reconciles_stale_and_wrapped_cursors() {
        assert_eq!(determine_next_event_log_sequence(4, 10, 4), Some(7));
        assert_eq!(determine_next_event_log_sequence(u32::MAX, 3, 4), Some(1));
        assert_eq!(determine_next_event_log_sequence(3, 3, 2), None);
    }

    #[test]
    fn metadata_reads_match_niagara_property_order_and_ids() {
        let cursor = EventLogImportCursor::new(object(), 0, 10).unwrap();
        let reads = cursor.metadata_reads(1_000).unwrap();
        assert_eq!(
            reads.iter().map(|r| r.property_id).collect::<Vec<_>>(),
            vec![145, 141]
        );
        assert!(reads.iter().all(|r| r.object.object_instance == 7));
    }

    #[test]
    fn metadata_detects_empty_or_already_imported_log() {
        let mut empty = EventLogImportCursor::new(object(), 0, 10).unwrap();
        empty.accept_metadata(0, 0).unwrap();
        assert_eq!(empty.phase, EventLogImportPhase::Complete);

        let mut caught_up = EventLogImportCursor::new(object(), 55, 10).unwrap();
        caught_up.accept_metadata(55, 9).unwrap();
        assert_eq!(caught_up.phase, EventLogImportPhase::Complete);
    }

    #[test]
    fn page_commit_advances_only_after_archive_confirmation() {
        let mut cursor = EventLogImportCursor::new(object(), 9, 10).unwrap();
        cursor.accept_metadata(10, 4).unwrap();
        let _request = cursor.next_page_request(1_000).unwrap();
        let commit = cursor
            .prepare_page_commit(&page(10, "sha256:page-10"), 4)
            .unwrap();
        assert_eq!(cursor.last_sequence_processed, 9);
        assert_eq!(commit.last_sequence_number, 10);
        cursor.confirm_page_commit(&commit).unwrap();
        assert_eq!(cursor.last_sequence_processed, 10);
        assert_eq!(cursor.phase, EventLogImportPhase::Complete);
        assert_eq!(cursor.records_committed, 1);
    }

    #[test]
    fn duplicate_page_and_stale_generation_are_rejected() {
        let mut cursor = EventLogImportCursor::new(object(), 9, 10).unwrap();
        cursor.accept_metadata(11, 4).unwrap();
        let _request = cursor.next_page_request(1_000).unwrap();
        let mut response = page(10, "same-page");
        response.more_items = true;
        response.includes_last_item = false;
        assert_eq!(
            cursor.prepare_page_commit(&response, 5),
            Err(EventLogImportError::StaleGeneration)
        );
        let commit = cursor.prepare_page_commit(&response, 4).unwrap();
        cursor.confirm_page_commit(&commit).unwrap();
        let _request = cursor.next_page_request(1_000).unwrap();
        assert_eq!(
            cursor.prepare_page_commit(&response, 4),
            Err(EventLogImportError::DuplicatePage)
        );
    }

    #[test]
    fn metadata_uses_read_property_and_buffer_uses_read_range() {
        let cursor = EventLogImportCursor::new(object(), 0, 10).unwrap();
        let reads = cursor.metadata_reads(1_000).unwrap();
        assert_eq!(reads[0].worker_command(), "read_bacnet_point");
        assert_eq!(reads[1].worker_command(), "read_bacnet_point");
        assert_eq!(reads[0].worker_payload()["array_index"], u32::MAX);
        assert!(reads[0].validate().is_ok());

        let mut cursor = cursor;
        cursor.accept_metadata(10, 4).unwrap();
        let page = cursor.next_page_request(1_000).unwrap();
        assert_eq!(page.worker_command(), "read_bacnet_history");
        assert_eq!(
            page.worker_payload()["first_sequence"],
            page.range_by_sequence
        );
        assert_eq!(page.worker_payload()["range_mode"], "sequence");
        assert!(page.validate().is_ok());
    }

    #[test]
    fn event_log_allows_wrapped_buffer_counts_and_rejects_sequence_gaps() {
        let mut cursor = EventLogImportCursor::new(object(), 0, 10).unwrap();
        cursor.accept_metadata(3, 4).unwrap();

        let mut cursor = EventLogImportCursor::new(object(), 9, 10).unwrap();
        cursor.accept_metadata(20, 10).unwrap();
        let _request = cursor.next_page_request(1_000).unwrap();
        assert_eq!(
            cursor.prepare_page_commit(&page(12, "gap"), 4),
            Err(EventLogImportError::SequenceGap)
        );
    }

    #[test]
    fn event_log_datum_choices_are_validated() {
        assert_eq!(
            EventLogDatum::LogStatus { flags: 0x10 }.validate(),
            Err(EventLogImportError::InvalidStatusFlags)
        );
        assert_eq!(
            EventLogDatum::TimeChange { seconds: f64::NAN }.validate(),
            Err(EventLogImportError::InvalidTimeChange)
        );
    }
}

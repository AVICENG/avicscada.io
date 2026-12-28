//! Niagara BacnetTrendLogUtil typed record and local TrendLog buffer semantics.
//!
//! Rust preserves typed BACnet LogDatum values, status and timestamp fields.
//! The C Worker is limited to transporting raw BACnet octets; this module
//! performs no network I/O and owns no durable Station storage.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

pub const BACNET_TREND_LOG_OBJECT_TYPE: u16 = 20;
pub const BACNET_TREND_LOG_MULTIPLE_OBJECT_TYPE: u16 = 27;
pub const BACNET_MAX_TREND_LOG_SEQUENCE: u32 = u32::MAX;
pub const BACNET_TREND_LOG_MAX_BUFFER_CAPACITY: usize = 65_535;
pub const BACNET_TREND_LOG_MAX_RECORD_BYTES: usize = 8_192;
pub const PROP_LOG_DEVICE_OBJECT_PROPERTY: u32 = 132;
pub const PROP_LOG_BUFFER: u32 = 131;
pub const PROP_RECORD_COUNT: u32 = 141;
pub const PROP_TOTAL_RECORD_COUNT: u32 = 145;
pub const PROP_BUFFER_SIZE: u32 = 126;
pub const PROP_ENABLE: u32 = 133;
pub const PROP_STOP_WHEN_FULL: u32 = 144;
pub const PROP_LOGGING_TYPE: u32 = 130;
pub const PROP_LOG_INTERVAL: u32 = 134;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendLogTypedValue {
    Null,
    Boolean(bool),
    Numeric(f64),
    Enumerated(u32),
    Unsigned(u64),
    Signed(i64),
    String { encoding: u8, bytes: Vec<u8> },
    BitString { unused_bits: u8, bytes: Vec<u8> },
    OctetString(Vec<u8>),
    Date([u8; 4]),
    Time([u8; 4]),
    ObjectIdentifier { object_type: u16, instance: u32 },
    Unsupported { tag_number: u32, bytes: Vec<u8> },
}

impl TrendLogTypedValue {
    /// Decode one lossless BACnet application value. Context-tagged LogDatum
    /// CHOICE values are retained as Unsupported until the Worker supplies
    /// the decoded choice payload; they are never coerced to a numeric value.
    pub fn decode_application_value(wire: &[u8]) -> Result<Self, TrendLogRecordError> {
        if wire.is_empty() || wire.len() > BACNET_TREND_LOG_MAX_RECORD_BYTES {
            return Err(TrendLogRecordError::InvalidValue);
        }
        use crate::bacnet_application_value::BacnetApplicationValue as Value;
        let values = crate::bacnet_application_value::decode_application_values(wire)
            .map_err(|_| TrendLogRecordError::InvalidValue)?;
        if values.len() != 1 { return Err(TrendLogRecordError::InvalidValue); }
        match values.into_iter().next().ok_or(TrendLogRecordError::InvalidValue)? {
            Value::Null => Ok(Self::Null),
            Value::Boolean(value) => Ok(Self::Boolean(value)),
            Value::Unsigned(value) => Ok(Self::Unsigned(value)),
            Value::Signed(value) => Ok(Self::Signed(value)),
            Value::Real(value) => Ok(Self::Numeric(f64::from(value))),
            Value::Double(value) if value.is_finite() => Ok(Self::Numeric(value)),
            Value::Enumerated(value) => Ok(Self::Enumerated(value)),
            Value::CharacterString { encoding, bytes } => Ok(Self::String { encoding, bytes }),
            Value::BitString { unused_bits, bytes } => Ok(Self::BitString { unused_bits, bytes }),
            Value::OctetString(bytes) => Ok(Self::OctetString(bytes)),
            Value::Date(value) => Ok(Self::Date(value)),
            Value::Time(value) => Ok(Self::Time(value)),
            Value::ObjectIdentifier { object_type, instance } => Ok(Self::ObjectIdentifier { object_type, instance }),
            Value::ContextPrimitive { tag_number, bytes }
            | Value::UnsupportedApplication { tag_number, bytes } => Ok(Self::Unsupported { tag_number, bytes }),
            Value::Double(_) | Value::OpeningTag(_) | Value::ClosingTag(_) => Err(TrendLogRecordError::InvalidValue),
        }
    }

    pub fn value_kind(&self) -> TrendLogValueKind {
        match self {
            Self::Null => TrendLogValueKind::Null,
            Self::Boolean(_) => TrendLogValueKind::Boolean,
            Self::Numeric(_) => TrendLogValueKind::Numeric,
            Self::Enumerated(_) => TrendLogValueKind::Enumerated,
            Self::Unsigned(_) => TrendLogValueKind::Unsigned,
            Self::Signed(_) => TrendLogValueKind::Signed,
            Self::String { .. } => TrendLogValueKind::String,
            Self::BitString { .. } => TrendLogValueKind::BitString,
            Self::OctetString(_) => TrendLogValueKind::OctetString,
            Self::Date(_) => TrendLogValueKind::Date,
            Self::Time(_) => TrendLogValueKind::Time,
            Self::ObjectIdentifier { .. } => TrendLogValueKind::ObjectIdentifier,
            Self::Unsupported { .. } => TrendLogValueKind::Unknown,
        }
    }

    pub fn validate(&self) -> Result<(), TrendLogRecordError> {
        match self {
            Self::Numeric(value) if !value.is_finite() => Err(TrendLogRecordError::InvalidValue),
            Self::String { bytes, .. } | Self::OctetString(bytes) | Self::BitString { bytes, .. }
                if bytes.len() > BACNET_TREND_LOG_MAX_RECORD_BYTES => Err(TrendLogRecordError::InvalidValue),
            Self::BitString { unused_bits, bytes } if *unused_bits > 7 || (bytes.is_empty() && *unused_bits != 0) =>
                Err(TrendLogRecordError::InvalidValue),
            Self::ObjectIdentifier { object_type, instance }
                if *object_type > 1_023 || *instance > 4_194_302 => Err(TrendLogRecordError::InvalidValue),
            Self::Unsupported { bytes, .. } if bytes.len() > BACNET_TREND_LOG_MAX_RECORD_BYTES =>
                Err(TrendLogRecordError::InvalidValue),
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendLogValueKind {
    Boolean,
    Numeric,
    Enumerated,
    Unsigned,
    Signed,
    String,
    BitString,
    OctetString,
    Date,
    Time,
    ObjectIdentifier,
    Null,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendLogTimestamp {
    Time { time: [u8; 4] },
    SequenceNumber(u16),
    DateTime { date: [u8; 4], time: [u8; 4] },
}

impl TrendLogTimestamp {
    pub fn validate(&self) -> Result<(), TrendLogRecordError> {
        if let Self::Time { time } | Self::DateTime { time, .. } = self {
            let value = crate::bacnet_server_calendar::BacnetTime {
                hour: time[0], minute: time[1], second: time[2], hundredths: time[3],
            };
            value.validate().map_err(|_| TrendLogRecordError::InvalidTimestamp)?;
        }
        if let Self::DateTime { date, .. } = self {
            let value = crate::bacnet_server_calendar::BacnetCalendarDate {
                year: date[0], month: date[1], day: date[2], weekday: date[3],
            };
            value.validate().map_err(|_| TrendLogRecordError::InvalidTimestamp)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTrendLogRecord {
    pub sequence_number: u32,
    pub timestamp: TrendLogTimestamp,
    pub value: TrendLogTypedValue,
    /// BACnet Log_Status flags: in-alarm, fault, overridden, out-of-service.
    pub status_flags: u8,
}

impl BacnetTrendLogRecord {
    pub fn validate(&self) -> Result<(), TrendLogRecordError> {
        if self.sequence_number == 0 || self.status_flags & !0x0f != 0 {
            return Err(TrendLogRecordError::InvalidRecord);
        }
        self.timestamp.validate()?;
        self.value.validate()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogMultipleReference {
    pub device_identifier: Option<u32>,
    pub object_type: u16,
    pub object_instance: u32,
    pub property_id: u32,
    pub array_index: Option<u32>,
}

impl TrendLogMultipleReference {
    pub fn validate(&self) -> Result<(), TrendLogRecordError> {
        if self.device_identifier.is_some_and(|v| v > 4_194_302)
            || self.object_type > 1_023 || self.object_instance > 4_194_302
            || self.property_id > 4_194_303
            || self.array_index.is_some_and(|v| v > 4_194_303)
        {
            return Err(TrendLogRecordError::InvalidReference);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogMultipleMapping {
    pub trend_log_instance: u32,
    pub mappings: BTreeMap<String, TrendLogMultipleReference>,
}

impl TrendLogMultipleMapping {
    pub fn validate(&self) -> Result<(), TrendLogRecordError> {
        if self.trend_log_instance > 4_194_302 || self.mappings.is_empty() || self.mappings.len() > 256 {
            return Err(TrendLogRecordError::InvalidReference);
        }
        let mut unique = std::collections::BTreeSet::new();
        for (history_id, reference) in &self.mappings {
            if history_id.trim().is_empty() || history_id.len() > 512 {
                return Err(TrendLogRecordError::InvalidReference);
            }
            reference.validate()?;
            if !unique.insert(*reference) {
                return Err(TrendLogRecordError::DuplicateReference);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrendLogRecordError {
    InvalidValue,
    InvalidTimestamp,
    InvalidRecord,
    InvalidReference,
    DuplicateReference,
    InvalidCapacity,
    LoggingDisabled,
    BufferFull,
    CounterExhausted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLocalTrendLogBuffer {
    pub object_instance: u32,
    pub enabled: bool,
    pub out_of_service: bool,
    pub stop_when_full: bool,
    pub buffer_size: usize,
    pub total_record_count: u32,
    pub next_sequence_number: u32,
    pub records: VecDeque<BacnetTrendLogRecord>,
}

impl BacnetLocalTrendLogBuffer {
    pub fn new(object_instance: u32, buffer_size: usize, stop_when_full: bool) -> Result<Self, TrendLogRecordError> {
        if object_instance > 4_194_302 || buffer_size == 0 || buffer_size > BACNET_TREND_LOG_MAX_BUFFER_CAPACITY {
            return Err(TrendLogRecordError::InvalidCapacity);
        }
        Ok(Self {
            object_instance, enabled: false, out_of_service: false, stop_when_full,
            buffer_size, total_record_count: 0, next_sequence_number: 1,
            records: VecDeque::with_capacity(buffer_size.min(4096)),
        })
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn append(
        &mut self,
        timestamp: TrendLogTimestamp,
        value: TrendLogTypedValue,
        status_flags: u8,
    ) -> Result<u32, TrendLogRecordError> {
        if !self.enabled || self.out_of_service { return Err(TrendLogRecordError::LoggingDisabled); }
        if self.records.len() >= self.buffer_size && self.stop_when_full {
            self.enabled = false;
            return Err(TrendLogRecordError::BufferFull);
        }
        let record = BacnetTrendLogRecord {
            sequence_number: self.next_sequence_number,
            timestamp, value, status_flags,
        };
        record.validate()?;
        let sequence = record.sequence_number;
        if self.records.len() == self.buffer_size {
            self.records.pop_front();
        }
        self.records.push_back(record);
        self.total_record_count = self.total_record_count.saturating_add(1);
        self.next_sequence_number = if sequence == BACNET_MAX_TREND_LOG_SEQUENCE { 1 } else { sequence + 1 };
        Ok(sequence)
    }

    pub fn record_count(&self) -> usize {
        self.records.len()
    }

    pub fn read_range_by_sequence(&self, reference: u32, count: usize) -> Result<Vec<&BacnetTrendLogRecord>, TrendLogRecordError> {
        if reference == 0 || count == 0 || count > self.buffer_size {
            return Err(TrendLogRecordError::InvalidRecord);
        }
        let start = self.records.iter().position(|record| record.sequence_number == reference)
            .ok_or(TrendLogRecordError::InvalidRecord)?;
        Ok(self.records.iter().skip(start).take(count).collect())
    }

    pub fn validate(&self) -> Result<(), TrendLogRecordError> {
        if self.object_instance > 4_194_302 || self.buffer_size == 0
            || self.buffer_size > BACNET_TREND_LOG_MAX_BUFFER_CAPACITY
            || self.records.len() > self.buffer_size || self.next_sequence_number == 0
        {
            return Err(TrendLogRecordError::InvalidCapacity);
        }
        let mut previous = None;
        for record in &self.records {
            record.validate()?;
            if previous.is_some_and(|last| record.sequence_number != next_sequence(last)) {
                return Err(TrendLogRecordError::InvalidRecord);
            }
            previous = Some(record.sequence_number);
        }
        Ok(())
    }
}

pub fn next_sequence(sequence: u32) -> u32 {
    if sequence == BACNET_MAX_TREND_LOG_SEQUENCE { 1 } else { sequence + 1 }
}


#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendLogTypeResolutionSource {
    LogDeviceObjectProperty,
    ExistingRecord,
    AsnFallback,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogTypeResolution {
    pub value_kind: TrendLogValueKind,
    pub source: TrendLogTypeResolutionSource,
    pub diagnostic_required: bool,
}

impl TrendLogTypeResolution {
    /// Niagara order: resolve Log_DeviceObjectProperty through object/property
    /// metadata; inspect existing typed records; fall back to referenced ASN
    /// type; otherwise preserve Unknown and require a visible diagnostic.
    pub fn resolve(
        reference: Option<&TrendLogMultipleReference>,
        sample_records: &[TrendLogTypedValue],
        asn_fallback: Option<i32>,
    ) -> Self {
        if let Some(reference) = reference {
            if reference.validate().is_ok() {
                if let Some(asn_type) = crate::bacnet_niagara_property_catalog::niagara_property_asn_type(
                    u32::from(reference.object_type), reference.property_id,
                ) {
                    if let Some(kind) = i32::try_from(asn_type).ok().and_then(value_kind_from_application_tag) {
                        return Self { value_kind: kind, source: TrendLogTypeResolutionSource::LogDeviceObjectProperty, diagnostic_required: false };
                    }
                }
            }
        }
        if let Some(record) = sample_records.iter().find(|value| !matches!(value, TrendLogTypedValue::Null | TrendLogTypedValue::Unsupported { .. })) {
            return Self { value_kind: record.value_kind(), source: TrendLogTypeResolutionSource::ExistingRecord, diagnostic_required: false };
        }
        if let Some(kind) = asn_fallback.and_then(value_kind_from_application_tag) {
            return Self { value_kind: kind, source: TrendLogTypeResolutionSource::AsnFallback, diagnostic_required: false };
        }
        Self { value_kind: TrendLogValueKind::Unknown, source: TrendLogTypeResolutionSource::Unknown, diagnostic_required: true }
    }
}

fn value_kind_from_application_tag(tag: i32) -> Option<TrendLogValueKind> {
    Some(match tag {
        0 => TrendLogValueKind::Null,
        1 => TrendLogValueKind::Boolean,
        2 => TrendLogValueKind::Unsigned,
        3 => TrendLogValueKind::Signed,
        4 | 5 => TrendLogValueKind::Numeric,
        6 => TrendLogValueKind::OctetString,
        7 => TrendLogValueKind::String,
        8 => TrendLogValueKind::BitString,
        9 => TrendLogValueKind::Enumerated,
        10 => TrendLogValueKind::Date,
        11 => TrendLogValueKind::Time,
        12 => TrendLogValueKind::ObjectIdentifier,
        _ => return None,
    })
}

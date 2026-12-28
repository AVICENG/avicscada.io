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
    LogStatus(u8),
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
    Failure { error_class: u16, error_code: u16 },
    TimeChange(f64),
    Any(serde_json::Value),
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
        if values.len() != 1 {
            return Err(TrendLogRecordError::InvalidValue);
        }
        match values
            .into_iter()
            .next()
            .ok_or(TrendLogRecordError::InvalidValue)?
        {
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
            Value::ObjectIdentifier {
                object_type,
                instance,
            } => Ok(Self::ObjectIdentifier {
                object_type,
                instance,
            }),
            Value::ContextPrimitive { tag_number, bytes }
            | Value::UnsupportedApplication { tag_number, bytes } => {
                Ok(Self::Unsupported { tag_number, bytes })
            }
            Value::Double(_) | Value::OpeningTag(_) | Value::ClosingTag(_) => {
                Err(TrendLogRecordError::InvalidValue)
            }
        }
    }

    /// Convert the typed JSON emitted by C bacnet_log_record_decode().
    /// The LogDatum CHOICE tag remains explicit; numeric-looking values are
    /// never used to infer a different BACnet choice.
    pub fn from_worker_datum(
        tag: u8,
        value: &serde_json::Value,
    ) -> Result<Self, TrendLogRecordError> {
        let result = match tag {
            0 => Self::LogStatus(
                value
                    .as_u64()
                    .and_then(|v| u8::try_from(v).ok())
                    .ok_or(TrendLogRecordError::InvalidValue)?,
            ),
            1 => Self::Boolean(value.as_bool().ok_or(TrendLogRecordError::InvalidValue)?),
            2 => Self::Numeric(
                value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or(TrendLogRecordError::InvalidValue)?,
            ),
            3 => Self::Enumerated(
                value
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or(TrendLogRecordError::InvalidValue)?,
            ),
            4 => Self::Unsigned(value.as_u64().ok_or(TrendLogRecordError::InvalidValue)?),
            5 => Self::Signed(value.as_i64().ok_or(TrendLogRecordError::InvalidValue)?),
            6 => {
                let values = value.as_array().ok_or(TrendLogRecordError::InvalidValue)?;
                if values.len() > BACNET_TREND_LOG_MAX_RECORD_BYTES * 8
                    || values.iter().any(|v| !v.is_boolean())
                {
                    return Err(TrendLogRecordError::InvalidValue);
                }
                let mut bytes = vec![0u8; values.len().div_ceil(8)];
                for (index, bit) in values.iter().enumerate() {
                    if bit.as_bool() == Some(true) {
                        bytes[index / 8] |= 0x80u8 >> (index % 8);
                    }
                }
                let unused_bits = if values.is_empty() {
                    0
                } else {
                    ((8 - (values.len() % 8)) % 8) as u8
                };
                Self::BitString { unused_bits, bytes }
            }
            7 if value.is_null() => Self::Null,
            8 => {
                let class = value
                    .get("error_class")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok())
                    .ok_or(TrendLogRecordError::InvalidValue)?;
                let code = value
                    .get("error_code")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok())
                    .ok_or(TrendLogRecordError::InvalidValue)?;
                Self::Failure {
                    error_class: class,
                    error_code: code,
                }
            }
            9 => Self::TimeChange(
                value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or(TrendLogRecordError::InvalidValue)?,
            ),
            10 => Self::Any(value.clone()),
            _ => return Err(TrendLogRecordError::InvalidValue),
        };
        result.validate()?;
        Ok(result)
    }

    pub fn value_kind(&self) -> TrendLogValueKind {
        match self {
            Self::Null => TrendLogValueKind::Null,
            Self::LogStatus(_) => TrendLogValueKind::LogStatus,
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
            Self::Failure { .. } => TrendLogValueKind::Failure,
            Self::TimeChange(_) => TrendLogValueKind::TimeChange,
            Self::Any(_) => TrendLogValueKind::Any,
            Self::Unsupported { .. } => TrendLogValueKind::Unknown,
        }
    }

    pub fn validate(&self) -> Result<(), TrendLogRecordError> {
        match self {
            Self::Numeric(value) | Self::TimeChange(value) if !value.is_finite() => {
                Err(TrendLogRecordError::InvalidValue)
            }
            Self::String { bytes, .. }
            | Self::OctetString(bytes)
            | Self::BitString { bytes, .. }
                if bytes.len() > BACNET_TREND_LOG_MAX_RECORD_BYTES =>
            {
                Err(TrendLogRecordError::InvalidValue)
            }
            Self::BitString { unused_bits, bytes }
                if *unused_bits > 7 || (bytes.is_empty() && *unused_bits != 0) =>
            {
                Err(TrendLogRecordError::InvalidValue)
            }
            Self::ObjectIdentifier {
                object_type,
                instance,
            } if *object_type > 1_023 || *instance > 4_194_302 => {
                Err(TrendLogRecordError::InvalidValue)
            }
            Self::Unsupported { bytes, .. } if bytes.len() > BACNET_TREND_LOG_MAX_RECORD_BYTES => {
                Err(TrendLogRecordError::InvalidValue)
            }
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
    LogStatus,
    Failure,
    TimeChange,
    Any,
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
    pub fn from_worker_json(value: &serde_json::Value) -> Result<Self, TrendLogRecordError> {
        let field = |name: &str| {
            value
                .get(name)
                .and_then(serde_json::Value::as_u64)
                .and_then(|v| u8::try_from(v).ok())
                .ok_or(TrendLogRecordError::InvalidTimestamp)
        };
        let date = [
            field("year")?,
            field("month")?,
            field("day")?,
            field("weekday")?,
        ];
        let time = [
            field("hour")?,
            field("minute")?,
            field("second")?,
            field("hundredths")?,
        ];
        let timestamp = Self::DateTime { date, time };
        timestamp.validate()?;
        Ok(timestamp)
    }

    pub fn validate(&self) -> Result<(), TrendLogRecordError> {
        if let Self::Time { time } | Self::DateTime { time, .. } = self {
            let value = crate::bacnet_server_calendar::BacnetTime {
                hour: time[0],
                minute: time[1],
                second: time[2],
                hundredths: time[3],
            };
            value
                .validate()
                .map_err(|_| TrendLogRecordError::InvalidTimestamp)?;
        }
        if let Self::DateTime { date, .. } = self {
            let value = crate::bacnet_server_calendar::BacnetCalendarDate {
                year: date[0],
                month: date[1],
                day: date[2],
                weekday: date[3],
            };
            value
                .validate()
                .map_err(|_| TrendLogRecordError::InvalidTimestamp)?;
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
    pub fn from_worker_json(value: &serde_json::Value) -> Result<Self, TrendLogRecordError> {
        let sequence_number = value
            .get("sequence")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(TrendLogRecordError::InvalidRecord)?;
        let datum_tag = value
            .get("datum_tag")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u8::try_from(v).ok())
            .ok_or(TrendLogRecordError::InvalidValue)?;
        let status_flags = value
            .get("status_flags")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u8::try_from(v).ok())
            .ok_or(TrendLogRecordError::InvalidRecord)?;
        let timestamp = TrendLogTimestamp::from_worker_json(
            value
                .get("timestamp")
                .ok_or(TrendLogRecordError::InvalidTimestamp)?,
        )?;
        let datum = value
            .get("value")
            .ok_or(TrendLogRecordError::InvalidValue)?;
        let record = Self {
            sequence_number,
            timestamp,
            value: TrendLogTypedValue::from_worker_datum(datum_tag, datum)?,
            status_flags,
        };
        record.validate()?;
        Ok(record)
    }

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
            || self.object_type > 1_023
            || self.object_instance > 4_194_302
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
        if self.trend_log_instance > 4_194_302
            || self.mappings.is_empty()
            || self.mappings.len() > 256
        {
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
    pub fn new(
        object_instance: u32,
        buffer_size: usize,
        stop_when_full: bool,
    ) -> Result<Self, TrendLogRecordError> {
        if object_instance > 4_194_302
            || buffer_size == 0
            || buffer_size > BACNET_TREND_LOG_MAX_BUFFER_CAPACITY
        {
            return Err(TrendLogRecordError::InvalidCapacity);
        }
        Ok(Self {
            object_instance,
            enabled: false,
            out_of_service: false,
            stop_when_full,
            buffer_size,
            total_record_count: 0,
            next_sequence_number: 1,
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
        if !self.enabled || self.out_of_service {
            return Err(TrendLogRecordError::LoggingDisabled);
        }
        if self.records.len() >= self.buffer_size && self.stop_when_full {
            self.enabled = false;
            return Err(TrendLogRecordError::BufferFull);
        }
        let record = BacnetTrendLogRecord {
            sequence_number: self.next_sequence_number,
            timestamp,
            value,
            status_flags,
        };
        record.validate()?;
        let sequence = record.sequence_number;
        if self.records.len() == self.buffer_size {
            self.records.pop_front();
        }
        self.records.push_back(record);
        self.total_record_count = self.total_record_count.saturating_add(1);
        self.next_sequence_number = if sequence == BACNET_MAX_TREND_LOG_SEQUENCE {
            1
        } else {
            sequence + 1
        };
        Ok(sequence)
    }

    pub fn record_count(&self) -> usize {
        self.records.len()
    }

    pub fn start_logging(&mut self) {
        self.enabled = true;
    }

    pub fn stop_logging(&mut self) {
        self.enabled = false;
    }

    pub fn set_out_of_service(&mut self, value: bool) {
        self.out_of_service = value;
    }

    /// BACnet ReadRange by position uses a one-based record position.
    pub fn read_range_by_position(
        &self,
        reference: u32,
        count: usize,
    ) -> Result<Vec<&BacnetTrendLogRecord>, TrendLogRecordError> {
        if reference == 0 || count == 0 || count > self.buffer_size {
            return Err(TrendLogRecordError::InvalidRecord);
        }
        let start =
            usize::try_from(reference - 1).map_err(|_| TrendLogRecordError::InvalidRecord)?;
        if start >= self.records.len() {
            return Err(TrendLogRecordError::InvalidRecord);
        }
        Ok(self.records.iter().skip(start).take(count).collect())
    }

    /// BACnet ReadRange by time. Mixing Time-only, DateTime and sequence
    /// timestamps is rejected rather than silently ordering unlike choices.
    pub fn read_range_by_time(
        &self,
        reference: &TrendLogTimestamp,
        count: usize,
    ) -> Result<Vec<&BacnetTrendLogRecord>, TrendLogRecordError> {
        reference.validate()?;
        if count == 0 || count > self.buffer_size {
            return Err(TrendLogRecordError::InvalidRecord);
        }
        let mut started = false;
        let mut result = Vec::new();
        for record in &self.records {
            if !started {
                let ordering = compare_timestamp(&record.timestamp, reference)?;
                if ordering != std::cmp::Ordering::Less {
                    started = true;
                }
            }
            if started && result.len() < count {
                result.push(record);
            }
        }
        Ok(result)
    }

    pub fn read_range_by_sequence(
        &self,
        reference: u32,
        count: usize,
    ) -> Result<Vec<&BacnetTrendLogRecord>, TrendLogRecordError> {
        if reference == 0 || count == 0 || count > self.buffer_size {
            return Err(TrendLogRecordError::InvalidRecord);
        }
        let start = self
            .records
            .iter()
            .position(|record| record.sequence_number == reference)
            .ok_or(TrendLogRecordError::InvalidRecord)?;
        Ok(self.records.iter().skip(start).take(count).collect())
    }

    pub fn validate(&self) -> Result<(), TrendLogRecordError> {
        if self.object_instance > 4_194_302
            || self.buffer_size == 0
            || self.buffer_size > BACNET_TREND_LOG_MAX_BUFFER_CAPACITY
            || self.records.len() > self.buffer_size
            || self.next_sequence_number == 0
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
        if previous.is_some_and(|last| self.next_sequence_number != next_sequence(last))
            || self.total_record_count < self.records.len() as u32
        {
            return Err(TrendLogRecordError::InvalidRecord);
        }
        Ok(())
    }
}

pub fn next_sequence(sequence: u32) -> u32 {
    if sequence == BACNET_MAX_TREND_LOG_SEQUENCE {
        1
    } else {
        sequence + 1
    }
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
                if let Some(asn_type) =
                    crate::bacnet_niagara_property_catalog::niagara_property_asn_type(
                        u32::from(reference.object_type),
                        reference.property_id,
                    )
                {
                    if let Some(kind) = i32::try_from(asn_type)
                        .ok()
                        .and_then(value_kind_from_application_tag)
                    {
                        return Self {
                            value_kind: kind,
                            source: TrendLogTypeResolutionSource::LogDeviceObjectProperty,
                            diagnostic_required: false,
                        };
                    }
                }
            }
        }
        if let Some(record) = sample_records.iter().find(|value| {
            !matches!(
                value,
                TrendLogTypedValue::Null | TrendLogTypedValue::Unsupported { .. }
            )
        }) {
            return Self {
                value_kind: record.value_kind(),
                source: TrendLogTypeResolutionSource::ExistingRecord,
                diagnostic_required: false,
            };
        }
        if let Some(kind) = asn_fallback.and_then(value_kind_from_application_tag) {
            return Self {
                value_kind: kind,
                source: TrendLogTypeResolutionSource::AsnFallback,
                diagnostic_required: false,
            };
        }
        Self {
            value_kind: TrendLogValueKind::Unknown,
            source: TrendLogTypeResolutionSource::Unknown,
            diagnostic_required: true,
        }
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

pub const BACNET_TREND_LOG_DISCOVERY_MAX_OBJECTS: usize = 4_096;
pub const BACNET_TREND_LOG_DISCOVERY_MAX_PROPERTY_BYTES: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogObjectId {
    pub object_type: u16,
    pub instance: u32,
}

impl TrendLogObjectId {
    pub fn validate(self) -> Result<(), TrendLogDiscoveryError> {
        if !matches!(
            self.object_type,
            BACNET_TREND_LOG_OBJECT_TYPE | BACNET_TREND_LOG_MULTIPLE_OBJECT_TYPE
        ) || self.instance > 4_194_302
        {
            return Err(TrendLogDiscoveryError::InvalidObject);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendLogDiscoveryPhase {
    Enumerating,
    ReadingProperties,
    Ready,
    Partial,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogDiscoveryReadRequest {
    pub object: TrendLogObjectId,
    pub property_id: u32,
    pub timeout_ms: u32,
}

impl TrendLogDiscoveryReadRequest {
    pub fn worker_payload(&self, device_instance: u32) -> serde_json::Value {
        serde_json::json!({
            "device_instance": device_instance,
            "object_type": self.object.object_type,
            "object_instance": self.object.instance,
            "property_id": self.property_id,
            "timeout_ms": self.timeout_ms
        })
    }

    pub const fn worker_command(&self) -> &'static str {
        "read_property_wire"
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogObjectListPageRequest {
    pub device_instance: u32,
    pub offset: u32,
    pub limit: u32,
    pub timeout_ms: u32,
}

impl TrendLogObjectListPageRequest {
    pub fn worker_payload(&self) -> serde_json::Value {
        serde_json::json!({
            "device_instance": self.device_instance,
            "offset": self.offset,
            "limit": self.limit,
            "timeout_ms": self.timeout_ms
        })
    }

    pub const fn worker_command(&self) -> &'static str {
        "read_object_list_page"
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogDiscoveryProposal {
    pub object: TrendLogObjectId,
    pub object_name: Option<String>,
    pub object_name_encoding: Option<u8>,
    pub object_name_bytes: Option<Vec<u8>>,
    pub description: Option<String>,
    pub description_encoding: Option<u8>,
    pub description_bytes: Option<Vec<u8>>,
    pub log_device_object_property_wire: Option<Vec<u8>>,
    pub resolution: TrendLogTypeResolution,
    pub diagnostic: Option<String>,
}

impl TrendLogDiscoveryProposal {
    pub fn resolve_from_log_device_object_property(
        &mut self,
        sample_records: &[TrendLogTypedValue],
        asn_fallback: Option<i32>,
    ) {
        let reference = self
            .log_device_object_property_wire
            .as_deref()
            .and_then(decode_log_device_object_property_reference);
        self.resolve_type(reference.as_ref(), sample_records, asn_fallback);
    }

    pub fn resolve_type(
        &mut self,
        reference: Option<&TrendLogMultipleReference>,
        samples: &[TrendLogTypedValue],
        asn_fallback: Option<i32>,
    ) {
        self.resolution = TrendLogTypeResolution::resolve(reference, samples, asn_fallback);
        self.diagnostic = self
            .resolution
            .diagnostic_required
            .then(|| "trend_log_value_type_unknown".to_owned());
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrendLogDiscoveryError {
    InvalidDevice,
    InvalidGeneration,
    InvalidTimeout,
    InvalidPage,
    InvalidObject,
    TooManyObjects,
    WrongPhase,
    UnknownObject,
    UnsupportedProperty,
    EmptyProperty,
    PropertyTooLarge,
    DuplicateProperty,
    InvalidWireResponse,
    StaleGeneration,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTrendLogDiscoveryJob {
    pub job_id: String,
    pub device_instance: u32,
    pub station_generation: u64,
    pub phase: TrendLogDiscoveryPhase,
    pub next_object_offset: u32,
    pub more_follows: bool,
    pub objects: Vec<TrendLogObjectId>,
    pub completed: BTreeMap<TrendLogObjectId, BTreeMap<u32, Vec<u8>>>,
    pub in_flight_reads: std::collections::BTreeSet<(TrendLogObjectId, u32)>,
    pub failed: Vec<TrendLogObjectId>,
}

impl BacnetTrendLogDiscoveryJob {
    pub fn new(
        job_id: impl Into<String>,
        device_instance: u32,
        station_generation: u64,
    ) -> Result<Self, TrendLogDiscoveryError> {
        let job_id = job_id.into();
        if job_id.trim().is_empty() || job_id.len() > 128 {
            return Err(TrendLogDiscoveryError::InvalidDevice);
        }
        if device_instance > 4_194_302 {
            return Err(TrendLogDiscoveryError::InvalidDevice);
        }
        if station_generation == 0 {
            return Err(TrendLogDiscoveryError::InvalidGeneration);
        }
        Ok(Self {
            job_id,
            device_instance,
            station_generation,
            phase: TrendLogDiscoveryPhase::Enumerating,
            next_object_offset: 0,
            more_follows: true,
            objects: Vec::new(),
            completed: BTreeMap::new(),
            in_flight_reads: std::collections::BTreeSet::new(),
            failed: Vec::new(),
        })
    }

    pub fn object_list_page_request(
        &self,
        limit: u32,
        timeout_ms: u32,
    ) -> Result<TrendLogObjectListPageRequest, TrendLogDiscoveryError> {
        if self.phase != TrendLogDiscoveryPhase::Enumerating
            || !self.more_follows
            || limit == 0
            || limit > 32
            || self.next_object_offset > 16_384
        {
            return Err(TrendLogDiscoveryError::InvalidPage);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(TrendLogDiscoveryError::InvalidTimeout);
        }
        Ok(TrendLogObjectListPageRequest {
            device_instance: self.device_instance,
            offset: self.next_object_offset,
            limit,
            timeout_ms,
        })
    }

    pub fn accept_object_list_page_response(
        &mut self,
        active_generation: u64,
        payload: &serde_json::Value,
    ) -> Result<(), TrendLogDiscoveryError> {
        self.check_generation(active_generation)?;
        if self.phase != TrendLogDiscoveryPhase::Enumerating
            || payload
                .get("device_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.device_instance))
        {
            return Err(TrendLogDiscoveryError::InvalidWireResponse);
        }
        let offset = payload
            .get("page_offset")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(TrendLogDiscoveryError::InvalidWireResponse)?;
        let complete = payload
            .get("complete")
            .and_then(serde_json::Value::as_bool)
            .ok_or(TrendLogDiscoveryError::InvalidWireResponse)?;
        let values = payload
            .get("objects")
            .and_then(serde_json::Value::as_array)
            .ok_or(TrendLogDiscoveryError::InvalidWireResponse)?;
        if offset != self.next_object_offset
            || values.len() > 32
            || (!complete && values.is_empty())
        {
            return Err(TrendLogDiscoveryError::InvalidPage);
        }
        let next_offset = self
            .next_object_offset
            .checked_add(values.len() as u32)
            .filter(|v| *v <= 16_384)
            .ok_or(TrendLogDiscoveryError::TooManyObjects)?;
        let mut staged = Vec::new();
        for value in values {
            let object_type = value
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                .and_then(|v| u16::try_from(v).ok())
                .ok_or(TrendLogDiscoveryError::InvalidWireResponse)?;
            let instance = value
                .get("instance")
                .and_then(serde_json::Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or(TrendLogDiscoveryError::InvalidWireResponse)?;
            let object = TrendLogObjectId {
                object_type,
                instance,
            };
            if matches!(
                object_type,
                BACNET_TREND_LOG_OBJECT_TYPE | BACNET_TREND_LOG_MULTIPLE_OBJECT_TYPE
            ) {
                object.validate()?;
                if !self.objects.contains(&object) && !staged.contains(&object) {
                    staged.push(object);
                }
            }
        }
        if self.objects.len().saturating_add(staged.len()) > BACNET_TREND_LOG_DISCOVERY_MAX_OBJECTS
        {
            return Err(TrendLogDiscoveryError::TooManyObjects);
        }
        self.objects.extend(staged);
        self.next_object_offset = next_offset;
        self.more_follows = !complete;
        if complete {
            self.phase = if self.objects.is_empty() {
                TrendLogDiscoveryPhase::Ready
            } else {
                TrendLogDiscoveryPhase::ReadingProperties
            };
        }
        Ok(())
    }

    pub fn pending_reads(
        &self,
        active_generation: u64,
        timeout_ms: u32,
    ) -> Result<Vec<TrendLogDiscoveryReadRequest>, TrendLogDiscoveryError> {
        self.check_generation(active_generation)?;
        if self.phase != TrendLogDiscoveryPhase::ReadingProperties {
            return Err(TrendLogDiscoveryError::WrongPhase);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(TrendLogDiscoveryError::InvalidTimeout);
        }
        let mut requests = Vec::new();
        for object in &self.objects {
            if self.failed.contains(object) {
                continue;
            }
            let properties = self.completed.get(object);
            for property_id in [77, PROP_LOG_DEVICE_OBJECT_PROPERTY, 28] {
                if !properties.is_some_and(|map| map.contains_key(&property_id))
                    && !self.in_flight_reads.contains(&(*object, property_id))
                {
                    requests.push(TrendLogDiscoveryReadRequest {
                        object: *object,
                        property_id,
                        timeout_ms,
                    });
                }
            }
        }
        Ok(requests)
    }

    pub fn schedule_pending_reads(
        &mut self,
        active_generation: u64,
        timeout_ms: u32,
    ) -> Result<Vec<TrendLogDiscoveryReadRequest>, TrendLogDiscoveryError> {
        self.check_generation(active_generation)?;
        let requests = self.pending_reads(active_generation, timeout_ms)?;
        for request in &requests {
            self.in_flight_reads
                .insert((request.object, request.property_id));
        }
        Ok(requests)
    }

    pub fn record_property_wire_response(
        &mut self,
        active_generation: u64,
        object: TrendLogObjectId,
        payload: &serde_json::Value,
    ) -> Result<bool, TrendLogDiscoveryError> {
        self.check_generation(active_generation)?;
        if payload
            .get("device_instance")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(self.device_instance))
            || payload
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(object.object_type))
            || payload
                .get("object_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(object.instance))
        {
            return Err(TrendLogDiscoveryError::InvalidWireResponse);
        }
        let property_id = payload
            .get("property_id")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(TrendLogDiscoveryError::InvalidWireResponse)?;
        let wire_hex = payload
            .get("wire_hex")
            .and_then(serde_json::Value::as_str)
            .ok_or(TrendLogDiscoveryError::InvalidWireResponse)?;
        if wire_hex.len() > BACNET_TREND_LOG_DISCOVERY_MAX_PROPERTY_BYTES * 2 {
            return Err(TrendLogDiscoveryError::PropertyTooLarge);
        }
        let bytes = decode_hex(wire_hex)?;
        self.record_property(active_generation, object, property_id, bytes)
    }

    pub fn record_property(
        &mut self,
        active_generation: u64,
        object: TrendLogObjectId,
        property_id: u32,
        bytes: Vec<u8>,
    ) -> Result<bool, TrendLogDiscoveryError> {
        self.check_generation(active_generation)?;
        if self.phase != TrendLogDiscoveryPhase::ReadingProperties {
            return Err(TrendLogDiscoveryError::WrongPhase);
        }
        if !self.objects.contains(&object) {
            return Err(TrendLogDiscoveryError::UnknownObject);
        }
        if !matches!(property_id, 77 | PROP_LOG_DEVICE_OBJECT_PROPERTY | 28) {
            return Err(TrendLogDiscoveryError::UnsupportedProperty);
        }
        if bytes.is_empty() {
            return Err(TrendLogDiscoveryError::EmptyProperty);
        }
        if bytes.len() > BACNET_TREND_LOG_DISCOVERY_MAX_PROPERTY_BYTES {
            return Err(TrendLogDiscoveryError::PropertyTooLarge);
        }
        let properties = self.completed.entry(object).or_default();
        if properties.contains_key(&property_id) {
            return Err(TrendLogDiscoveryError::DuplicateProperty);
        }
        properties.insert(property_id, bytes);
        self.in_flight_reads.remove(&(object, property_id));
        self.refresh_phase();
        Ok(matches!(
            self.phase,
            TrendLogDiscoveryPhase::Ready | TrendLogDiscoveryPhase::Partial
        ))
    }

    pub fn record_failure(
        &mut self,
        active_generation: u64,
        object: TrendLogObjectId,
    ) -> Result<bool, TrendLogDiscoveryError> {
        self.check_generation(active_generation)?;
        if self.phase != TrendLogDiscoveryPhase::ReadingProperties {
            return Err(TrendLogDiscoveryError::WrongPhase);
        }
        if !self.objects.contains(&object) {
            return Err(TrendLogDiscoveryError::UnknownObject);
        }
        self.completed.remove(&object);
        self.in_flight_reads
            .retain(|(candidate, _)| *candidate != object);
        if !self.failed.contains(&object) {
            self.failed.push(object);
        }
        self.refresh_phase();
        Ok(matches!(
            self.phase,
            TrendLogDiscoveryPhase::Ready | TrendLogDiscoveryPhase::Partial
        ))
    }

    pub fn proposals(
        &self,
        active_generation: u64,
    ) -> Result<Vec<TrendLogDiscoveryProposal>, TrendLogDiscoveryError> {
        self.check_generation(active_generation)?;
        if !matches!(
            self.phase,
            TrendLogDiscoveryPhase::Ready | TrendLogDiscoveryPhase::Partial
        ) {
            return Err(TrendLogDiscoveryError::WrongPhase);
        }
        let mut proposals = Vec::new();
        for object in &self.objects {
            let Some(properties) = self.completed.get(object) else {
                continue;
            };
            let object_name_raw = properties
                .get(&77)
                .and_then(|bytes| decode_character_string(bytes));
            let description_raw = properties
                .get(&28)
                .and_then(|bytes| decode_character_string(bytes));
            let object_name = object_name_raw.as_ref().and_then(|(encoding, bytes)| {
                (*encoding == 0)
                    .then(|| String::from_utf8(bytes.clone()).ok())
                    .flatten()
            });
            let description = description_raw.as_ref().and_then(|(encoding, bytes)| {
                (*encoding == 0)
                    .then(|| String::from_utf8(bytes.clone()).ok())
                    .flatten()
            });
            let raw_reference = properties.get(&PROP_LOG_DEVICE_OBJECT_PROPERTY).cloned();
            let resolution = TrendLogTypeResolution::resolve(None, &[], None);
            proposals.push(TrendLogDiscoveryProposal {
                object: *object,
                object_name,
                object_name_encoding: object_name_raw.as_ref().map(|(encoding, _)| *encoding),
                object_name_bytes: object_name_raw.map(|(_, bytes)| bytes),
                description,
                description_encoding: description_raw.as_ref().map(|(encoding, _)| *encoding),
                description_bytes: description_raw.map(|(_, bytes)| bytes),
                log_device_object_property_wire: raw_reference,
                resolution,
                diagnostic: Some("trend_log_type_resolution_pending".to_owned()),
            });
        }
        Ok(proposals)
    }

    pub fn validate(&self) -> Result<(), TrendLogDiscoveryError> {
        if self.job_id.trim().is_empty()
            || self.job_id.len() > 128
            || self.device_instance > 4_194_302
            || self.station_generation == 0
            || self.next_object_offset > 16_384
            || self.objects.len() > BACNET_TREND_LOG_DISCOVERY_MAX_OBJECTS
            || self.completed.len() > self.objects.len()
            || self.in_flight_reads.len() > self.objects.len().saturating_mul(3)
        {
            return Err(TrendLogDiscoveryError::InvalidPage);
        }
        let object_set: std::collections::BTreeSet<_> = self.objects.iter().copied().collect();
        let failed_set: std::collections::BTreeSet<_> = self.failed.iter().copied().collect();
        if object_set.len() != self.objects.len()
            || failed_set.len() != self.failed.len()
            || !failed_set.is_subset(&object_set)
            || self
                .completed
                .keys()
                .any(|object| !object_set.contains(object) || failed_set.contains(object))
        {
            return Err(TrendLogDiscoveryError::InvalidObject);
        }
        for (object, properties) in &self.completed {
            object.validate()?;
            if properties.len() > 3
                || properties.iter().any(|(property, bytes)| {
                    !matches!(*property, 77 | PROP_LOG_DEVICE_OBJECT_PROPERTY | 28)
                        || bytes.is_empty()
                        || bytes.len() > BACNET_TREND_LOG_DISCOVERY_MAX_PROPERTY_BYTES
                })
            {
                return Err(TrendLogDiscoveryError::PropertyTooLarge);
            }
        }
        for (object, property) in &self.in_flight_reads {
            if !object_set.contains(object)
                || failed_set.contains(object)
                || !matches!(*property, 77 | PROP_LOG_DEVICE_OBJECT_PROPERTY | 28)
                || self
                    .completed
                    .get(object)
                    .is_some_and(|map| map.contains_key(property))
            {
                return Err(TrendLogDiscoveryError::InvalidPage);
            }
        }
        if matches!(
            self.phase,
            TrendLogDiscoveryPhase::Ready | TrendLogDiscoveryPhase::Partial
        ) && (self.more_follows
            || !self.in_flight_reads.is_empty()
            || self.objects.iter().any(|object| {
                !failed_set.contains(object)
                    && !self.completed.get(object).is_some_and(|map| {
                        [77, PROP_LOG_DEVICE_OBJECT_PROPERTY, 28]
                            .iter()
                            .all(|id| map.contains_key(id))
                    })
            }))
        {
            return Err(TrendLogDiscoveryError::WrongPhase);
        }
        Ok(())
    }

    pub fn cancel(&mut self, active_generation: u64) -> Result<(), TrendLogDiscoveryError> {
        self.check_generation(active_generation)?;
        if matches!(
            self.phase,
            TrendLogDiscoveryPhase::Ready
                | TrendLogDiscoveryPhase::Partial
                | TrendLogDiscoveryPhase::Cancelled
        ) {
            return Err(TrendLogDiscoveryError::WrongPhase);
        }
        self.phase = TrendLogDiscoveryPhase::Cancelled;
        self.more_follows = false;
        self.in_flight_reads.clear();
        Ok(())
    }

    fn refresh_phase(&mut self) {
        let all_terminal = self.objects.iter().all(|object| {
            self.failed.contains(object)
                || self.completed.get(object).is_some_and(|properties| {
                    [77, PROP_LOG_DEVICE_OBJECT_PROPERTY, 28]
                        .iter()
                        .all(|id| properties.contains_key(id))
                })
        });
        if all_terminal {
            self.phase = if self.failed.is_empty() {
                TrendLogDiscoveryPhase::Ready
            } else {
                TrendLogDiscoveryPhase::Partial
            };
        }
    }

    fn check_generation(&self, active_generation: u64) -> Result<(), TrendLogDiscoveryError> {
        if self.station_generation != active_generation {
            Err(TrendLogDiscoveryError::StaleGeneration)
        } else {
            Ok(())
        }
    }
}

fn decode_hex(value: &str) -> Result<Vec<u8>, TrendLogDiscoveryError> {
    if value.is_empty() || value.len() % 2 != 0 {
        return Err(TrendLogDiscoveryError::InvalidWireResponse);
    }
    let mut bytes = Vec::with_capacity(value.len() / 2);
    for pair in value.as_bytes().chunks_exact(2) {
        let digit = |b: u8| -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            }
        };
        let high = digit(pair[0]).ok_or(TrendLogDiscoveryError::InvalidWireResponse)?;
        let low = digit(pair[1]).ok_or(TrendLogDiscoveryError::InvalidWireResponse)?;
        bytes.push((high << 4) | low);
    }
    Ok(bytes)
}

fn decode_character_string(wire: &[u8]) -> Option<(u8, Vec<u8>)> {
    use crate::bacnet_application_value::BacnetApplicationValue;
    match crate::bacnet_application_value::decode_application_values(wire)
        .ok()?
        .as_slice()
    {
        [BacnetApplicationValue::CharacterString { encoding, bytes }] => {
            Some((*encoding, bytes.clone()))
        }
        _ => None,
    }
}

fn compare_timestamp(
    left: &TrendLogTimestamp,
    right: &TrendLogTimestamp,
) -> Result<std::cmp::Ordering, TrendLogRecordError> {
    use std::cmp::Ordering;
    match (left, right) {
        (TrendLogTimestamp::Time { time: a }, TrendLogTimestamp::Time { time: b }) => Ok(a.cmp(b)),
        (
            TrendLogTimestamp::DateTime { date: ad, time: at },
            TrendLogTimestamp::DateTime { date: bd, time: bt },
        ) => Ok((ad, at).cmp(&(bd, bt))),
        (TrendLogTimestamp::SequenceNumber(a), TrendLogTimestamp::SequenceNumber(b)) => {
            Ok(a.cmp(b))
        }
        _ => Err(TrendLogRecordError::InvalidTimestamp),
    }
    .map(|value| {
        if value == Ordering::Equal {
            Ordering::Equal
        } else {
            value
        }
    })
}

/// Decode BACnet DeviceObjectPropertyReference from Log_DeviceObjectProperty
/// (property 132), preserving optional device identity and array index.
pub fn decode_log_device_object_property_reference(
    wire: &[u8],
) -> Option<TrendLogMultipleReference> {
    use crate::bacnet_application_value::BacnetApplicationValue as Value;
    fn unsigned(bytes: &[u8]) -> Option<u32> {
        if bytes.is_empty() || bytes.len() > 4 {
            return None;
        }
        Some(
            bytes
                .iter()
                .fold(0u32, |value, byte| (value << 8) | u32::from(*byte)),
        )
    }
    let values = crate::bacnet_application_value::decode_application_values(wire).ok()?;
    let mut object = None;
    let mut property = None;
    let mut array_index = None;
    let mut device_identifier = None;
    for value in &values {
        if let Value::ContextPrimitive { tag_number, bytes } = value {
            match *tag_number {
                0 if bytes.len() == 4 => {
                    let identifier = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                    object = Some(((identifier >> 22) as u16, identifier & 0x003f_ffff));
                }
                1 => property = unsigned(bytes),
                2 => array_index = unsigned(bytes),
                3 if bytes.len() == 4 => {
                    let identifier = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                    device_identifier = Some(identifier & 0x003f_ffff);
                }
                _ => {}
            }
        }
    }
    let (object_type, object_instance) = object?;
    let reference = TrendLogMultipleReference {
        device_identifier,
        object_type,
        object_instance,
        property_id: property?,
        array_index,
    };
    reference.validate().ok()?;
    Some(reference)
}

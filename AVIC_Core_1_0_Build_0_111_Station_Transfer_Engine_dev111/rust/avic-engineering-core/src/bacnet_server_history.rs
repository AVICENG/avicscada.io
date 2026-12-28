//! Rust-owned BACnet TrendLog/TrendLogMultiple runtime buffers.
//!
//! The Niagara archive identifies separate TrendLog and TrendLogMultiple
//! objects and Log Export manager surfaces. This module implements bounded
//! BACnet log-buffer semantics; StationRuntime owns these buffers and accepts
//! samples only from its generation-fenced history sampler. APDU decoding and
//! encoding remain in the C Worker.

use crate::bacnet_server_resources::{
    BacnetHistoryBinding, BacnetHistoryExportDescriptor, BacnetHistoryExportTable,
    BacnetTrendLogKind,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

pub const BACNET_LOG_STATUS_IN_ALARM: u8 = 0x01;
pub const BACNET_LOG_STATUS_FAULT: u8 = 0x02;
pub const BACNET_LOG_STATUS_OVERRIDDEN: u8 = 0x04;
pub const BACNET_LOG_STATUS_OUT_OF_SERVICE: u8 = 0x08;
const BACNET_LOG_STATUS_MASK: u8 = 0x0f;

pub const BACNET_MAX_SEQUENCE_NUMBER: u64 = u32::MAX as u64;

fn bacnet_sequence_after(candidate: u64, reference: u64) -> bool {
    if candidate == 0
        || candidate > BACNET_MAX_SEQUENCE_NUMBER
        || reference == 0
        || reference > BACNET_MAX_SEQUENCE_NUMBER
        || candidate == reference
    {
        return false;
    }
    let distance = if candidate > reference {
        candidate - reference
    } else {
        candidate + BACNET_MAX_SEQUENCE_NUMBER - reference
    };
    distance <= BACNET_MAX_SEQUENCE_NUMBER / 2
}

fn bacnet_sequence_at_or_after(candidate: u64, reference: u64) -> bool {
    candidate == reference || bacnet_sequence_after(candidate, reference)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLogTimestamp {
    /// Full calendar year (1900..=2154); conversion to BACnet wire date is in the C codec.
    pub year: u16,
    pub month: u8,
    pub day: u8,
    /// BACnet weekday: Monday=1 .. Sunday=7.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub hundredth: u8,
}

impl BacnetLogTimestamp {
    pub fn validate(self) -> Result<(), BacnetHistoryError> {
        if !(1900..=2154).contains(&self.year)
            || !(1..=12).contains(&self.month)
            || self.day == 0
            || self.day > days_in_month(self.year, self.month)
            || (self.weekday != 255 && !(1..=7).contains(&self.weekday))
            || self.hour > 23
            || self.minute > 59
            || self.second > 59
            || self.hundredth > 99
        {
            return Err(BacnetHistoryError::InvalidTimestamp);
        }
        Ok(())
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BacnetLogValue {
    Null,
    Boolean(bool),
    Unsigned(u32),
    Signed(i32),
    Real(f64),
    Enumerated(u32),
    Text(String),
}

impl BacnetLogValue {
    fn validate(&self) -> Result<(), BacnetHistoryError> {
        match self {
            Self::Real(value) if !value.is_finite() => Err(BacnetHistoryError::NonFiniteValue),
            Self::Text(value) if value.len() > 1024 => Err(BacnetHistoryError::ValueTooLong),
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetHistorySample {
    pub station_id: String,
    pub history_id: String,
    pub generation: u64,
    pub value: BacnetLogValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLogRecord {
    pub sequence_number: u64,
    pub timestamp: BacnetLogTimestamp,
    pub values: Vec<BacnetLogValue>,
    /// BACnet StatusFlags bit order: in-alarm, fault, overridden, out-of-service.
    pub status_flags: u8,
}

impl BacnetLogRecord {
    fn validate(&self, expected_values: usize) -> Result<(), BacnetHistoryError> {
        self.timestamp.validate()?;
        if self.sequence_number == 0 || self.sequence_number > BACNET_MAX_SEQUENCE_NUMBER {
            return Err(BacnetHistoryError::InvalidSequenceNumber);
        }
        if self.values.len() != expected_values || self.values.is_empty() {
            return Err(BacnetHistoryError::RecordShapeMismatch);
        }
        if self.status_flags & !BACNET_LOG_STATUS_MASK != 0 {
            return Err(BacnetHistoryError::InvalidStatusFlags);
        }
        for value in &self.values {
            value.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetHistoryBufferStatus {
    pub enabled: bool,
    pub stopped: bool,
    pub buffer_full: bool,
    pub buffer_size: u32,
    pub record_count: u32,
    /// Niagara Total_Record_Count: current nonzero 32-bit sequence counter.
    pub total_record_count: u64,
    pub first_sequence_number: Option<u64>,
    pub last_sequence_number: Option<u64>,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetHistoryBuffer {
    pub object_type: u16,
    pub object_instance: u32,
    pub stop_when_full: bool,
    pub enabled: bool,
    pub stopped: bool,
    pub buffer_size: u32,
    pub total_record_count: u64,
    pub revision: u64,
    records: VecDeque<BacnetLogRecord>,
    expected_values: usize,
    bindings: Vec<BacnetHistoryBinding>,
}

impl BacnetHistoryBuffer {
    /// Construct a BACnet log buffer only after every source identity has
    /// been resolved by the authoritative Station History Manager.
    pub fn from_descriptor_with_station_manager(
        descriptor: &BacnetHistoryExportDescriptor,
        manager: &crate::station_history_manager::StationHistoryManager,
    ) -> Result<Self, BacnetHistoryError> {
        manager
            .validate_bindings(&descriptor.histories)
            .map_err(|_| BacnetHistoryError::StationHistoryNotRegistered)?;
        Self::from_descriptor(descriptor)
    }

    pub fn from_descriptor(
        descriptor: &BacnetHistoryExportDescriptor,
    ) -> Result<Self, BacnetHistoryError> {
        descriptor
            .validate()
            .map_err(|_| BacnetHistoryError::InvalidDescriptor)?;
        Ok(Self {
            object_type: descriptor.log_kind.object_type_id(),
            object_instance: descriptor.object_instance,
            stop_when_full: descriptor.stop_when_full,
            enabled: descriptor.enable,
            stopped: false,
            buffer_size: descriptor.buffer_size,
            total_record_count: 0,
            revision: descriptor.property_revision,
            records: VecDeque::with_capacity(descriptor.buffer_size.min(4096) as usize),
            expected_values: descriptor.histories.len(),
            bindings: descriptor.histories.clone(),
        })
    }

    fn append(&mut self, record: BacnetLogRecord) -> Result<(), BacnetHistoryError> {
        if !self.enabled || self.stopped {
            return Err(BacnetHistoryError::LoggingDisabled);
        }
        record.validate(self.expected_values)?;
        if self.records.back().is_some_and(|last| {
            !bacnet_sequence_after(record.sequence_number, last.sequence_number)
        }) {
            return Err(BacnetHistoryError::SequenceNotIncreasing);
        }
        /* Niagara Total_Record_Count is the 32-bit sequence counter; it wraps
         * from 0xFFFFFFFF to 1 rather than growing as an unbounded record count. */
        let next_total = record.sequence_number;
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetHistoryError::CounterOverflow)?;

        if self.records.len() >= self.buffer_size as usize {
            if self.stop_when_full {
                self.stopped = true;
                self.revision = next_revision;
                return Err(BacnetHistoryError::BufferFull);
            }
            self.records.pop_front();
        }
        self.records.push_back(record);
        self.total_record_count = next_total;
        self.revision = next_revision;
        Ok(())
    }

    /// Accept samples only from the exact Station history bindings and generation
    /// captured by this descriptor. Authorization is performed by the Station
    /// history service before it calls this method.
    pub fn append_from_station(
        &mut self,
        timestamp: BacnetLogTimestamp,
        samples: &[BacnetHistorySample],
        status_flags: u8,
        sequence_number: u64,
    ) -> Result<(), BacnetHistoryError> {
        if samples.len() != self.bindings.len() {
            return Err(BacnetHistoryError::RecordShapeMismatch);
        }
        let mut values = Vec::with_capacity(samples.len());
        for (binding, sample) in self.bindings.iter().zip(samples) {
            if binding.station_id != sample.station_id
                || binding.history_id != sample.history_id
                || binding.generation != sample.generation
            {
                return Err(BacnetHistoryError::StaleSourceGeneration);
            }
            sample.value.validate()?;
            values.push(sample.value.clone());
        }
        self.append(BacnetLogRecord {
            sequence_number,
            timestamp,
            values,
            status_flags,
        })
    }

    pub fn set_enabled(&mut self, enabled: bool) -> Result<(), BacnetHistoryError> {
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetHistoryError::CounterOverflow)?;
        self.enabled = enabled;
        self.revision = next_revision;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), BacnetHistoryError> {
        if self.stopped {
            return Ok(());
        }
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetHistoryError::CounterOverflow)?;
        self.stopped = true;
        self.revision = next_revision;
        Ok(())
    }

    pub fn resume(&mut self) -> Result<(), BacnetHistoryError> {
        if !self.enabled {
            return Err(BacnetHistoryError::LoggingDisabled);
        }
        if !self.stopped {
            return Ok(());
        }
        if self.stop_when_full && self.records.len() >= self.buffer_size as usize {
            return Err(BacnetHistoryError::BufferFull);
        }
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetHistoryError::CounterOverflow)?;
        self.stopped = false;
        self.revision = next_revision;
        Ok(())
    }

    pub fn clear(&mut self) -> Result<(), BacnetHistoryError> {
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetHistoryError::CounterOverflow)?;
        self.records.clear();
        self.stopped = false;
        self.revision = next_revision;
        Ok(())
    }

    pub fn status(&self) -> BacnetHistoryBufferStatus {
        BacnetHistoryBufferStatus {
            enabled: self.enabled,
            stopped: self.stopped,
            buffer_full: self.records.len() == self.buffer_size as usize,
            buffer_size: self.buffer_size,
            record_count: self.records.len() as u32,
            total_record_count: self.total_record_count,
            first_sequence_number: self.records.front().map(|record| record.sequence_number),
            last_sequence_number: self.records.back().map(|record| record.sequence_number),
            revision: self.revision,
        }
    }

    pub fn records(&self) -> &VecDeque<BacnetLogRecord> {
        &self.records
    }

    /// Niagara ByPosition scans the retained history by row index, not by
    /// sequence number. Position zero aliases the first row. A negative count
    /// selects the final abs(count) rows, matching the inspected bytecode.
    pub fn read_range_by_position(
        &self,
        reference_index: u32,
        count: i32,
    ) -> Result<Vec<BacnetLogRecord>, BacnetHistoryError> {
        if count == 0 {
            return Err(BacnetHistoryError::InvalidReadRange);
        }
        // Niagara scans the history cursor by row position; sequence values
        // are not assumed contiguous. A zero reference aliases the first row.
        // The negative-count bytecode path collects the final N supported rows.
        if count < 0 {
            let limit = count.unsigned_abs() as usize;
            let start = self.records.len().saturating_sub(limit);
            return Ok(self.records.iter().skip(start).cloned().collect());
        }
        let start = (reference_index as usize).saturating_sub(1);
        if start >= self.records.len() {
            return Ok(Vec::new());
        }
        Ok(self
            .records
            .iter()
            .skip(start)
            .take(count as usize)
            .cloned()
            .collect())
    }

    pub fn read_range_by_time(
        &self,
        reference_time: BacnetLogTimestamp,
        count: i32,
    ) -> Result<Vec<BacnetLogRecord>, BacnetHistoryError> {
        reference_time.validate()?;
        if count == 0 {
            return Err(BacnetHistoryError::InvalidReadRange);
        }
        let key = |timestamp: BacnetLogTimestamp| {
            (
                timestamp.year,
                timestamp.month,
                timestamp.day,
                timestamp.hour,
                timestamp.minute,
                timestamp.second,
                timestamp.hundredth,
            )
        };
        let reference = key(reference_time);
        // Niagara uses HistoryDatabaseConnection.timeQuery directly for ByTime.
        // It does not convert the selected timestamp to a sequence cursor.
        // Positive reads take the first N rows strictly after the reference;
        // negative reads take the last N rows strictly before it. Query order
        // is chronological even when sequence numbers arrived differently.
        if count > 0 {
            let mut matching: Vec<_> = self
                .records
                .iter()
                .filter(|record| key(record.timestamp) > reference)
                .cloned()
                .collect();
            matching.sort_by_key(|record| key(record.timestamp));
            Ok(matching.into_iter().take(count as usize).collect())
        } else {
            let limit = count.unsigned_abs() as usize;
            let mut matching: Vec<_> = self
                .records
                .iter()
                .filter(|record| key(record.timestamp) < reference)
                .cloned()
                .collect();
            matching.sort_by_key(|record| key(record.timestamp));
            let start = matching.len().saturating_sub(limit);
            Ok(matching.drain(start..).collect())
        }
    }

    /// Niagara ReadAll queries the first history timestamp to obtain its
    /// sequence cursor, then scans forward by sequence for the record count.
    /// This is deliberately separate from BACnet ByPosition.
    pub fn read_range_all(&self) -> Result<Vec<BacnetLogRecord>, BacnetHistoryError> {
        let first = self.records.iter().min_by_key(|record| {
            (
                record.timestamp.year,
                record.timestamp.month,
                record.timestamp.day,
                record.timestamp.hour,
                record.timestamp.minute,
                record.timestamp.second,
                record.timestamp.hundredth,
            )
        });
        let Some(first) = first else {
            return Ok(Vec::new());
        };
        let count = self.records.len().min(i32::MAX as usize) as i32;
        self.read_range_by_sequence(first.sequence_number as u32, count)
    }

    pub fn read_range_by_sequence(
        &self,
        reference: u32,
        count: i32,
    ) -> Result<Vec<BacnetLogRecord>, BacnetHistoryError> {
        if count == 0 {
            return Err(BacnetHistoryError::InvalidReadRange);
        }
        if reference == 0 {
            return Ok(Vec::new());
        }
        let reference = u64::from(reference);
        if count > 0 {
            let Some(start) = self
                .records
                .iter()
                .position(|record| bacnet_sequence_at_or_after(record.sequence_number, reference))
            else {
                return Ok(Vec::new());
            };
            Ok(self
                .records
                .iter()
                .skip(start)
                .take(count as usize)
                .cloned()
                .collect())
        } else {
            // Niagara computes reference + count + 1, scans to the first
            // retained sequence >= that target, then emits forward. This
            // differs from taking the last N rows <= reference when gaps exist.
            let offset = count.unsigned_abs().saturating_sub(1) as u64;
            let target = ((reference - 1 + BACNET_MAX_SEQUENCE_NUMBER
                - (offset % BACNET_MAX_SEQUENCE_NUMBER))
                % BACNET_MAX_SEQUENCE_NUMBER)
                + 1;
            let Some(start) = self
                .records
                .iter()
                .position(|record| bacnet_sequence_at_or_after(record.sequence_number, target))
            else {
                return Ok(Vec::new());
            };
            Ok(self
                .records
                .iter()
                .skip(start)
                .take(count.unsigned_abs() as usize)
                .cloned()
                .collect())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BacnetHistoryRangeReference {
    ByPosition {
        reference_index: u32,
    },
    BySequence {
        reference_sequence_number: u32,
    },
    ByTime {
        reference_time: BacnetLogTimestamp,
    },
    /// BACnet ReadAll (-1) is a distinct Niagara local-history operation.
    ReadAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetHistoryReadRangeRequest {
    pub object_type: u16,
    pub object_instance: u32,
    pub reference: BacnetHistoryRangeReference,
    /// Signed BACnet count: positive reads forward; negative reads backward.
    pub count: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetHistoryReadRangeAck {
    pub object_type: u16,
    pub object_instance: u32,
    pub first_sequence_number: Option<u64>,
    /// Niagara boundary flag: timestamp boundary for ByPosition/ByTime;
    /// exact cursor-start match for internal sequence scans / ReadAll.
    pub first_item: bool,
    /// Niagara boundary flag: timestamp boundary for ByPosition/ByTime;
    /// cursor exhaustion for internal sequence scans / ReadAll.
    pub last_item: bool,
    pub item_count: u32,
    pub buffer_revision: u64,
    pub records: Vec<BacnetLogRecord>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetHistoryRuntimeTable {
    pub buffers: BTreeMap<String, BacnetHistoryBuffer>,
}

impl BacnetHistoryRuntimeTable {
    pub fn insert_descriptor(
        &mut self,
        descriptor: &BacnetHistoryExportDescriptor,
    ) -> Result<(), BacnetHistoryError> {
        let key = format!(
            "{}:{}",
            descriptor.log_kind.object_type_id(),
            descriptor.object_instance
        );
        if self.buffers.contains_key(&key) {
            return Err(BacnetHistoryError::DuplicateBuffer);
        }
        let buffer = BacnetHistoryBuffer::from_descriptor(descriptor)?;
        self.buffers.insert(key, buffer);
        Ok(())
    }

    pub fn insert_descriptor_with_station_manager(
        &mut self,
        descriptor: &BacnetHistoryExportDescriptor,
        manager: &crate::station_history_manager::StationHistoryManager,
    ) -> Result<(), BacnetHistoryError> {
        let key = format!(
            "{}:{}",
            descriptor.log_kind.object_type_id(),
            descriptor.object_instance
        );
        if self.buffers.contains_key(&key) {
            return Err(BacnetHistoryError::DuplicateBuffer);
        }
        let buffer =
            BacnetHistoryBuffer::from_descriptor_with_station_manager(descriptor, manager)?;
        self.buffers.insert(key, buffer);
        Ok(())
    }

    /// Validate every descriptor against the authoritative Station History
    /// Manager and atomically materialize the complete BACnet export table.
    pub fn insert_export_table_with_station_manager(
        &mut self,
        exports: &BacnetHistoryExportTable,
        manager: &crate::station_history_manager::StationHistoryManager,
    ) -> Result<(), BacnetHistoryError> {
        exports
            .validate()
            .map_err(|_| BacnetHistoryError::InvalidDescriptor)?;
        let mut next = self.clone();
        for descriptor in exports.descriptors.values() {
            let key = format!(
                "{}:{}",
                descriptor.log_kind.object_type_id(),
                descriptor.object_instance
            );
            if next.buffers.contains_key(&key) {
                return Err(BacnetHistoryError::DuplicateBuffer);
            }
            let buffer =
                BacnetHistoryBuffer::from_descriptor_with_station_manager(descriptor, manager)?;
            next.buffers.insert(key, buffer);
        }
        *self = next;
        Ok(())
    }

    /// Atomically materialize all configured Niagara Log Export descriptors
    /// into Station runtime buffers. Existing runtime buffers are retained;
    /// any duplicate or invalid descriptor aborts the complete insertion.
    pub fn insert_export_table(
        &mut self,
        exports: &BacnetHistoryExportTable,
    ) -> Result<(), BacnetHistoryError> {
        exports
            .validate()
            .map_err(|_| BacnetHistoryError::InvalidDescriptor)?;
        let mut next = self.clone();
        for descriptor in exports.descriptors.values() {
            let key = format!(
                "{}:{}",
                descriptor.log_kind.object_type_id(),
                descriptor.object_instance
            );
            if next.buffers.contains_key(&key) {
                return Err(BacnetHistoryError::DuplicateBuffer);
            }
            next.buffers
                .insert(key, BacnetHistoryBuffer::from_descriptor(descriptor)?);
        }
        *self = next;
        Ok(())
    }

    pub fn remove(
        &mut self,
        kind: BacnetTrendLogKind,
        instance: u32,
    ) -> Result<BacnetHistoryBuffer, BacnetHistoryError> {
        self.buffers
            .remove(&format!("{}:{instance}", kind.object_type_id()))
            .ok_or(BacnetHistoryError::UnknownBuffer)
    }

    /// Resolve a BACnet ReadRange service request against the configured
    /// TrendLog object family and return the exact sequence cursor from the
    /// selected records. No cursor is fabricated for an empty response.
    pub fn read_range(
        &self,
        request: BacnetHistoryReadRangeRequest,
    ) -> Result<BacnetHistoryReadRangeAck, BacnetHistoryError> {
        let kind = match request.object_type {
            20 => BacnetTrendLogKind::TrendLog,
            27 => BacnetTrendLogKind::TrendLogMultiple,
            _ => return Err(BacnetHistoryError::UnknownBuffer),
        };
        let buffer = self
            .get(kind, request.object_instance)
            .ok_or(BacnetHistoryError::UnknownBuffer)?;
        let records = match request.reference {
            BacnetHistoryRangeReference::ByPosition { reference_index } => {
                buffer.read_range_by_position(reference_index, request.count)?
            }
            // The Niagara Log Export manager creates
            // BBacnetNiagaraHistoryDescriptor, whose ReadRange handler
            // rejects BySequence with Reject reason 6. The generic
            // BBacnetTrendLogDescriptor path is not this local-history export.
            BacnetHistoryRangeReference::BySequence { .. } => {
                return Err(BacnetHistoryError::UnsupportedRangeType);
            }
            BacnetHistoryRangeReference::ByTime { reference_time } => {
                buffer.read_range_by_time(reference_time, request.count)?
            }
            BacnetHistoryRangeReference::ReadAll => buffer.read_range_all()?,
        };
        // Niagara ByPosition/ByTime flags are set when any encoded record
        // matches the history DB first/last timestamp. Sequence scans instead
        // use exact cursor-start and cursor-exhaustion semantics.
        let timestamp_key = |timestamp: BacnetLogTimestamp| {
            (
                timestamp.year,
                timestamp.month,
                timestamp.day,
                timestamp.hour,
                timestamp.minute,
                timestamp.second,
                timestamp.hundredth,
            )
        };
        let oldest_timestamp = buffer
            .records
            .iter()
            .map(|record| timestamp_key(record.timestamp))
            .min();
        let newest_timestamp = buffer
            .records
            .iter()
            .map(|record| timestamp_key(record.timestamp))
            .max();
        let (first_item, last_item) = match request.reference {
            BacnetHistoryRangeReference::ReadAll => (
                !records.is_empty(),
                records
                    .last()
                    .zip(buffer.records.back())
                    .is_some_and(|(selected, newest)| {
                        selected.sequence_number == newest.sequence_number
                    }),
            ),
            BacnetHistoryRangeReference::BySequence {
                reference_sequence_number,
            } => (
                records.first().is_some_and(|first| {
                    first.sequence_number == u64::from(reference_sequence_number)
                }),
                records
                    .last()
                    .zip(buffer.records.back())
                    .is_some_and(|(selected, newest)| {
                        selected.sequence_number == newest.sequence_number
                    }),
            ),
            _ => (
                records.iter().any(|record| {
                    oldest_timestamp.is_some_and(|oldest| timestamp_key(record.timestamp) == oldest)
                }),
                records.iter().any(|record| {
                    newest_timestamp.is_some_and(|newest| timestamp_key(record.timestamp) == newest)
                }),
            ),
        };
        Ok(BacnetHistoryReadRangeAck {
            object_type: request.object_type,
            object_instance: request.object_instance,
            first_sequence_number: records.first().map(|record| record.sequence_number),
            first_item,
            last_item,
            item_count: records.len() as u32,
            buffer_revision: buffer.revision,
            records,
        })
    }

    /// Restore a persisted runtime snapshot only when it exactly matches the
    /// current Station export table and registered history generations. This
    /// is the crash-recovery gate: stale or partially-written snapshots are
    /// rejected as a whole; no buffer is silently dropped or rebound.
    pub fn restore_snapshot(
        snapshot: Self,
        exports: &BacnetHistoryExportTable,
        manager: &crate::station_history_manager::StationHistoryManager,
    ) -> Result<Self, BacnetHistoryError> {
        exports
            .validate()
            .map_err(|_| BacnetHistoryError::InvalidDescriptor)?;
        if snapshot.buffers.len() != exports.descriptors.len() {
            return Err(BacnetHistoryError::SnapshotMismatch);
        }

        for descriptor in exports.descriptors.values() {
            manager
                .validate_bindings(&descriptor.histories)
                .map_err(|_| BacnetHistoryError::StationHistoryNotRegistered)?;
            let key = format!(
                "{}:{}",
                descriptor.log_kind.object_type_id(),
                descriptor.object_instance
            );
            let buffer = snapshot
                .buffers
                .get(&key)
                .ok_or(BacnetHistoryError::SnapshotMismatch)?;

            if buffer.object_type != descriptor.log_kind.object_type_id()
                || buffer.object_instance != descriptor.object_instance
                || buffer.stop_when_full != descriptor.stop_when_full
                || buffer.buffer_size != descriptor.buffer_size
                || buffer.expected_values != descriptor.histories.len()
                || buffer.bindings != descriptor.histories
                || buffer.revision < descriptor.property_revision
                || buffer.records.len() > buffer.buffer_size as usize
                || buffer.total_record_count > BACNET_MAX_SEQUENCE_NUMBER
                || (buffer.stopped
                    && (!buffer.stop_when_full
                        || buffer.records.len() != buffer.buffer_size as usize))
            {
                return Err(BacnetHistoryError::SnapshotMismatch);
            }

            let mut previous = None;
            for record in &buffer.records {
                record
                    .validate(buffer.expected_values)
                    .map_err(|_| BacnetHistoryError::CorruptSnapshot)?;
                if previous.is_some_and(|sequence| {
                    !bacnet_sequence_after(record.sequence_number, sequence)
                }) {
                    return Err(BacnetHistoryError::CorruptSnapshot);
                }
                previous = Some(record.sequence_number);
            }
            if previous.is_some_and(|sequence| sequence != buffer.total_record_count) {
                return Err(BacnetHistoryError::CorruptSnapshot);
            }
        }
        Ok(snapshot)
    }

    pub fn get(&self, kind: BacnetTrendLogKind, instance: u32) -> Option<&BacnetHistoryBuffer> {
        self.buffers
            .get(&format!("{}:{instance}", kind.object_type_id()))
    }

    pub fn get_mut(
        &mut self,
        kind: BacnetTrendLogKind,
        instance: u32,
    ) -> Option<&mut BacnetHistoryBuffer> {
        self.buffers
            .get_mut(&format!("{}:{instance}", kind.object_type_id()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetHistoryError {
    InvalidDescriptor,
    InvalidTimestamp,
    InvalidStatusFlags,
    NonFiniteValue,
    ValueTooLong,
    RecordShapeMismatch,
    LoggingDisabled,
    BufferFull,
    CounterOverflow,
    SequenceNotIncreasing,
    InvalidSequenceNumber,
    InvalidReadRange,
    UnsupportedRangeType,
    DuplicateBuffer,
    UnknownBuffer,
    StaleSourceGeneration,
    StationHistoryNotRegistered,
    SnapshotMismatch,
    CorruptSnapshot,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_resources::{
        BacnetHistoryBinding, BacnetHistoryRecordMode, BacnetTrendLogKind,
    };

    fn descriptor(stop_when_full: bool, capacity: u32) -> BacnetHistoryExportDescriptor {
        BacnetHistoryExportDescriptor {
            object_instance: 9,
            object_name: "zone-temp".into(),
            description: String::new(),
            log_kind: BacnetTrendLogKind::TrendLog,
            record_mode: BacnetHistoryRecordMode::TimestampedValue,
            histories: vec![BacnetHistoryBinding {
                station_id: "station".into(),
                history_id: "zone.temp".into(),
                generation: 1,
            }],
            buffer_size: capacity,
            stop_when_full,
            enable: true,
            folder_id: None,
            property_revision: 1,
        }
    }

    fn record(sequence_number: u64, value: f64) -> BacnetLogRecord {
        BacnetLogRecord {
            sequence_number,
            timestamp: BacnetLogTimestamp {
                year: 2026,
                month: 12,
                day: 19,
                weekday: 6,
                hour: 10,
                minute: 30,
                second: 0,
                hundredth: 0,
            },
            values: vec![BacnetLogValue::Real(value)],
            status_flags: 0,
        }
    }

    #[test]
    fn trendlog_buffer_requires_registered_station_history() {
        let descriptor = descriptor(false, 8);
        let mut manager =
            crate::station_history_manager::StationHistoryManager::new("station", 1).unwrap();
        assert_eq!(
            BacnetHistoryBuffer::from_descriptor_with_station_manager(&descriptor, &manager),
            Err(BacnetHistoryError::StationHistoryNotRegistered)
        );
        manager
            .register(crate::station_history_manager::StationHistoryDescriptor {
                history_id: "zone.temp".into(),
                point_id: "point.zone_temp".into(),
                generation: 1,
                revision: 1,
                enabled: true,
            })
            .unwrap();
        assert!(
            BacnetHistoryBuffer::from_descriptor_with_station_manager(&descriptor, &manager)
                .is_ok()
        );
    }

    #[test]
    fn rolling_buffer_evicts_oldest_and_preserves_cumulative_count() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 2)).unwrap();
        b.append(record(1, 20.0)).unwrap();
        b.append(record(2, 21.0)).unwrap();
        b.append(record(3, 22.0)).unwrap();
        assert_eq!(b.records().len(), 2);
        assert_eq!(b.records().front().unwrap().sequence_number, 2);
        assert_eq!(b.status().total_record_count, 3);
        assert_eq!(b.status().first_sequence_number, Some(2));
        assert_eq!(b.status().last_sequence_number, Some(3));
        assert!(b.status().buffer_full);
    }

    #[test]
    fn stop_when_full_stops_without_overwriting_existing_records() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(true, 1)).unwrap();
        b.append(record(1, 20.0)).unwrap();
        assert_eq!(
            b.append(record(2, 21.0)),
            Err(BacnetHistoryError::BufferFull)
        );
        assert!(b.status().stopped);
        assert_eq!(b.records().front().unwrap().sequence_number, 1);
        assert_eq!(b.status().total_record_count, 1);
        assert_eq!(
            b.append(record(3, 22.0)),
            Err(BacnetHistoryError::LoggingDisabled)
        );
        assert_eq!(b.status().revision, 3);
    }

    #[test]
    fn disable_and_reenable_are_explicit_and_versioned() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 2)).unwrap();
        b.set_enabled(false).unwrap();
        assert_eq!(
            b.append(record(1, 20.0)),
            Err(BacnetHistoryError::LoggingDisabled)
        );
        b.set_enabled(true).unwrap();
        b.append(record(2, 21.0)).unwrap();
        assert_eq!(b.status().record_count, 1);
        assert_eq!(b.status().revision, 4);
    }

    #[test]
    fn station_ingest_rejects_stale_or_mismatched_history_binding() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 2)).unwrap();
        let timestamp = record(1, 20.0).timestamp;
        let sample = BacnetHistorySample {
            station_id: "station".into(),
            history_id: "zone.temp".into(),
            generation: 2,
            value: BacnetLogValue::Real(20.0),
        };
        assert_eq!(
            b.append_from_station(timestamp, std::slice::from_ref(&sample), 0, 1),
            Err(BacnetHistoryError::StaleSourceGeneration)
        );
        assert_eq!(b.status().record_count, 0);
        let mut current = sample;
        current.generation = 1;
        b.append_from_station(timestamp, &[current], 0, 1).unwrap();
        assert_eq!(b.status().record_count, 1);
    }

    #[test]
    fn read_all_uses_niagara_first_timestamp_sequence_cursor() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 4)).unwrap();
        for n in 1..=3 {
            let mut item = record(n, n as f64);
            item.timestamp.minute = 30 + n as u8;
            b.append(item).unwrap();
        }
        assert_eq!(
            b.read_range_all()
                .unwrap()
                .iter()
                .map(|record| record.sequence_number)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        let mut table = BacnetHistoryRuntimeTable::default();
        table.insert_descriptor(&descriptor(false, 4)).unwrap();
        let buffer = table.get_mut(BacnetTrendLogKind::TrendLog, 9).unwrap();
        for n in 1..=3 {
            let mut item = record(n, n as f64);
            item.timestamp.minute = 30 + n as u8;
            buffer.append(item).unwrap();
        }
        let ack = table
            .read_range(BacnetHistoryReadRangeRequest {
                object_type: 20,
                object_instance: 9,
                reference: BacnetHistoryRangeReference::ReadAll,
                count: 0,
            })
            .unwrap();
        assert_eq!(ack.item_count, 3);
        assert!(ack.first_item);
        assert!(ack.last_item);

        let empty = BacnetHistoryRuntimeTable::default();
        // An unknown/empty export has no fabricated cursor or boundary flags.
        assert_eq!(
            empty.read_range(BacnetHistoryReadRangeRequest {
                object_type: 20,
                object_instance: 9,
                reference: BacnetHistoryRangeReference::ReadAll,
                count: 0,
            }),
            Err(BacnetHistoryError::UnknownBuffer)
        );
        let empty_buffer = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 4)).unwrap();
        assert!(empty_buffer.read_range_all().unwrap().is_empty());
    }

    #[test]
    fn niagara_history_export_rejects_read_range_by_sequence() {
        let mut table = BacnetHistoryRuntimeTable::default();
        table.insert_descriptor(&descriptor(false, 4)).unwrap();
        assert_eq!(
            table.read_range(BacnetHistoryReadRangeRequest {
                object_type: 20,
                object_instance: 9,
                reference: BacnetHistoryRangeReference::BySequence {
                    reference_sequence_number: 1,
                },
                count: 1,
            }),
            Err(BacnetHistoryError::UnsupportedRangeType),
        );
    }

    #[test]
    fn read_range_uses_one_based_position_and_signed_backward_windows() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 4)).unwrap();
        for n in 1..=3 {
            let mut item = record(n, n as f64);
            item.timestamp.minute = 30 + n as u8;
            b.append(item).unwrap();
        }
        assert_eq!(
            b.read_range_by_position(1, 2)
                .unwrap()
                .iter()
                .map(|r| r.sequence_number)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            b.read_range_by_position(3, -2)
                .unwrap()
                .iter()
                .map(|r| r.sequence_number)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        assert_eq!(
            b.read_range_by_position(0, 2)
                .unwrap()
                .iter()
                .map(|r| r.sequence_number)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            b.read_range_by_position(0, -2)
                .unwrap()
                .iter()
                .map(|r| r.sequence_number)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        assert!(b.read_range_by_position(99, 2).unwrap().is_empty());
        assert_eq!(
            b.read_range_by_sequence(2, 1).unwrap()[0].sequence_number,
            2
        );
        assert_eq!(
            b.read_range_by_sequence(2, -2)
                .unwrap()
                .iter()
                .map(|r| r.sequence_number)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
    }

    #[test]
    fn read_range_by_time_excludes_the_reference_timestamp() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 4)).unwrap();
        for n in 1..=3 {
            let mut item = record(n, n as f64);
            item.timestamp.minute = 30 + n as u8;
            b.append(item).unwrap();
        }
        let mut reference = record(2, 0.0).timestamp;
        reference.minute = 32;
        assert_eq!(
            b.read_range_by_time(reference, 1)
                .unwrap()
                .iter()
                .map(|r| r.sequence_number)
                .collect::<Vec<_>>(),
            vec![3]
        );
        assert_eq!(
            b.read_range_by_time(reference, -1)
                .unwrap()
                .iter()
                .map(|r| r.sequence_number)
                .collect::<Vec<_>>(),
            vec![1]
        );
    }

    #[test]
    fn read_range_by_time_sorts_time_query_rows_not_sequence_cursors() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 4)).unwrap();
        let mut late = record(1, 1.0);
        late.timestamp.minute = 35;
        let mut early = record(2, 2.0);
        early.timestamp.minute = 31;
        let mut middle = record(3, 3.0);
        middle.timestamp.minute = 33;
        b.append(late).unwrap();
        b.append(early).unwrap();
        b.append(middle).unwrap();

        let mut reference = record(4, 0.0).timestamp;
        reference.minute = 30;
        assert_eq!(
            b.read_range_by_time(reference, 3)
                .unwrap()
                .iter()
                .map(|record| record.sequence_number)
                .collect::<Vec<_>>(),
            vec![2, 3, 1]
        );
    }

    #[test]
    fn by_time_uses_database_timestamp_order_and_timestamp_boundary_flags() {
        let mut table = BacnetHistoryRuntimeTable::default();
        table.insert_descriptor(&descriptor(false, 4)).unwrap();
        let buffer = table.get_mut(BacnetTrendLogKind::TrendLog, 9).unwrap();

        let mut late = record(1, 1.0);
        late.timestamp.minute = 35;
        let mut early = record(2, 2.0);
        early.timestamp.minute = 31;
        let mut middle = record(3, 3.0);
        middle.timestamp.minute = 33;
        buffer.append(late).unwrap();
        buffer.append(early).unwrap();
        buffer.append(middle).unwrap();

        let ack = table
            .read_range(BacnetHistoryReadRangeRequest {
                object_type: 20,
                object_instance: 9,
                reference: BacnetHistoryRangeReference::ByTime {
                    reference_time: {
                        let mut reference = record(4, 0.0).timestamp;
                        reference.minute = 30;
                        reference
                    },
                },
                count: 3,
            })
            .unwrap();
        assert_eq!(
            ack.records
                .iter()
                .map(|record| record.sequence_number)
                .collect::<Vec<_>>(),
            vec![2, 3, 1]
        );
        assert!(ack.first_item);
        assert!(ack.last_item);

        let backward = table
            .read_range(BacnetHistoryReadRangeRequest {
                object_type: 20,
                object_instance: 9,
                reference: BacnetHistoryRangeReference::ByTime {
                    reference_time: {
                        let mut reference = record(4, 0.0).timestamp;
                        reference.minute = 36;
                        reference
                    },
                },
                count: -2,
            })
            .unwrap();
        assert_eq!(
            backward
                .records
                .iter()
                .map(|record| record.sequence_number)
                .collect::<Vec<_>>(),
            vec![3, 1]
        );
        assert!(!backward.first_item);
        assert!(backward.last_item);
    }

    #[test]
    fn negative_sequence_cursor_scans_forward_from_requested_start_across_gaps() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 8)).unwrap();
        for sequence in [1, 3, 7] {
            b.append(record(sequence, sequence as f64)).unwrap();
        }
        assert_eq!(
            b.read_range_by_sequence(7, -2)
                .unwrap()
                .iter()
                .map(|row| row.sequence_number)
                .collect::<Vec<_>>(),
            vec![7],
        );
        assert_eq!(
            b.read_range_by_sequence(3, -2)
                .unwrap()
                .iter()
                .map(|row| row.sequence_number)
                .collect::<Vec<_>>(),
            vec![3, 7],
        );
    }

    #[test]
    fn sequence_numbers_must_increase_and_zero_read_range_count_is_invalid() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 4)).unwrap();
        let first = record(1, 20.0);
        b.append(first.clone()).unwrap();
        assert_eq!(
            b.append(record(1, 21.0)),
            Err(BacnetHistoryError::SequenceNotIncreasing)
        );
        assert_eq!(
            b.read_range_by_time(first.timestamp, 0),
            Err(BacnetHistoryError::InvalidReadRange)
        );
        assert_eq!(b.status().total_record_count, 1);
    }

    #[test]
    fn sequence_numbers_wrap_at_bacnet_u32_max_like_niagara() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 8)).unwrap();
        for sequence in [u32::MAX as u64 - 1, u32::MAX as u64, 1, 2] {
            b.append(record(sequence, sequence as f64)).unwrap();
        }
        assert_eq!(b.status().total_record_count, 2);
        assert_eq!(
            b.read_range_by_sequence(u32::MAX, 3)
                .unwrap()
                .iter()
                .map(|r| r.sequence_number)
                .collect::<Vec<_>>(),
            vec![u32::MAX as u64, 1, 2]
        );
        assert_eq!(
            b.read_range_by_sequence(1, -2)
                .unwrap()
                .iter()
                .map(|r| r.sequence_number)
                .collect::<Vec<_>>(),
            vec![u32::MAX as u64, 1]
        );
        assert_eq!(
            b.read_range_by_position(2, 2)
                .unwrap()
                .iter()
                .map(|r| r.sequence_number)
                .collect::<Vec<_>>(),
            vec![u32::MAX as u64, 1]
        );
    }

    #[test]
    fn by_position_uses_retained_row_index_after_ring_eviction() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 2)).unwrap();
        for sequence in 1..=4 {
            b.append(record(sequence, sequence as f64)).unwrap();
        }
        assert_eq!(
            b.read_range_by_position(1, 2)
                .unwrap()
                .iter()
                .map(|record| record.sequence_number)
                .collect::<Vec<_>>(),
            vec![3, 4]
        );
        assert_eq!(
            b.read_range_by_position(2, -2)
                .unwrap()
                .iter()
                .map(|record| record.sequence_number)
                .collect::<Vec<_>>(),
            vec![3, 4]
        );
    }

    #[test]
    fn invalid_records_do_not_mutate_buffer_or_counters() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 2)).unwrap();
        let mut invalid = record(1, f64::NAN);
        assert_eq!(
            b.append(invalid.clone()),
            Err(BacnetHistoryError::NonFiniteValue)
        );
        invalid.status_flags = 0x80;
        assert_eq!(
            b.append(invalid),
            Err(BacnetHistoryError::InvalidStatusFlags)
        );
        assert_eq!(
            b.append(record(0, 20.0)),
            Err(BacnetHistoryError::InvalidSequenceNumber)
        );
        assert_eq!(
            b.append(record(u32::MAX as u64 + 1, 20.0)),
            Err(BacnetHistoryError::InvalidSequenceNumber)
        );
        assert_eq!(b.status().record_count, 0);
        assert_eq!(b.status().total_record_count, 0);
    }

    #[test]
    fn multi_log_requires_exactly_bound_value_count() {
        let mut d = descriptor(false, 2);
        d.log_kind = BacnetTrendLogKind::TrendLogMultiple;
        d.record_mode = BacnetHistoryRecordMode::TimestampedMultiValue;
        d.histories.push(BacnetHistoryBinding {
            station_id: "station".into(),
            history_id: "zone.humidity".into(),
            generation: 1,
        });
        let mut b = BacnetHistoryBuffer::from_descriptor(&d).unwrap();
        assert_eq!(
            b.append(record(1, 20.0)),
            Err(BacnetHistoryError::RecordShapeMismatch)
        );
        let multi = BacnetLogRecord {
            sequence_number: 1,
            timestamp: record(1, 20.0).timestamp,
            values: vec![BacnetLogValue::Real(20.0), BacnetLogValue::Real(45.0)],
            status_flags: 0,
        };
        b.append(multi).unwrap();
        assert_eq!(b.status().record_count, 1);
    }

    #[test]
    fn export_table_materialization_is_atomic_and_removable_by_object_family() {
        let mut exports = crate::bacnet_server_resources::BacnetHistoryExportTable::default();
        exports.insert(descriptor(false, 2)).unwrap();
        let mut fresh_runtime = BacnetHistoryRuntimeTable::default();
        fresh_runtime.insert_export_table(&exports).unwrap();
        assert_eq!(fresh_runtime.buffers.len(), 1);
        assert!(fresh_runtime.get(BacnetTrendLogKind::TrendLog, 9).is_some());

        let mut existing_runtime_descriptor = descriptor(false, 2);
        existing_runtime_descriptor.object_instance = 10;
        existing_runtime_descriptor.object_name = "existing-runtime".into();
        let mut runtime = BacnetHistoryRuntimeTable::default();
        runtime
            .insert_descriptor(&existing_runtime_descriptor)
            .unwrap();

        let mut second_export = descriptor(false, 2);
        second_export.object_instance = 10;
        second_export.object_name = "second-export".into();
        exports.insert(second_export).unwrap();

        // Instance 9 would be inserted into the temporary copy before 10
        // collides. The original runtime table must remain unchanged.
        assert_eq!(
            runtime.insert_export_table(&exports),
            Err(BacnetHistoryError::DuplicateBuffer)
        );
        assert_eq!(runtime.buffers.len(), 1);
        assert!(runtime.get(BacnetTrendLogKind::TrendLog, 9).is_none());
        assert!(runtime.remove(BacnetTrendLogKind::TrendLog, 10).is_ok());
        assert_eq!(
            runtime.remove(BacnetTrendLogKind::TrendLog, 10),
            Err(BacnetHistoryError::UnknownBuffer)
        );
    }

    #[test]
    fn read_range_service_dispatches_by_position_and_rejects_unsupported_sequence() {
        let mut runtime = BacnetHistoryRuntimeTable::default();
        runtime.insert_descriptor(&descriptor(false, 4)).unwrap();
        let buffer = runtime.get_mut(BacnetTrendLogKind::TrendLog, 9).unwrap();
        buffer.append(record(41, 20.0)).unwrap();
        buffer.append(record(42, 21.0)).unwrap();

        let ack = runtime
            .read_range(BacnetHistoryReadRangeRequest {
                object_type: 20,
                object_instance: 9,
                reference: BacnetHistoryRangeReference::ByPosition { reference_index: 2 },
                count: 10,
            })
            .unwrap();
        assert_eq!(ack.first_sequence_number, Some(42));
        assert_eq!(ack.item_count, 1);
        assert_eq!(ack.records[0].sequence_number, 42);

        let empty = runtime
            .read_range(BacnetHistoryReadRangeRequest {
                object_type: 20,
                object_instance: 9,
                reference: BacnetHistoryRangeReference::ByPosition {
                    reference_index: 99,
                },
                count: 10,
            })
            .unwrap();
        assert_eq!(empty.first_sequence_number, None);
        assert_eq!(empty.item_count, 0);

        assert_eq!(
            runtime.read_range(BacnetHistoryReadRangeRequest {
                object_type: 20,
                object_instance: 9,
                reference: BacnetHistoryRangeReference::BySequence {
                    reference_sequence_number: 42,
                },
                count: 10,
            }),
            Err(BacnetHistoryError::UnsupportedRangeType)
        );
        assert_eq!(
            runtime.read_range(BacnetHistoryReadRangeRequest {
                object_type: 27,
                object_instance: 9,
                reference: BacnetHistoryRangeReference::ByPosition { reference_index: 0 },
                count: 1,
            }),
            Err(BacnetHistoryError::UnknownBuffer)
        );
    }

    #[test]
    fn json_round_trip_preserves_runtime_records() {
        let mut b = BacnetHistoryBuffer::from_descriptor(&descriptor(false, 2)).unwrap();
        b.append(record(1, 20.0)).unwrap();
        let encoded = serde_json::to_string(&b).unwrap();
        assert_eq!(
            serde_json::from_str::<BacnetHistoryBuffer>(&encoded).unwrap(),
            b
        );
    }
}

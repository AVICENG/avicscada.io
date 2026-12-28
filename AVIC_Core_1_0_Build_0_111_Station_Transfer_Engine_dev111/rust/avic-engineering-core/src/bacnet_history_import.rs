//! Niagara BAbstractBacnetHistory / BBacnetHistoryImport /
//! BBacnetTrendLogMultipleImport behavior port.
//!
//! C Worker decodes ReadRange ACK wire data into typed records. This module
//! owns Niagara-compatible import cursor selection, sequence rollover,
//! reference-time fallback, duplicate-page detection, history fan-out and
//! cursor commit rules. Durable archive append is performed by Station's
//! History Manager before confirm_page() is called.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const PROP_LOG_BUFFER: u32 = 131;
pub const PROP_RECORD_COUNT: u32 = 141;
pub const PROP_TOTAL_RECORD_COUNT: u32 = 145;
pub const PROP_LOG_DEVICE_OBJECT_PROPERTY: u32 = 132;
pub const PROP_OBJECT_NAME: u32 = 77;
pub const BACNET_MAX_SEQUENCE: u64 = u32::MAX as u64;
pub const DEFAULT_MAX_RECORDS_PER_REQUEST: u16 = 10;
pub const MAX_RECORDS_PER_REQUEST: u16 = 10_000;
pub const MAX_STARTING_EVENTS_DEFAULT: u16 = 100;
pub const MAX_HISTORY_IMPORT_PAGE_DIGESTS: usize = 8_192;
pub const MAX_HISTORY_IMPORT_ID_BYTES: usize = 512;
pub const MAX_HISTORY_IMPORT_MULTIPLE_ROWS: usize = 65_536;

pub fn increment_sequence_number(sequence: u64) -> u64 {
    if sequence >= BACNET_MAX_SEQUENCE || sequence == 0 {
        1
    } else {
        sequence + 1
    }
}

/// Exact Niagara sequence selection: use Total_Record_Count (145) and
/// Record_Count (141) to detect an empty/current buffer and move a stale
/// local cursor to the oldest retained record after buffer rollover.
pub fn determine_next_sequence(
    last_processed: u64,
    total_record_count: u64,
    record_count: u64,
) -> Option<u64> {
    if record_count == 0
        || total_record_count == 0
        || total_record_count > BACNET_MAX_SEQUENCE
        || last_processed > BACNET_MAX_SEQUENCE
        || last_processed == total_record_count
    {
        return None;
    }
    let mut expected = increment_sequence_number(last_processed);
    let oldest = if record_count <= total_record_count {
        total_record_count - record_count + 1
    } else {
        BACNET_MAX_SEQUENCE - record_count + total_record_count + 1
    };
    if record_count <= total_record_count {
        if expected < oldest || expected > total_record_count {
            expected = oldest;
        }
    } else if expected < oldest && expected > total_record_count {
        expected = oldest;
    }
    Some(expected)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadRangeMode {
    /// BACnet ReadRange by sequence number (choice 6).
    SequenceNumber,
    /// BACnet ReadRange by time (choice 7).
    ReferenceTime,
    /// Legacy device path: ReadRange by position (choice 4).
    Position,
}

impl ReadRangeMode {
    pub const fn choice(self) -> u8 {
        match self {
            Self::Position => 4,
            Self::SequenceNumber => 6,
            Self::ReferenceTime => 7,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryImportConfig {
    pub device_instance: u32,
    pub object_instance: u32,
    pub device_generation: u64,
    pub protocol_revision: u16,
    pub last_sequence_processed: u64,
    pub reference_time: Option<String>,
    pub max_records_per_request: u16,
    pub always_request_by_reference_time: bool,
    pub max_starting_events: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryImportError {
    InvalidIdentity,
    InvalidGeneration,
    InvalidSequence,
    InvalidRequestLimit,
    MissingReferenceTime,
    EmptyPage,
    DuplicatePage,
    InvalidPageShape,
    StaleGeneration,
    StaleCursor,
    ArchiveNotCommitted,
    InvalidMultipleMapping,
    DuplicateHistoryTarget,
    SequenceOverflow,
    InvalidBatch,
    DigestCapacity,
}

impl HistoryImportConfig {
    pub fn validate(&self) -> Result<(), HistoryImportError> {
        if self.device_instance > 4_194_302 || self.object_instance > 4_194_302 {
            return Err(HistoryImportError::InvalidIdentity);
        }
        if self.device_generation == 0 {
            return Err(HistoryImportError::InvalidGeneration);
        }
        if self.last_sequence_processed > BACNET_MAX_SEQUENCE {
            return Err(HistoryImportError::InvalidSequence);
        }
        if self.max_records_per_request > MAX_RECORDS_PER_REQUEST {
            return Err(HistoryImportError::InvalidRequestLimit);
        }
        Ok(())
    }

    pub fn request(
        &self,
        record_count: u64,
        total_record_count: u64,
    ) -> Result<Option<ReadRangeRequest>, HistoryImportError> {
        self.validate()?;
        let count = if self.max_records_per_request == 0 {
            DEFAULT_MAX_RECORDS_PER_REQUEST
        } else {
            self.max_records_per_request
        };
        let mode = if self.always_request_by_reference_time {
            ReadRangeMode::ReferenceTime
        } else if self.protocol_revision < 3 {
            ReadRangeMode::Position
        } else {
            ReadRangeMode::SequenceNumber
        };
        let reference_index = match mode {
            ReadRangeMode::SequenceNumber => match determine_next_sequence(
                self.last_sequence_processed,
                total_record_count,
                record_count,
            ) {
                Some(value) => value as i64,
                None => return Ok(None),
            },
            ReadRangeMode::Position => self.last_sequence_processed as i64,
            ReadRangeMode::ReferenceTime => -1,
        };
        if mode == ReadRangeMode::ReferenceTime && self.reference_time.is_none() {
            return Err(HistoryImportError::MissingReferenceTime);
        }
        Ok(Some(ReadRangeRequest {
            property_id: PROP_LOG_BUFFER,
            mode,
            reference_index,
            reference_time: if mode == ReadRangeMode::ReferenceTime {
                self.reference_time.clone()
            } else {
                None
            },
            count: count as i32,
        }))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadRangeRequest {
    pub property_id: u32,
    pub mode: ReadRangeMode,
    pub reference_index: i64,
    pub reference_time: Option<String>,
    pub count: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedLogRecord {
    pub timestamp: String,
    /// Already decoded BACnet LogDatum/application value from the C Worker.
    pub value: Vec<u8>,
    pub status_flags: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadRangePage {
    pub first_sequence_number: Option<u64>,
    pub records: Vec<ImportedLogRecord>,
    pub more_items: bool,
    pub includes_last_item: bool,
    /// Stable digest of the ACK envelope and encoded item data.
    pub response_digest: String,
}

impl ReadRangePage {
    pub fn validate(&self, max_records: u16) -> Result<(), HistoryImportError> {
        if self.records.is_empty() {
            return Err(HistoryImportError::EmptyPage);
        }
        if self.records.len() > max_records as usize {
            return Err(HistoryImportError::InvalidPageShape);
        }
        if self.response_digest.is_empty() || self.response_digest.len() > 256 {
            return Err(HistoryImportError::InvalidPageShape);
        }
        if let Some(first) = self.first_sequence_number {
            if first == 0 || first > BACNET_MAX_SEQUENCE {
                return Err(HistoryImportError::InvalidPageShape);
            }
            // Sequence rollover is valid; sequence_increment_number() assigns
            // the following record numbers with BACnet's 1..=u32::MAX wrap.
        }
        if self
            .records
            .iter()
            .any(|r| r.timestamp.is_empty() || r.timestamp.len() > 128 || r.value.len() > 65_536)
        {
            return Err(HistoryImportError::InvalidPageShape);
        }
        Ok(())
    }

    pub fn has_more(self: &Self) -> bool {
        self.more_items || !self.includes_last_item
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryArchiveRow {
    pub history_id: String,
    pub sequence_number: u64,
    pub timestamp: String,
    pub value: Vec<u8>,
    pub status_flags: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryImportBatch {
    pub expected_generation: u64,
    pub expected_last_sequence: u64,
    pub first_sequence_number: u64,
    pub next_last_sequence: u64,
    pub next_reference_time: String,
    pub rows: Vec<HistoryArchiveRow>,
    pub response_digest: String,
    pub continue_import: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryImportCursor {
    pub config: HistoryImportConfig,
    pub seen_response_digests: BTreeSet<String>,
}

impl HistoryImportCursor {
    pub fn new(config: HistoryImportConfig) -> Result<Self, HistoryImportError> {
        config.validate()?;
        Ok(Self {
            config,
            seen_response_digests: BTreeSet::new(),
        })
    }

    pub fn prepare_page(
        &self,
        page: &ReadRangePage,
        archive_history_id: &str,
        current_generation: u64,
        max_records: u16,
    ) -> Result<HistoryImportBatch, HistoryImportError> {
        if current_generation != self.config.device_generation {
            return Err(HistoryImportError::StaleGeneration);
        }
        if self.seen_response_digests.contains(&page.response_digest) {
            return Err(HistoryImportError::DuplicatePage);
        }
        page.validate(max_records)?;
        if archive_history_id.is_empty() || archive_history_id.len() > 512 {
            return Err(HistoryImportError::InvalidPageShape);
        }
        let first = page
            .first_sequence_number
            .unwrap_or_else(|| increment_sequence_number(self.config.last_sequence_processed));
        let mut sequence = first;
        let mut rows = Vec::with_capacity(page.records.len());
        for record in &page.records {
            rows.push(HistoryArchiveRow {
                history_id: archive_history_id.to_owned(),
                sequence_number: sequence,
                timestamp: record.timestamp.clone(),
                value: record.value.clone(),
                status_flags: record.status_flags,
            });
            sequence = increment_sequence_number(sequence);
        }
        let last = rows.last().ok_or(HistoryImportError::EmptyPage)?;
        Ok(HistoryImportBatch {
            expected_generation: self.config.device_generation,
            expected_last_sequence: self.config.last_sequence_processed,
            first_sequence_number: first,
            next_last_sequence: last.sequence_number,
            next_reference_time: last.timestamp.clone(),
            rows,
            response_digest: page.response_digest.clone(),
            continue_import: page.has_more(),
        })
    }

    /// Call only after History Manager confirms the archive append transaction.
    /// Niagara advances lastSequenceNumberProcessed from firstSequence + count - 1
    /// and copies the final record timestamp into ReferenceTime.
    pub fn confirm_page(
        &mut self,
        batch: &HistoryImportBatch,
        archive_committed: bool,
        current_generation: u64,
    ) -> Result<(), HistoryImportError> {
        if current_generation != self.config.device_generation {
            return Err(HistoryImportError::StaleGeneration);
        }
        if !archive_committed {
            return Err(HistoryImportError::ArchiveNotCommitted);
        }
        if batch.expected_generation != self.config.device_generation {
            return Err(HistoryImportError::StaleGeneration);
        }
        if batch.expected_last_sequence != self.config.last_sequence_processed {
            return Err(HistoryImportError::StaleCursor);
        }
        if batch.rows.is_empty()
            || batch.response_digest.is_empty()
            || batch.response_digest.len() > 256
            || batch.rows.len() > MAX_RECORDS_PER_REQUEST as usize
            || self.seen_response_digests.contains(&batch.response_digest)
        {
            return Err(
                if self.seen_response_digests.contains(&batch.response_digest) {
                    HistoryImportError::DuplicatePage
                } else {
                    HistoryImportError::InvalidBatch
                },
            );
        }
        if self.seen_response_digests.len() >= MAX_HISTORY_IMPORT_PAGE_DIGESTS {
            return Err(HistoryImportError::DigestCapacity);
        }
        let history_id = &batch.rows[0].history_id;
        if history_id.is_empty() || history_id.len() > MAX_HISTORY_IMPORT_ID_BYTES {
            return Err(HistoryImportError::InvalidBatch);
        }
        let mut expected_sequence = batch.first_sequence_number;
        if expected_sequence == 0
            || expected_sequence > BACNET_MAX_SEQUENCE
            || batch.rows[0].sequence_number != batch.first_sequence_number
        {
            return Err(HistoryImportError::InvalidBatch);
        }
        for row in &batch.rows {
            if row.history_id != *history_id
                || row.sequence_number != expected_sequence
                || row.timestamp.is_empty()
                || row.timestamp.len() > 128
                || row.value.len() > 65_536
            {
                return Err(HistoryImportError::InvalidBatch);
            }
            expected_sequence = increment_sequence_number(expected_sequence);
        }
        let last = batch.rows.last().ok_or(HistoryImportError::InvalidBatch)?;
        if last.sequence_number != batch.next_last_sequence
            || last.timestamp != batch.next_reference_time
            || batch.next_reference_time.is_empty()
            || batch.next_reference_time.len() > 128
        {
            return Err(HistoryImportError::InvalidBatch);
        }
        self.config.last_sequence_processed = batch.next_last_sequence;
        self.config.reference_time = Some(batch.next_reference_time.clone());
        self.seen_response_digests
            .insert(batch.response_digest.clone());
        Ok(())
    }

    /// BACnet Reject reason 6 (unrecognized service parameter) for sequence
    /// ReadRange causes Niagara to persist AlwaysRequestByReferenceTime=true
    /// and retry the same import loop with choice 7.
    pub fn sequence_read_rejected(&mut self, reject_reason: u8) -> bool {
        if reject_reason == 6 {
            self.config.always_request_by_reference_time = true;
            true
        } else {
            false
        }
    }

    pub fn should_continue(&self, page: &ReadRangePage) -> bool {
        page.has_more()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogMultipleReference {
    pub object_type: u16,
    pub object_instance: u32,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub device_instance: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogMultipleHistoryTarget {
    pub reference: TrendLogMultipleReference,
    pub history_id: String,
    pub display_name: String,
}

pub fn derive_multiple_history_names(
    base_name: &str,
    references: &[TrendLogMultipleReference],
    object_names: &[Option<String>],
    property_names: &[Option<String>],
) -> Result<Vec<String>, HistoryImportError> {
    if base_name.is_empty()
        || references.is_empty()
        || references.len() != object_names.len()
        || references.len() != property_names.len()
    {
        return Err(HistoryImportError::InvalidMultipleMapping);
    }
    let mut names = Vec::with_capacity(references.len());
    for (index, reference) in references.iter().enumerate() {
        if reference.object_instance > 4_194_302
            || reference.object_type > 1023
            || reference.property_id > 4_194_303
        {
            return Err(HistoryImportError::InvalidMultipleMapping);
        }
        let object_name = object_names[index]
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{}:{}", reference.object_type, reference.object_instance));
        let suffix = property_names[index]
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("p{}", reference.property_id));
        names.push(format!("{}_{}_{}", base_name, object_name, suffix));
    }
    let unique: BTreeSet<_> = names.iter().collect();
    if unique.len() != names.len() {
        return Err(HistoryImportError::DuplicateHistoryTarget);
    }
    Ok(names)
}

pub fn fan_out_multiple_record(
    sequence_number: u64,
    timestamp: &str,
    values: &[Option<Vec<u8>>],
    status_flags: u8,
    targets: &[TrendLogMultipleHistoryTarget],
) -> Result<Vec<HistoryArchiveRow>, HistoryImportError> {
    if sequence_number == 0
        || sequence_number > BACNET_MAX_SEQUENCE
        || timestamp.is_empty()
        || values.len() != targets.len()
        || values.is_empty()
    {
        return Err(HistoryImportError::InvalidMultipleMapping);
    }
    let mut rows = Vec::new();
    for (value, target) in values.iter().zip(targets) {
        let Some(value) = value else {
            continue;
        };
        if target.history_id.is_empty() || value.len() > 65_536 {
            return Err(HistoryImportError::InvalidMultipleMapping);
        }
        rows.push(HistoryArchiveRow {
            history_id: target.history_id.clone(),
            sequence_number,
            timestamp: timestamp.to_owned(),
            value: value.clone(),
            status_flags,
        });
    }
    Ok(rows)
}

/// One decoded TrendLogMultiple LogRecord. Each value position corresponds
/// exactly to the ordered Log_DeviceObject_Property reference list; NULL
/// values are retained as absent history samples rather than shifted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogMultipleSample {
    pub sequence_number: u64,
    pub timestamp: String,
    pub values: Vec<Option<Vec<u8>>>,
    pub status_flags: u8,
}

/// Station transaction payload for a whole TrendLogMultiple ReadRange page.
/// The sample envelopes are retained alongside the fan-out rows so confirm
/// can independently reconstruct and validate the exact archive append.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryImportMultipleBatch {
    pub expected_generation: u64,
    pub expected_last_sequence: u64,
    pub first_sequence_number: u64,
    pub next_last_sequence: u64,
    pub next_reference_time: String,
    pub samples: Vec<TrendLogMultipleSample>,
    pub rows: Vec<HistoryArchiveRow>,
    pub response_digest: String,
}

impl HistoryImportCursor {
    /// Build a single atomic archive batch for a TrendLogMultiple page.
    /// Targets are Station-resolved and their order is the BACnet reference
    /// order; the peer cannot supply or reorder Station history identities.
    pub fn prepare_multiple_batch(
        &self,
        samples: &[TrendLogMultipleSample],
        targets: &[TrendLogMultipleHistoryTarget],
        current_generation: u64,
        response_digest: &str,
    ) -> Result<HistoryImportMultipleBatch, HistoryImportError> {
        if current_generation != self.config.device_generation {
            return Err(HistoryImportError::StaleGeneration);
        }
        if self.seen_response_digests.contains(response_digest) {
            return Err(HistoryImportError::DuplicatePage);
        }
        if self.seen_response_digests.len() >= MAX_HISTORY_IMPORT_PAGE_DIGESTS {
            return Err(HistoryImportError::DigestCapacity);
        }
        let request_limit = if self.config.max_records_per_request == 0 {
            DEFAULT_MAX_RECORDS_PER_REQUEST
        } else {
            self.config.max_records_per_request
        };
        let maximum_rows = samples
            .len()
            .checked_mul(targets.len())
            .ok_or(HistoryImportError::InvalidMultipleMapping)?;
        if samples.is_empty()
            || samples.len() > request_limit as usize
            || targets.is_empty()
            || targets.len() > 256
            || maximum_rows > MAX_HISTORY_IMPORT_MULTIPLE_ROWS
            || response_digest.is_empty()
            || response_digest.len() > 256
        {
            return Err(HistoryImportError::InvalidMultipleMapping);
        }
        let mut history_ids = BTreeSet::new();
        let mut references = BTreeSet::new();
        for target in targets {
            if target.history_id.is_empty()
                || target.history_id.len() > MAX_HISTORY_IMPORT_ID_BYTES
                || target.display_name.is_empty()
                || target.display_name.len() > 255
                || target
                    .reference
                    .device_instance
                    .is_some_and(|value| value > 4_194_302)
                || target.reference.object_type > 1_023
                || target.reference.object_instance > 4_194_302
                || target.reference.property_id > 4_194_303
                || target
                    .reference
                    .array_index
                    .is_some_and(|value| value > 4_194_303)
            {
                return Err(HistoryImportError::InvalidMultipleMapping);
            }
            if !history_ids.insert(target.history_id.as_str())
                || !references.insert((
                    target.reference.device_instance,
                    target.reference.object_type,
                    target.reference.object_instance,
                    target.reference.property_id,
                    target.reference.array_index,
                ))
            {
                return Err(HistoryImportError::DuplicateHistoryTarget);
            }
        }
        let mut rows = Vec::new();
        let mut expected_sequence = samples[0].sequence_number;
        for sample in samples {
            if sample.sequence_number != expected_sequence
                || sample.sequence_number == 0
                || sample.sequence_number > BACNET_MAX_SEQUENCE
                || sample.timestamp.is_empty()
                || sample.timestamp.len() > 128
                || sample.status_flags & !0x0f != 0
                || sample.values.len() != targets.len()
                || sample
                    .values
                    .iter()
                    .flatten()
                    .any(|value| value.len() > 65_536)
            {
                return Err(HistoryImportError::InvalidMultipleMapping);
            }
            rows.extend(fan_out_multiple_record(
                sample.sequence_number,
                &sample.timestamp,
                &sample.values,
                sample.status_flags,
                targets,
            )?);
            expected_sequence = increment_sequence_number(expected_sequence);
        }
        let first = samples
            .first()
            .ok_or(HistoryImportError::InvalidMultipleMapping)?;
        let last = samples
            .last()
            .ok_or(HistoryImportError::InvalidMultipleMapping)?;
        Ok(HistoryImportMultipleBatch {
            expected_generation: self.config.device_generation,
            expected_last_sequence: self.config.last_sequence_processed,
            first_sequence_number: first.sequence_number,
            next_last_sequence: last.sequence_number,
            next_reference_time: last.timestamp.clone(),
            samples: samples.to_vec(),
            rows,
            response_digest: response_digest.to_owned(),
        })
    }

    /// Advance the shared TrendLogMultiple cursor only after Station confirms
    /// one transaction containing every fan-out row in the page.
    pub fn confirm_multiple_batch(
        &mut self,
        batch: &HistoryImportMultipleBatch,
        targets: &[TrendLogMultipleHistoryTarget],
        archive_committed: bool,
        current_generation: u64,
    ) -> Result<(), HistoryImportError> {
        if current_generation != self.config.device_generation
            || batch.expected_generation != self.config.device_generation
        {
            return Err(HistoryImportError::StaleGeneration);
        }
        if !archive_committed {
            return Err(HistoryImportError::ArchiveNotCommitted);
        }
        if batch.expected_last_sequence != self.config.last_sequence_processed {
            return Err(HistoryImportError::StaleCursor);
        }
        if batch.response_digest.is_empty()
            || batch.response_digest.len() > 256
            || self.seen_response_digests.contains(&batch.response_digest)
        {
            return Err(
                if self.seen_response_digests.contains(&batch.response_digest) {
                    HistoryImportError::DuplicatePage
                } else {
                    HistoryImportError::InvalidBatch
                },
            );
        }
        if self.seen_response_digests.len() >= MAX_HISTORY_IMPORT_PAGE_DIGESTS {
            return Err(HistoryImportError::DigestCapacity);
        }
        let rebuilt = self.prepare_multiple_batch(
            &batch.samples,
            targets,
            current_generation,
            &batch.response_digest,
        )?;
        if rebuilt.first_sequence_number != batch.first_sequence_number
            || rebuilt.next_last_sequence != batch.next_last_sequence
            || rebuilt.next_reference_time != batch.next_reference_time
            || rebuilt.rows != batch.rows
        {
            return Err(HistoryImportError::InvalidBatch);
        }
        self.config.last_sequence_processed = batch.next_last_sequence;
        self.config.reference_time = Some(batch.next_reference_time.clone());
        self.seen_response_digests
            .insert(batch.response_digest.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> HistoryImportConfig {
        HistoryImportConfig {
            device_instance: 100,
            object_instance: 12,
            device_generation: 7,
            protocol_revision: 4,
            last_sequence_processed: 19,
            reference_time: Some("2026-12-28T12:00:00Z".into()),
            max_records_per_request: 0,
            always_request_by_reference_time: false,
            max_starting_events: MAX_STARTING_EVENTS_DEFAULT,
        }
    }
    fn page() -> ReadRangePage {
        ReadRangePage {
            first_sequence_number: Some(20),
            records: vec![
                ImportedLogRecord {
                    timestamp: "2026-12-28T12:01:00Z".into(),
                    value: vec![1],
                    status_flags: 0,
                },
                ImportedLogRecord {
                    timestamp: "2026-12-28T12:02:00Z".into(),
                    value: vec![2],
                    status_flags: 0,
                },
            ],
            more_items: true,
            includes_last_item: false,
            response_digest: "page-20-21".into(),
        }
    }

    #[test]
    fn request_mode_matches_niagara_revision_and_user_override() {
        assert_eq!(
            config().request(10, 100).unwrap().unwrap().mode,
            ReadRangeMode::SequenceNumber
        );
        let mut legacy = config();
        legacy.protocol_revision = 2;
        assert_eq!(
            legacy.request(10, 100).unwrap().unwrap().mode,
            ReadRangeMode::Position
        );
        let mut by_time = config();
        by_time.always_request_by_reference_time = true;
        assert_eq!(
            by_time.request(10, 100).unwrap().unwrap().mode,
            ReadRangeMode::ReferenceTime
        );
    }

    #[test]
    fn sequence_selection_detects_empty_and_lagging_cursor() {
        assert_eq!(determine_next_sequence(5, 0, 0), None);
        assert_eq!(determine_next_sequence(9, 100, 10), Some(91));
        assert_eq!(determine_next_sequence(95, 100, 10), Some(96));
        assert_eq!(increment_sequence_number(BACNET_MAX_SEQUENCE), 1);
    }

    #[test]
    fn reject_reason_six_switches_to_reference_time() {
        let mut cursor = HistoryImportCursor::new(config()).unwrap();
        assert!(cursor.sequence_read_rejected(6));
        assert_eq!(
            cursor.config.request(10, 100).unwrap().unwrap().mode,
            ReadRangeMode::ReferenceTime
        );
        assert!(!cursor.sequence_read_rejected(9));
    }

    #[test]
    fn page_cursor_advances_only_after_archive_commit() {
        let mut cursor = HistoryImportCursor::new(config()).unwrap();
        let batch = cursor.prepare_page(&page(), "hist-1", 7, 10).unwrap();
        assert_eq!(batch.next_last_sequence, 21);
        assert_eq!(
            cursor.confirm_page(&batch, false, 7),
            Err(HistoryImportError::ArchiveNotCommitted)
        );
        cursor.confirm_page(&batch, true, 7).unwrap();
        assert_eq!(cursor.config.last_sequence_processed, 21);
        assert_eq!(
            cursor.config.reference_time.as_deref(),
            Some("2026-12-28T12:02:00Z")
        );
        assert_eq!(
            cursor.prepare_page(&page(), "hist-1", 7, 10),
            Err(HistoryImportError::DuplicatePage)
        );
    }

    #[test]
    fn stale_generation_and_cursor_cannot_commit() {
        let mut cursor = HistoryImportCursor::new(config()).unwrap();
        let batch = cursor.prepare_page(&page(), "hist-1", 7, 10).unwrap();
        assert_eq!(
            cursor.confirm_page(&batch, true, 8),
            Err(HistoryImportError::StaleGeneration)
        );
        cursor.config.last_sequence_processed = 20;
        assert_eq!(
            cursor.confirm_page(&batch, true, 7),
            Err(HistoryImportError::StaleCursor)
        );
    }

    #[test]
    fn multiple_history_names_and_null_fanout_match_niagara() {
        let refs = vec![
            TrendLogMultipleReference {
                object_type: 0,
                object_instance: 1,
                property_id: 85,
                array_index: None,
                device_instance: None,
            },
            TrendLogMultipleReference {
                object_type: 1,
                object_instance: 2,
                property_id: 85,
                array_index: None,
                device_instance: None,
            },
        ];
        let names = derive_multiple_history_names(
            "ahu",
            &refs,
            &[Some("SupplyFan".into()), None],
            &[Some("presentValue".into()), None],
        )
        .unwrap();
        assert_eq!(names, vec!["ahu_SupplyFan_presentValue", "ahu_1:2_p85"]);
        let targets = names
            .iter()
            .enumerate()
            .map(|(i, name)| TrendLogMultipleHistoryTarget {
                reference: refs[i].clone(),
                history_id: format!("h{}", i),
                display_name: name.clone(),
            })
            .collect::<Vec<_>>();
        let rows = fan_out_multiple_record(
            44,
            "2026-12-28T12:00:00Z",
            &[Some(vec![1]), None],
            0,
            &targets,
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].history_id, "h0");
    }

    #[test]
    fn trend_log_multiple_page_is_fanned_out_and_committed_atomically() {
        let mut cursor = HistoryImportCursor::new(config()).unwrap();
        let references = vec![
            TrendLogMultipleReference {
                object_type: 0,
                object_instance: 1,
                property_id: 85,
                array_index: None,
                device_instance: None,
            },
            TrendLogMultipleReference {
                object_type: 1,
                object_instance: 2,
                property_id: 85,
                array_index: Some(1),
                device_instance: Some(100),
            },
        ];
        let targets = vec![
            TrendLogMultipleHistoryTarget {
                reference: references[0].clone(),
                history_id: "history-a".into(),
                display_name: "Supply temperature".into(),
            },
            TrendLogMultipleHistoryTarget {
                reference: references[1].clone(),
                history_id: "history-b".into(),
                display_name: "Supply humidity".into(),
            },
        ];
        let samples = vec![
            TrendLogMultipleSample {
                sequence_number: 20,
                timestamp: "2026-12-28T12:01:00Z".into(),
                values: vec![Some(vec![1]), None],
                status_flags: 0,
            },
            TrendLogMultipleSample {
                sequence_number: 21,
                timestamp: "2026-12-28T12:02:00Z".into(),
                values: vec![Some(vec![2]), Some(vec![3])],
                status_flags: 0,
            },
        ];
        let batch = cursor
            .prepare_multiple_batch(&samples, &targets, 7, "multi-page-20-21")
            .unwrap();
        assert_eq!(batch.rows.len(), 3);
        assert_eq!(batch.rows[0].history_id, "history-a");
        assert_eq!(batch.rows[1].history_id, "history-a");
        assert_eq!(batch.rows[2].history_id, "history-b");
        assert_eq!(
            cursor.confirm_multiple_batch(&batch, &targets, false, 7),
            Err(HistoryImportError::ArchiveNotCommitted)
        );
        let mut tampered = batch.clone();
        tampered.rows[0].value = vec![99];
        assert_eq!(
            cursor.confirm_multiple_batch(&tampered, &targets, true, 7),
            Err(HistoryImportError::InvalidBatch)
        );
        assert_eq!(cursor.config.last_sequence_processed, 19);
        cursor
            .confirm_multiple_batch(&batch, &targets, true, 7)
            .unwrap();
        assert_eq!(cursor.config.last_sequence_processed, 21);
        assert_eq!(
            cursor.config.reference_time.as_deref(),
            Some("2026-12-28T12:02:00Z")
        );
        assert_eq!(
            cursor.confirm_multiple_batch(&batch, &targets, true, 7),
            Err(HistoryImportError::DuplicatePage)
        );
    }
}

/// Niagara history import's optional timezone correction. Java computes:
/// source record UTC offset - configured device timezone UTC offset, applies
/// that delta to the absolute timestamp, then labels the result in device TZ.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryTimestampCorrection {
    pub source_utc_offset_seconds: i32,
    pub device_utc_offset_seconds: i32,
}

impl HistoryTimestampCorrection {
    pub fn correct_epoch_seconds(
        self,
        source_epoch_seconds: i64,
    ) -> Result<i64, HistoryImportError> {
        let delta = self.source_utc_offset_seconds as i64 - self.device_utc_offset_seconds as i64;
        source_epoch_seconds
            .checked_add(delta)
            .ok_or(HistoryImportError::InvalidPageShape)
    }
}

/// Niagara Log_Interval is in hundredths of a second. A negative value maps
/// to an irregular history; non-negative values become fixed collection
/// intervals after multiplication by 10 milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportedHistoryInterval {
    Irregular,
    FixedMilliseconds(u64),
}

pub fn interval_from_bacnet_log_interval(
    log_interval_hundredths: i64,
) -> Result<ImportedHistoryInterval, HistoryImportError> {
    if log_interval_hundredths < 0 {
        return Ok(ImportedHistoryInterval::Irregular);
    }
    let milliseconds = (log_interval_hundredths as u64)
        .checked_mul(10)
        .ok_or(HistoryImportError::InvalidRequestLimit)?;
    if milliseconds == 0 {
        Ok(ImportedHistoryInterval::Irregular)
    } else {
        Ok(ImportedHistoryInterval::FixedMilliseconds(milliseconds))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryValueFacetReference {
    pub device_instance: Option<u32>,
    pub object_type: u16,
    pub object_instance: u32,
    pub property_id: u32,
    pub array_index: Option<u32>,
}

impl HistoryValueFacetReference {
    /// Mirrors BAbstractBacnetHistory.hasValueFacets(): only Present_Value
    /// of the enumerated object families qualifies, and only when scalar.
    pub fn requires_facets_discovery(&self) -> bool {
        self.property_id == 85
            && self.array_index.is_none()
            && matches!(self.object_type, 3 | 4 | 5 | 13 | 14 | 19)
    }

    pub fn resolved_device_instance(&self, owning_device_instance: u32) -> u32 {
        self.device_instance.unwrap_or(owning_device_instance)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryImportDeviceOverrides {
    pub timezone_id: String,
    pub timezone_utc_offset_seconds: i32,
    pub log_interval: ImportedHistoryInterval,
    pub value_facets: Option<Vec<(String, String)>>,
}

impl HistoryImportDeviceOverrides {
    pub fn build(
        timezone_id: Option<&str>,
        timezone_utc_offset_seconds: Option<i32>,
        log_interval_hundredths: Result<i64, ()>,
        value_reference: Option<&HistoryValueFacetReference>,
        owning_device_instance: u32,
        discovered_facets: Option<Vec<(String, String)>>,
    ) -> Result<Self, HistoryImportError> {
        let timezone_id = timezone_id
            .filter(|v| !v.is_empty())
            .unwrap_or("local")
            .to_owned();
        let timezone_utc_offset_seconds = timezone_utc_offset_seconds.unwrap_or(0);
        let log_interval = match log_interval_hundredths {
            Ok(value) => interval_from_bacnet_log_interval(value)?,
            // Niagara logs the read failure and leaves the collection
            // interval irregular instead of aborting the history import.
            Err(()) => ImportedHistoryInterval::Irregular,
        };
        let should_discover = value_reference.is_some_and(|reference| {
            reference.requires_facets_discovery()
                && reference.resolved_device_instance(owning_device_instance) <= 4_194_302
        });
        let value_facets = if should_discover {
            discovered_facets
        } else {
            None
        };
        Ok(Self {
            timezone_id,
            timezone_utc_offset_seconds,
            log_interval,
            value_facets,
        })
    }
}

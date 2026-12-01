//! Versioned codec for the Station-owned Critical Event Journal.
//!
//! This module is codec-only: it performs no filesystem I/O, locking, WAL
//! append, receipt issuance, event publication, or protocol ACK. Those belong
//! to later Station Runtime layers. The telemetry IngressJournal v1 is
//! intentionally independent and unchanged.

use sha2::{Digest, Sha256};

pub const CRITICAL_EVENT_FILE_MAGIC: [u8; 8] = *b"AVICEVT1";
pub const CRITICAL_EVENT_RECORD_MAGIC: [u8; 8] = *b"AVICEVR1";
pub const CRITICAL_EVENT_FORMAT_MAJOR: u16 = 1;
pub const CRITICAL_EVENT_FORMAT_MINOR: u16 = 0;
pub const CRITICAL_EVENT_FILE_HEADER_SIZE: usize = 180;
pub const CRITICAL_EVENT_RECORD_HEADER_SIZE: usize = 160;
pub const CRITICAL_EVENT_DIGEST_SIZE: usize = 32;
pub const CRITICAL_EVENT_MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
pub const CRITICAL_EVENT_MAX_RECORD_BYTES: usize = 2 * 1024 * 1024;
pub const CRITICAL_EVENT_MAX_BATCH_ITEMS: usize = 256;
pub const CRITICAL_EVENT_MAX_ID_BYTES: usize = 128;
pub const CRITICAL_EVENT_MAX_WORKER_ID_BYTES: usize = 64;
pub const CRITICAL_EVENT_MAX_SESSION_ID_BYTES: usize = 64;
const CRITICAL_EVENT_RECORD_KIND_BATCH_COMMIT: u16 = 1;
const EVENT_BATCH_SCHEMA_VERSION: u16 = 1;
const EVENT_ITEM_FIXED_SIZE: usize = 92;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EventTimeQuality {
    Unknown = 0,
    Source = 1,
    Receive = 2,
}

impl TryFrom<u8> for EventTimeQuality {
    type Error = CriticalEventCodecError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Unknown),
            1 => Ok(Self::Source),
            2 => Ok(Self::Receive),
            _ => Err(CriticalEventCodecError::InvalidTimeQuality(value)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CriticalEvent {
    /// Stable protocol/source event identifier. Empty only when the protocol
    /// profile explicitly relies on the supplied idempotency key.
    pub source_event_id: Vec<u8>,
    pub event_class: u16,
    pub source_sequence: u64,
    pub timestamp_ns: Option<u64>,
    pub time_quality: EventTimeQuality,
    /// Computed by the trusted Station event adapter, never accepted as
    /// authority from an untrusted C Worker payload.
    pub idempotency_key: [u8; CRITICAL_EVENT_DIGEST_SIZE],
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CriticalEventBatchRecord {
    pub commit_index: u64,
    pub generation: u64,
    pub worker_batch_sequence: u64,
    pub correlation_id: u64,
    pub station_id: String,
    pub artifact_id: String,
    pub worker_id: String,
    pub session_id: String,
    pub source_id: String,
    pub source_profile_id: String,
    pub batch_id: [u8; 16],
    pub events: Vec<CriticalEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CriticalEventFileHeader {
    pub station_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CriticalEventCodecError {
    Truncated,
    BadMagic,
    UnsupportedMajor(u16),
    UnsupportedMinor(u16),
    InvalidHeaderSize(u16),
    UnknownRecordKind(u16),
    UnsupportedFlags(u32),
    InvalidTotalLength(u32),
    RecordTooLarge(u32),
    EmptyIdentity(&'static str),
    InvalidIdentity(&'static str),
    InvalidCommitIndex,
    InvalidGeneration,
    InvalidSequence,
    InvalidCorrelationId,
    InvalidBatchId,
    InvalidEventCount(u32),
    InvalidEventClass,
    InvalidEventSequence,
    InvalidTimeQuality(u8),
    InvalidTimestamp,
    InvalidIdempotencyKey,
    EmptyEventPayload,
    PayloadTooLarge(u32),
    LengthOverflow,
    LengthMismatch { expected: usize, actual: usize },
    PayloadDigestMismatch,
    RecordDigestMismatch,
    NonZeroReserved,
    InvalidEventSchema(u16),
    InvalidEventItem(usize),
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("fixed u32 field"))
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes(bytes[offset..offset + 8].try_into().expect("fixed u64 field"))
}

fn digest(bytes: &[u8]) -> [u8; CRITICAL_EVENT_DIGEST_SIZE] {
    Sha256::digest(bytes).into()
}

fn valid_identifier(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

fn valid_worker_id(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

fn validate_record(record: &CriticalEventBatchRecord) -> Result<(), CriticalEventCodecError> {
    if record.commit_index == 0 {
        return Err(CriticalEventCodecError::InvalidCommitIndex);
    }
    if record.generation == 0 {
        return Err(CriticalEventCodecError::InvalidGeneration);
    }
    if record.worker_batch_sequence == 0 {
        return Err(CriticalEventCodecError::InvalidSequence);
    }
    if record.correlation_id == 0 {
        return Err(CriticalEventCodecError::InvalidCorrelationId);
    }
    if record.batch_id.iter().all(|byte| *byte == 0) {
        return Err(CriticalEventCodecError::InvalidBatchId);
    }
    for (name, value, max, worker_style) in [
        ("station_id", record.station_id.as_str(), CRITICAL_EVENT_MAX_ID_BYTES, false),
        ("artifact_id", record.artifact_id.as_str(), CRITICAL_EVENT_MAX_ID_BYTES, false),
        ("worker_id", record.worker_id.as_str(), CRITICAL_EVENT_MAX_WORKER_ID_BYTES, true),
        ("session_id", record.session_id.as_str(), CRITICAL_EVENT_MAX_SESSION_ID_BYTES, true),
        ("source_id", record.source_id.as_str(), CRITICAL_EVENT_MAX_ID_BYTES, false),
        ("source_profile_id", record.source_profile_id.as_str(), CRITICAL_EVENT_MAX_ID_BYTES, false),
    ] {
        let valid = if worker_style {
            valid_worker_id(value, max)
        } else {
            valid_identifier(value, max)
        };
        if !valid {
            return Err(CriticalEventCodecError::InvalidIdentity(name));
        }
    }
    if record.events.is_empty() || record.events.len() > CRITICAL_EVENT_MAX_BATCH_ITEMS {
        return Err(CriticalEventCodecError::InvalidEventCount(
            u32::try_from(record.events.len()).unwrap_or(u32::MAX),
        ));
    }
    for event in &record.events {
        if event.event_class == 0 {
            return Err(CriticalEventCodecError::InvalidEventClass);
        }
        if event.source_sequence == 0 {
            return Err(CriticalEventCodecError::InvalidEventSequence);
        }
        if event.source_event_id.len() > CRITICAL_EVENT_MAX_ID_BYTES {
            return Err(CriticalEventCodecError::InvalidEventItem(event.source_event_id.len()));
        }
        if event.idempotency_key.iter().all(|byte| *byte == 0) {
            return Err(CriticalEventCodecError::InvalidIdempotencyKey);
        }
        match (event.timestamp_ns, event.time_quality) {
            (None, EventTimeQuality::Unknown) => {}
            (Some(value), quality) if value > 0 && quality != EventTimeQuality::Unknown => {}
            (Some(_), _) => return Err(CriticalEventCodecError::InvalidTimestamp),
            (None, _) => return Err(CriticalEventCodecError::InvalidTimestamp),
        }
        if event.payload.is_empty() {
            return Err(CriticalEventCodecError::EmptyEventPayload);
        }
        if event.payload.len() > CRITICAL_EVENT_MAX_PAYLOAD_BYTES {
            return Err(CriticalEventCodecError::PayloadTooLarge(
                u32::try_from(event.payload.len()).unwrap_or(u32::MAX),
            ));
        }
    }
    Ok(())
}

fn encode_event_batch(events: &[CriticalEvent]) -> Result<Vec<u8>, CriticalEventCodecError> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&EVENT_BATCH_SCHEMA_VERSION.to_be_bytes());
    bytes.extend_from_slice(&(events.len() as u16).to_be_bytes());
    for event in events {
        let source_id_len = u16::try_from(event.source_event_id.len())
            .map_err(|_| CriticalEventCodecError::LengthOverflow)?;
        let payload_len = u32::try_from(event.payload.len())
            .map_err(|_| CriticalEventCodecError::PayloadTooLarge(u32::MAX))?;
        bytes.extend_from_slice(&source_id_len.to_be_bytes());
        bytes.extend_from_slice(&event.event_class.to_be_bytes());
        bytes.extend_from_slice(&event.source_sequence.to_be_bytes());
        bytes.extend_from_slice(&event.timestamp_ns.unwrap_or(0).to_be_bytes());
        bytes.push(event.time_quality as u8);
        bytes.extend_from_slice(&[0u8; 3]);
        bytes.extend_from_slice(&event.idempotency_key);
        bytes.extend_from_slice(&payload_len.to_be_bytes());
        bytes.extend_from_slice(&digest(&event.payload));
        debug_assert_eq!(EVENT_ITEM_FIXED_SIZE, 92);
        bytes.extend_from_slice(&event.source_event_id);
        bytes.extend_from_slice(&event.payload);
        if bytes.len() > CRITICAL_EVENT_MAX_PAYLOAD_BYTES {
            return Err(CriticalEventCodecError::PayloadTooLarge(
                u32::try_from(bytes.len()).unwrap_or(u32::MAX),
            ));
        }
    }
    Ok(bytes)
}

fn decode_event_batch(
    bytes: &[u8],
    expected_count: usize,
) -> Result<Vec<CriticalEvent>, CriticalEventCodecError> {
    if bytes.len() < 4 {
        return Err(CriticalEventCodecError::Truncated);
    }
    let schema = read_u16(bytes, 0);
    if schema != EVENT_BATCH_SCHEMA_VERSION {
        return Err(CriticalEventCodecError::InvalidEventSchema(schema));
    }
    let count = usize::from(read_u16(bytes, 2));
    if count == 0 || count > CRITICAL_EVENT_MAX_BATCH_ITEMS || count != expected_count {
        return Err(CriticalEventCodecError::InvalidEventCount(count as u32));
    }
    let mut offset = 4usize;
    let mut events = Vec::with_capacity(count);
    for index in 0..count {
        let fixed_end = offset
            .checked_add(EVENT_ITEM_FIXED_SIZE)
            .ok_or(CriticalEventCodecError::LengthOverflow)?;
        if fixed_end > bytes.len() {
            return Err(CriticalEventCodecError::InvalidEventItem(index));
        }
        let source_id_len = usize::from(read_u16(bytes, offset));
        let event_class = read_u16(bytes, offset + 2);
        let source_sequence = read_u64(bytes, offset + 4);
        let timestamp = read_u64(bytes, offset + 12);
        let time_quality = EventTimeQuality::try_from(bytes[offset + 20])?;
        if bytes[offset + 21..offset + 24].iter().any(|byte| *byte != 0) {
            return Err(CriticalEventCodecError::NonZeroReserved);
        }
        let mut idempotency_key = [0u8; CRITICAL_EVENT_DIGEST_SIZE];
        idempotency_key.copy_from_slice(&bytes[offset + 24..offset + 56]);
        let payload_len = read_u32(bytes, offset + 56) as usize;
        let mut payload_digest = [0u8; CRITICAL_EVENT_DIGEST_SIZE];
        payload_digest.copy_from_slice(&bytes[offset + 60..offset + 92]);
        if source_id_len > CRITICAL_EVENT_MAX_ID_BYTES
            || payload_len == 0
            || payload_len > CRITICAL_EVENT_MAX_PAYLOAD_BYTES
            || event_class == 0
            || source_sequence == 0
            || idempotency_key.iter().all(|byte| *byte == 0)
        {
            return Err(CriticalEventCodecError::InvalidEventItem(index));
        }
        let source_end = fixed_end
            .checked_add(source_id_len)
            .ok_or(CriticalEventCodecError::LengthOverflow)?;
        let payload_end = source_end
            .checked_add(payload_len)
            .ok_or(CriticalEventCodecError::LengthOverflow)?;
        if payload_end > bytes.len() {
            return Err(CriticalEventCodecError::InvalidEventItem(index));
        }
        let source_event_id = bytes[fixed_end..source_end].to_vec();
        let payload = bytes[source_end..payload_end].to_vec();
        if digest(&payload) != payload_digest {
            return Err(CriticalEventCodecError::PayloadDigestMismatch);
        }
        let timestamp_ns = if timestamp == 0 { None } else { Some(timestamp) };
        match (timestamp_ns, time_quality) {
            (None, EventTimeQuality::Unknown) => {}
            (Some(value), quality) if value > 0 && quality != EventTimeQuality::Unknown => {}
            _ => return Err(CriticalEventCodecError::InvalidTimestamp),
        }
        events.push(CriticalEvent {
            source_event_id,
            event_class,
            source_sequence,
            timestamp_ns,
            time_quality,
            idempotency_key,
            payload,
        });
        offset = payload_end;
    }
    if offset != bytes.len() {
        return Err(CriticalEventCodecError::LengthMismatch {
            expected: offset,
            actual: bytes.len(),
        });
    }
    Ok(events)
}

pub fn encode_file_header(
    station_id: &str,
) -> Result<[u8; CRITICAL_EVENT_FILE_HEADER_SIZE], CriticalEventCodecError> {
    if !valid_identifier(station_id, CRITICAL_EVENT_MAX_ID_BYTES) {
        return Err(CriticalEventCodecError::InvalidIdentity("station_id"));
    }
    let mut bytes = [0u8; CRITICAL_EVENT_FILE_HEADER_SIZE];
    bytes[0..8].copy_from_slice(&CRITICAL_EVENT_FILE_MAGIC);
    bytes[8..10].copy_from_slice(&CRITICAL_EVENT_FORMAT_MAJOR.to_be_bytes());
    bytes[10..12].copy_from_slice(&CRITICAL_EVENT_FORMAT_MINOR.to_be_bytes());
    bytes[12..14].copy_from_slice(&(CRITICAL_EVENT_FILE_HEADER_SIZE as u16).to_be_bytes());
    bytes[14..16].copy_from_slice(&0u16.to_be_bytes());
    bytes[16..18].copy_from_slice(&(station_id.len() as u16).to_be_bytes());
    bytes[18..20].copy_from_slice(&0u16.to_be_bytes());
    bytes[20..20 + station_id.len()].copy_from_slice(station_id.as_bytes());
    let header_digest = digest(&bytes[..148]);
    bytes[148..180].copy_from_slice(&header_digest);
    Ok(bytes)
}

pub fn decode_file_header(
    bytes: &[u8],
) -> Result<CriticalEventFileHeader, CriticalEventCodecError> {
    if bytes.len() < CRITICAL_EVENT_FILE_HEADER_SIZE {
        return Err(CriticalEventCodecError::Truncated);
    }
    if bytes.len() != CRITICAL_EVENT_FILE_HEADER_SIZE {
        return Err(CriticalEventCodecError::LengthMismatch {
            expected: CRITICAL_EVENT_FILE_HEADER_SIZE,
            actual: bytes.len(),
        });
    }
    if bytes[0..8] != CRITICAL_EVENT_FILE_MAGIC {
        return Err(CriticalEventCodecError::BadMagic);
    }
    let major = read_u16(bytes, 8);
    if major != CRITICAL_EVENT_FORMAT_MAJOR {
        return Err(CriticalEventCodecError::UnsupportedMajor(major));
    }
    let minor = read_u16(bytes, 10);
    if minor > CRITICAL_EVENT_FORMAT_MINOR {
        return Err(CriticalEventCodecError::UnsupportedMinor(minor));
    }
    let header_size = read_u16(bytes, 12);
    if usize::from(header_size) != CRITICAL_EVENT_FILE_HEADER_SIZE {
        return Err(CriticalEventCodecError::InvalidHeaderSize(header_size));
    }
    let flags = read_u16(bytes, 14);
    if flags != 0 || read_u16(bytes, 18) != 0 {
        return Err(CriticalEventCodecError::NonZeroReserved);
    }
    let station_len = usize::from(read_u16(bytes, 16));
    if station_len == 0 || station_len > CRITICAL_EVENT_MAX_ID_BYTES {
        return Err(CriticalEventCodecError::InvalidIdentity("station_id"));
    }
    if bytes[20 + station_len..148].iter().any(|byte| *byte != 0) {
        return Err(CriticalEventCodecError::NonZeroReserved);
    }
    let station_id = std::str::from_utf8(&bytes[20..20 + station_len])
        .map_err(|_| CriticalEventCodecError::InvalidIdentity("station_id"))?
        .to_owned();
    if !valid_identifier(&station_id, CRITICAL_EVENT_MAX_ID_BYTES) {
        return Err(CriticalEventCodecError::InvalidIdentity("station_id"));
    }
    if digest(&bytes[..148]).as_slice() != &bytes[148..180] {
        return Err(CriticalEventCodecError::RecordDigestMismatch);
    }
    Ok(CriticalEventFileHeader { station_id })
}

pub fn encode_record(
    record: &CriticalEventBatchRecord,
) -> Result<Vec<u8>, CriticalEventCodecError> {
    validate_record(record)?;
    let payload = encode_event_batch(&record.events)?;
    let identities = [
        record.station_id.as_bytes(),
        record.artifact_id.as_bytes(),
        record.worker_id.as_bytes(),
        record.session_id.as_bytes(),
        record.source_id.as_bytes(),
        record.source_profile_id.as_bytes(),
    ];
    let variable_len = identities.iter().try_fold(0usize, |total, value| {
        total.checked_add(value.len()).ok_or(CriticalEventCodecError::LengthOverflow)
    })?;
    let total_len = CRITICAL_EVENT_RECORD_HEADER_SIZE
        .checked_add(variable_len)
        .and_then(|value| value.checked_add(payload.len()))
        .and_then(|value| value.checked_add(CRITICAL_EVENT_DIGEST_SIZE))
        .ok_or(CriticalEventCodecError::LengthOverflow)?;
    if total_len > CRITICAL_EVENT_MAX_RECORD_BYTES || total_len > u32::MAX as usize {
        return Err(CriticalEventCodecError::RecordTooLarge(
            u32::try_from(total_len).unwrap_or(u32::MAX),
        ));
    }
    let mut bytes = Vec::with_capacity(total_len);
    bytes.extend_from_slice(&CRITICAL_EVENT_RECORD_MAGIC);
    bytes.extend_from_slice(&CRITICAL_EVENT_FORMAT_MAJOR.to_be_bytes());
    bytes.extend_from_slice(&CRITICAL_EVENT_FORMAT_MINOR.to_be_bytes());
    bytes.extend_from_slice(&(CRITICAL_EVENT_RECORD_HEADER_SIZE as u16).to_be_bytes());
    bytes.extend_from_slice(&CRITICAL_EVENT_RECORD_KIND_BATCH_COMMIT.to_be_bytes());
    bytes.extend_from_slice(&(total_len as u32).to_be_bytes());
    bytes.extend_from_slice(&record.commit_index.to_be_bytes());
    bytes.extend_from_slice(&record.generation.to_be_bytes());
    bytes.extend_from_slice(&record.worker_batch_sequence.to_be_bytes());
    bytes.extend_from_slice(&record.correlation_id.to_be_bytes());
    for value in identities {
        bytes.extend_from_slice(&(value.len() as u16).to_be_bytes());
    }
    bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&(record.events.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&record.batch_id);
    bytes.extend_from_slice(&digest(&payload));
    bytes.extend_from_slice(&[0u8; 36]);
    debug_assert_eq!(bytes.len(), CRITICAL_EVENT_RECORD_HEADER_SIZE);
    for value in identities {
        bytes.extend_from_slice(value);
    }
    bytes.extend_from_slice(&payload);
    let record_digest = digest(&bytes);
    bytes.extend_from_slice(&record_digest);
    Ok(bytes)
}

pub fn decode_record(
    bytes: &[u8],
) -> Result<CriticalEventBatchRecord, CriticalEventCodecError> {
    if bytes.len() < CRITICAL_EVENT_RECORD_HEADER_SIZE + CRITICAL_EVENT_DIGEST_SIZE {
        return Err(CriticalEventCodecError::Truncated);
    }
    if bytes[0..8] != CRITICAL_EVENT_RECORD_MAGIC {
        return Err(CriticalEventCodecError::BadMagic);
    }
    let major = read_u16(bytes, 8);
    if major != CRITICAL_EVENT_FORMAT_MAJOR {
        return Err(CriticalEventCodecError::UnsupportedMajor(major));
    }
    let minor = read_u16(bytes, 10);
    if minor > CRITICAL_EVENT_FORMAT_MINOR {
        return Err(CriticalEventCodecError::UnsupportedMinor(minor));
    }
    let header_size = read_u16(bytes, 12);
    if usize::from(header_size) != CRITICAL_EVENT_RECORD_HEADER_SIZE {
        return Err(CriticalEventCodecError::InvalidHeaderSize(header_size));
    }
    let kind = read_u16(bytes, 14);
    if kind != CRITICAL_EVENT_RECORD_KIND_BATCH_COMMIT {
        return Err(CriticalEventCodecError::UnknownRecordKind(kind));
    }
    let total_len = read_u32(bytes, 16);
    if total_len as usize > CRITICAL_EVENT_MAX_RECORD_BYTES {
        return Err(CriticalEventCodecError::RecordTooLarge(total_len));
    }
    if total_len as usize != bytes.len() {
        return Err(CriticalEventCodecError::LengthMismatch {
            expected: total_len as usize,
            actual: bytes.len(),
        });
    }
    let commit_index = read_u64(bytes, 20);
    let generation = read_u64(bytes, 28);
    let worker_batch_sequence = read_u64(bytes, 36);
    let correlation_id = read_u64(bytes, 44);
    let lengths = [
        usize::from(read_u16(bytes, 52)),
        usize::from(read_u16(bytes, 54)),
        usize::from(read_u16(bytes, 56)),
        usize::from(read_u16(bytes, 58)),
        usize::from(read_u16(bytes, 60)),
        usize::from(read_u16(bytes, 62)),
    ];
    let payload_len = read_u32(bytes, 64) as usize;
    let event_count = read_u32(bytes, 68) as usize;
    if read_u32(bytes, 72) != 0 || bytes[124..160].iter().any(|byte| *byte != 0) {
        return Err(CriticalEventCodecError::NonZeroReserved);
    }
    if commit_index == 0 {
        return Err(CriticalEventCodecError::InvalidCommitIndex);
    }
    if generation == 0 {
        return Err(CriticalEventCodecError::InvalidGeneration);
    }
    if worker_batch_sequence == 0 {
        return Err(CriticalEventCodecError::InvalidSequence);
    }
    if correlation_id == 0 {
        return Err(CriticalEventCodecError::InvalidCorrelationId);
    }
    if event_count == 0 || event_count > CRITICAL_EVENT_MAX_BATCH_ITEMS {
        return Err(CriticalEventCodecError::InvalidEventCount(event_count as u32));
    }
    if payload_len == 0 || payload_len > CRITICAL_EVENT_MAX_PAYLOAD_BYTES {
        return Err(CriticalEventCodecError::PayloadTooLarge(payload_len as u32));
    }
    for (index, length) in lengths.iter().enumerate() {
        let max = if index == 2 { CRITICAL_EVENT_MAX_WORKER_ID_BYTES }
            else if index == 3 { CRITICAL_EVENT_MAX_SESSION_ID_BYTES }
            else { CRITICAL_EVENT_MAX_ID_BYTES };
        if *length == 0 || *length > max {
            return Err(CriticalEventCodecError::InvalidIdentity("record identity"));
        }
    }
    let variable_len = lengths.iter().try_fold(0usize, |total, value| {
        total.checked_add(*value).ok_or(CriticalEventCodecError::LengthOverflow)
    })?;
    let expected_len = CRITICAL_EVENT_RECORD_HEADER_SIZE
        .checked_add(variable_len)
        .and_then(|value| value.checked_add(payload_len))
        .and_then(|value| value.checked_add(CRITICAL_EVENT_DIGEST_SIZE))
        .ok_or(CriticalEventCodecError::LengthOverflow)?;
    if expected_len != bytes.len() {
        return Err(CriticalEventCodecError::LengthMismatch {
            expected: expected_len,
            actual: bytes.len(),
        });
    }
    let mut batch_id = [0u8; 16];
    batch_id.copy_from_slice(&bytes[76..92]);
    if batch_id.iter().all(|byte| *byte == 0) {
        return Err(CriticalEventCodecError::InvalidBatchId);
    }
    let mut payload_digest = [0u8; CRITICAL_EVENT_DIGEST_SIZE];
    payload_digest.copy_from_slice(&bytes[92..124]);
    let mut offset = CRITICAL_EVENT_RECORD_HEADER_SIZE;
    let mut identity_values = Vec::with_capacity(6);
    for (index, length) in lengths.iter().enumerate() {
        let end = offset.checked_add(*length).ok_or(CriticalEventCodecError::LengthOverflow)?;
        let value = std::str::from_utf8(&bytes[offset..end])
            .map_err(|_| CriticalEventCodecError::InvalidIdentity("record identity"))?
            .to_owned();
        let max = if index == 2 { CRITICAL_EVENT_MAX_WORKER_ID_BYTES }
            else if index == 3 { CRITICAL_EVENT_MAX_SESSION_ID_BYTES }
            else { CRITICAL_EVENT_MAX_ID_BYTES };
        let valid = if index == 2 || index == 3 {
            valid_worker_id(&value, max)
        } else {
            valid_identifier(&value, max)
        };
        if !valid {
            return Err(CriticalEventCodecError::InvalidIdentity("record identity"));
        }
        identity_values.push(value);
        offset = end;
    }
    let payload_end = offset.checked_add(payload_len).ok_or(CriticalEventCodecError::LengthOverflow)?;
    let payload = &bytes[offset..payload_end];
    if digest(payload) != payload_digest {
        return Err(CriticalEventCodecError::PayloadDigestMismatch);
    }
    if digest(&bytes[..payload_end]).as_slice() != &bytes[payload_end..payload_end + CRITICAL_EVENT_DIGEST_SIZE] {
        return Err(CriticalEventCodecError::RecordDigestMismatch);
    }
    let events = decode_event_batch(payload, event_count)?;
    let record = CriticalEventBatchRecord {
        commit_index,
        generation,
        worker_batch_sequence,
        correlation_id,
        station_id: identity_values.remove(0),
        artifact_id: identity_values.remove(0),
        worker_id: identity_values.remove(0),
        session_id: identity_values.remove(0),
        source_id: identity_values.remove(0),
        source_profile_id: identity_values.remove(0),
        batch_id,
        events,
    };
    validate_record(&record)?;
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_record() -> CriticalEventBatchRecord {
        CriticalEventBatchRecord {
            commit_index: 1,
            generation: 7,
            worker_batch_sequence: 42,
            correlation_id: 99,
            station_id: "station-a".to_owned(),
            artifact_id: "artifact-7".to_owned(),
            worker_id: "bacnet01".to_owned(),
            session_id: "session-a".to_owned(),
            source_id: "source:bacnet01".to_owned(),
            source_profile_id: "bacnet-confirmed-event".to_owned(),
            batch_id: [7u8; 16],
            events: vec![CriticalEvent {
                source_event_id: b"event-123".to_vec(),
                event_class: 1,
                source_sequence: 11,
                timestamp_ns: Some(1_700_000_000_000_000_000),
                time_quality: EventTimeQuality::Source,
                idempotency_key: [9u8; 32],
                payload: br#"{"alarm":"high-temp"}"#.to_vec(),
            }],
        }
    }

    #[test]
    fn file_header_roundtrips_and_rejects_tampering() {
        let encoded = encode_file_header("station-a").unwrap();
        assert_eq!(encoded.len(), CRITICAL_EVENT_FILE_HEADER_SIZE);
        assert_eq!(
            decode_file_header(&encoded).unwrap(),
            CriticalEventFileHeader { station_id: "station-a".to_owned() }
        );
        let mut tampered = encoded;
        tampered[20] ^= 1;
        assert_eq!(
            decode_file_header(&tampered),
            Err(CriticalEventCodecError::RecordDigestMismatch)
        );
    }

    #[test]
    fn record_roundtrips_deterministically() {
        let record = sample_record();
        let first = encode_record(&record).unwrap();
        let second = encode_record(&record).unwrap();
        assert_eq!(first, second);
        assert_eq!(decode_record(&first).unwrap(), record);
    }

    #[test]
    fn record_rejects_unknown_kind_version_and_reserved_bits() {
        let encoded = encode_record(&sample_record()).unwrap();
        let mut unknown = encoded.clone();
        unknown[14..16].copy_from_slice(&99u16.to_be_bytes());
        assert_eq!(
            decode_record(&unknown),
            Err(CriticalEventCodecError::UnknownRecordKind(99))
        );
        let mut major = encoded.clone();
        major[8..10].copy_from_slice(&2u16.to_be_bytes());
        assert_eq!(
            decode_record(&major),
            Err(CriticalEventCodecError::UnsupportedMajor(2))
        );
        let mut flags = encoded;
        flags[72..76].copy_from_slice(&1u32.to_be_bytes());
        assert_eq!(
            decode_record(&flags),
            Err(CriticalEventCodecError::NonZeroReserved)
        );
    }

    #[test]
    fn record_rejects_payload_and_record_digest_tampering() {
        let encoded = encode_record(&sample_record()).unwrap();
        let payload_offset = CRITICAL_EVENT_RECORD_HEADER_SIZE
            + "station-a".len()
            + "artifact-7".len()
            + "bacnet01".len()
            + "session-a".len()
            + "source:bacnet01".len()
            + "bacnet-confirmed-event".len()
            + 4
            + EVENT_ITEM_FIXED_SIZE
            + "event-123".len();
        let mut payload_tamper = encoded.clone();
        payload_tamper[payload_offset] ^= 1;
        assert_eq!(
            decode_record(&payload_tamper),
            Err(CriticalEventCodecError::PayloadDigestMismatch)
        );
        let mut record_tamper = encoded;
        let last = record_tamper.len() - 1;
        record_tamper[last] ^= 1;
        assert_eq!(
            decode_record(&record_tamper),
            Err(CriticalEventCodecError::RecordDigestMismatch)
        );
    }

    #[test]
    fn rejects_zero_commit_and_missing_idempotency_key() {
        let mut record = sample_record();
        record.commit_index = 0;
        assert_eq!(
            encode_record(&record),
            Err(CriticalEventCodecError::InvalidCommitIndex)
        );
        let mut record = sample_record();
        record.events[0].idempotency_key = [0u8; 32];
        assert_eq!(
            encode_record(&record),
            Err(CriticalEventCodecError::InvalidIdempotencyKey)
        );
    }

    #[test]
    fn rejects_empty_batch_and_invalid_time_quality() {
        let mut record = sample_record();
        record.events.clear();
        assert!(matches!(
            encode_record(&record),
            Err(CriticalEventCodecError::InvalidEventCount(_))
        ));
        let mut record = sample_record();
        record.events[0].timestamp_ns = None;
        record.events[0].time_quality = EventTimeQuality::Source;
        assert_eq!(
            encode_record(&record),
            Err(CriticalEventCodecError::InvalidTimestamp)
        );
    }
}

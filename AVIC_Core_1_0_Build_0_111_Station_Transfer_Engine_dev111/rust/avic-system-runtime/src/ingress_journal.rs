//! Versioned, bounded WAL record codec for durable Worker ingress.
//!
//! This module is deliberately filesystem-free. It defines a deterministic
//! binary record envelope and integrity checks; append, flush, locking,
//! scanning/recovery and checkpointing are implemented in later DEV349 stages.

use sha2::{Digest, Sha256};

pub const INGRESS_JOURNAL_MAGIC: [u8; 8] = *b"AVICWAL1";
pub const INGRESS_JOURNAL_FORMAT_MAJOR: u16 = 1;
pub const INGRESS_JOURNAL_FORMAT_MINOR: u16 = 0;
pub const INGRESS_JOURNAL_HEADER_SIZE: usize = 100;
pub const INGRESS_JOURNAL_DIGEST_SIZE: usize = 32;
pub const INGRESS_JOURNAL_MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
pub const INGRESS_JOURNAL_MAX_RECORD_BYTES: usize = 2 * 1024 * 1024;
pub const INGRESS_JOURNAL_MAX_SCAN_RECORDS: usize = 65_536;
const RECORD_KIND_TELEMETRY_BATCH_COMMIT: u16 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DurableIngressRecord {
    pub commit_index: u64,
    pub generation: u64,
    pub frame_sequence: u64,
    pub correlation_id: u64,
    pub station_id: String,
    pub artifact_id: String,
    pub worker_id: String,
    pub session_id: String,
    /// Exact validated Worker Data Plane frame payload bytes.
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IngressJournalCodecError {
    TruncatedRecord,
    BadMagic,
    UnsupportedMajor(u16),
    UnsupportedMinor(u16),
    InvalidHeaderSize(u16),
    UnknownRecordKind(u16),
    UnsupportedFlags(u32),
    InvalidTotalLength(u32),
    RecordTooLarge(u32),
    EmptyPayload,
    PayloadTooLarge(u32),
    InvalidIdentity(&'static str),
    InvalidCommitIndex,
    InvalidGeneration,
    InvalidFrameSequence,
    InvalidCorrelationId,
    LengthOverflow,
    RecordLengthMismatch { expected: usize, actual: usize },
    PayloadDigestMismatch,
    RecordDigestMismatch,
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("fixed WAL header slice"),
    )
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("fixed WAL header slice"),
    )
}

fn valid_identifier(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

fn digest(bytes: &[u8]) -> [u8; INGRESS_JOURNAL_DIGEST_SIZE] {
    Sha256::digest(bytes).into()
}

fn valid_worker_or_session_id(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

fn validate_record(record: &DurableIngressRecord) -> Result<(), IngressJournalCodecError> {
    if record.commit_index == 0 {
        return Err(IngressJournalCodecError::InvalidCommitIndex);
    }
    if record.generation == 0 {
        return Err(IngressJournalCodecError::InvalidGeneration);
    }
    if record.frame_sequence == 0 {
        return Err(IngressJournalCodecError::InvalidFrameSequence);
    }
    if record.correlation_id == 0 {
        return Err(IngressJournalCodecError::InvalidCorrelationId);
    }
    for (name, value, max) in [
        ("station_id", record.station_id.as_str(), 128),
        ("artifact_id", record.artifact_id.as_str(), 128),
        ("worker_id", record.worker_id.as_str(), 64),
        ("session_id", record.session_id.as_str(), 64),
    ] {
        let valid = if name == "worker_id" || name == "session_id" {
            valid_worker_or_session_id(value, max)
        } else {
            valid_identifier(value, max)
        };
        if !valid {
            return Err(IngressJournalCodecError::InvalidIdentity(name));
        }
    }
    if record.payload.is_empty() {
        return Err(IngressJournalCodecError::EmptyPayload);
    }
    if record.payload.len() > INGRESS_JOURNAL_MAX_PAYLOAD_BYTES {
        return Err(IngressJournalCodecError::PayloadTooLarge(
            u32::try_from(record.payload.len()).unwrap_or(u32::MAX),
        ));
    }
    Ok(())
}

/// Encode one deterministic telemetry commit record. The trailer digest covers
/// the complete header, identities and payload; the header also carries a
/// separate digest of the payload for idempotency/replay verification.
pub fn encode_ingress_record(
    record: &DurableIngressRecord,
) -> Result<Vec<u8>, IngressJournalCodecError> {
    validate_record(record)?;

    let station = record.station_id.as_bytes();
    let artifact = record.artifact_id.as_bytes();
    let worker = record.worker_id.as_bytes();
    let session = record.session_id.as_bytes();
    let payload = record.payload.as_slice();

    let variable_len = station
        .len()
        .checked_add(artifact.len())
        .and_then(|value| value.checked_add(worker.len()))
        .and_then(|value| value.checked_add(session.len()))
        .and_then(|value| value.checked_add(payload.len()))
        .ok_or(IngressJournalCodecError::LengthOverflow)?;
    let total_len = INGRESS_JOURNAL_HEADER_SIZE
        .checked_add(variable_len)
        .and_then(|value| value.checked_add(INGRESS_JOURNAL_DIGEST_SIZE))
        .ok_or(IngressJournalCodecError::LengthOverflow)?;
    if total_len > INGRESS_JOURNAL_MAX_RECORD_BYTES || total_len > u32::MAX as usize {
        return Err(IngressJournalCodecError::RecordTooLarge(
            u32::try_from(total_len).unwrap_or(u32::MAX),
        ));
    }

    let station_len = u16::try_from(station.len())
        .map_err(|_| IngressJournalCodecError::InvalidIdentity("station_id"))?;
    let artifact_len = u16::try_from(artifact.len())
        .map_err(|_| IngressJournalCodecError::InvalidIdentity("artifact_id"))?;
    let worker_len = u16::try_from(worker.len())
        .map_err(|_| IngressJournalCodecError::InvalidIdentity("worker_id"))?;
    let session_len = u16::try_from(session.len())
        .map_err(|_| IngressJournalCodecError::InvalidIdentity("session_id"))?;
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| IngressJournalCodecError::PayloadTooLarge(u32::MAX))?;

    let mut bytes = Vec::with_capacity(total_len);
    bytes.extend_from_slice(&INGRESS_JOURNAL_MAGIC);
    bytes.extend_from_slice(&INGRESS_JOURNAL_FORMAT_MAJOR.to_be_bytes());
    bytes.extend_from_slice(&INGRESS_JOURNAL_FORMAT_MINOR.to_be_bytes());
    bytes.extend_from_slice(&(INGRESS_JOURNAL_HEADER_SIZE as u16).to_be_bytes());
    bytes.extend_from_slice(&RECORD_KIND_TELEMETRY_BATCH_COMMIT.to_be_bytes());
    bytes.extend_from_slice(&(total_len as u32).to_be_bytes());
    bytes.extend_from_slice(&record.commit_index.to_be_bytes());
    bytes.extend_from_slice(&record.generation.to_be_bytes());
    bytes.extend_from_slice(&record.frame_sequence.to_be_bytes());
    bytes.extend_from_slice(&record.correlation_id.to_be_bytes());
    bytes.extend_from_slice(&station_len.to_be_bytes());
    bytes.extend_from_slice(&artifact_len.to_be_bytes());
    bytes.extend_from_slice(&worker_len.to_be_bytes());
    bytes.extend_from_slice(&session_len.to_be_bytes());
    bytes.extend_from_slice(&payload_len.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes()); // flags reserved in format v1
    bytes.extend_from_slice(&digest(payload));

    debug_assert_eq!(bytes.len(), INGRESS_JOURNAL_HEADER_SIZE);
    bytes.extend_from_slice(station);
    bytes.extend_from_slice(artifact);
    bytes.extend_from_slice(worker);
    bytes.extend_from_slice(session);
    bytes.extend_from_slice(payload);
    let record_digest = digest(&bytes);
    bytes.extend_from_slice(&record_digest);
    Ok(bytes)
}

/// Decode and fully validate exactly one WAL record. The caller must enforce
/// the record-length ceiling before reading the complete record from a file.
pub fn decode_ingress_record(
    bytes: &[u8],
) -> Result<DurableIngressRecord, IngressJournalCodecError> {
    if bytes.len() < INGRESS_JOURNAL_HEADER_SIZE + INGRESS_JOURNAL_DIGEST_SIZE {
        return Err(IngressJournalCodecError::TruncatedRecord);
    }
    if bytes[0..8] != INGRESS_JOURNAL_MAGIC {
        return Err(IngressJournalCodecError::BadMagic);
    }
    let major = read_u16(bytes, 8);
    if major != INGRESS_JOURNAL_FORMAT_MAJOR {
        return Err(IngressJournalCodecError::UnsupportedMajor(major));
    }
    let minor = read_u16(bytes, 10);
    if minor > INGRESS_JOURNAL_FORMAT_MINOR {
        return Err(IngressJournalCodecError::UnsupportedMinor(minor));
    }
    let header_size = read_u16(bytes, 12);
    if usize::from(header_size) != INGRESS_JOURNAL_HEADER_SIZE {
        return Err(IngressJournalCodecError::InvalidHeaderSize(header_size));
    }
    let kind = read_u16(bytes, 14);
    if kind != RECORD_KIND_TELEMETRY_BATCH_COMMIT {
        return Err(IngressJournalCodecError::UnknownRecordKind(kind));
    }
    let total_len = read_u32(bytes, 16);
    if (total_len as usize) < INGRESS_JOURNAL_HEADER_SIZE + INGRESS_JOURNAL_DIGEST_SIZE {
        return Err(IngressJournalCodecError::InvalidTotalLength(total_len));
    }
    if total_len as usize > INGRESS_JOURNAL_MAX_RECORD_BYTES {
        return Err(IngressJournalCodecError::RecordTooLarge(total_len));
    }
    if total_len as usize != bytes.len() {
        return Err(IngressJournalCodecError::RecordLengthMismatch {
            expected: total_len as usize,
            actual: bytes.len(),
        });
    }

    let commit_index = read_u64(bytes, 20);
    let generation = read_u64(bytes, 28);
    let frame_sequence = read_u64(bytes, 36);
    let correlation_id = read_u64(bytes, 44);
    let station_len = usize::from(read_u16(bytes, 52));
    let artifact_len = usize::from(read_u16(bytes, 54));
    let worker_len = usize::from(read_u16(bytes, 56));
    let session_len = usize::from(read_u16(bytes, 58));
    let payload_len = read_u32(bytes, 60) as usize;
    let flags = read_u32(bytes, 64);
    if flags != 0 {
        return Err(IngressJournalCodecError::UnsupportedFlags(flags));
    }
    if station_len == 0 || station_len > 128 {
        return Err(IngressJournalCodecError::InvalidIdentity("station_id"));
    }
    if artifact_len == 0 || artifact_len > 128 {
        return Err(IngressJournalCodecError::InvalidIdentity("artifact_id"));
    }
    if worker_len == 0 || worker_len > 64 {
        return Err(IngressJournalCodecError::InvalidIdentity("worker_id"));
    }
    if session_len == 0 || session_len > 64 {
        return Err(IngressJournalCodecError::InvalidIdentity("session_id"));
    }
    if payload_len == 0 {
        return Err(IngressJournalCodecError::EmptyPayload);
    }
    if payload_len > INGRESS_JOURNAL_MAX_PAYLOAD_BYTES {
        return Err(IngressJournalCodecError::PayloadTooLarge(
            payload_len as u32,
        ));
    }

    let variable_len = station_len
        .checked_add(artifact_len)
        .and_then(|value| value.checked_add(worker_len))
        .and_then(|value| value.checked_add(session_len))
        .and_then(|value| value.checked_add(payload_len))
        .ok_or(IngressJournalCodecError::LengthOverflow)?;
    let expected_len = INGRESS_JOURNAL_HEADER_SIZE
        .checked_add(variable_len)
        .and_then(|value| value.checked_add(INGRESS_JOURNAL_DIGEST_SIZE))
        .ok_or(IngressJournalCodecError::LengthOverflow)?;
    if expected_len != bytes.len() {
        return Err(IngressJournalCodecError::RecordLengthMismatch {
            expected: expected_len,
            actual: bytes.len(),
        });
    }

    let mut payload_digest = [0u8; INGRESS_JOURNAL_DIGEST_SIZE];
    payload_digest.copy_from_slice(&bytes[68..100]);

    let mut offset = INGRESS_JOURNAL_HEADER_SIZE;
    let station_end = offset + station_len;
    let station_id = std::str::from_utf8(&bytes[offset..station_end])
        .map_err(|_| IngressJournalCodecError::InvalidIdentity("station_id"))?
        .to_owned();
    offset = station_end;
    let artifact_end = offset + artifact_len;
    let artifact_id = std::str::from_utf8(&bytes[offset..artifact_end])
        .map_err(|_| IngressJournalCodecError::InvalidIdentity("artifact_id"))?
        .to_owned();
    offset = artifact_end;
    let worker_end = offset + worker_len;
    let worker_id = std::str::from_utf8(&bytes[offset..worker_end])
        .map_err(|_| IngressJournalCodecError::InvalidIdentity("worker_id"))?
        .to_owned();
    offset = worker_end;
    let session_end = offset + session_len;
    let session_id = std::str::from_utf8(&bytes[offset..session_end])
        .map_err(|_| IngressJournalCodecError::InvalidIdentity("session_id"))?
        .to_owned();
    offset = session_end;
    let payload_end = offset + payload_len;
    let payload = bytes[offset..payload_end].to_vec();

    if digest(&payload) != payload_digest {
        return Err(IngressJournalCodecError::PayloadDigestMismatch);
    }
    let trailer_digest = &bytes[payload_end..payload_end + INGRESS_JOURNAL_DIGEST_SIZE];
    if digest(&bytes[..payload_end]).as_slice() != trailer_digest {
        return Err(IngressJournalCodecError::RecordDigestMismatch);
    }

    let record = DurableIngressRecord {
        commit_index,
        generation,
        frame_sequence,
        correlation_id,
        station_id,
        artifact_id,
        worker_id,
        session_id,
        payload,
    };
    validate_record(&record)?;
    Ok(record)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalRecordIndex {
    pub offset: usize,
    pub total_len: usize,
    pub commit_index: u64,
    pub generation: u64,
    pub station_id: String,
    pub artifact_id: String,
    pub worker_id: String,
    pub session_id: String,
    pub frame_sequence: u64,
    pub correlation_id: u64,
    pub payload_digest: [u8; INGRESS_JOURNAL_DIGEST_SIZE],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalScan {
    pub records: Vec<JournalRecordIndex>,
    /// Byte offset of the last complete, verified record.
    pub valid_len: usize,
    /// True only when the final bytes are an incomplete header or record body.
    pub incomplete_tail: bool,
    pub next_commit_index: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IngressJournalScanError {
    InvalidFirstCommitIndex,
    InvalidScanLimit,
    CommitIndexMismatch {
        offset: usize,
        expected: u64,
        actual: u64,
    },
    RecordCountExceeded {
        limit: usize,
    },
    CommitIndexOverflow,
    CorruptRecord {
        offset: usize,
        reason: IngressJournalCodecError,
    },
}

/// Scan concatenated records without modifying the input. A partial final
/// header/body is reported as an incomplete tail; any complete invalid record
/// fails closed and is never skipped. Filesystem truncation is a later stage.
pub fn scan_ingress_journal(
    bytes: &[u8],
    first_commit_index: u64,
    max_records: usize,
) -> Result<JournalScan, IngressJournalScanError> {
    if first_commit_index == 0 {
        return Err(IngressJournalScanError::InvalidFirstCommitIndex);
    }
    if max_records == 0 || max_records > INGRESS_JOURNAL_MAX_SCAN_RECORDS {
        return Err(IngressJournalScanError::InvalidScanLimit);
    }

    let mut records = Vec::new();
    let mut offset = 0usize;
    let mut expected_commit_index = first_commit_index;
    let mut incomplete_tail = false;

    while offset < bytes.len() {
        if records.len() >= max_records {
            return Err(IngressJournalScanError::RecordCountExceeded { limit: max_records });
        }
        let remaining = bytes.len() - offset;
        if remaining < INGRESS_JOURNAL_HEADER_SIZE {
            incomplete_tail = true;
            break;
        }

        let header = &bytes[offset..offset + INGRESS_JOURNAL_HEADER_SIZE];
        let header_error = if header[0..8] != INGRESS_JOURNAL_MAGIC {
            Some(IngressJournalCodecError::BadMagic)
        } else if read_u16(header, 8) != INGRESS_JOURNAL_FORMAT_MAJOR {
            Some(IngressJournalCodecError::UnsupportedMajor(read_u16(
                header, 8,
            )))
        } else if read_u16(header, 10) > INGRESS_JOURNAL_FORMAT_MINOR {
            Some(IngressJournalCodecError::UnsupportedMinor(read_u16(
                header, 10,
            )))
        } else if usize::from(read_u16(header, 12)) != INGRESS_JOURNAL_HEADER_SIZE {
            Some(IngressJournalCodecError::InvalidHeaderSize(read_u16(
                header, 12,
            )))
        } else if read_u16(header, 14) != RECORD_KIND_TELEMETRY_BATCH_COMMIT {
            Some(IngressJournalCodecError::UnknownRecordKind(read_u16(
                header, 14,
            )))
        } else if read_u32(header, 64) != 0 {
            Some(IngressJournalCodecError::UnsupportedFlags(read_u32(
                header, 64,
            )))
        } else {
            None
        };
        if let Some(reason) = header_error {
            return Err(IngressJournalScanError::CorruptRecord { offset, reason });
        }

        let commit_index = read_u64(header, 20);
        let generation = read_u64(header, 28);
        let frame_sequence = read_u64(header, 36);
        let correlation_id = read_u64(header, 44);
        let total_len = read_u32(header, 16);
        if commit_index == 0 {
            return Err(IngressJournalScanError::CorruptRecord {
                offset,
                reason: IngressJournalCodecError::InvalidCommitIndex,
            });
        }
        if generation == 0 {
            return Err(IngressJournalScanError::CorruptRecord {
                offset,
                reason: IngressJournalCodecError::InvalidGeneration,
            });
        }
        if frame_sequence == 0 {
            return Err(IngressJournalScanError::CorruptRecord {
                offset,
                reason: IngressJournalCodecError::InvalidFrameSequence,
            });
        }
        if correlation_id == 0 {
            return Err(IngressJournalScanError::CorruptRecord {
                offset,
                reason: IngressJournalCodecError::InvalidCorrelationId,
            });
        }
        if (total_len as usize) < INGRESS_JOURNAL_HEADER_SIZE + INGRESS_JOURNAL_DIGEST_SIZE {
            return Err(IngressJournalScanError::CorruptRecord {
                offset,
                reason: IngressJournalCodecError::InvalidTotalLength(total_len),
            });
        }
        if total_len as usize > INGRESS_JOURNAL_MAX_RECORD_BYTES {
            return Err(IngressJournalScanError::CorruptRecord {
                offset,
                reason: IngressJournalCodecError::RecordTooLarge(total_len),
            });
        }

        let station_len = usize::from(read_u16(header, 52));
        let artifact_len = usize::from(read_u16(header, 54));
        let worker_len = usize::from(read_u16(header, 56));
        let session_len = usize::from(read_u16(header, 58));
        let payload_len = read_u32(header, 60) as usize;
        if station_len == 0
            || station_len > 128
            || artifact_len == 0
            || artifact_len > 128
            || worker_len == 0
            || worker_len > 64
            || session_len == 0
            || session_len > 64
        {
            return Err(IngressJournalScanError::CorruptRecord {
                offset,
                reason: IngressJournalCodecError::InvalidIdentity("record header"),
            });
        }
        if payload_len == 0 || payload_len > INGRESS_JOURNAL_MAX_PAYLOAD_BYTES {
            return Err(IngressJournalScanError::CorruptRecord {
                offset,
                reason: if payload_len == 0 {
                    IngressJournalCodecError::EmptyPayload
                } else {
                    IngressJournalCodecError::PayloadTooLarge(payload_len as u32)
                },
            });
        }
        let expected_len = INGRESS_JOURNAL_HEADER_SIZE
            .checked_add(station_len)
            .and_then(|value| value.checked_add(artifact_len))
            .and_then(|value| value.checked_add(worker_len))
            .and_then(|value| value.checked_add(session_len))
            .and_then(|value| value.checked_add(payload_len))
            .and_then(|value| value.checked_add(INGRESS_JOURNAL_DIGEST_SIZE))
            .ok_or(IngressJournalScanError::CorruptRecord {
                offset,
                reason: IngressJournalCodecError::LengthOverflow,
            })?;
        if expected_len != total_len as usize {
            return Err(IngressJournalScanError::CorruptRecord {
                offset,
                reason: IngressJournalCodecError::RecordLengthMismatch {
                    expected: expected_len,
                    actual: total_len as usize,
                },
            });
        }

        if remaining < total_len as usize {
            incomplete_tail = true;
            break;
        }

        let record_bytes = &bytes[offset..offset + total_len as usize];
        let record = decode_ingress_record(record_bytes)
            .map_err(|reason| IngressJournalScanError::CorruptRecord { offset, reason })?;
        if record.commit_index != expected_commit_index {
            return Err(IngressJournalScanError::CommitIndexMismatch {
                offset,
                expected: expected_commit_index,
                actual: record.commit_index,
            });
        }

        let mut payload_digest = [0u8; INGRESS_JOURNAL_DIGEST_SIZE];
        payload_digest.copy_from_slice(&header[68..100]);
        records.push(JournalRecordIndex {
            offset,
            total_len: total_len as usize,
            commit_index: record.commit_index,
            generation: record.generation,
            station_id: record.station_id,
            artifact_id: record.artifact_id,
            worker_id: record.worker_id,
            session_id: record.session_id,
            frame_sequence: record.frame_sequence,
            correlation_id: record.correlation_id,
            payload_digest,
        });
        offset += total_len as usize;
        expected_commit_index = expected_commit_index
            .checked_add(1)
            .ok_or(IngressJournalScanError::CommitIndexOverflow)?;
    }

    Ok(JournalScan {
        records,
        valid_len: offset,
        incomplete_tail,
        next_commit_index: expected_commit_index,
    })
}

pub const INGRESS_JOURNAL_FILE_MAGIC: [u8; 8] = *b"AVICJNL1";
pub const INGRESS_JOURNAL_FILE_HEADER_SIZE: usize = 180;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IngressJournalFileHeader {
    pub station_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IngressJournalFileHeaderError {
    TruncatedHeader,
    HeaderLengthMismatch { expected: usize, actual: usize },
    BadMagic,
    UnsupportedMajor(u16),
    UnsupportedMinor(u16),
    InvalidHeaderSize(u16),
    UnsupportedFlags(u16),
    InvalidStationIdLength(u16),
    NonZeroReserved,
    NonZeroStationIdPadding,
    InvalidStationId,
    HeaderDigestMismatch,
}

/// Encode the Station-scoped file header. Artifact ID and Generation are
/// intentionally record-scoped because they can change across deployments.
pub fn encode_ingress_journal_file_header(
    station_id: &str,
) -> Result<[u8; INGRESS_JOURNAL_FILE_HEADER_SIZE], IngressJournalFileHeaderError> {
    if !valid_identifier(station_id, 128) {
        return Err(IngressJournalFileHeaderError::InvalidStationId);
    }

    let station = station_id.as_bytes();
    let station_len = u16::try_from(station.len())
        .map_err(|_| IngressJournalFileHeaderError::InvalidStationId)?;
    let mut bytes = [0u8; INGRESS_JOURNAL_FILE_HEADER_SIZE];
    bytes[0..8].copy_from_slice(&INGRESS_JOURNAL_FILE_MAGIC);
    bytes[8..10].copy_from_slice(&INGRESS_JOURNAL_FORMAT_MAJOR.to_be_bytes());
    bytes[10..12].copy_from_slice(&INGRESS_JOURNAL_FORMAT_MINOR.to_be_bytes());
    bytes[12..14].copy_from_slice(&(INGRESS_JOURNAL_FILE_HEADER_SIZE as u16).to_be_bytes());
    bytes[14..16].copy_from_slice(&0u16.to_be_bytes());
    bytes[16..18].copy_from_slice(&station_len.to_be_bytes());
    bytes[18..20].copy_from_slice(&0u16.to_be_bytes());
    bytes[20..20 + station.len()].copy_from_slice(station);
    let header_digest = digest(&bytes[..148]);
    bytes[148..180].copy_from_slice(&header_digest);
    Ok(bytes)
}

/// Decode exactly one fixed-size Station journal file header.
pub fn decode_ingress_journal_file_header(
    bytes: &[u8],
) -> Result<IngressJournalFileHeader, IngressJournalFileHeaderError> {
    if bytes.len() < INGRESS_JOURNAL_FILE_HEADER_SIZE {
        return Err(IngressJournalFileHeaderError::TruncatedHeader);
    }
    if bytes.len() != INGRESS_JOURNAL_FILE_HEADER_SIZE {
        return Err(IngressJournalFileHeaderError::HeaderLengthMismatch {
            expected: INGRESS_JOURNAL_FILE_HEADER_SIZE,
            actual: bytes.len(),
        });
    }
    if bytes[0..8] != INGRESS_JOURNAL_FILE_MAGIC {
        return Err(IngressJournalFileHeaderError::BadMagic);
    }
    let major = read_u16(bytes, 8);
    if major != INGRESS_JOURNAL_FORMAT_MAJOR {
        return Err(IngressJournalFileHeaderError::UnsupportedMajor(major));
    }
    let minor = read_u16(bytes, 10);
    if minor > INGRESS_JOURNAL_FORMAT_MINOR {
        return Err(IngressJournalFileHeaderError::UnsupportedMinor(minor));
    }
    let header_size = read_u16(bytes, 12);
    if usize::from(header_size) != INGRESS_JOURNAL_FILE_HEADER_SIZE {
        return Err(IngressJournalFileHeaderError::InvalidHeaderSize(
            header_size,
        ));
    }
    let flags = read_u16(bytes, 14);
    if flags != 0 {
        return Err(IngressJournalFileHeaderError::UnsupportedFlags(flags));
    }
    let station_len = usize::from(read_u16(bytes, 16));
    if station_len == 0 || station_len > 128 {
        return Err(IngressJournalFileHeaderError::InvalidStationIdLength(
            read_u16(bytes, 16),
        ));
    }
    if read_u16(bytes, 18) != 0 {
        return Err(IngressJournalFileHeaderError::NonZeroReserved);
    }
    if bytes[20 + station_len..148].iter().any(|byte| *byte != 0) {
        return Err(IngressJournalFileHeaderError::NonZeroStationIdPadding);
    }
    let station_id = std::str::from_utf8(&bytes[20..20 + station_len])
        .map_err(|_| IngressJournalFileHeaderError::InvalidStationId)?
        .to_owned();
    if !valid_identifier(&station_id, 128) {
        return Err(IngressJournalFileHeaderError::InvalidStationId);
    }
    if digest(&bytes[..148]).as_slice() != &bytes[148..180] {
        return Err(IngressJournalFileHeaderError::HeaderDigestMismatch);
    }
    Ok(IngressJournalFileHeader { station_id })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOLDEN_HEX: &str = "4156494357414c310001000000640001000000ff00000000000000010000000000000007000000000000002a00000000000000630009000a000800090000005700000000c45dc8e9fca2caed694773ebb95f78529a1c23693970dfa3dfe2aeff4ba6813373746174696f6e2d6161727469666163742d376261636e6574303173657373696f6e2d617b22736368656d615f76657273696f6e223a312c226974656d73223a5b7b22706f696e745f6964223a2270222c2276616c7565223a312c227175616c697479223a22474f4f44222c2273657175656e6365223a317d5d7d85f8f1fdb9a924e03048cdcc84388cc11582217d4786fc178a1e0e6dfee88aea";

    fn record() -> DurableIngressRecord {
        DurableIngressRecord {
            commit_index: 1,
            generation: 7,
            frame_sequence: 42,
            correlation_id: 99,
            station_id: "station-a".to_owned(),
            artifact_id: "artifact-7".to_owned(),
            worker_id: "bacnet01".to_owned(),
            session_id: "session-a".to_owned(),
            payload: br#"{"schema_version":1,"items":[{"point_id":"p","value":1,"quality":"GOOD","sequence":1}]}"#.to_vec(),
        }
    }

    fn from_hex(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn file_header_matches_fixed_golden_vector_and_roundtrips() {
        const GOLDEN_HEX: &str = "415649434a4e4c310001000000b400000009000073746174696f6e2d6100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000003dd08fae1f7b9a78736b897421c679e7545a4f5868224e7445f682c11383a4b4";
        let encoded = encode_ingress_journal_file_header("station-a").unwrap();
        assert_eq!(encoded.as_slice(), from_hex(GOLDEN_HEX));
        assert_eq!(
            decode_ingress_journal_file_header(&encoded).unwrap(),
            IngressJournalFileHeader {
                station_id: "station-a".to_owned()
            }
        );
    }

    #[test]
    fn file_header_rejects_truncation_padding_flags_and_digest_tampering() {
        let encoded = encode_ingress_journal_file_header("station-a").unwrap();
        assert_eq!(
            decode_ingress_journal_file_header(&encoded[..100]),
            Err(IngressJournalFileHeaderError::TruncatedHeader)
        );

        let mut invalid = encoded;
        invalid[14..16].copy_from_slice(&1u16.to_be_bytes());
        assert_eq!(
            decode_ingress_journal_file_header(&invalid),
            Err(IngressJournalFileHeaderError::UnsupportedFlags(1))
        );

        let mut invalid = encode_ingress_journal_file_header("station-a").unwrap();
        invalid[30] = 1;
        assert_eq!(
            decode_ingress_journal_file_header(&invalid),
            Err(IngressJournalFileHeaderError::NonZeroStationIdPadding)
        );

        let mut invalid = encode_ingress_journal_file_header("station-a").unwrap();
        invalid[148] ^= 1;
        assert_eq!(
            decode_ingress_journal_file_header(&invalid),
            Err(IngressJournalFileHeaderError::HeaderDigestMismatch)
        );
    }

    #[test]
    fn encodes_and_decodes_fixed_golden_vector() {
        let expected = from_hex(GOLDEN_HEX);
        let encoded = encode_ingress_record(&record()).unwrap();
        assert_eq!(encoded, expected);
        assert_eq!(decode_ingress_record(&expected).unwrap(), record());
    }

    #[test]
    fn rejects_payload_tampering() {
        let mut bytes = encode_ingress_record(&record()).unwrap();
        let payload_offset = INGRESS_JOURNAL_HEADER_SIZE
            + "station-a".len()
            + "artifact-7".len()
            + "bacnet01".len()
            + "session-a".len();
        bytes[payload_offset] ^= 1;
        assert_eq!(
            decode_ingress_record(&bytes),
            Err(IngressJournalCodecError::PayloadDigestMismatch)
        );
    }

    #[test]
    fn rejects_record_header_tampering() {
        let mut bytes = encode_ingress_record(&record()).unwrap();
        bytes[20] ^= 1;
        assert_eq!(
            decode_ingress_record(&bytes),
            Err(IngressJournalCodecError::RecordDigestMismatch)
        );
    }

    #[test]
    fn rejects_truncated_record_and_length_mismatch() {
        let bytes = encode_ingress_record(&record()).unwrap();
        assert_eq!(
            decode_ingress_record(&bytes[..50]),
            Err(IngressJournalCodecError::TruncatedRecord)
        );
        let mut changed = bytes;
        changed[16..20].copy_from_slice(&254u32.to_be_bytes());
        assert!(matches!(
            decode_ingress_record(&changed),
            Err(IngressJournalCodecError::RecordLengthMismatch { .. })
        ));
    }

    #[test]
    fn rejects_unknown_version_kind_and_flags() {
        let mut bytes = encode_ingress_record(&record()).unwrap();
        bytes[8..10].copy_from_slice(&2u16.to_be_bytes());
        assert_eq!(
            decode_ingress_record(&bytes),
            Err(IngressJournalCodecError::UnsupportedMajor(2))
        );

        let mut bytes = encode_ingress_record(&record()).unwrap();
        bytes[14..16].copy_from_slice(&99u16.to_be_bytes());
        assert_eq!(
            decode_ingress_record(&bytes),
            Err(IngressJournalCodecError::UnknownRecordKind(99))
        );

        let mut bytes = encode_ingress_record(&record()).unwrap();
        bytes[64..68].copy_from_slice(&1u32.to_be_bytes());
        assert_eq!(
            decode_ingress_record(&bytes),
            Err(IngressJournalCodecError::UnsupportedFlags(1))
        );
    }

    #[test]
    fn rejects_invalid_identity_and_zero_sequences() {
        let mut invalid = record();
        invalid.worker_id = "bad worker".to_owned();
        assert_eq!(
            encode_ingress_record(&invalid),
            Err(IngressJournalCodecError::InvalidIdentity("worker_id"))
        );

        let mut invalid = record();
        invalid.generation = 0;
        assert_eq!(
            encode_ingress_record(&invalid),
            Err(IngressJournalCodecError::InvalidGeneration)
        );

        let mut invalid = record();
        invalid.commit_index = 0;
        assert_eq!(
            encode_ingress_record(&invalid),
            Err(IngressJournalCodecError::InvalidCommitIndex)
        );
    }

    #[test]
    fn scanner_indexes_contiguous_records_and_next_commit_index() {
        let first = encode_ingress_record(&record()).unwrap();
        let mut second_record = record();
        second_record.commit_index = 2;
        second_record.frame_sequence = 43;
        second_record.correlation_id = 100;
        let second = encode_ingress_record(&second_record).unwrap();
        let mut bytes = first.clone();
        bytes.extend_from_slice(&second);

        let scan = scan_ingress_journal(&bytes, 1, 10).unwrap();
        assert_eq!(scan.records.len(), 2);
        assert_eq!(scan.records[0].offset, 0);
        assert_eq!(scan.records[0].station_id, "station-a");
        assert_eq!(scan.records[0].artifact_id, "artifact-7");
        assert_eq!(scan.records[0].worker_id, "bacnet01");
        assert_eq!(scan.records[0].frame_sequence, 42);
        assert_eq!(scan.records[0].payload_digest, digest(&record().payload));
        assert_eq!(scan.records[1].offset, first.len());
        assert_eq!(scan.valid_len, bytes.len());
        assert!(!scan.incomplete_tail);
        assert_eq!(scan.next_commit_index, 3);
    }

    #[test]
    fn scanner_reports_only_incomplete_final_tail() {
        let first = encode_ingress_record(&record()).unwrap();
        let mut second_record = record();
        second_record.commit_index = 2;
        second_record.frame_sequence = 43;
        let second = encode_ingress_record(&second_record).unwrap();
        let mut bytes = first.clone();
        bytes.extend_from_slice(&second[..INGRESS_JOURNAL_HEADER_SIZE + 5]);

        let scan = scan_ingress_journal(&bytes, 1, 10).unwrap();
        assert_eq!(scan.records.len(), 1);
        assert_eq!(scan.valid_len, first.len());
        assert!(scan.incomplete_tail);
        assert_eq!(scan.next_commit_index, 2);
    }

    #[test]
    fn scanner_fails_closed_on_complete_corrupt_record() {
        let mut bytes = encode_ingress_record(&record()).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x80;
        assert!(matches!(
            scan_ingress_journal(&bytes, 1, 10),
            Err(IngressJournalScanError::CorruptRecord {
                offset: 0,
                reason: IngressJournalCodecError::RecordDigestMismatch
            })
        ));
    }

    #[test]
    fn scanner_rejects_commit_index_gap_and_record_limit() {
        let mut second_record = record();
        second_record.commit_index = 3;
        let second = encode_ingress_record(&second_record).unwrap();
        assert!(matches!(
            scan_ingress_journal(&second, 1, 10),
            Err(IngressJournalScanError::CommitIndexMismatch {
                expected: 1,
                actual: 3,
                ..
            })
        ));

        let first = encode_ingress_record(&record()).unwrap();
        let mut second_record = record();
        second_record.commit_index = 2;
        let second = encode_ingress_record(&second_record).unwrap();
        let mut both = first;
        both.extend_from_slice(&second);
        assert_eq!(
            scan_ingress_journal(&both, 1, 1),
            Err(IngressJournalScanError::RecordCountExceeded { limit: 1 })
        );
    }

    #[test]
    fn rejects_payload_above_protocol_ceiling() {
        let mut invalid = record();
        invalid.payload = vec![0u8; INGRESS_JOURNAL_MAX_PAYLOAD_BYTES + 1];
        assert!(matches!(
            encode_ingress_record(&invalid),
            Err(IngressJournalCodecError::PayloadTooLarge(_))
        ));
    }
}

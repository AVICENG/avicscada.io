//! Strict binary AVTP telemetry payload codec for Worker Data Plane v1.
//!
//! JSON/text serialization is deliberately excluded from the high-frequency
//! Worker Data Plane. The C SDK encoder and this Rust decoder share the same
//! fixed, network-byte-order schema and golden vector.

use crate::station_runtime::{PointQuality, PointValue, POINT_VALUE_SCHEMA_VERSION};
use serde_json::{Number, Value};
use std::collections::BTreeSet;

pub const WORKER_TELEMETRY_MAGIC: [u8; 4] = *b"AVTP";
pub const WORKER_TELEMETRY_SCHEMA_VERSION: u16 = 1;
pub const WORKER_TELEMETRY_HEADER_SIZE: usize = 8;
pub const WORKER_TELEMETRY_ITEM_HEADER_SIZE: usize = 30;
pub const WORKER_TELEMETRY_MAX_ITEMS: usize = 4096;
pub const WORKER_POINT_ID_MAX_BYTES: usize = 256;
pub const WORKER_TEXT_MAX_BYTES: usize = 4096;

const VALUE_NULL: u8 = 0;
const VALUE_BOOL: u8 = 1;
const VALUE_I64: u8 = 2;
const VALUE_U64: u8 = 3;
const VALUE_F64: u8 = 4;
const VALUE_UTF8: u8 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerPayloadError {
    InvalidHostTimestamp,
    Truncated,
    InvalidMagic,
    UnsupportedSchema(u16),
    InvalidItems,
    TooManyItems,
    InvalidLength,
    InvalidReserved,
    InvalidPointId(usize),
    DuplicatePointId(usize),
    InvalidValueType(usize),
    InvalidValue(usize),
    InvalidUtf8(usize),
    InvalidQuality(usize),
    InvalidSequence(usize),
    InvalidSourceTimestamp(usize),
}

fn take<'a>(
    payload: &'a [u8],
    cursor: &mut usize,
    length: usize,
) -> Result<&'a [u8], WorkerPayloadError> {
    let end = cursor.checked_add(length).ok_or(WorkerPayloadError::InvalidLength)?;
    let value = payload.get(*cursor..end).ok_or(WorkerPayloadError::Truncated)?;
    *cursor = end;
    Ok(value)
}

fn read_u16(payload: &[u8], cursor: &mut usize) -> Result<u16, WorkerPayloadError> {
    Ok(u16::from_be_bytes(
        take(payload, cursor, 2)?
            .try_into()
            .map_err(|_| WorkerPayloadError::Truncated)?,
    ))
}

fn read_u32(payload: &[u8], cursor: &mut usize) -> Result<u32, WorkerPayloadError> {
    Ok(u32::from_be_bytes(
        take(payload, cursor, 4)?
            .try_into()
            .map_err(|_| WorkerPayloadError::Truncated)?,
    ))
}

fn read_u64(payload: &[u8], cursor: &mut usize) -> Result<u64, WorkerPayloadError> {
    Ok(u64::from_be_bytes(
        take(payload, cursor, 8)?
            .try_into()
            .map_err(|_| WorkerPayloadError::Truncated)?,
    ))
}

fn valid_point_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= WORKER_POINT_ID_MAX_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

fn decode_value(
    value_type: u8,
    value_bytes: &[u8],
    index: usize,
) -> Result<Value, WorkerPayloadError> {
    match value_type {
        VALUE_NULL if value_bytes.is_empty() => Ok(Value::Null),
        VALUE_BOOL if value_bytes.len() == 1 && value_bytes[0] <= 1 => {
            Ok(Value::Bool(value_bytes[0] == 1))
        }
        VALUE_I64 if value_bytes.len() == 8 => {
            let bytes: [u8; 8] = value_bytes.try_into().map_err(|_| WorkerPayloadError::InvalidValue(index))?;
            Ok(Value::Number(Number::from(i64::from_be_bytes(bytes))))
        }
        VALUE_U64 if value_bytes.len() == 8 => {
            let bytes: [u8; 8] = value_bytes.try_into().map_err(|_| WorkerPayloadError::InvalidValue(index))?;
            Ok(Value::Number(Number::from(u64::from_be_bytes(bytes))))
        }
        VALUE_F64 if value_bytes.len() == 8 => {
            let bytes: [u8; 8] = value_bytes.try_into().map_err(|_| WorkerPayloadError::InvalidValue(index))?;
            let value = f64::from_bits(u64::from_be_bytes(bytes));
            if !value.is_finite() {
                return Err(WorkerPayloadError::InvalidValue(index));
            }
            Number::from_f64(value)
                .map(Value::Number)
                .ok_or(WorkerPayloadError::InvalidValue(index))
        }
        VALUE_UTF8 if value_bytes.len() <= WORKER_TEXT_MAX_BYTES => {
            let value = std::str::from_utf8(value_bytes)
                .map_err(|_| WorkerPayloadError::InvalidUtf8(index))?;
            if value.contains('\0') {
                return Err(WorkerPayloadError::InvalidUtf8(index));
            }
            Ok(Value::String(value.to_owned()))
        }
        VALUE_NULL | VALUE_BOOL | VALUE_I64 | VALUE_U64 | VALUE_F64 | VALUE_UTF8 => {
            Err(WorkerPayloadError::InvalidValue(index))
        }
        _ => Err(WorkerPayloadError::InvalidValueType(index)),
    }
}

pub fn decode_telemetry_batch(
    payload: &[u8],
    source_id: &str,
    generation: u64,
    receive_timestamp_ns: u64,
    server_timestamp_ns: u64,
) -> Result<Vec<(String, PointValue)>, WorkerPayloadError> {
    if source_id.trim().is_empty()
        || generation == 0
        || receive_timestamp_ns == 0
        || server_timestamp_ns < receive_timestamp_ns
    {
        return Err(WorkerPayloadError::InvalidHostTimestamp);
    }
    if payload.len() < WORKER_TELEMETRY_HEADER_SIZE {
        return Err(WorkerPayloadError::Truncated);
    }
    if payload.len() > crate::worker_contract::WORKER_MAX_PAYLOAD_BYTES {
        return Err(WorkerPayloadError::InvalidLength);
    }
    if payload[..4] != WORKER_TELEMETRY_MAGIC {
        return Err(WorkerPayloadError::InvalidMagic);
    }

    let schema = u16::from_be_bytes([payload[4], payload[5]]);
    if schema != WORKER_TELEMETRY_SCHEMA_VERSION {
        return Err(WorkerPayloadError::UnsupportedSchema(schema));
    }
    let item_count = u16::from_be_bytes([payload[6], payload[7]]) as usize;
    if item_count == 0 {
        return Err(WorkerPayloadError::InvalidItems);
    }
    if item_count > WORKER_TELEMETRY_MAX_ITEMS {
        return Err(WorkerPayloadError::TooManyItems);
    }

    let mut cursor = WORKER_TELEMETRY_HEADER_SIZE;
    let mut decoded = Vec::with_capacity(item_count);
    let mut seen_point_ids = BTreeSet::new();

    for index in 0..item_count {
        let point_id_len = read_u16(payload, &mut cursor)? as usize;
        let value_type = take(payload, &mut cursor, 1)?[0];
        let quality_code = take(payload, &mut cursor, 1)?[0];
        let reserved = read_u16(payload, &mut cursor)?;
        if reserved != 0 {
            return Err(WorkerPayloadError::InvalidReserved);
        }
        let sequence = read_u64(payload, &mut cursor)?;
        let source_timestamp = read_u64(payload, &mut cursor)?;
        let status_flags = read_u32(payload, &mut cursor)?;
        let value_len = read_u32(payload, &mut cursor)? as usize;

        if point_id_len == 0 || point_id_len > WORKER_POINT_ID_MAX_BYTES {
            return Err(WorkerPayloadError::InvalidPointId(index));
        }
        if sequence == 0 {
            return Err(WorkerPayloadError::InvalidSequence(index));
        }
        if value_type == VALUE_UTF8 && value_len > WORKER_TEXT_MAX_BYTES {
            return Err(WorkerPayloadError::InvalidLength);
        }

        let point_id = std::str::from_utf8(take(payload, &mut cursor, point_id_len)?)
            .map_err(|_| WorkerPayloadError::InvalidPointId(index))?;
        if !valid_point_id(point_id) {
            return Err(WorkerPayloadError::InvalidPointId(index));
        }
        if !seen_point_ids.insert(point_id.to_owned()) {
            return Err(WorkerPayloadError::DuplicatePointId(index));
        }

        let value_bytes = take(payload, &mut cursor, value_len)?;
        let value = decode_value(value_type, value_bytes, index)?;
        let quality = match quality_code {
            0 => PointQuality::Good,
            1 => PointQuality::Uncertain,
            2 => PointQuality::Bad,
            3 => PointQuality::CommLost,
            _ => return Err(WorkerPayloadError::InvalidQuality(index)),
        };
        let source_timestamp_ns = if source_timestamp == 0 {
            None
        } else {
            Some(source_timestamp)
        };

        decoded.push((
            point_id.to_owned(),
            PointValue {
                value,
                quality,
                source_timestamp_ns,
                receive_timestamp_ns,
                server_timestamp_ns,
                source_id: source_id.to_owned(),
                generation,
                sequence,
                status_flags,
                schema_version: POINT_VALUE_SCHEMA_VERSION,
            },
        ));
    }

    if cursor != payload.len() {
        return Err(WorkerPayloadError::InvalidLength);
    }
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_test_batch(items: &[(&str, u8, u8, u64, u64, u32, &[u8])]) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&WORKER_TELEMETRY_MAGIC);
        payload.extend_from_slice(&WORKER_TELEMETRY_SCHEMA_VERSION.to_be_bytes());
        payload.extend_from_slice(&(items.len() as u16).to_be_bytes());
        for (point_id, value_type, quality, sequence, timestamp, flags, value) in items {
            payload.extend_from_slice(&(point_id.len() as u16).to_be_bytes());
            payload.push(*value_type);
            payload.push(*quality);
            payload.extend_from_slice(&0u16.to_be_bytes());
            payload.extend_from_slice(&sequence.to_be_bytes());
            payload.extend_from_slice(&timestamp.to_be_bytes());
            payload.extend_from_slice(&flags.to_be_bytes());
            payload.extend_from_slice(&(value.len() as u32).to_be_bytes());
            payload.extend_from_slice(point_id.as_bytes());
            payload.extend_from_slice(value);
        }
        payload
    }

    fn decode_hex(hex: &str) -> Vec<u8> {
        hex.trim()
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                let text = std::str::from_utf8(pair).unwrap();
                u8::from_str_radix(text, 16).unwrap()
            })
            .collect()
    }

    #[test]
    fn decodes_shared_c_golden_vector_and_injects_trusted_envelope_fields() {
        let frame = decode_hex(include_str!(
            "../../../native-workers/worker-data-plane-v1/tests/golden_vector.hex"
        ));
        let header = crate::worker_contract::validate_worker_frame(&frame).unwrap();
        let values = decode_telemetry_batch(
            &frame[crate::worker_contract::WORKER_HEADER_SIZE..],
            "worker:bacnet-a",
            header.station_generation,
            100,
            101,
        )
        .unwrap();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].0, "ahu.supply_temp");
        assert_eq!(values[0].1.value, Value::Number(Number::from_f64(21.5).unwrap()));
        assert_eq!(values[0].1.quality, PointQuality::Good);
        assert_eq!(values[0].1.source_id, "worker:bacnet-a");
        assert_eq!(values[0].1.generation, 7);
        assert_eq!(values[0].1.receive_timestamp_ns, 100);
        assert_eq!(values[0].1.server_timestamp_ns, 101);
        assert_eq!(values[0].1.source_timestamp_ns, Some(1_700_000_000_000_000_000));
    }

    #[test]
    fn decodes_all_supported_scalar_types_and_quality_values() {
        let minus_42 = (-42i64).to_be_bytes();
        let large_u64 = 18_446_744_073_709_551_600u64.to_be_bytes();
        let real = 0.125f64.to_bits().to_be_bytes();
        let payload = encode_test_batch(&[
            ("p.null", VALUE_NULL, 2, 1, 0, 0, &[]),
            ("p.bool", VALUE_BOOL, 0, 2, 0, 0, &[1]),
            ("p.i64", VALUE_I64, 1, 3, 0, 0, &minus_42),
            ("p.u64", VALUE_U64, 0, 4, 0, 0, &large_u64),
            ("p.f64", VALUE_F64, 0, 5, 0, 0, &real),
            ("p.text", VALUE_UTF8, 3, 6, 0, 0, "Привет".as_bytes()),
        ]);
        let decoded = decode_telemetry_batch(&payload, "worker:mqtt-a", 9, 100, 101).unwrap();
        assert_eq!(decoded.len(), 6);
        assert_eq!(decoded[0].1.value, Value::Null);
        assert_eq!(decoded[1].1.value, Value::Bool(true));
        assert_eq!(decoded[2].1.value, Value::Number(Number::from(-42)));
        assert_eq!(decoded[3].1.value, Value::Number(Number::from(18_446_744_073_709_551_600u64)));
        assert_eq!(decoded[4].1.value, Value::Number(Number::from_f64(0.125).unwrap()));
        assert_eq!(decoded[5].1.value, Value::String("Привет".to_owned()));
        assert_eq!(decoded[5].1.quality, PointQuality::CommLost);
    }

    #[test]
    fn duplicate_point_ids_and_invalid_quality_are_rejected() {
        let duplicate = encode_test_batch(&[
            ("p", VALUE_NULL, 0, 1, 0, 0, &[]),
            ("p", VALUE_NULL, 0, 2, 0, 0, &[]),
        ]);
        assert_eq!(
            decode_telemetry_batch(&duplicate, "w", 1, 1, 2),
            Err(WorkerPayloadError::DuplicatePointId(1))
        );

        let invalid_quality = encode_test_batch(&[("p", VALUE_NULL, 99, 1, 0, 0, &[])]);
        assert_eq!(
            decode_telemetry_batch(&invalid_quality, "w", 1, 1, 2),
            Err(WorkerPayloadError::InvalidQuality(0))
        );
    }

    #[test]
    fn rejects_invalid_schema_type_sequence_reserved_and_trailing_bytes() {
        let mut schema = encode_test_batch(&[("p", VALUE_NULL, 0, 1, 0, 0, &[])]);
        schema[4..6].copy_from_slice(&2u16.to_be_bytes());
        assert_eq!(
            decode_telemetry_batch(&schema, "w", 1, 1, 2),
            Err(WorkerPayloadError::UnsupportedSchema(2))
        );

        let unknown_type = encode_test_batch(&[("p", 99, 0, 1, 0, 0, &[])]);
        assert_eq!(
            decode_telemetry_batch(&unknown_type, "w", 1, 1, 2),
            Err(WorkerPayloadError::InvalidValueType(0))
        );

        let invalid_sequence = encode_test_batch(&[("p", VALUE_NULL, 0, 0, 0, 0, &[])]);
        assert_eq!(
            decode_telemetry_batch(&invalid_sequence, "w", 1, 1, 2),
            Err(WorkerPayloadError::InvalidSequence(0))
        );

        let mut reserved = encode_test_batch(&[("p", VALUE_NULL, 0, 1, 0, 0, &[])]);
        reserved[12..14].copy_from_slice(&1u16.to_be_bytes());
        assert_eq!(
            decode_telemetry_batch(&reserved, "w", 1, 1, 2),
            Err(WorkerPayloadError::InvalidReserved)
        );

        let mut trailing = encode_test_batch(&[("p", VALUE_NULL, 0, 1, 0, 0, &[])]);
        trailing.push(0);
        assert_eq!(
            decode_telemetry_batch(&trailing, "w", 1, 1, 2),
            Err(WorkerPayloadError::InvalidLength)
        );
    }

    #[test]
    fn rejects_nonfinite_float_invalid_utf8_and_bad_timestamps() {
        let nan = f64::NAN.to_bits().to_be_bytes();
        let payload = encode_test_batch(&[("p", VALUE_F64, 0, 1, 0, 0, &nan)]);
        assert_eq!(
            decode_telemetry_batch(&payload, "w", 1, 1, 2),
            Err(WorkerPayloadError::InvalidValue(0))
        );

        let invalid_utf8 = encode_test_batch(&[("p", VALUE_UTF8, 0, 1, 0, 0, &[0xff])]);
        assert_eq!(
            decode_telemetry_batch(&invalid_utf8, "w", 1, 1, 2),
            Err(WorkerPayloadError::InvalidUtf8(0))
        );

        let valid = encode_test_batch(&[("p", VALUE_NULL, 0, 1, 0, 0, &[])]);
        assert_eq!(
            decode_telemetry_batch(&valid, "", 1, 1, 2),
            Err(WorkerPayloadError::InvalidHostTimestamp)
        );
        assert_eq!(
            decode_telemetry_batch(&valid, "w", 0, 1, 2),
            Err(WorkerPayloadError::InvalidHostTimestamp)
        );
        assert_eq!(
            decode_telemetry_batch(&valid, "w", 1, 2, 1),
            Err(WorkerPayloadError::InvalidHostTimestamp)
        );
    }
}

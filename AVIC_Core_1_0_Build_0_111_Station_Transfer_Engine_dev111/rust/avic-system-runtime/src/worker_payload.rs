//! Strict JSON telemetry payload codec for Worker Data Plane v1.
//!
//! Protocol errors are rejected, never guessed into GOOD quality. Host-owned
//! source identity, generation and receive/server timestamps are injected by
//! the trusted ingress, not accepted from Worker payload fields.

use crate::station_runtime::{PointQuality, PointValue, POINT_VALUE_SCHEMA_VERSION};
use serde_json::Value;
use std::collections::BTreeSet;

pub const WORKER_TELEMETRY_SCHEMA_VERSION: u64 = 1;
pub const WORKER_TELEMETRY_MAX_ITEMS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerPayloadError {
    InvalidJson,
    InvalidRoot,
    UnsupportedSchema(u64),
    InvalidItems,
    TooManyItems,
    InvalidItem(usize),
    InvalidPointId(usize),
    DuplicatePointId(usize),
    InvalidQuality(usize),
    InvalidSequence(usize),
    InvalidSourceTimestamp(usize),
    InvalidStatusFlags(usize),
    InvalidHostTimestamp,
    UnknownField(usize, String),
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
    let root: Value =
        serde_json::from_slice(payload).map_err(|_| WorkerPayloadError::InvalidJson)?;
    let object = root.as_object().ok_or(WorkerPayloadError::InvalidRoot)?;
    if object
        .keys()
        .any(|key| key != "schema_version" && key != "items")
    {
        return Err(WorkerPayloadError::InvalidRoot);
    }
    let schema = object
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or(WorkerPayloadError::InvalidRoot)?;
    if schema != WORKER_TELEMETRY_SCHEMA_VERSION {
        return Err(WorkerPayloadError::UnsupportedSchema(schema));
    }
    let items = object
        .get("items")
        .and_then(Value::as_array)
        .ok_or(WorkerPayloadError::InvalidItems)?;
    if items.is_empty() {
        return Err(WorkerPayloadError::InvalidItems);
    }
    if items.len() > WORKER_TELEMETRY_MAX_ITEMS {
        return Err(WorkerPayloadError::TooManyItems);
    }

    let mut decoded = Vec::with_capacity(items.len());
    let mut seen_point_ids = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let fields = item
            .as_object()
            .ok_or(WorkerPayloadError::InvalidItem(index))?;
        for key in fields.keys() {
            if !matches!(
                key.as_str(),
                "point_id"
                    | "value"
                    | "quality"
                    | "sequence"
                    | "source_timestamp_ns"
                    | "status_flags"
            ) {
                return Err(WorkerPayloadError::UnknownField(index, key.clone()));
            }
        }
        let point_id = fields
            .get("point_id")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty() && value.len() <= 256)
            .ok_or(WorkerPayloadError::InvalidPointId(index))?;
        if !seen_point_ids.insert(point_id) {
            return Err(WorkerPayloadError::DuplicatePointId(index));
        }
        let value = fields
            .get("value")
            .cloned()
            .ok_or(WorkerPayloadError::InvalidItem(index))?;
        let quality = match fields.get("quality").and_then(Value::as_str) {
            Some("GOOD") => PointQuality::Good,
            Some("UNCERTAIN") => PointQuality::Uncertain,
            Some("BAD") => PointQuality::Bad,
            Some("COMM_LOST") => PointQuality::CommLost,
            _ => return Err(WorkerPayloadError::InvalidQuality(index)),
        };
        let sequence = fields
            .get("sequence")
            .and_then(Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or(WorkerPayloadError::InvalidSequence(index))?;
        let source_timestamp_ns = match fields.get("source_timestamp_ns") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .filter(|value| *value > 0)
                    .ok_or(WorkerPayloadError::InvalidSourceTimestamp(index))?,
            ),
        };
        let status_flags = match fields.get("status_flags") {
            None => 0,
            Some(value) => value
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .ok_or(WorkerPayloadError::InvalidStatusFlags(index))?,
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
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &[u8] = br#"{"schema_version":1,"items":[{"point_id":"ahu.supply_temp","value":21.5,"quality":"GOOD","sequence":1,"source_timestamp_ns":1700000000000000000,"status_flags":0}]}"#;

    #[test]
    fn decodes_values_and_injects_trusted_envelope_fields() {
        let values = decode_telemetry_batch(VALID, "worker:bacnet-a", 7, 100, 101).unwrap();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].0, "ahu.supply_temp");
        assert_eq!(values[0].1.quality, PointQuality::Good);
        assert_eq!(values[0].1.source_id, "worker:bacnet-a");
        assert_eq!(values[0].1.generation, 7);
        assert_eq!(values[0].1.receive_timestamp_ns, 100);
        assert_eq!(values[0].1.server_timestamp_ns, 101);
    }

    #[test]
    fn preserves_missing_source_timestamp_and_maps_quality_explicitly() {
        let payload = br#"{"schema_version":1,"items":[{"point_id":"p","value":null,"quality":"UNCERTAIN","sequence":2}]}"#;
        let values = decode_telemetry_batch(payload, "worker:mqtt-a", 2, 100, 101).unwrap();
        assert_eq!(values[0].1.source_timestamp_ns, None);
        assert_eq!(values[0].1.quality, PointQuality::Uncertain);
    }

    #[test]
    fn explicit_null_source_timestamp_is_preserved_as_unknown() {
        let payload = br#"{"schema_version":1,"items":[{"point_id":"p","value":21.5,"quality":"GOOD","sequence":3,"source_timestamp_ns":null}]}"#;
        let values = decode_telemetry_batch(payload, "worker:bacnet-a", 9, 100, 101).unwrap();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].1.source_timestamp_ns, None);
        assert_eq!(values[0].1.quality, PointQuality::Good);
    }

    #[test]
    fn unknown_quality_and_fields_fail_closed() {
        let quality = br#"{"schema_version":1,"items":[{"point_id":"p","value":1,"quality":"UNKNOWN","sequence":1}]}"#;
        assert_eq!(
            decode_telemetry_batch(quality, "w", 1, 1, 2),
            Err(WorkerPayloadError::InvalidQuality(0))
        );
        let extra = br#"{"schema_version":1,"items":[{"point_id":"p","value":1,"quality":"GOOD","sequence":1,"source_id":"spoof"}]}"#;
        assert!(matches!(
            decode_telemetry_batch(extra, "w", 1, 1, 2),
            Err(WorkerPayloadError::UnknownField(0, _))
        ));
    }

    #[test]
    fn duplicate_point_ids_in_one_batch_are_rejected_before_enqueue() {
        let duplicate = br#"{"schema_version":1,"items":[{"point_id":"p","value":1,"quality":"GOOD","sequence":1},{"point_id":"p","value":2,"quality":"GOOD","sequence":2}]}"#;
        assert_eq!(
            decode_telemetry_batch(duplicate, "worker:bacnet-a", 1, 1, 2),
            Err(WorkerPayloadError::DuplicatePointId(1))
        );
    }

    #[test]
    fn rejects_bad_schema_identity_and_timestamps() {
        let schema = br#"{"schema_version":2,"items":[]}"#;
        assert_eq!(
            decode_telemetry_batch(schema, "w", 1, 1, 2),
            Err(WorkerPayloadError::UnsupportedSchema(2))
        );
        assert_eq!(
            decode_telemetry_batch(VALID, "", 1, 1, 2),
            Err(WorkerPayloadError::InvalidHostTimestamp)
        );
        assert_eq!(
            decode_telemetry_batch(VALID, "w", 0, 1, 2),
            Err(WorkerPayloadError::InvalidHostTimestamp)
        );
        assert_eq!(
            decode_telemetry_batch(VALID, "w", 1, 10, 9),
            Err(WorkerPayloadError::InvalidHostTimestamp)
        );
    }
}

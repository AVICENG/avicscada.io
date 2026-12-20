//! Versioned C Worker <-> Rust Station Runtime Data Plane frame contract.
//!
//! This module defines framing and validation only. It does not open sockets,
//! pipes, shared memory, spawn workers, or route physical commands. Host Control
//! remains a separate protocol. Version 1 carries worker hello/ready, telemetry
//! batches and delivery acknowledgements. Process heartbeat is owned by the
//! Supervisor's Worker lifecycle control stream. Physical command ownership and
//! dispatch are intentionally excluded and will be specified with Command Engine / OWN.

pub const WORKER_FRAME_MAGIC: u32 = 0x4156_574B; // "AVWK"
pub const WORKER_PROTOCOL_MAJOR: u16 = 1;
pub const WORKER_PROTOCOL_MINOR: u16 = 0;
pub const WORKER_HEADER_SIZE: usize = 108;
pub const WORKER_ID_CAPACITY: usize = 64;
pub const WORKER_MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
pub const WORKER_FLAG_MASK: u32 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum WorkerFrameKind {
    Hello = 1,
    Ready = 2,
    TelemetryBatch = 3,
    Ack = 5,
    Nack = 6,
    BacnetServerRequest = 7,
    BacnetServerResponse = 8,
    BacnetCovDeliveryRequest = 9,
    BacnetCovDeliveryResponse = 10,
}

impl TryFrom<u16> for WorkerFrameKind {
    type Error = WorkerFrameError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Hello),
            2 => Ok(Self::Ready),
            3 => Ok(Self::TelemetryBatch),
            5 => Ok(Self::Ack),
            6 => Ok(Self::Nack),
            7 => Ok(Self::BacnetServerRequest),
            8 => Ok(Self::BacnetServerResponse),
            9 => Ok(Self::BacnetCovDeliveryRequest),
            10 => Ok(Self::BacnetCovDeliveryResponse),
            _ => Err(WorkerFrameError::UnknownKind(value)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerFrameHeader {
    pub kind: WorkerFrameKind,
    pub flags: u32,
    pub payload_len: u32,
    pub worker_id: String,
    pub station_generation: u64,
    pub sequence: u64,
    pub correlation_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerFrameError {
    TruncatedHeader,
    BadMagic,
    UnsupportedMajor(u16),
    UnsupportedMinor(u16),
    InvalidHeaderSize(u16),
    UnknownKind(u16),
    UnsupportedFlags(u32),
    PayloadTooLarge(u32),
    FrameLengthMismatch { expected: usize, actual: usize },
    InvalidWorkerId,
    InvalidGeneration,
    InvalidSequence,
    InvalidMessageShape,
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("fixed frame slice"),
    )
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("fixed frame slice"),
    )
}

/// Parse and validate a complete frame. The input must contain exactly one
/// frame; stream transports must first read the fixed header and then the
/// declared payload length, under an independent I/O deadline.
pub fn validate_worker_frame(frame: &[u8]) -> Result<WorkerFrameHeader, WorkerFrameError> {
    if frame.len() < WORKER_HEADER_SIZE {
        return Err(WorkerFrameError::TruncatedHeader);
    }
    if read_u32(frame, 0) != WORKER_FRAME_MAGIC {
        return Err(WorkerFrameError::BadMagic);
    }
    let major = read_u16(frame, 4);
    if major != WORKER_PROTOCOL_MAJOR {
        return Err(WorkerFrameError::UnsupportedMajor(major));
    }
    let minor = read_u16(frame, 6);
    if minor > WORKER_PROTOCOL_MINOR {
        return Err(WorkerFrameError::UnsupportedMinor(minor));
    }
    let header_size = read_u16(frame, 8);
    if usize::from(header_size) != WORKER_HEADER_SIZE {
        return Err(WorkerFrameError::InvalidHeaderSize(header_size));
    }
    let kind = WorkerFrameKind::try_from(read_u16(frame, 10))?;
    let flags = read_u32(frame, 12);
    if flags & !WORKER_FLAG_MASK != 0 {
        return Err(WorkerFrameError::UnsupportedFlags(flags));
    }
    let payload_len = read_u32(frame, 16);
    if payload_len > WORKER_MAX_PAYLOAD_BYTES as u32 {
        return Err(WorkerFrameError::PayloadTooLarge(payload_len));
    }
    let expected = WORKER_HEADER_SIZE + payload_len as usize;
    if frame.len() != expected {
        return Err(WorkerFrameError::FrameLengthMismatch {
            expected,
            actual: frame.len(),
        });
    }

    let id_bytes = &frame[20..20 + WORKER_ID_CAPACITY];
    let nul = id_bytes
        .iter()
        .position(|byte| *byte == 0)
        .ok_or(WorkerFrameError::InvalidWorkerId)?;
    if nul == 0 || id_bytes[nul..].iter().any(|byte| *byte != 0) {
        return Err(WorkerFrameError::InvalidWorkerId);
    }
    let worker_id =
        std::str::from_utf8(&id_bytes[..nul]).map_err(|_| WorkerFrameError::InvalidWorkerId)?;
    if !worker_id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
    {
        return Err(WorkerFrameError::InvalidWorkerId);
    }

    let station_generation = read_u64(frame, 84);
    let sequence = read_u64(frame, 92);
    let correlation_id = read_u64(frame, 100);

    if kind != WorkerFrameKind::Hello && station_generation == 0 {
        return Err(WorkerFrameError::InvalidGeneration);
    }
    if matches!(
        kind,
        WorkerFrameKind::TelemetryBatch
            | WorkerFrameKind::BacnetServerRequest
            | WorkerFrameKind::BacnetServerResponse
            | WorkerFrameKind::BacnetCovDeliveryRequest
            | WorkerFrameKind::BacnetCovDeliveryResponse
    ) && sequence == 0
    {
        return Err(WorkerFrameError::InvalidSequence);
    }
    if matches!(kind, WorkerFrameKind::Hello | WorkerFrameKind::Ready) && payload_len != 0 {
        return Err(WorkerFrameError::InvalidMessageShape);
    }
    if matches!(
        kind,
        WorkerFrameKind::TelemetryBatch
            | WorkerFrameKind::Ack
            | WorkerFrameKind::Nack
            | WorkerFrameKind::BacnetServerRequest
            | WorkerFrameKind::BacnetServerResponse
            | WorkerFrameKind::BacnetCovDeliveryRequest
            | WorkerFrameKind::BacnetCovDeliveryResponse
    ) && correlation_id == 0
    {
        return Err(WorkerFrameError::InvalidMessageShape);
    }

    Ok(WorkerFrameHeader {
        kind,
        flags,
        payload_len,
        worker_id: worker_id.to_owned(),
        station_generation,
        sequence,
        correlation_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(
        kind: WorkerFrameKind,
        payload: &[u8],
        generation: u64,
        sequence: u64,
        correlation: u64,
    ) -> Vec<u8> {
        let mut bytes = vec![0u8; WORKER_HEADER_SIZE + payload.len()];
        bytes[0..4].copy_from_slice(&WORKER_FRAME_MAGIC.to_be_bytes());
        bytes[4..6].copy_from_slice(&WORKER_PROTOCOL_MAJOR.to_be_bytes());
        bytes[6..8].copy_from_slice(&WORKER_PROTOCOL_MINOR.to_be_bytes());
        bytes[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
        bytes[10..12].copy_from_slice(&(kind as u16).to_be_bytes());
        bytes[16..20].copy_from_slice(&(payload.len() as u32).to_be_bytes());
        bytes[20..28].copy_from_slice(b"bacnet01");
        bytes[84..92].copy_from_slice(&generation.to_be_bytes());
        bytes[92..100].copy_from_slice(&sequence.to_be_bytes());
        bytes[100..108].copy_from_slice(&correlation.to_be_bytes());
        bytes[WORKER_HEADER_SIZE..].copy_from_slice(payload);
        bytes
    }

    #[test]
    fn accepts_valid_telemetry_frame() {
        let bytes = frame(WorkerFrameKind::TelemetryBatch, b"{}", 7, 42, 99);
        let parsed = validate_worker_frame(&bytes).unwrap();
        assert_eq!(parsed.worker_id, "bacnet01");
        assert_eq!(parsed.station_generation, 7);
        assert_eq!(parsed.sequence, 42);
        assert_eq!(parsed.payload_len, 2);
    }

    #[test]
    fn accepts_cov_delivery_request_and_response_frames() {
        let request = frame(
            WorkerFrameKind::BacnetCovDeliveryRequest,
            b"{\"action\":\"claim\"}",
            7,
            1,
            41,
        );
        let parsed_request = validate_worker_frame(&request).unwrap();
        assert_eq!(
            parsed_request.kind,
            WorkerFrameKind::BacnetCovDeliveryRequest
        );
        assert_eq!(parsed_request.sequence, 1);
        assert_eq!(parsed_request.correlation_id, 41);

        let response = frame(
            WorkerFrameKind::BacnetCovDeliveryResponse,
            b"{\"lease\":null}",
            7,
            1,
            41,
        );
        let parsed_response = validate_worker_frame(&response).unwrap();
        assert_eq!(
            parsed_response.kind,
            WorkerFrameKind::BacnetCovDeliveryResponse
        );
        assert_eq!(parsed_response.sequence, 1);
        assert_eq!(parsed_response.correlation_id, 41);
    }

    #[test]
    fn rejects_truncated_header_and_bad_magic() {
        assert_eq!(
            validate_worker_frame(&[0; 20]),
            Err(WorkerFrameError::TruncatedHeader)
        );
        let mut bytes = frame(WorkerFrameKind::TelemetryBatch, b"", 1, 1, 0);
        bytes[0] = 0;
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::BadMagic)
        );
    }

    #[test]
    fn rejects_unknown_version_kind_and_flags() {
        let mut bytes = frame(WorkerFrameKind::TelemetryBatch, b"", 1, 1, 0);
        bytes[4..6].copy_from_slice(&2u16.to_be_bytes());
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::UnsupportedMajor(2))
        );

        let mut bytes = frame(WorkerFrameKind::TelemetryBatch, b"", 1, 1, 0);
        bytes[10..12].copy_from_slice(&99u16.to_be_bytes());
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::UnknownKind(99))
        );

        let mut bytes = frame(WorkerFrameKind::TelemetryBatch, b"", 1, 1, 0);
        bytes[12..16].copy_from_slice(&1u32.to_be_bytes());
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::UnsupportedFlags(1))
        );
    }

    #[test]
    fn rejects_length_mismatch_and_oversized_payload() {
        let mut bytes = frame(WorkerFrameKind::TelemetryBatch, b"x", 1, 1, 0);
        bytes[16..20].copy_from_slice(&2u32.to_be_bytes());
        assert!(matches!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::FrameLengthMismatch { .. })
        ));

        let mut bytes = frame(WorkerFrameKind::TelemetryBatch, b"", 1, 1, 0);
        bytes[16..20].copy_from_slice(&(WORKER_MAX_PAYLOAD_BYTES as u32 + 1).to_be_bytes());
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::PayloadTooLarge(
                WORKER_MAX_PAYLOAD_BYTES as u32 + 1
            ))
        );
    }

    #[test]
    fn rejects_invalid_identity_generation_and_sequence() {
        let mut bytes = frame(WorkerFrameKind::TelemetryBatch, b"", 1, 1, 0);
        bytes[20..84].fill(b'A');
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::InvalidWorkerId)
        );

        let bytes = frame(WorkerFrameKind::TelemetryBatch, b"", 0, 1, 0);
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::InvalidGeneration)
        );

        let bytes = frame(WorkerFrameKind::TelemetryBatch, b"", 1, 0, 0);
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::InvalidSequence)
        );
    }

    #[test]
    fn accepts_bacnet_server_request_and_response_frames() {
        let request = frame(WorkerFrameKind::BacnetServerRequest, b"{}", 7, 1, 901);
        assert_eq!(
            validate_worker_frame(&request).unwrap().kind,
            WorkerFrameKind::BacnetServerRequest
        );
        let response = frame(WorkerFrameKind::BacnetServerResponse, b"{}", 7, 1, 901);
        assert_eq!(
            validate_worker_frame(&response).unwrap().kind,
            WorkerFrameKind::BacnetServerResponse
        );
    }

    #[test]
    fn accepts_shared_c_sdk_golden_vector() {
        let hex =
            include_str!("../../../native-workers/worker-data-plane-v1/tests/golden_vector.hex")
                .trim();
        assert_eq!(hex.len() % 2, 0);
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect();
        let parsed = validate_worker_frame(&bytes).unwrap();
        assert_eq!(parsed.kind, WorkerFrameKind::TelemetryBatch);
        assert_eq!(parsed.worker_id, "bacnet01");
        assert_eq!(parsed.station_generation, 7);
        assert_eq!(parsed.sequence, 42);
        assert_eq!(parsed.correlation_id, 99);
        assert_eq!(&bytes[WORKER_HEADER_SIZE..], b"{}");
    }

    #[test]
    fn rejects_reserved_heartbeat_kind_in_v1() {
        let mut bytes = frame(WorkerFrameKind::TelemetryBatch, b"{}", 1, 1, 101);
        bytes[10..12].copy_from_slice(&4u16.to_be_bytes());
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::UnknownKind(4))
        );
    }

    #[test]
    fn rejects_payload_on_empty_control_frames_and_missing_correlation() {
        let bytes = frame(WorkerFrameKind::Ready, b"x", 1, 1, 0);
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::InvalidMessageShape)
        );

        let bytes = frame(WorkerFrameKind::Ack, b"", 1, 1, 0);
        assert_eq!(
            validate_worker_frame(&bytes),
            Err(WorkerFrameError::InvalidMessageShape)
        );
    }
}

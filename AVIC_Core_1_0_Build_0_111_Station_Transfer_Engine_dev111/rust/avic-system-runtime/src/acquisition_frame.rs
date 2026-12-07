//! Bounded binary framing for the dedicated Station ↔ C Worker acquisition lane.
//!
//! This is deliberately separate from Worker Data Plane v1 telemetry frames.
//! It defines framing only: endpoint authentication, session admission, deadlines,
//! and dispatch ownership remain responsibilities of the transport/runtime layer.

use std::io::{self, Read, Write};

pub const ACQUISITION_FRAME_MAGIC: u32 = 0x4156_4151; // "AVAQ"
pub const ACQUISITION_FRAME_MAJOR: u16 = 1;
pub const ACQUISITION_FRAME_MINOR: u16 = 0;
pub const ACQUISITION_FRAME_HEADER_SIZE: usize = 36;
pub const ACQUISITION_FRAME_MAX_PAYLOAD: usize = 1024 * 1024;
pub const ACQUISITION_FRAME_FLAG_MASK: u32 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum AcquisitionFrameKind {
    ReadRequest = 1,
    DispatchAccepted = 2,
    ProtocolResponse = 3,
    ReadResult = 4,
    Nack = 5,
}

impl TryFrom<u16> for AcquisitionFrameKind {
    type Error = AcquisitionFrameError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::ReadRequest),
            2 => Ok(Self::DispatchAccepted),
            3 => Ok(Self::ProtocolResponse),
            4 => Ok(Self::ReadResult),
            5 => Ok(Self::Nack),
            other => Err(AcquisitionFrameError::UnknownKind(other)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcquisitionFrameHeader {
    pub kind: AcquisitionFrameKind,
    pub flags: u32,
    pub payload_len: u32,
    pub sequence: u64,
    pub correlation_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionFrameError {
    TruncatedHeader,
    BadMagic,
    UnsupportedMajor(u16),
    UnsupportedMinor(u16),
    InvalidHeaderSize(u16),
    UnknownKind(u16),
    UnexpectedKind { expected: AcquisitionFrameKind, actual: AcquisitionFrameKind },
    UnsupportedFlags(u32),
    PayloadTooLarge(u32),
    InvalidSequence,
    InvalidCorrelation,
    FrameLengthMismatch { expected: usize, actual: usize },
    Io(String),
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("fixed frame slice"))
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes(bytes[offset..offset + 8].try_into().expect("fixed frame slice"))
}

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_be_bytes());
}

pub fn encode_acquisition_frame(
    kind: AcquisitionFrameKind,
    sequence: u64,
    correlation_id: u64,
    payload: &[u8],
) -> Result<Vec<u8>, AcquisitionFrameError> {
    if sequence == 0 {
        return Err(AcquisitionFrameError::InvalidSequence);
    }
    if correlation_id == 0 {
        return Err(AcquisitionFrameError::InvalidCorrelation);
    }
    if payload.len() > ACQUISITION_FRAME_MAX_PAYLOAD {
        return Err(AcquisitionFrameError::PayloadTooLarge(
            u32::try_from(payload.len()).unwrap_or(u32::MAX),
        ));
    }
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| AcquisitionFrameError::PayloadTooLarge(u32::MAX))?;
    let mut frame = vec![0u8; ACQUISITION_FRAME_HEADER_SIZE + payload.len()];
    put_u32(&mut frame, 0, ACQUISITION_FRAME_MAGIC);
    put_u16(&mut frame, 4, ACQUISITION_FRAME_MAJOR);
    put_u16(&mut frame, 6, ACQUISITION_FRAME_MINOR);
    put_u16(&mut frame, 8, ACQUISITION_FRAME_HEADER_SIZE as u16);
    put_u16(&mut frame, 10, kind as u16);
    put_u32(&mut frame, 12, 0);
    put_u32(&mut frame, 16, payload_len);
    put_u64(&mut frame, 20, sequence);
    put_u64(&mut frame, 28, correlation_id);
    frame[ACQUISITION_FRAME_HEADER_SIZE..].copy_from_slice(payload);
    Ok(frame)
}

/// Validate exactly one complete frame. Stream callers must read the fixed
/// header first, validate its declared bounded length, then read that payload.
pub fn validate_acquisition_frame(
    frame: &[u8],
) -> Result<AcquisitionFrameHeader, AcquisitionFrameError> {
    if frame.len() < ACQUISITION_FRAME_HEADER_SIZE {
        return Err(AcquisitionFrameError::TruncatedHeader);
    }
    if read_u32(frame, 0) != ACQUISITION_FRAME_MAGIC {
        return Err(AcquisitionFrameError::BadMagic);
    }
    let major = read_u16(frame, 4);
    if major != ACQUISITION_FRAME_MAJOR {
        return Err(AcquisitionFrameError::UnsupportedMajor(major));
    }
    let minor = read_u16(frame, 6);
    if minor > ACQUISITION_FRAME_MINOR {
        return Err(AcquisitionFrameError::UnsupportedMinor(minor));
    }
    let header_size = read_u16(frame, 8);
    if usize::from(header_size) != ACQUISITION_FRAME_HEADER_SIZE {
        return Err(AcquisitionFrameError::InvalidHeaderSize(header_size));
    }
    let kind = AcquisitionFrameKind::try_from(read_u16(frame, 10))?;
    let flags = read_u32(frame, 12);
    if flags & !ACQUISITION_FRAME_FLAG_MASK != 0 {
        return Err(AcquisitionFrameError::UnsupportedFlags(flags));
    }
    let payload_len = read_u32(frame, 16);
    if payload_len as usize > ACQUISITION_FRAME_MAX_PAYLOAD {
        return Err(AcquisitionFrameError::PayloadTooLarge(payload_len));
    }
    let expected = ACQUISITION_FRAME_HEADER_SIZE + payload_len as usize;
    if frame.len() != expected {
        return Err(AcquisitionFrameError::FrameLengthMismatch {
            expected,
            actual: frame.len(),
        });
    }
    let sequence = read_u64(frame, 20);
    if sequence == 0 {
        return Err(AcquisitionFrameError::InvalidSequence);
    }
    let correlation_id = read_u64(frame, 28);
    if correlation_id == 0 {
        return Err(AcquisitionFrameError::InvalidCorrelation);
    }
    Ok(AcquisitionFrameHeader {
        kind,
        flags,
        payload_len,
        sequence,
        correlation_id,
    })
}

fn encode_typed_payload<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, AcquisitionFrameError> {
    serde_json::to_vec(value).map_err(|error| AcquisitionFrameError::Io(error.to_string()))
}

fn decode_typed_payload<T: serde::de::DeserializeOwned>(
    payload: &[u8],
) -> Result<T, AcquisitionFrameError> {
    serde_json::from_slice(payload).map_err(|error| AcquisitionFrameError::Io(error.to_string()))
}

pub fn encode_dispatch_receipt_frame(
    receipt: &crate::acquisition_contract::AcquisitionDispatchReceipt,
    request: &crate::acquisition_contract::AcquisitionReadRequest,
    frame_sequence: u64,
) -> Result<Vec<u8>, AcquisitionFrameError> {
    receipt.validate_for(request)
        .map_err(|error| AcquisitionFrameError::Io(format!("invalid dispatch receipt: {error:?}")))?;
    encode_acquisition_frame(
        AcquisitionFrameKind::DispatchAccepted,
        frame_sequence,
        receipt.correlation_id,
        &encode_typed_payload(receipt)?,
    )
}

pub fn decode_dispatch_receipt_frame(
    frame: &[u8],
    request: &crate::acquisition_contract::AcquisitionReadRequest,
) -> Result<crate::acquisition_contract::AcquisitionDispatchReceipt, AcquisitionFrameError> {
    let header = validate_acquisition_frame(frame)?;
    if header.kind != AcquisitionFrameKind::DispatchAccepted {
        return Err(AcquisitionFrameError::UnexpectedKind {
            expected: AcquisitionFrameKind::DispatchAccepted,
            actual: header.kind,
        });
    }
    if header.correlation_id != request.correlation_id {
        return Err(AcquisitionFrameError::InvalidCorrelation);
    }
    let receipt: crate::acquisition_contract::AcquisitionDispatchReceipt =
        decode_typed_payload(&frame[ACQUISITION_FRAME_HEADER_SIZE..])?;
    receipt.validate_for(request)
        .map_err(|error| AcquisitionFrameError::Io(format!("invalid dispatch receipt: {error:?}")))?;
    Ok(receipt)
}

pub fn encode_protocol_response_frame(
    response: &crate::acquisition_contract::AcquisitionProtocolResponse,
    request: &crate::acquisition_contract::AcquisitionReadRequest,
    frame_sequence: u64,
) -> Result<Vec<u8>, AcquisitionFrameError> {
    response.validate_for(request)
        .map_err(|error| AcquisitionFrameError::Io(format!("invalid protocol response: {error:?}")))?;
    encode_acquisition_frame(
        AcquisitionFrameKind::ProtocolResponse,
        frame_sequence,
        response.correlation_id,
        &encode_typed_payload(response)?,
    )
}

pub fn decode_protocol_response_frame(
    frame: &[u8],
    request: &crate::acquisition_contract::AcquisitionReadRequest,
) -> Result<crate::acquisition_contract::AcquisitionProtocolResponse, AcquisitionFrameError> {
    let header = validate_acquisition_frame(frame)?;
    if header.kind != AcquisitionFrameKind::ProtocolResponse {
        return Err(AcquisitionFrameError::UnexpectedKind {
            expected: AcquisitionFrameKind::ProtocolResponse,
            actual: header.kind,
        });
    }
    if header.correlation_id != request.correlation_id {
        return Err(AcquisitionFrameError::InvalidCorrelation);
    }
    let response: crate::acquisition_contract::AcquisitionProtocolResponse =
        decode_typed_payload(&frame[ACQUISITION_FRAME_HEADER_SIZE..])?;
    response.validate_for(request)
        .map_err(|error| AcquisitionFrameError::Io(format!("invalid protocol response: {error:?}")))?;
    Ok(response)
}

pub fn encode_dispatch_nack_frame(
    nack: &crate::acquisition_contract::AcquisitionDispatchNack,
    request: &crate::acquisition_contract::AcquisitionReadRequest,
    frame_sequence: u64,
) -> Result<Vec<u8>, AcquisitionFrameError> {
    nack.validate_for(request)
        .map_err(|error| AcquisitionFrameError::Io(format!("invalid dispatch NACK: {error:?}")))?;
    encode_acquisition_frame(
        AcquisitionFrameKind::Nack,
        frame_sequence,
        nack.correlation_id,
        &encode_typed_payload(nack)?,
    )
}

pub fn decode_dispatch_nack_frame(
    frame: &[u8],
    request: &crate::acquisition_contract::AcquisitionReadRequest,
) -> Result<crate::acquisition_contract::AcquisitionDispatchNack, AcquisitionFrameError> {
    let header = validate_acquisition_frame(frame)?;
    if header.kind != AcquisitionFrameKind::Nack {
        return Err(AcquisitionFrameError::UnexpectedKind {
            expected: AcquisitionFrameKind::Nack,
            actual: header.kind,
        });
    }
    // Frame sequence is per-direction transport ordering. The semantic
    // dispatch_sequence is validated from the typed NACK payload by
    // nack.validate_for(request); the two counters are intentionally distinct.
    if header.correlation_id != request.correlation_id {
        return Err(AcquisitionFrameError::InvalidCorrelation);
    }
    let nack: crate::acquisition_contract::AcquisitionDispatchNack =
        decode_typed_payload(&frame[ACQUISITION_FRAME_HEADER_SIZE..])?;
    nack.validate_for(request)
        .map_err(|error| AcquisitionFrameError::Io(format!("invalid dispatch NACK: {error:?}")))?;
    Ok(nack)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionFrameSequenceError {
    ReplayOrOutOfOrder { last_accepted: u64, received: u64 },
    CorrelationPayloadMismatch,
    StalePreview,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcquisitionFrameSequenceAcceptance {
    pub gap: Option<(u64, u64)>,
    pub duplicate: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcquisitionFrameSequenceToken {
    expected_last_sequence: u64,
    header: AcquisitionFrameHeader,
    payload_digest: [u8; 32],
    acceptance: AcquisitionFrameSequenceAcceptance,
}

impl AcquisitionFrameSequenceToken {
    /// Whether preview identified an exact retry of the most recently accepted frame.
    pub fn is_duplicate(&self) -> bool {
        self.acceptance.duplicate
    }
}

#[derive(Clone, Debug, Default)]
pub struct AcquisitionFrameSequenceGuard {
    last_sequence: u64,
    last_kind: Option<AcquisitionFrameKind>,
    last_correlation_id: Option<u64>,
    last_payload_digest: Option<[u8; 32]>,
}

impl AcquisitionFrameSequenceGuard {
    /// Preview without mutation so callers can validate and enqueue before commit.
    pub fn preview(
        &self,
        header: &AcquisitionFrameHeader,
        payload: &[u8],
    ) -> Result<AcquisitionFrameSequenceToken, AcquisitionFrameSequenceError> {
        use sha2::{Digest, Sha256};
        let digest: [u8; 32] = Sha256::digest(payload).into();
        if header.sequence == self.last_sequence && self.last_sequence != 0 {
            if self.last_kind == Some(header.kind)
                && self.last_correlation_id == Some(header.correlation_id)
                && self.last_payload_digest == Some(digest)
            {
                return Ok(AcquisitionFrameSequenceToken {
                    expected_last_sequence: self.last_sequence,
                    header: header.clone(),
                    payload_digest: digest,
                    acceptance: AcquisitionFrameSequenceAcceptance {
                        gap: None,
                        duplicate: true,
                    },
                });
            }
            return Err(AcquisitionFrameSequenceError::CorrelationPayloadMismatch);
        }
        if header.sequence <= self.last_sequence {
            return Err(AcquisitionFrameSequenceError::ReplayOrOutOfOrder {
                last_accepted: self.last_sequence,
                received: header.sequence,
            });
        }
        let expected = self.last_sequence.saturating_add(1);
        let gap = (header.sequence > expected).then_some((expected, header.sequence - 1));
        Ok(AcquisitionFrameSequenceToken {
            expected_last_sequence: self.last_sequence,
            header: header.clone(),
            payload_digest: digest,
            acceptance: AcquisitionFrameSequenceAcceptance {
                gap,
                duplicate: false,
            },
        })
    }

    /// Commit only after the receiving Runtime owner has accepted the message.
    pub fn commit(
        &mut self,
        token: AcquisitionFrameSequenceToken,
    ) -> Result<AcquisitionFrameSequenceAcceptance, AcquisitionFrameSequenceError> {
        if token.acceptance.duplicate {
            if token.expected_last_sequence != self.last_sequence
                || self.last_kind != Some(token.header.kind)
                || self.last_correlation_id != Some(token.header.correlation_id)
                || self.last_payload_digest != Some(token.payload_digest)
            {
                return Err(AcquisitionFrameSequenceError::StalePreview);
            }
            return Ok(token.acceptance);
        }
        if token.expected_last_sequence != self.last_sequence
            || token.header.sequence <= self.last_sequence
        {
            return Err(AcquisitionFrameSequenceError::StalePreview);
        }
        self.last_sequence = token.header.sequence;
        self.last_kind = Some(token.header.kind);
        self.last_correlation_id = Some(token.header.correlation_id);
        self.last_payload_digest = Some(token.payload_digest);
        Ok(token.acceptance)
    }

    pub fn last_sequence(&self) -> u64 {
        self.last_sequence
    }
}

/// Encode a typed read request into the dedicated acquisition frame.
pub fn encode_read_request_frame(
    request: &crate::acquisition_contract::AcquisitionReadRequest,
    frame_sequence: u64,
) -> Result<Vec<u8>, AcquisitionFrameError> {
    let payload = crate::acquisition_contract::encode_read_request(request)
        .map_err(|error| AcquisitionFrameError::Io(format!("invalid read request: {error:?}")))?;
    encode_acquisition_frame(
        AcquisitionFrameKind::ReadRequest,
        frame_sequence,
        request.correlation_id,
        &payload,
    )
}

/// Decode a typed read request and bind its semantic tokens to the frame header.
pub fn decode_read_request_frame(
    frame: &[u8],
) -> Result<crate::acquisition_contract::AcquisitionReadRequest, AcquisitionFrameError> {
    let header = validate_acquisition_frame(frame)?;
    if header.kind != AcquisitionFrameKind::ReadRequest {
        return Err(AcquisitionFrameError::UnexpectedKind { expected: AcquisitionFrameKind::ReadRequest, actual: header.kind });
    }
    let request = crate::acquisition_contract::decode_read_request(
        &frame[ACQUISITION_FRAME_HEADER_SIZE..],
    )
    .map_err(|error| AcquisitionFrameError::Io(format!("invalid read request: {error:?}")))?;
    if header.correlation_id != request.correlation_id
    {
        return Err(AcquisitionFrameError::InvalidCorrelation);
    }
    Ok(request)
}

/// Encode a typed read result only when it matches its original request.
pub fn encode_read_result_frame(
    result: &crate::acquisition_contract::AcquisitionReadResult,
    request: &crate::acquisition_contract::AcquisitionReadRequest,
    frame_sequence: u64,
) -> Result<Vec<u8>, AcquisitionFrameError> {
    let payload = crate::acquisition_contract::encode_read_result(result, request)
        .map_err(|error| AcquisitionFrameError::Io(format!("invalid read result: {error:?}")))?;
    encode_acquisition_frame(
        AcquisitionFrameKind::ReadResult,
        frame_sequence,
        result.correlation_id,
        &payload,
    )
}

/// Decode a result and verify frame correlation plus all Station/Worker fences.
pub fn decode_read_result_frame(
    frame: &[u8],
    request: &crate::acquisition_contract::AcquisitionReadRequest,
) -> Result<crate::acquisition_contract::AcquisitionReadResult, AcquisitionFrameError> {
    let header = validate_acquisition_frame(frame)?;
    if header.kind != AcquisitionFrameKind::ReadResult {
        return Err(AcquisitionFrameError::UnexpectedKind { expected: AcquisitionFrameKind::ReadResult, actual: header.kind });
    }
    if header.correlation_id != request.correlation_id
    {
        return Err(AcquisitionFrameError::InvalidCorrelation);
    }
    crate::acquisition_contract::decode_read_result(
        &frame[ACQUISITION_FRAME_HEADER_SIZE..],
        request,
    )
    .map_err(|error| AcquisitionFrameError::Io(format!("invalid read result: {error:?}")))
}

/// Read one bounded frame from a stream. The caller must configure a finite
/// read timeout on the stream before calling this function.
pub fn read_acquisition_frame<R: Read>(
    reader: &mut R,
) -> Result<(AcquisitionFrameHeader, Vec<u8>), AcquisitionFrameError> {
    let mut header = [0u8; ACQUISITION_FRAME_HEADER_SIZE];
    reader
        .read_exact(&mut header)
        .map_err(|error| AcquisitionFrameError::Io(error.to_string()))?;
    let payload_len = read_u32(&header, 16);
    if payload_len as usize > ACQUISITION_FRAME_MAX_PAYLOAD {
        return Err(AcquisitionFrameError::PayloadTooLarge(payload_len));
    }
    let mut frame = Vec::with_capacity(ACQUISITION_FRAME_HEADER_SIZE + payload_len as usize);
    frame.extend_from_slice(&header);
    frame.resize(ACQUISITION_FRAME_HEADER_SIZE + payload_len as usize, 0);
    reader
        .read_exact(&mut frame[ACQUISITION_FRAME_HEADER_SIZE..])
        .map_err(|error| AcquisitionFrameError::Io(error.to_string()))?;
    let parsed = validate_acquisition_frame(&frame)?;
    let payload = frame.split_off(ACQUISITION_FRAME_HEADER_SIZE);
    Ok((parsed, payload))
}

/// Write exactly one frame. The caller owns peer authentication and write timeout.
pub fn write_acquisition_frame<W: Write>(
    writer: &mut W,
    kind: AcquisitionFrameKind,
    sequence: u64,
    correlation_id: u64,
    payload: &[u8],
) -> Result<(), AcquisitionFrameError> {
    let frame = encode_acquisition_frame(kind, sequence, correlation_id, payload)?;
    writer
        .write_all(&frame)
        .map_err(|error| AcquisitionFrameError::Io(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn acquisition_frame_v1_header_matches_golden_vector() {
        let frame = encode_acquisition_frame(
            AcquisitionFrameKind::ReadRequest,
            1,
            2,
            b"",
        )
        .unwrap();
        let expected = vec![
            0x41, 0x56, 0x41, 0x51, // AVAQ
            0x00, 0x01, 0x00, 0x00, // major/minor
            0x00, 0x24, 0x00, 0x01, // header size/kind
            0x00, 0x00, 0x00, 0x00, // flags
            0x00, 0x00, 0x00, 0x00, // payload length
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, // sequence
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, // correlation
        ];
        assert_eq!(frame, expected);
    }

    #[test]
    fn frame_round_trips_and_preserves_correlation() {
        let payload = br#"{"task_id":"task-1"}"#;
        let encoded = encode_acquisition_frame(
            AcquisitionFrameKind::ReadRequest,
            7,
            19,
            payload,
        )
        .unwrap();
        let header = validate_acquisition_frame(&encoded).unwrap();
        assert_eq!(header.kind, AcquisitionFrameKind::ReadRequest);
        assert_eq!(header.sequence, 7);
        assert_eq!(header.correlation_id, 19);
        assert_eq!(&encoded[ACQUISITION_FRAME_HEADER_SIZE..], payload);

        let (read_header, read_payload) =
            read_acquisition_frame(&mut Cursor::new(encoded)).unwrap();
        assert_eq!(read_header, header);
        assert_eq!(read_payload, payload);
    }

    #[test]
    fn typed_request_frame_round_trips_and_checks_header_tokens() {
        let request = crate::acquisition_contract::tests::request();
        let encoded = encode_read_request_frame(&request, 1).unwrap();
        let decoded = decode_read_request_frame(&encoded).unwrap();
        assert_eq!(decoded, request);

        let mut stale = encoded;
        put_u64(&mut stale, 20, 2);
        assert_eq!(
            decode_read_request_frame(&stale),
            Err(AcquisitionFrameError::InvalidCorrelation)
        );
    }

    #[test]
    fn typed_result_frame_checks_request_fencing_and_round_trips() {
        let request = crate::acquisition_contract::tests::request();
        let result = crate::acquisition_contract::tests::success_result(&request);
        let encoded = encode_read_result_frame(&result, &request, 2).unwrap();
        let decoded = decode_read_result_frame(&encoded, &request).unwrap();
        assert_eq!(decoded, result);

        let mut stale = encoded;
        put_u64(&mut stale, 28, request.correlation_id + 1);
        assert_eq!(
            decode_read_result_frame(&stale, &request),
            Err(AcquisitionFrameError::InvalidCorrelation)
        );
    }

    #[test]
    fn dispatch_acceptance_is_not_protocol_response_or_readback() {
        let request = crate::acquisition_contract::tests::request();

        let receipt = crate::acquisition_contract::tests::dispatch_receipt(&request);
        let receipt_frame = encode_dispatch_receipt_frame(&receipt, &request, 1).unwrap();
        assert_eq!(
            decode_dispatch_receipt_frame(&receipt_frame, &request).unwrap(),
            receipt
        );

        let protocol = crate::acquisition_contract::tests::protocol_response(&request);
        let protocol_frame = encode_protocol_response_frame(&protocol, &request, 2).unwrap();
        assert_eq!(
            decode_protocol_response_frame(&protocol_frame, &request).unwrap(),
            protocol
        );

        let nack = crate::acquisition_contract::tests::dispatch_nack(&request);
        let nack_frame = encode_dispatch_nack_frame(&nack, &request, 3).unwrap();
        assert_eq!(decode_dispatch_nack_frame(&nack_frame, &request).unwrap(), nack);

        let mut stale = receipt_frame;
        put_u64(&mut stale, 28, request.correlation_id + 1);
        assert!(matches!(
            decode_dispatch_receipt_frame(&stale, &request),
            Err(AcquisitionFrameError::InvalidCorrelation)
        ));
    }

    #[test]
    fn sequence_guard_allows_exact_retry_and_rejects_replay_or_payload_change() {
        let first = encode_acquisition_frame(
            AcquisitionFrameKind::DispatchAccepted,
            1,
            100,
            b"accepted",
        )
        .unwrap();
        let (header, payload) = read_acquisition_frame(&mut Cursor::new(first.clone())).unwrap();
        let mut guard = AcquisitionFrameSequenceGuard::default();
        let token = guard.preview(&header, &payload).unwrap();
        let accepted = guard.commit(token).unwrap();
        assert!(!accepted.duplicate);
        assert_eq!(guard.last_sequence(), 1);

        let (duplicate_header, duplicate_payload) =
            read_acquisition_frame(&mut Cursor::new(first)).unwrap();
        let duplicate = guard.preview(&duplicate_header, &duplicate_payload).unwrap();
        assert!(guard.commit(duplicate).unwrap().duplicate);

        let changed = encode_acquisition_frame(
            AcquisitionFrameKind::DispatchAccepted,
            1,
            100,
            b"changed",
        )
        .unwrap();
        let (changed_header, changed_payload) =
            read_acquisition_frame(&mut Cursor::new(changed)).unwrap();
        assert_eq!(
            guard.preview(&changed_header, &changed_payload),
            Err(AcquisitionFrameSequenceError::CorrelationPayloadMismatch)
        );

        let third = encode_acquisition_frame(
            AcquisitionFrameKind::ReadResult,
            3,
            101,
            b"result",
        )
        .unwrap();
        let (third_header, third_payload) =
            read_acquisition_frame(&mut Cursor::new(third)).unwrap();
        let token = guard.preview(&third_header, &third_payload).unwrap();
        assert_eq!(token.acceptance.gap, Some((2, 2)));
        guard.commit(token).unwrap();

        let second = encode_acquisition_frame(
            AcquisitionFrameKind::ProtocolResponse,
            2,
            100,
            b"late",
        )
        .unwrap();
        let (second_header, second_payload) =
            read_acquisition_frame(&mut Cursor::new(second)).unwrap();
        assert!(matches!(
            guard.preview(&second_header, &second_payload),
            Err(AcquisitionFrameSequenceError::ReplayOrOutOfOrder { .. })
        ));
    }

    #[test]
    fn frame_rejects_truncation_bad_magic_and_wrong_length() {
        assert_eq!(
            validate_acquisition_frame(&[0u8; 8]),
            Err(AcquisitionFrameError::TruncatedHeader)
        );
        let mut bad_magic =
            encode_acquisition_frame(AcquisitionFrameKind::ReadRequest, 1, 1, b"x").unwrap();
        put_u32(&mut bad_magic, 0, 0);
        assert_eq!(
            validate_acquisition_frame(&bad_magic),
            Err(AcquisitionFrameError::BadMagic)
        );
        let mut wrong_length =
            encode_acquisition_frame(AcquisitionFrameKind::ReadRequest, 1, 1, b"x").unwrap();
        wrong_length.pop();
        assert!(matches!(
            validate_acquisition_frame(&wrong_length),
            Err(AcquisitionFrameError::FrameLengthMismatch { .. })
        ));
    }

    #[test]
    fn frame_rejects_zero_tokens_and_oversized_payloads() {
        assert_eq!(
            encode_acquisition_frame(AcquisitionFrameKind::ReadRequest, 0, 1, b""),
            Err(AcquisitionFrameError::InvalidSequence)
        );
        assert_eq!(
            encode_acquisition_frame(AcquisitionFrameKind::ReadRequest, 1, 0, b""),
            Err(AcquisitionFrameError::InvalidCorrelation)
        );
        assert!(matches!(
            encode_acquisition_frame(
                AcquisitionFrameKind::ReadRequest,
                1,
                1,
                &vec![0u8; ACQUISITION_FRAME_MAX_PAYLOAD + 1]
            ),
            Err(AcquisitionFrameError::PayloadTooLarge(_))
        ));
    }

    #[test]
    fn frame_rejects_unsupported_flags_and_kind() {
        let mut unsupported =
            encode_acquisition_frame(AcquisitionFrameKind::ReadRequest, 1, 1, b"").unwrap();
        put_u32(&mut unsupported, 12, 1);
        assert_eq!(
            validate_acquisition_frame(&unsupported),
            Err(AcquisitionFrameError::UnsupportedFlags(1))
        );
        let mut unknown =
            encode_acquisition_frame(AcquisitionFrameKind::ReadRequest, 1, 1, b"").unwrap();
        put_u16(&mut unknown, 10, 99);
        assert_eq!(
            validate_acquisition_frame(&unknown),
            Err(AcquisitionFrameError::UnknownKind(99))
        );
    }

    #[test]
    fn read_rejects_declared_oversize_before_allocating_payload() {
        let mut header = [0u8; ACQUISITION_FRAME_HEADER_SIZE];
        put_u32(&mut header, 0, ACQUISITION_FRAME_MAGIC);
        put_u32(&mut header, 16, (ACQUISITION_FRAME_MAX_PAYLOAD + 1) as u32);
        assert!(matches!(
            read_acquisition_frame(&mut Cursor::new(header)),
            Err(AcquisitionFrameError::PayloadTooLarge(_))
        ));
    }
}

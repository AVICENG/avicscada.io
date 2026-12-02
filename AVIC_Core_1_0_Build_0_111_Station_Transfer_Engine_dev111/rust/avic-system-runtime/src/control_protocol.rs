//! Authenticated, bounded binary Control-to-Data envelope.
//!
//! This codec is transport-agnostic. The caller must still authenticate the OS peer,
//! obtain a session key through the protected secret handoff, and apply the decoded
//! message to ControlBindingRegistry. It never starts processes or admits telemetry.

use crate::session_auth::{SessionDirection, SessionKeyMaterial};
use std::io::{self, Read, Write};

pub const CONTROL_PROTOCOL_VERSION: u16 = 1;
pub const MAX_CONTROL_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_CONTROL_PAYLOAD_BYTES: usize = 48 * 1024;
const MAGIC: &[u8; 4] = b"AVCS";
const MAC_BYTES: usize = 32;
const ID_BYTES: usize = 16;
const DIGEST_BYTES: usize = 32;
pub const CONTROL_STREAM_LENGTH_PREFIX_BYTES: usize = 4;

/// Read one bounded length-prefixed AVCS frame from a byte-stream transport.
/// The outer length is big-endian u32 and includes the entire authenticated frame.
pub fn read_control_stream_frame<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut prefix = [0u8; CONTROL_STREAM_LENGTH_PREFIX_BYTES];
    let mut received = 0usize;
    while received < prefix.len() {
        match reader.read(&mut prefix[received..])? {
            0 if received == 0 => return Ok(None),
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated AVIC control stream length prefix",
                ))
            }
            count => received += count,
        }
    }
    let length = u32::from_be_bytes(prefix) as usize;
    if length == 0 || length > MAX_CONTROL_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "AVIC control stream frame length is outside allowed bounds",
        ));
    }
    let mut frame = vec![0u8; length];
    reader.read_exact(&mut frame).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated AVIC control stream frame body",
            )
        } else {
            error
        }
    })?;
    Ok(Some(frame))
}

/// Write one complete AVCS frame with a bounded big-endian length prefix.
pub fn write_control_stream_frame<W: Write>(writer: &mut W, frame: &[u8]) -> io::Result<()> {
    if frame.is_empty() || frame.len() > MAX_CONTROL_FRAME_BYTES || frame.len() > u32::MAX as usize
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "AVIC control stream frame length is outside allowed bounds",
        ));
    }
    writer.write_all(&(frame.len() as u32).to_be_bytes())?;
    writer.write_all(frame)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum ControlMessageType {
    PrepareBinding = 1,
    BindingPrepared = 2,
    WorkerReady = 3,
    ActivateBinding = 4,
    BindingActive = 5,
    RenewBinding = 6,
    RevokeBinding = 7,
    BindingRevoked = 8,
    ControlSnapshot = 9,
    ResyncRequired = 10,
    WorkerReadyAccepted = 11,
    LeaseRenewed = 12,
    BindingRevoking = 13,
}

impl TryFrom<u16> for ControlMessageType {
    type Error = ControlProtocolError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::PrepareBinding),
            2 => Ok(Self::BindingPrepared),
            3 => Ok(Self::WorkerReady),
            4 => Ok(Self::ActivateBinding),
            5 => Ok(Self::BindingActive),
            6 => Ok(Self::RenewBinding),
            7 => Ok(Self::RevokeBinding),
            8 => Ok(Self::BindingRevoked),
            9 => Ok(Self::ControlSnapshot),
            10 => Ok(Self::ResyncRequired),
            11 => Ok(Self::WorkerReadyAccepted),
            12 => Ok(Self::LeaseRenewed),
            13 => Ok(Self::BindingRevoking),
            _ => Err(ControlProtocolError::UnknownMessageType),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlEnvelope {
    pub message_type: ControlMessageType,
    pub message_id: [u8; ID_BYTES],
    pub correlation_id: [u8; ID_BYTES],
    pub control_revision: u64,
    pub sequence: u64,
    pub deadline_monotonic_ns: u64,
    pub station_id: String,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub artifact_id: String,
    pub generation: u64,
    pub epoch: u64,
    pub session_id: String,
    pub key_id: String,
    pub capability_digest: [u8; DIGEST_BYTES],
    pub payload: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlProtocolError {
    FrameTooLarge,
    PayloadTooLarge,
    Truncated,
    InvalidMagic,
    UnsupportedVersion,
    UnknownMessageType,
    InvalidField,
    InvalidMac,
    KeyIdMismatch,
    SessionContextMismatch,
    DeadlineExpired,
    TrailingBytes,
}

impl ControlEnvelope {
    /// Extract the session ID only as an untrusted routing hint before HMAC
    /// verification. The caller MUST pass the original frame unchanged to
    /// decode_authenticated; this function grants no authority and performs
    /// no state transition.
    pub fn peek_session_id(frame: &[u8]) -> Result<String, ControlProtocolError> {
        if frame.len() > MAX_CONTROL_FRAME_BYTES {
            return Err(ControlProtocolError::FrameTooLarge);
        }
        if frame.len() < MAC_BYTES + 4 + 2 + 2 + 2 + 4 {
            return Err(ControlProtocolError::Truncated);
        }
        let body = &frame[..frame.len() - MAC_BYTES];
        let mut cursor = 0usize;
        if take(body, &mut cursor, 4)? != MAGIC {
            return Err(ControlProtocolError::InvalidMagic);
        }
        if read_u16(body, &mut cursor)? != CONTROL_PROTOCOL_VERSION {
            return Err(ControlProtocolError::UnsupportedVersion);
        }
        let _message_type = ControlMessageType::try_from(read_u16(body, &mut cursor)?)?;
        if read_u16(body, &mut cursor)? != 0 {
            return Err(ControlProtocolError::InvalidField);
        }
        let payload_len = read_u32(body, &mut cursor)? as usize;
        if payload_len > MAX_CONTROL_PAYLOAD_BYTES {
            return Err(ControlProtocolError::PayloadTooLarge);
        }
        // Skip message_id, correlation_id, control_revision, sequence,
        // monotonic deadline, generation, epoch and capability digest.
        let _ = take(body, &mut cursor, ID_BYTES * 2 + 8 * 5 + DIGEST_BYTES)?;
        for _ in 0..4 {
            let _ = read_string(body, &mut cursor)?;
        }
        let session_id = read_string(body, &mut cursor)?;
        let _key_id = read_string(body, &mut cursor)?;
        if body.len().saturating_sub(cursor) != payload_len {
            return Err(ControlProtocolError::InvalidField);
        }
        let _ = take(body, &mut cursor, payload_len)?;
        if cursor != body.len() {
            return Err(ControlProtocolError::TrailingBytes);
        }
        Ok(session_id)
    }

    fn validate(&self) -> Result<(), ControlProtocolError> {
        if self.message_id.iter().all(|byte| *byte == 0)
            || self.correlation_id.iter().all(|byte| *byte == 0)
            || self.control_revision == 0
            || self.sequence == 0
            || self.deadline_monotonic_ns == 0
            || self.generation == 0
            || self.epoch == 0
            || self.capability_digest.iter().all(|byte| *byte == 0)
            || self.payload.len() > MAX_CONTROL_PAYLOAD_BYTES
        {
            return Err(if self.payload.len() > MAX_CONTROL_PAYLOAD_BYTES {
                ControlProtocolError::PayloadTooLarge
            } else {
                ControlProtocolError::InvalidField
            });
        }
        for value in [
            &self.station_id,
            &self.worker_id,
            &self.driver_instance_id,
            &self.artifact_id,
            &self.session_id,
            &self.key_id,
        ] {
            if value.trim().is_empty()
                || value.len() > 128
                || value.bytes().any(|byte| byte.is_ascii_control())
            {
                return Err(ControlProtocolError::InvalidField);
            }
        }
        Ok(())
    }

    fn validate_session_binding(
        &self,
        key: &SessionKeyMaterial,
    ) -> Result<(), ControlProtocolError> {
        let context = key.context();
        if self.key_id != key.key_id() {
            return Err(ControlProtocolError::KeyIdMismatch);
        }
        if self.station_id != context.station_id
            || self.worker_id != context.worker_id
            || self.driver_instance_id != context.driver_instance_id
            || self.artifact_id != context.artifact_id
            || self.generation != context.generation
            || self.epoch != context.epoch
            || self.session_id != context.session_id
            || self.control_revision != context.control_revision
            || context.protocol_version != CONTROL_PROTOCOL_VERSION
        {
            return Err(ControlProtocolError::SessionContextMismatch);
        }
        Ok(())
    }

    fn encode_without_mac(&self) -> Result<Vec<u8>, ControlProtocolError> {
        self.validate()?;
        let mut out = Vec::with_capacity(256 + self.payload.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&CONTROL_PROTOCOL_VERSION.to_be_bytes());
        out.extend_from_slice(&(self.message_type as u16).to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes()); // reserved flags; unknown flags fail closed
        out.extend_from_slice(&(self.payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.message_id);
        out.extend_from_slice(&self.correlation_id);
        out.extend_from_slice(&self.control_revision.to_be_bytes());
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(&self.deadline_monotonic_ns.to_be_bytes());
        out.extend_from_slice(&self.generation.to_be_bytes());
        out.extend_from_slice(&self.epoch.to_be_bytes());
        out.extend_from_slice(&self.capability_digest);
        for value in [
            self.station_id.as_str(),
            self.worker_id.as_str(),
            self.driver_instance_id.as_str(),
            self.artifact_id.as_str(),
            self.session_id.as_str(),
            self.key_id.as_str(),
        ] {
            let bytes = value.as_bytes();
            let length =
                u16::try_from(bytes.len()).map_err(|_| ControlProtocolError::InvalidField)?;
            out.extend_from_slice(&length.to_be_bytes());
            out.extend_from_slice(bytes);
        }
        out.extend_from_slice(&self.payload);
        if out.len() + MAC_BYTES > MAX_CONTROL_FRAME_BYTES {
            return Err(ControlProtocolError::FrameTooLarge);
        }
        Ok(out)
    }

    /// Encode the complete envelope and append a session-scoped HMAC-SHA256.
    pub fn encode_authenticated(
        &self,
        key: &SessionKeyMaterial,
        direction: SessionDirection,
    ) -> Result<Vec<u8>, ControlProtocolError> {
        self.validate_session_binding(key)?;
        let mut frame = self.encode_without_mac()?;
        let mac = key
            .authenticate_frame(direction, &frame)
            .map_err(|_| ControlProtocolError::InvalidMac)?;
        frame.extend_from_slice(&mac);
        Ok(frame)
    }

    /// Verify the MAC before trusting decoded fields, then enforce schema and deadline.
    pub fn decode_authenticated(
        frame: &[u8],
        key: &SessionKeyMaterial,
        now_monotonic_ns: u64,
        direction: SessionDirection,
    ) -> Result<Self, ControlProtocolError> {
        if frame.len() > MAX_CONTROL_FRAME_BYTES {
            return Err(ControlProtocolError::FrameTooLarge);
        }
        if frame.len() < MAC_BYTES + 4 + 2 + 2 + 2 + 4 {
            return Err(ControlProtocolError::Truncated);
        }
        let body_len = frame.len() - MAC_BYTES;
        let (body, mac_bytes) = frame.split_at(body_len);
        let received_mac: &[u8; MAC_BYTES] = mac_bytes
            .try_into()
            .map_err(|_| ControlProtocolError::Truncated)?;
        if !key
            .verify_frame_mac(direction, body, received_mac)
            .map_err(|_| ControlProtocolError::InvalidMac)?
        {
            return Err(ControlProtocolError::InvalidMac);
        }

        let mut cursor = 0usize;
        if take(body, &mut cursor, 4)? != MAGIC {
            return Err(ControlProtocolError::InvalidMagic);
        }
        let version = read_u16(body, &mut cursor)?;
        if version != CONTROL_PROTOCOL_VERSION {
            return Err(ControlProtocolError::UnsupportedVersion);
        }
        let message_type = ControlMessageType::try_from(read_u16(body, &mut cursor)?)?;
        if read_u16(body, &mut cursor)? != 0 {
            return Err(ControlProtocolError::InvalidField);
        }
        let payload_len = read_u32(body, &mut cursor)? as usize;
        if payload_len > MAX_CONTROL_PAYLOAD_BYTES {
            return Err(ControlProtocolError::PayloadTooLarge);
        }
        let message_id = take(body, &mut cursor, ID_BYTES)?
            .try_into()
            .map_err(|_| ControlProtocolError::Truncated)?;
        let correlation_id = take(body, &mut cursor, ID_BYTES)?
            .try_into()
            .map_err(|_| ControlProtocolError::Truncated)?;
        let control_revision = read_u64(body, &mut cursor)?;
        let sequence = read_u64(body, &mut cursor)?;
        let deadline_monotonic_ns = read_u64(body, &mut cursor)?;
        let generation = read_u64(body, &mut cursor)?;
        let epoch = read_u64(body, &mut cursor)?;
        let capability_digest = take(body, &mut cursor, DIGEST_BYTES)?
            .try_into()
            .map_err(|_| ControlProtocolError::Truncated)?;
        let station_id = read_string(body, &mut cursor)?;
        let worker_id = read_string(body, &mut cursor)?;
        let driver_instance_id = read_string(body, &mut cursor)?;
        let artifact_id = read_string(body, &mut cursor)?;
        let session_id = read_string(body, &mut cursor)?;
        let key_id = read_string(body, &mut cursor)?;
        if key_id != key.key_id() {
            return Err(ControlProtocolError::KeyIdMismatch);
        }
        let payload = take(body, &mut cursor, payload_len)?.to_vec();
        if cursor != body.len() {
            return Err(ControlProtocolError::TrailingBytes);
        }

        let envelope = Self {
            message_type,
            message_id,
            correlation_id,
            control_revision,
            sequence,
            deadline_monotonic_ns,
            station_id,
            worker_id,
            driver_instance_id,
            artifact_id,
            generation,
            epoch,
            session_id,
            key_id,
            capability_digest,
            payload,
        };
        envelope.validate()?;
        envelope.validate_session_binding(key)?;
        if now_monotonic_ns >= envelope.deadline_monotonic_ns {
            return Err(ControlProtocolError::DeadlineExpired);
        }
        Ok(envelope)
    }
}

fn take<'a>(
    input: &'a [u8],
    cursor: &mut usize,
    length: usize,
) -> Result<&'a [u8], ControlProtocolError> {
    let end = cursor
        .checked_add(length)
        .ok_or(ControlProtocolError::Truncated)?;
    let value = input
        .get(*cursor..end)
        .ok_or(ControlProtocolError::Truncated)?;
    *cursor = end;
    Ok(value)
}

fn read_u16(input: &[u8], cursor: &mut usize) -> Result<u16, ControlProtocolError> {
    Ok(u16::from_be_bytes(
        take(input, cursor, 2)?
            .try_into()
            .map_err(|_| ControlProtocolError::Truncated)?,
    ))
}

fn read_u32(input: &[u8], cursor: &mut usize) -> Result<u32, ControlProtocolError> {
    Ok(u32::from_be_bytes(
        take(input, cursor, 4)?
            .try_into()
            .map_err(|_| ControlProtocolError::Truncated)?,
    ))
}

fn read_u64(input: &[u8], cursor: &mut usize) -> Result<u64, ControlProtocolError> {
    Ok(u64::from_be_bytes(
        take(input, cursor, 8)?
            .try_into()
            .map_err(|_| ControlProtocolError::Truncated)?,
    ))
}

fn read_string(input: &[u8], cursor: &mut usize) -> Result<String, ControlProtocolError> {
    let length = read_u16(input, cursor)? as usize;
    if length == 0 || length > 128 {
        return Err(ControlProtocolError::InvalidField);
    }
    let bytes = take(input, cursor, length)?;
    let value = std::str::from_utf8(bytes).map_err(|_| ControlProtocolError::InvalidField)?;
    if value.trim().is_empty() || value.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(ControlProtocolError::InvalidField);
    }
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_auth::{
        derive_session_key, SessionContext, SessionDirection, SessionTransport,
    };

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-a".into(),
            worker_id: "worker-a".into(),
            driver_instance_id: "bacnet-segment-a".into(),
            artifact_id: "artifact-42".into(),
            generation: 42,
            epoch: 7,
            session_id: "session-7".into(),
            control_revision: 3,
            protocol_version: 1,
        }
    }

    fn key() -> SessionKeyMaterial {
        derive_session_key(
            "key-7",
            &[0x5a; 32],
            &context(),
            &[0x11; 32],
            &[0x22; 32],
            SessionTransport::LinuxUds,
        )
        .unwrap()
    }

    fn envelope() -> ControlEnvelope {
        ControlEnvelope {
            message_type: ControlMessageType::PrepareBinding,
            message_id: [0x01; ID_BYTES],
            correlation_id: [0x02; ID_BYTES],
            control_revision: 3,
            sequence: 1,
            deadline_monotonic_ns: 10_000,
            station_id: "station-a".into(),
            worker_id: "worker-a".into(),
            driver_instance_id: "bacnet-segment-a".into(),
            artifact_id: "artifact-42".into(),
            generation: 42,
            epoch: 7,
            session_id: "session-7".into(),
            key_id: "key-7".into(),
            capability_digest: [0x03; DIGEST_BYTES],
            payload: b"binding-descriptor".to_vec(),
        }
    }

    #[test]
    fn control_stream_frame_round_trips_and_rejects_truncation_or_oversize() {
        let frame = envelope()
            .encode_authenticated(&key(), SessionDirection::SupervisorToRuntime)
            .unwrap();
        let mut stream = Vec::new();
        write_control_stream_frame(&mut stream, &frame).unwrap();
        let mut cursor = std::io::Cursor::new(stream);
        assert_eq!(
            read_control_stream_frame(&mut cursor).unwrap(),
            Some(frame.clone())
        );
        assert_eq!(read_control_stream_frame(&mut cursor).unwrap(), None);

        let mut truncated_prefix = std::io::Cursor::new(vec![0, 0]);
        assert_eq!(
            read_control_stream_frame(&mut truncated_prefix)
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        let mut truncated_body = std::io::Cursor::new(vec![0, 0, 0, 3, 1, 2]);
        assert_eq!(
            read_control_stream_frame(&mut truncated_body)
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        let mut oversized = std::io::Cursor::new(
            ((MAX_CONTROL_FRAME_BYTES as u32) + 1)
                .to_be_bytes()
                .to_vec(),
        );
        assert_eq!(
            read_control_stream_frame(&mut oversized)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn session_routing_hint_is_bounded_and_never_replaces_authentication() {
        let key = key();
        let expected = envelope();
        let frame = expected
            .encode_authenticated(&key, SessionDirection::SupervisorToRuntime)
            .unwrap();
        assert_eq!(
            ControlEnvelope::peek_session_id(&frame).unwrap(),
            expected.session_id
        );

        let mut tampered = frame.clone();
        tampered[70..78].copy_from_slice(&999u64.to_be_bytes());
        assert_eq!(
            ControlEnvelope::peek_session_id(&tampered).unwrap(),
            expected.session_id
        );
        assert_eq!(
            ControlEnvelope::decode_authenticated(
                &tampered,
                &key,
                1,
                SessionDirection::SupervisorToRuntime,
            ),
            Err(ControlProtocolError::InvalidMac)
        );

        assert_eq!(
            ControlEnvelope::peek_session_id(&vec![0; MAX_CONTROL_FRAME_BYTES + 1]),
            Err(ControlProtocolError::FrameTooLarge)
        );
    }

    #[test]
    fn authenticated_binary_envelope_round_trips() {
        let key = key();
        let expected = envelope();
        let frame = expected
            .encode_authenticated(&key, SessionDirection::SupervisorToRuntime)
            .unwrap();
        assert!(frame.len() <= MAX_CONTROL_FRAME_BYTES);
        assert_eq!(
            ControlEnvelope::decode_authenticated(
                &frame,
                &key,
                9_999,
                SessionDirection::SupervisorToRuntime,
            )
            .unwrap(),
            expected
        );
    }

    #[test]
    fn tampered_identity_or_payload_fails_mac_before_admission() {
        let key = key();
        let mut frame = envelope()
            .encode_authenticated(&key, SessionDirection::SupervisorToRuntime)
            .unwrap();
        let payload_index = frame.len() - MAC_BYTES - 1;
        frame[payload_index] ^= 0x01;
        assert_eq!(
            ControlEnvelope::decode_authenticated(
                &frame,
                &key,
                1,
                SessionDirection::SupervisorToRuntime,
            ),
            Err(ControlProtocolError::InvalidMac)
        );
    }

    #[test]
    fn envelope_identity_cannot_escape_the_session_transcript() {
        let key = key();
        let mut wrong_identity = envelope();
        wrong_identity.epoch += 1;
        assert_eq!(
            wrong_identity.encode_authenticated(&key, SessionDirection::SupervisorToRuntime),
            Err(ControlProtocolError::SessionContextMismatch)
        );

        // Simulate a sender that owns the session key but attempts to reuse it
        // for a frame whose Generation does not match the negotiated context.
        let expected = envelope();
        let mut frame = expected
            .encode_authenticated(&key, SessionDirection::SupervisorToRuntime)
            .unwrap();
        const GENERATION_OFFSET: usize = 70;
        frame[GENERATION_OFFSET..GENERATION_OFFSET + 8].copy_from_slice(&43u64.to_be_bytes());
        let body_len = frame.len() - MAC_BYTES;
        let mac = key
            .authenticate_frame(SessionDirection::SupervisorToRuntime, &frame[..body_len])
            .unwrap();
        frame[body_len..].copy_from_slice(&mac);
        assert_eq!(
            ControlEnvelope::decode_authenticated(
                &frame,
                &key,
                1,
                SessionDirection::SupervisorToRuntime,
            ),
            Err(ControlProtocolError::SessionContextMismatch)
        );
    }

    #[test]
    fn avcs_frame_mac_is_bound_to_supervisor_to_runtime_direction() {
        let key = key();
        let frame = envelope()
            .encode_authenticated(&key, SessionDirection::SupervisorToRuntime)
            .unwrap();
        assert_eq!(
            ControlEnvelope::decode_authenticated(
                &frame,
                &key,
                1,
                SessionDirection::RuntimeToSupervisor,
            ),
            Err(ControlProtocolError::InvalidMac)
        );
    }

    #[test]
    fn wrong_session_key_and_expired_deadline_are_rejected() {
        let key = key();
        let frame = envelope()
            .encode_authenticated(&key, SessionDirection::SupervisorToRuntime)
            .unwrap();
        let mut other_context = context();
        other_context.epoch += 1;
        let other_key = derive_session_key(
            "key-7",
            &[0x5a; 32],
            &other_context,
            &[0x11; 32],
            &[0x22; 32],
            SessionTransport::LinuxUds,
        )
        .unwrap();
        assert_eq!(
            ControlEnvelope::decode_authenticated(
                &frame,
                &other_key,
                1,
                SessionDirection::SupervisorToRuntime,
            ),
            Err(ControlProtocolError::InvalidMac)
        );
        assert_eq!(
            ControlEnvelope::decode_authenticated(
                &frame,
                &key,
                10_000,
                SessionDirection::SupervisorToRuntime,
            ),
            Err(ControlProtocolError::DeadlineExpired)
        );
    }

    #[test]
    fn malformed_length_unknown_type_and_oversized_frame_fail_closed() {
        let key = key();
        let mut truncated = envelope()
            .encode_authenticated(&key, SessionDirection::SupervisorToRuntime)
            .unwrap();
        truncated.truncate(12);
        assert_eq!(
            ControlEnvelope::decode_authenticated(
                &truncated,
                &key,
                1,
                SessionDirection::SupervisorToRuntime,
            ),
            Err(ControlProtocolError::Truncated)
        );
        assert_eq!(
            ControlEnvelope::decode_authenticated(
                &vec![0; MAX_CONTROL_FRAME_BYTES + 1],
                &key,
                1,
                SessionDirection::SupervisorToRuntime,
            ),
            Err(ControlProtocolError::FrameTooLarge)
        );
        let mut unknown = envelope();
        unknown.message_type = ControlMessageType::PrepareBinding;
        let mut frame = unknown
            .encode_authenticated(&key, SessionDirection::SupervisorToRuntime)
            .unwrap();
        // Message type is encoded immediately after magic and protocol version.
        frame[6..8].copy_from_slice(&u16::MAX.to_be_bytes());
        let body_len = frame.len() - MAC_BYTES;
        let mac = key
            .authenticate_frame(SessionDirection::SupervisorToRuntime, &frame[..body_len])
            .unwrap();
        frame[body_len..].copy_from_slice(&mac);
        assert_eq!(
            ControlEnvelope::decode_authenticated(
                &frame,
                &key,
                1,
                SessionDirection::SupervisorToRuntime,
            ),
            Err(ControlProtocolError::UnknownMessageType)
        );
    }
}

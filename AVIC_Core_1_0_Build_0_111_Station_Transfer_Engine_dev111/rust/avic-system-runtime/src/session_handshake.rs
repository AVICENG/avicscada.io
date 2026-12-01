//! Pre-session mutual authentication handshake for Supervisor ↔ Station Runtime.
//!
//! The handshake is separate from post-handshake ControlEnvelope frames.
//! Secret material must be supplied by a protected OS/SecretStore handoff;
//! this module never opens IPC, reads files or activates a Worker binding.

use crate::session_auth::{
    create_runtime_proof, create_supervisor_proof, derive_session_key, generate_nonce,
    verify_runtime_proof, verify_supervisor_proof, SessionAuthError, SessionContext,
    SessionKeyMaterial, SessionProof, SessionReplayGuard, SessionTransport,
};
use std::fmt;
use zeroize::Zeroize;

const MAGIC: &[u8; 4] = b"AVCH";
const VERSION: u16 = 2;
const HEADER_BYTES: usize = 12;
pub const MAX_HANDSHAKE_FRAME_BYTES: usize = 4096;
const NONCE_BYTES: usize = 32;
const PROOF_BYTES: usize = 32;
const CONFIRM_DOMAIN: &[u8] = b"AVIC/CONTROL-SESSION/V1/CONFIRM";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
enum MessageType {
    Hello = 1,
    Challenge = 2,
    Finish = 3,
    Confirm = 4,
}

impl TryFrom<u16> for MessageType {
    type Error = HandshakeError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Hello),
            2 => Ok(Self::Challenge),
            3 => Ok(Self::Finish),
            4 => Ok(Self::Confirm),
            _ => Err(HandshakeError::UnknownMessageType),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandshakeError {
    FrameTooLarge,
    Truncated,
    InvalidMagic,
    UnsupportedVersion,
    UnknownMessageType,
    WrongMessageType,
    InvalidLength,
    InvalidField,
    KeyIdMismatch,
    SessionContextMismatch,
    TranscriptMismatch,
    Replay,
    InvalidState,
    SessionAuth(SessionAuthError),
}

impl From<SessionAuthError> for HandshakeError {
    fn from(value: SessionAuthError) -> Self {
        match value {
            SessionAuthError::Replay => Self::Replay,
            other => Self::SessionAuth(other),
        }
    }
}

struct SecretBytes(Vec<u8>);

impl SecretBytes {
    fn new(mut bytes: Vec<u8>) -> Result<Self, HandshakeError> {
        if bytes.len() < 32 || bytes.len() > 4096 {
            bytes.zeroize();
            return Err(HandshakeError::InvalidField);
        }
        Ok(Self(bytes))
    }

    fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SecretBytes").field(&"[REDACTED]").finish()
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandshakeHello {
    pub key_id: String,
    pub context: SessionContext,
    pub supervisor_nonce: [u8; NONCE_BYTES],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandshakeChallenge {
    pub key_id: String,
    pub runtime_nonce: [u8; NONCE_BYTES],
    pub transcript_sha256: [u8; PROOF_BYTES],
    pub runtime_proof: [u8; PROOF_BYTES],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandshakeFinish {
    pub key_id: String,
    pub transcript_sha256: [u8; PROOF_BYTES],
    pub supervisor_proof: [u8; PROOF_BYTES],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandshakeConfirm {
    pub key_id: String,
    pub transcript_sha256: [u8; PROOF_BYTES],
    pub session_mac: [u8; PROOF_BYTES],
}

fn validate_key_id(key_id: &str) -> Result<(), HandshakeError> {
    if key_id.trim().is_empty()
        || key_id.len() > 128
        || key_id.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(HandshakeError::InvalidField);
    }
    Ok(())
}

fn encode_packet(kind: MessageType, body: &[u8]) -> Result<Vec<u8>, HandshakeError> {
    let total = HEADER_BYTES
        .checked_add(body.len())
        .ok_or(HandshakeError::FrameTooLarge)?;
    if total > MAX_HANDSHAKE_FRAME_BYTES {
        return Err(HandshakeError::FrameTooLarge);
    }
    let body_len = u32::try_from(body.len()).map_err(|_| HandshakeError::FrameTooLarge)?;
    let mut frame = Vec::with_capacity(total);
    frame.extend_from_slice(MAGIC);
    frame.extend_from_slice(&VERSION.to_be_bytes());
    frame.extend_from_slice(&(kind as u16).to_be_bytes());
    frame.extend_from_slice(&body_len.to_be_bytes());
    frame.extend_from_slice(body);
    Ok(frame)
}

fn decode_packet(frame: &[u8], expected: MessageType) -> Result<&[u8], HandshakeError> {
    if frame.len() > MAX_HANDSHAKE_FRAME_BYTES {
        return Err(HandshakeError::FrameTooLarge);
    }
    if frame.len() < HEADER_BYTES {
        return Err(HandshakeError::Truncated);
    }
    if &frame[..4] != MAGIC {
        return Err(HandshakeError::InvalidMagic);
    }
    let version = u16::from_be_bytes([frame[4], frame[5]]);
    if version != VERSION {
        return Err(HandshakeError::UnsupportedVersion);
    }
    let kind = MessageType::try_from(u16::from_be_bytes([frame[6], frame[7]]))?;
    if kind != expected {
        return Err(HandshakeError::WrongMessageType);
    }
    let body_len = u32::from_be_bytes(frame[8..12].try_into().unwrap()) as usize;
    if frame.len() != HEADER_BYTES + body_len {
        return Err(HandshakeError::InvalidLength);
    }
    Ok(&frame[HEADER_BYTES..])
}

fn put_string(out: &mut Vec<u8>, value: &str) -> Result<(), HandshakeError> {
    if value.trim().is_empty()
        || value.len() > 128
        || value.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(HandshakeError::InvalidField);
    }
    let length = u16::try_from(value.len()).map_err(|_| HandshakeError::InvalidField)?;
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(value.as_bytes());
    Ok(())
}

fn take<'a>(
    input: &'a [u8],
    cursor: &mut usize,
    length: usize,
) -> Result<&'a [u8], HandshakeError> {
    let end = cursor
        .checked_add(length)
        .ok_or(HandshakeError::Truncated)?;
    let value = input.get(*cursor..end).ok_or(HandshakeError::Truncated)?;
    *cursor = end;
    Ok(value)
}

fn read_u16(input: &[u8], cursor: &mut usize) -> Result<u16, HandshakeError> {
    Ok(u16::from_be_bytes(
        take(input, cursor, 2)?
            .try_into()
            .map_err(|_| HandshakeError::Truncated)?,
    ))
}

fn read_u64(input: &[u8], cursor: &mut usize) -> Result<u64, HandshakeError> {
    Ok(u64::from_be_bytes(
        take(input, cursor, 8)?
            .try_into()
            .map_err(|_| HandshakeError::Truncated)?,
    ))
}

fn read_string(input: &[u8], cursor: &mut usize) -> Result<String, HandshakeError> {
    let length = read_u16(input, cursor)? as usize;
    if length == 0 || length > 128 {
        return Err(HandshakeError::InvalidField);
    }
    let bytes = take(input, cursor, length)?;
    let value = std::str::from_utf8(bytes).map_err(|_| HandshakeError::InvalidField)?;
    if value.trim().is_empty() || value.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(HandshakeError::InvalidField);
    }
    Ok(value.to_owned())
}

fn encode_context(out: &mut Vec<u8>, context: &SessionContext) -> Result<(), HandshakeError> {
    context.validate()?;
    put_string(out, &context.station_id)?;
    put_string(out, &context.worker_id)?;
    put_string(out, &context.driver_instance_id)?;
    put_string(out, &context.artifact_id)?;
    out.extend_from_slice(&context.generation.to_be_bytes());
    out.extend_from_slice(&context.epoch.to_be_bytes());
    put_string(out, &context.session_id)?;
    out.extend_from_slice(&context.control_revision.to_be_bytes());
    out.extend_from_slice(&context.protocol_version.to_be_bytes());
    Ok(())
}

fn decode_context(input: &[u8], cursor: &mut usize) -> Result<SessionContext, HandshakeError> {
    let context = SessionContext {
        station_id: read_string(input, cursor)?,
        worker_id: read_string(input, cursor)?,
        driver_instance_id: read_string(input, cursor)?,
        artifact_id: read_string(input, cursor)?,
        generation: read_u64(input, cursor)?,
        epoch: read_u64(input, cursor)?,
        session_id: read_string(input, cursor)?,
        control_revision: read_u64(input, cursor)?,
        protocol_version: read_u16(input, cursor)?,
    };
    context.validate()?;
    Ok(context)
}

impl HandshakeHello {
    pub fn encode(&self) -> Result<Vec<u8>, HandshakeError> {
        validate_key_id(&self.key_id)?;
        self.context.validate()?;
        if self.supervisor_nonce.iter().all(|byte| *byte == 0) {
            return Err(HandshakeError::InvalidField);
        }
        let mut body = Vec::with_capacity(512);
        put_string(&mut body, &self.key_id)?;
        encode_context(&mut body, &self.context)?;
        body.extend_from_slice(&self.supervisor_nonce);
        encode_packet(MessageType::Hello, &body)
    }

    pub fn decode(frame: &[u8]) -> Result<Self, HandshakeError> {
        let body = decode_packet(frame, MessageType::Hello)?;
        let mut cursor = 0usize;
        let key_id = read_string(body, &mut cursor)?;
        let context = decode_context(body, &mut cursor)?;
        let supervisor_nonce: [u8; NONCE_BYTES] = take(body, &mut cursor, NONCE_BYTES)?
            .try_into()
            .map_err(|_| HandshakeError::Truncated)?;
        if cursor != body.len() || supervisor_nonce.iter().all(|byte| *byte == 0) {
            return Err(HandshakeError::InvalidField);
        }
        Ok(Self {
            key_id,
            context,
            supervisor_nonce,
        })
    }
}

impl HandshakeChallenge {
    pub fn encode(&self) -> Result<Vec<u8>, HandshakeError> {
        validate_key_id(&self.key_id)?;
        if self.runtime_nonce.iter().all(|byte| *byte == 0)
            || self.transcript_sha256.iter().all(|byte| *byte == 0)
            || self.runtime_proof.iter().all(|byte| *byte == 0)
        {
            return Err(HandshakeError::InvalidField);
        }
        let mut body = Vec::with_capacity(256);
        put_string(&mut body, &self.key_id)?;
        body.extend_from_slice(&self.runtime_nonce);
        body.extend_from_slice(&self.transcript_sha256);
        body.extend_from_slice(&self.runtime_proof);
        encode_packet(MessageType::Challenge, &body)
    }

    pub fn decode(frame: &[u8]) -> Result<Self, HandshakeError> {
        let body = decode_packet(frame, MessageType::Challenge)?;
        let mut cursor = 0usize;
        let key_id = read_string(body, &mut cursor)?;
        let runtime_nonce = take(body, &mut cursor, NONCE_BYTES)?
            .try_into()
            .map_err(|_| HandshakeError::Truncated)?;
        let transcript_sha256 = take(body, &mut cursor, PROOF_BYTES)?
            .try_into()
            .map_err(|_| HandshakeError::Truncated)?;
        let runtime_proof = take(body, &mut cursor, PROOF_BYTES)?
            .try_into()
            .map_err(|_| HandshakeError::Truncated)?;
        if cursor != body.len() {
            return Err(HandshakeError::InvalidLength);
        }
        let decoded = Self {
            key_id,
            runtime_nonce,
            transcript_sha256,
            runtime_proof,
        };
        decoded.encode()?;
        Ok(decoded)
    }
}

impl HandshakeFinish {
    pub fn encode(&self) -> Result<Vec<u8>, HandshakeError> {
        validate_key_id(&self.key_id)?;
        if self.transcript_sha256.iter().all(|byte| *byte == 0)
            || self.supervisor_proof.iter().all(|byte| *byte == 0)
        {
            return Err(HandshakeError::InvalidField);
        }
        let mut body = Vec::with_capacity(192);
        put_string(&mut body, &self.key_id)?;
        body.extend_from_slice(&self.transcript_sha256);
        body.extend_from_slice(&self.supervisor_proof);
        encode_packet(MessageType::Finish, &body)
    }

    pub fn decode(frame: &[u8]) -> Result<Self, HandshakeError> {
        let body = decode_packet(frame, MessageType::Finish)?;
        let mut cursor = 0usize;
        let key_id = read_string(body, &mut cursor)?;
        let transcript_sha256 = take(body, &mut cursor, PROOF_BYTES)?
            .try_into()
            .map_err(|_| HandshakeError::Truncated)?;
        let supervisor_proof = take(body, &mut cursor, PROOF_BYTES)?
            .try_into()
            .map_err(|_| HandshakeError::Truncated)?;
        if cursor != body.len() {
            return Err(HandshakeError::InvalidLength);
        }
        let decoded = Self {
            key_id,
            transcript_sha256,
            supervisor_proof,
        };
        decoded.encode()?;
        Ok(decoded)
    }
}

impl HandshakeConfirm {
    pub fn encode(&self) -> Result<Vec<u8>, HandshakeError> {
        validate_key_id(&self.key_id)?;
        if self.transcript_sha256.iter().all(|byte| *byte == 0)
            || self.session_mac.iter().all(|byte| *byte == 0)
        {
            return Err(HandshakeError::InvalidField);
        }
        let mut body = Vec::with_capacity(192);
        put_string(&mut body, &self.key_id)?;
        body.extend_from_slice(&self.transcript_sha256);
        body.extend_from_slice(&self.session_mac);
        encode_packet(MessageType::Confirm, &body)
    }

    pub fn decode(frame: &[u8]) -> Result<Self, HandshakeError> {
        let body = decode_packet(frame, MessageType::Confirm)?;
        let mut cursor = 0usize;
        let key_id = read_string(body, &mut cursor)?;
        let transcript_sha256 = take(body, &mut cursor, PROOF_BYTES)?
            .try_into()
            .map_err(|_| HandshakeError::Truncated)?;
        let session_mac = take(body, &mut cursor, PROOF_BYTES)?
            .try_into()
            .map_err(|_| HandshakeError::Truncated)?;
        if cursor != body.len() {
            return Err(HandshakeError::InvalidLength);
        }
        let decoded = Self {
            key_id,
            transcript_sha256,
            session_mac,
        };
        decoded.encode()?;
        Ok(decoded)
    }
}

pub struct SupervisorHandshake {
    hello: HandshakeHello,
    secret: SecretBytes,
    transport: SessionTransport,
}

impl SupervisorHandshake {
    pub fn begin(
        key_id: impl Into<String>,
        secret: Vec<u8>,
        context: SessionContext,
        transport: SessionTransport,
    ) -> Result<(Self, HandshakeHello), HandshakeError> {
        Self::begin_with_nonce(key_id, secret, context, transport, generate_nonce()?)
    }

    pub fn begin_with_nonce(
        key_id: impl Into<String>,
        secret: Vec<u8>,
        context: SessionContext,
        transport: SessionTransport,
        supervisor_nonce: [u8; NONCE_BYTES],
    ) -> Result<(Self, HandshakeHello), HandshakeError> {
        let hello = HandshakeHello {
            key_id: key_id.into(),
            context,
            supervisor_nonce,
        };
        hello.encode()?;
        let state = Self {
            hello: hello.clone(),
            secret: SecretBytes::new(secret)?,
            transport,
        };
        Ok((state, hello))
    }

    pub fn accept_challenge(
        self,
        challenge: HandshakeChallenge,
        replay_guard: &mut SessionReplayGuard,
    ) -> Result<(HandshakeFinish, PendingSupervisorSession), HandshakeError> {
        if challenge.key_id != self.hello.key_id {
            return Err(HandshakeError::KeyIdMismatch);
        }
        let verified = verify_runtime_proof(
            &self.hello.key_id,
            self.secret.expose(),
            &self.hello.context,
            &self.hello.supervisor_nonce,
            &challenge.runtime_nonce,
            self.transport,
            &SessionProof {
                key_id: challenge.key_id.clone(),
                transcript_sha256: challenge.transcript_sha256,
                proof: challenge.runtime_proof,
            },
        )?;
        replay_guard
            .record(
                &self.hello.context,
                &self.hello.supervisor_nonce,
                &challenge.runtime_nonce,
                self.transport,
            )
            .map_err(HandshakeError::from)?;
        let supervisor_proof = create_supervisor_proof(
            &self.hello.key_id,
            self.secret.expose(),
            &self.hello.context,
            &self.hello.supervisor_nonce,
            &challenge.runtime_nonce,
            self.transport,
        )?;
        if supervisor_proof.transcript_sha256 != *verified.transcript_sha256() {
            return Err(HandshakeError::TranscriptMismatch);
        }
        let key = derive_session_key(
            &self.hello.key_id,
            self.secret.expose(),
            &self.hello.context,
            &self.hello.supervisor_nonce,
            &challenge.runtime_nonce,
            self.transport,
        )?;
        let finish = HandshakeFinish {
            key_id: supervisor_proof.key_id,
            transcript_sha256: supervisor_proof.transcript_sha256,
            supervisor_proof: supervisor_proof.proof,
        };
        Ok((
            finish,
            PendingSupervisorSession {
                key,
                transcript_sha256: verified.transcript_sha256().to_owned(),
            },
        ))
    }
}

#[derive(Debug)]
pub struct PendingSupervisorSession {
    key: SessionKeyMaterial,
    transcript_sha256: [u8; PROOF_BYTES],
}

impl PendingSupervisorSession {
    pub fn accept_confirm(
        self,
        confirm: HandshakeConfirm,
    ) -> Result<SessionKeyMaterial, HandshakeError> {
        if confirm.key_id != self.key.key_id() {
            return Err(HandshakeError::KeyIdMismatch);
        }
        if confirm.transcript_sha256 != self.transcript_sha256 {
            return Err(HandshakeError::TranscriptMismatch);
        }
        if !self
            .key
            .verify_frame_mac(CONFIRM_DOMAIN, &confirm.session_mac)?
        {
            return Err(HandshakeError::SessionAuth(SessionAuthError::InvalidProof));
        }
        Ok(self.key)
    }
}

pub struct RuntimeHandshake {
    hello: HandshakeHello,
    runtime_nonce: [u8; NONCE_BYTES],
    secret: SecretBytes,
    transport: SessionTransport,
}

impl RuntimeHandshake {
    pub fn accept_hello(
        hello: HandshakeHello,
        expected_context: &SessionContext,
        secret: Vec<u8>,
        transport: SessionTransport,
    ) -> Result<(Self, HandshakeChallenge), HandshakeError> {
        Self::accept_hello_with_nonce(hello, expected_context, secret, transport, generate_nonce()?)
    }

    pub fn accept_hello_with_nonce(
        hello: HandshakeHello,
        expected_context: &SessionContext,
        secret: Vec<u8>,
        transport: SessionTransport,
        runtime_nonce: [u8; NONCE_BYTES],
    ) -> Result<(Self, HandshakeChallenge), HandshakeError> {
        hello.encode()?;
        expected_context.validate()?;
        if &hello.context != expected_context {
            return Err(HandshakeError::SessionContextMismatch);
        }
        let secret = SecretBytes::new(secret)?;
        let proof = create_runtime_proof(
            &hello.key_id,
            secret.expose(),
            &hello.context,
            &hello.supervisor_nonce,
            &runtime_nonce,
            transport,
        )?;
        let challenge = HandshakeChallenge {
            key_id: proof.key_id,
            runtime_nonce,
            transcript_sha256: proof.transcript_sha256,
            runtime_proof: proof.proof,
        };
        challenge.encode()?;
        Ok((
            Self {
                hello,
                runtime_nonce,
                secret,
                transport,
            },
            challenge,
        ))
    }

    pub fn accept_finish(
        self,
        finish: HandshakeFinish,
        replay_guard: &mut SessionReplayGuard,
    ) -> Result<(HandshakeConfirm, SessionKeyMaterial), HandshakeError> {
        if finish.key_id != self.hello.key_id {
            return Err(HandshakeError::KeyIdMismatch);
        }
        let verified = verify_supervisor_proof(
            &self.hello.key_id,
            self.secret.expose(),
            &self.hello.context,
            &self.hello.supervisor_nonce,
            &self.runtime_nonce,
            self.transport,
            &SessionProof {
                key_id: finish.key_id.clone(),
                transcript_sha256: finish.transcript_sha256,
                proof: finish.supervisor_proof,
            },
        )?;
        replay_guard
            .record(
                &self.hello.context,
                &self.hello.supervisor_nonce,
                &self.runtime_nonce,
                self.transport,
            )
            .map_err(HandshakeError::from)?;
        let key = derive_session_key(
            &self.hello.key_id,
            self.secret.expose(),
            &self.hello.context,
            &self.hello.supervisor_nonce,
            &self.runtime_nonce,
            self.transport,
        )?;
        if key.context() != &self.hello.context {
            return Err(HandshakeError::TranscriptMismatch);
        }
        let confirm = HandshakeConfirm {
            key_id: key.key_id().to_owned(),
            transcript_sha256: verified.transcript_sha256().to_owned(),
            session_mac: key.authenticate_frame(CONFIRM_DOMAIN)?,
        };
        Ok((confirm, key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-a".into(),
            worker_id: "worker-bacnet-a".into(),
            driver_instance_id: "bacnet-site-a".into(),
            artifact_id: "artifact-42".into(),
            generation: 42,
            epoch: 7,
            session_id: "session-42-7".into(),
            control_revision: 3,
            protocol_version: 1,
        }
    }

    fn secret() -> Vec<u8> {
        vec![0x5a; 32]
    }

    #[test]
    fn full_mutual_handshake_round_trips_over_binary_frames() {
        let ctx = context();
        let (supervisor, hello) =
            SupervisorHandshake::begin_with_nonce("key-7", secret(), ctx, SessionTransport::LinuxUds, [0x11; NONCE_BYTES])
                .unwrap();
        let hello = HandshakeHello::decode(&hello.encode().unwrap()).unwrap();

        let (runtime, challenge) = RuntimeHandshake::accept_hello_with_nonce(
            hello,
            &context(),
            secret(),
            SessionTransport::LinuxUds,
            [0x22; NONCE_BYTES],
        )
        .unwrap();
        let challenge = HandshakeChallenge::decode(&challenge.encode().unwrap()).unwrap();

        let mut supervisor_replay = SessionReplayGuard::new(16).unwrap();
        let mut runtime_replay = SessionReplayGuard::new(16).unwrap();
        let (finish, pending) = supervisor
            .accept_challenge(challenge, &mut supervisor_replay)
            .unwrap();
        let finish = HandshakeFinish::decode(&finish.encode().unwrap()).unwrap();
        let (confirm, runtime_key) = runtime.accept_finish(finish, &mut runtime_replay).unwrap();
        let confirm = HandshakeConfirm::decode(&confirm.encode().unwrap()).unwrap();
        let supervisor_key = pending.accept_confirm(confirm).unwrap();

        let frame = b"same authenticated control message";
        let mac = supervisor_key.authenticate_frame(frame).unwrap();
        assert!(runtime_key.verify_frame_mac(frame, &mac).unwrap());
    }

    #[test]
    fn runtime_proof_cannot_be_reflected_between_transports() {
        let secret = secret();
        let ctx = context();
        let supervisor_nonce = [0x11; NONCE_BYTES];
        let runtime_nonce = [0x22; NONCE_BYTES];
        let (_, hello) = SupervisorHandshake::begin_with_nonce(
            "key-7",
            secret.clone(),
            ctx.clone(),
            SessionTransport::LinuxUds,
            supervisor_nonce,
        )
        .unwrap();
        let (runtime, challenge) = RuntimeHandshake::accept_hello_with_nonce(
            hello,
            &ctx,
            secret,
            SessionTransport::LinuxUds,
            runtime_nonce,
        )
        .unwrap();
        let mut replay = SessionReplayGuard::new(16).unwrap();
        let (finish, _) = SupervisorHandshake::begin_with_nonce(
            "key-7",
            secret(),
            ctx.clone(),
            SessionTransport::WindowsNamedPipe,
            supervisor_nonce,
        )
        .unwrap();
        let _ = finish;
        let supervisor_proof = verify_runtime_proof(
            "key-7",
            &[0x5a; 32],
            &ctx,
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::WindowsNamedPipe,
            &SessionProof {
                key_id: challenge.key_id,
                transcript_sha256: challenge.transcript_sha256,
                proof: challenge.runtime_proof,
            },
        );
        assert_eq!(supervisor_proof, Err(SessionAuthError::TranscriptMismatch));
        drop(runtime);
        drop(replay);
    }

    #[test]
    fn wrong_secret_context_and_transcript_are_rejected() {
        let (supervisor, hello) = SupervisorHandshake::begin_with_nonce(
            "key-7",
            secret(),
            context(),
            SessionTransport::LinuxUds,
            [0x11; NONCE_BYTES],
        )
        .unwrap();
        let (runtime, challenge) = RuntimeHandshake::accept_hello_with_nonce(
            hello,
            &context(),
            vec![0x6b; 32],
            SessionTransport::LinuxUds,
            [0x22; NONCE_BYTES],
        )
        .unwrap();
        let mut replay = SessionReplayGuard::new(16).unwrap();
        assert_eq!(
            supervisor
                .accept_challenge(challenge, &mut replay)
                .unwrap_err(),
            HandshakeError::SessionAuth(SessionAuthError::InvalidProof)
        );
        drop(runtime);
    }

    #[test]
    fn runtime_rejects_hello_outside_trusted_artifact_context() {
        let (_, hello) = SupervisorHandshake::begin_with_nonce(
            "key-7",
            secret(),
            context(),
            SessionTransport::LinuxUds,
            [0x11; NONCE_BYTES],
        )
        .unwrap();
        let mut expected = context();
        expected.generation += 1;
        assert!(matches!(
            RuntimeHandshake::accept_hello_with_nonce(
                hello,
                &expected,
                secret(),
                SessionTransport::LinuxUds,
                [0x22; NONCE_BYTES]
            ),
            Err(HandshakeError::SessionContextMismatch)
        ));
    }

    #[test]
    fn duplicate_handshake_transcript_is_rejected_by_replay_guard() {
        let ctx = context();
        let supervisor_nonce = [0x11; NONCE_BYTES];
        let runtime_nonce = [0x22; NONCE_BYTES];
        let mut replay = SessionReplayGuard::new(16).unwrap();
        replay
            .record(&ctx, &supervisor_nonce, &runtime_nonce, SessionTransport::LinuxUds)
            .unwrap();
        assert_eq!(
            replay.record(&ctx, &supervisor_nonce, &runtime_nonce, SessionTransport::LinuxUds),
            Err(SessionAuthError::Replay)
        );
    }

    #[test]
    fn malformed_handshake_frames_fail_closed() {
        let (_, hello) = SupervisorHandshake::begin_with_nonce(
            "key-7",
            secret(),
            context(),
            SessionTransport::LinuxUds,
            [0x11; NONCE_BYTES],
        )
        .unwrap();
        let mut frame = hello.encode().unwrap();
        frame[0] ^= 0xff;
        assert_eq!(
            HandshakeHello::decode(&frame),
            Err(HandshakeError::InvalidMagic)
        );
        assert_eq!(
            HandshakeHello::decode(&vec![0; MAX_HANDSHAKE_FRAME_BYTES + 1]),
            Err(HandshakeError::FrameTooLarge)
        );
    }
}

//! Authenticated Supervisor <-> Station Runtime control-stream admission.
//!
//! Platform endpoints must authenticate the OS peer first, then call this
//! routine before accepting any AVCS lifecycle frame. Credentials are resolved
//! by a trusted provider (SecretStore/secure OS handoff); this module contains
//! no embedded secret, filesystem lookup, or Worker process ownership.
//!
//! Each connection performs Hello -> Challenge -> Finish -> Confirm before
//! registering its session key with the single Station Runtime owner queue.
//! Only then is one authenticated AVCS control request accepted.

use crate::control_protocol::{
    read_control_stream_frame, write_control_stream_frame, ControlEnvelope,
    CONTROL_STREAM_LENGTH_PREFIX_BYTES,
};
use crate::session_auth::{SessionContext, SessionReplayGuard, VerifiedSession};
use crate::session_handshake::{
    HandshakeChallenge, HandshakeConfirm, HandshakeFinish, HandshakeHello,
    RuntimeHandshake, SupervisorHandshake, MAX_HANDSHAKE_FRAME_BYTES,
};
use crate::station_control_service::StationRuntimeControlClient;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zeroize::Zeroize;

/// Secret material and the exact expected session scope supplied by a trusted
/// platform credential provider. The key is wiped when this value is dropped.
pub struct StationControlCredential {
    pub expected_context: SessionContext,
    pub capability_digest: [u8; 32],
    secret: Vec<u8>,
}

impl StationControlCredential {
    pub fn new(
        expected_context: SessionContext,
        capability_digest: [u8; 32],
        secret: Vec<u8>,
    ) -> Self {
        Self {
            expected_context,
            capability_digest,
            secret,
        }
    }

    fn take_secret(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.secret)
    }
}

impl Drop for StationControlCredential {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.capability_digest.zeroize();
    }
}

/// Implementations must resolve only provisioned key IDs and authorize the
/// complete Station/Worker/Driver/Artifact/Generation/Epoch/Session/revision
/// tuple. Returning a caller-supplied context without policy validation is
/// not a trusted implementation.
pub trait StationControlCredentialProvider: Send + Sync {
    fn resolve(
        &self,
        key_id: &str,
        requested: &SessionContext,
    ) -> io::Result<StationControlCredential>;
}

/// Run the Supervisor side of the mutual Station Runtime handshake.
///
/// The stream must already be connected to an OS-peer-authenticated Runtime
/// endpoint and configured with an absolute read/write deadline. The replay
/// guard must be retained for the lifetime of the Supervisor owner. The
/// returned proof is released only after the Runtime Confirm MAC is verified;
/// derived session key material is zeroized when this function returns.
pub fn perform_supervisor_handshake<S: Read + Write>(
    stream: &mut S,
    key_id: &str,
    secret: Vec<u8>,
    context: SessionContext,
    replay_guard: &mut SessionReplayGuard,
) -> io::Result<VerifiedSession> {
    if key_id.trim().is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty control key id"));
    }
    let expected_context = context.clone();
    let (handshake, hello) = SupervisorHandshake::begin(key_id, secret, context)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "cannot initialize Supervisor handshake"))?;
    write_handshake_frame(stream, &hello.encode().map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, "cannot encode Supervisor Hello")
    })?)?;

    let challenge_frame = read_handshake_frame(stream)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Runtime Challenge"))?;
    let challenge = HandshakeChallenge::decode(&challenge_frame).map_err(|_| {
        io::Error::new(io::ErrorKind::PermissionDenied, "invalid Runtime Challenge")
    })?;
    let (finish, pending) = handshake.accept_challenge(challenge, replay_guard).map_err(|_| {
        io::Error::new(io::ErrorKind::PermissionDenied, "Runtime proof rejected or replayed")
    })?;
    write_handshake_frame(stream, &finish.encode().map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, "cannot encode Supervisor Finish")
    })?)?;

    let confirm_frame = read_handshake_frame(stream)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Runtime Confirm"))?;
    let confirm = HandshakeConfirm::decode(&confirm_frame).map_err(|_| {
        io::Error::new(io::ErrorKind::PermissionDenied, "invalid Runtime Confirm")
    })?;
    let (session_key, verified_session) = pending.accept_confirm(confirm).map_err(|_| {
        io::Error::new(io::ErrorKind::PermissionDenied, "Runtime Confirm MAC rejected")
    })?;
    if verified_session.context() != &expected_context || session_key.context() != &expected_context {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "handshake context mismatch"));
    }
    drop(session_key);
    Ok(verified_session)
}

/// Perform the mutual handshake and then process exactly one control frame.
/// The stream must already be OS-peer-authenticated and protected by an
/// absolute I/O deadline. ReplayGuard must be shared by all endpoint workers
/// for the lifetime of this Station Runtime process.
pub fn serve_authenticated_control_stream<S: Read + Write>(
    stream: &mut S,
    client: &StationRuntimeControlClient,
    credentials: &dyn StationControlCredentialProvider,
    replay_guard: &Arc<Mutex<SessionReplayGuard>>,
    timeout: Duration,
) -> io::Result<()> {
    if timeout.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "handshake timeout is zero",
        ));
    }

    let hello_frame = read_handshake_frame(stream)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Supervisor Hello"))?;
    let hello = HandshakeHello::decode(&hello_frame)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "invalid Supervisor Hello"))?;

    let mut credential = credentials
        .resolve(&hello.key_id, &hello.context)
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "control credential unavailable",
            )
        })?;
    if credential.expected_context != hello.context
        || credential.capability_digest.iter().all(|byte| *byte == 0)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Supervisor session scope or capability digest is not authorized",
        ));
    }

    let expected_context = credential.expected_context.clone();
    let secret = credential.take_secret();
    let (runtime_handshake, challenge) =
        RuntimeHandshake::accept_hello(hello, &expected_context, secret).map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Supervisor authentication failed",
            )
        })?;
    write_handshake_frame(
        stream,
        &challenge.encode().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "cannot encode Runtime Challenge",
            )
        })?,
    )?;

    let finish_frame = read_handshake_frame(stream)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Supervisor Finish"))?;
    let finish = HandshakeFinish::decode(&finish_frame).map_err(|_| {
        io::Error::new(io::ErrorKind::PermissionDenied, "invalid Supervisor Finish")
    })?;

    let (confirm, session_key) = {
        let mut guard = replay_guard.lock().map_err(|_| {
            io::Error::new(
                io::ErrorKind::Other,
                "Station Runtime replay guard is poisoned",
            )
        })?;
        runtime_handshake
            .accept_finish(finish, &mut guard)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Supervisor proof rejected or replayed",
                )
            })?
    };

    // Confirm is sent only after the Supervisor proof and replay check pass.
    // The server does not read a lifecycle frame until the owner queue has
    // installed the matching key and immutable context.
    write_handshake_frame(
        stream,
        &confirm.encode().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "cannot encode Runtime Confirm")
        })?,
    )?;
    let expected_context = session_key.context().clone();
    client
        .register_session_key(
            session_key,
            expected_context,
            credential.capability_digest,
            timeout,
        )
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime refused session registration",
            )
        })?;

    let Some(control_frame) = read_control_stream_frame(stream)? else {
        return Ok(());
    };
    let session_id = ControlEnvelope::peek_session_id(&control_frame)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid AVCS control frame"))?;
    if session_id != credential.expected_context.session_id {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "control frame session does not match authenticated handshake",
        ));
    }
    let (_, reply) = client.submit_frame(control_frame, timeout).map_err(|_| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Runtime rejected control frame",
        )
    })?;
    write_control_stream_frame(stream, &reply)?;
    stream.flush()
}

fn read_handshake_frame<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut prefix = [0u8; CONTROL_STREAM_LENGTH_PREFIX_BYTES];
    let mut received = 0usize;
    while received < prefix.len() {
        match reader.read(&mut prefix[received..])? {
            0 if received == 0 => return Ok(None),
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated Station Control handshake length prefix",
                ));
            }
            count => received += count,
        }
    }
    let length = u32::from_be_bytes(prefix) as usize;
    if length == 0 || length > MAX_HANDSHAKE_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "handshake frame exceeds 4096-byte limit",
        ));
    }
    let mut frame = vec![0u8; length];
    reader.read_exact(&mut frame).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated Station Control handshake body",
            )
        } else {
            error
        }
    })?;
    Ok(Some(frame))
}

fn write_handshake_frame<W: Write>(writer: &mut W, frame: &[u8]) -> io::Result<()> {
    if frame.is_empty() || frame.len() > MAX_HANDSHAKE_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "handshake frame exceeds 4096-byte limit",
        ));
    }
    write_control_stream_frame(writer, frame)?;
    writer.flush()
}

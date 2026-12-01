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
    write_control_stream_frame, ControlEnvelope, CONTROL_STREAM_LENGTH_PREFIX_BYTES,
};
use crate::session_auth::{SessionContext, SessionReplayGuard, SessionTransport};
use crate::session_handshake::{
    HandshakeFinish, HandshakeHello, RuntimeHandshake,
    MAX_HANDSHAKE_FRAME_BYTES,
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
    /// Current durable epoch reported by the trusted Supervisor owner, never
    /// copied from the untrusted Hello context.
    pub supervisor_epoch: u64,
    pub capability_digest: [u8; 32],
    secret: Vec<u8>,
}

impl StationControlCredential {
    pub fn new(
        expected_context: SessionContext,
        supervisor_epoch: u64,
        capability_digest: [u8; 32],
        secret: Vec<u8>,
    ) -> Self {
        Self { expected_context, supervisor_epoch, capability_digest, secret }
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
/// tuple. The epoch must come from the live Supervisor owner, whose value is
/// backed by SupervisorEpochLock's durable journal; never echo the requested
/// epoch. Returning a caller-supplied context without policy validation is
/// not a trusted implementation.
pub trait StationControlCredentialProvider: Send + Sync {
    fn resolve(
        &self,
        key_id: &str,
        requested: &SessionContext,
    ) -> io::Result<StationControlCredential>;
}

/// One Station-wide admission authority shared by every local control transport.
/// Construct once from the trusted credential source and pass the same Arc to
/// both UDS and Named Pipe endpoint lifecycles.
pub struct StationControlAdmission {
    credentials: Arc<dyn StationControlCredentialProvider>,
    replay_guard: Arc<Mutex<SessionReplayGuard>>,
}

impl StationControlAdmission {
    pub fn new(
        credentials: Arc<dyn StationControlCredentialProvider>,
        replay_guard: SessionReplayGuard,
    ) -> Self {
        Self {
            credentials,
            replay_guard: Arc::new(Mutex::new(replay_guard)),
        }
    }

    pub fn serve<S: Read + Write>(
        &self,
        stream: &mut S,
        client: &StationRuntimeControlClient,
        timeout: Duration,
        transport: SessionTransport,
    ) -> io::Result<()> {
        serve_authenticated_control_stream(
            stream,
            client,
            self.credentials.as_ref(),
            &self.replay_guard,
            timeout,
            transport,
        )
    }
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
    transport: SessionTransport,
) -> io::Result<()> {
    if timeout.is_zero() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "handshake timeout is zero"));
    }

    let hello_frame = read_handshake_frame(stream)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Supervisor Hello"))?;
    let hello = HandshakeHello::decode(&hello_frame)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "invalid Supervisor Hello"))?;

    let mut credential = credentials
        .resolve(&hello.key_id, &hello.context)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "control credential unavailable"))?;
    if credential.supervisor_epoch == 0
        || hello.context.epoch != credential.supervisor_epoch
        || credential.expected_context.epoch != credential.supervisor_epoch
        || credential.expected_context != hello.context
        || credential.capability_digest.iter().all(|byte| *byte == 0)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Supervisor epoch, session scope or capability digest is not authorized",
        ));
    }

    let (runtime_handshake, challenge) = RuntimeHandshake::accept_hello(
        hello,
        &credential.expected_context,
        credential.take_secret(),
        transport,
    )
    .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "Supervisor authentication failed"))?;
    write_handshake_frame(stream, &challenge.encode()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "cannot encode Runtime Challenge"))?)?;

    let finish_frame = read_handshake_frame(stream)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Supervisor Finish"))?;
    let finish = HandshakeFinish::decode(&finish_frame)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "invalid Supervisor Finish"))?;

    let (confirm, session_key) = {
        let mut guard = replay_guard.lock().map_err(|_| {
            io::Error::new(io::ErrorKind::Other, "Station Runtime replay guard is poisoned")
        })?;
        runtime_handshake
            .accept_finish(finish, &mut guard)
            .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "Supervisor proof rejected or replayed"))?
    };

    // Register the authenticated key with the single Runtime owner before
    // confirming success to the Supervisor. A failed owner-queue admission
    // must never produce a successful handshake acknowledgement.
    let expected_context = session_key.context().clone();
    client
        .register_session_key(
            session_key,
            expected_context,
            credential.capability_digest,
            timeout,
        )
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "Station Runtime refused session registration"))?;
    write_handshake_frame(stream, &confirm.encode()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "cannot encode Runtime Confirm"))?)?;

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
    let (_, reply) = client
        .submit_frame(control_frame, timeout)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "Station Runtime rejected control frame"))?;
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
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "handshake frame exceeds 4096-byte limit"));
    }
    write_control_stream_frame(writer, frame)?;
    writer.flush()
}

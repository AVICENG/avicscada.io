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
use crate::session_auth::{
    SessionContext, SessionKeyMaterial, SessionReplayGuard, VerifiedSession,
};
use crate::session_handshake::{
    HandshakeChallenge, HandshakeConfirm, HandshakeFinish, HandshakeHello, RuntimeHandshake,
    SupervisorHandshake, MAX_HANDSHAKE_FRAME_BYTES,
};
use crate::station_control_service::StationRuntimeControlClient;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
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

/// Credential record returned only by a trusted platform backend. Ephemeral
/// session keys may remain in zeroizing process memory; persistent secrets must
/// use protected OS storage. This wrapper enforces exact key and complete
/// session-scope binding before the secret reaches handshake.
pub struct StoredStationControlCredential {
    key_id: String,
    expected_context: SessionContext,
    capability_digest: [u8; 32],
    secret: Vec<u8>,
}

impl StoredStationControlCredential {
    pub fn expected_context(&self) -> &SessionContext {
        &self.expected_context
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn into_parts(mut self) -> (String, SessionContext, [u8; 32], Vec<u8>) {
        let capability_digest = std::mem::take(&mut self.capability_digest);
        (
            std::mem::take(&mut self.key_id),
            self.expected_context.clone(),
            capability_digest,
            std::mem::take(&mut self.secret),
        )
    }

    pub fn new(
        key_id: String,
        expected_context: SessionContext,
        capability_digest: [u8; 32],
        secret: Vec<u8>,
    ) -> Self {
        Self {
            key_id,
            expected_context,
            capability_digest,
            secret,
        }
    }
}

impl Drop for StoredStationControlCredential {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.capability_digest.zeroize();
    }
}

/// Platform credential-store boundary. Implementations must not accept a
/// path, secret, capability or session scope from the IPC peer; key_id is only
/// a lookup selector and the returned immutable record supplies the authorized
/// scope. Persistent OS-backed implementations must validate owner/ACL and
/// no-follow semantics before returning any bytes.
pub trait StationControlSecretStore: Send + Sync {
    fn load(&self, key_id: &str) -> io::Result<StoredStationControlCredential>;
}

/// Ephemeral in-process session credential store shared by the Supervisor
/// and Station Runtime owners. Session keys are never written to disk; each
/// record is zeroized when revoked or when the owner process exits. The host
/// must disable same-UID ptrace before launching Worker processes.
pub struct EphemeralStationControlSecretStore {
    records: Mutex<BTreeMap<String, EphemeralStationControlSecretRecord>>,
}

struct EphemeralStationControlSecretRecord {
    context: SessionContext,
    capability_digest: [u8; 32],
    secret: Vec<u8>,
}

impl Drop for EphemeralStationControlSecretRecord {
    fn drop(&mut self) {
        self.capability_digest.zeroize();
        self.secret.zeroize();
    }
}

impl Default for EphemeralStationControlSecretStore {
    fn default() -> Self {
        Self::new()
    }
}

impl EphemeralStationControlSecretStore {
    pub fn new() -> Self {
        Self {
            records: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn provision(
        &self,
        key_id: &str,
        context: SessionContext,
        mut capability_digest: [u8; 32],
        mut secret: Vec<u8>,
    ) -> io::Result<()> {
        if key_id.trim().is_empty()
            || key_id.len() > 128
            || key_id
                .bytes()
                .any(|byte| !byte.is_ascii_alphanumeric() && !matches!(byte, b'-' | b'_' | b'.'))
            || context.validate().is_err()
            || !(32..=4096).contains(&secret.len())
            || capability_digest.iter().all(|byte| *byte == 0)
        {
            capability_digest.zeroize();
            secret.zeroize();
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ephemeral credential scope or material rejected",
            ));
        }
        let mut records = self.records.lock().map_err(|_| {
            capability_digest.zeroize();
            secret.zeroize();
            io::Error::other("ephemeral credential store poisoned")
        })?;
        if records.contains_key(key_id) {
            capability_digest.zeroize();
            secret.zeroize();
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "ephemeral credential selector already provisioned",
            ));
        }
        records.insert(
            key_id.to_owned(),
            EphemeralStationControlSecretRecord {
                context,
                capability_digest,
                secret,
            },
        );
        Ok(())
    }

    pub fn revoke(&self, key_id: &str) -> io::Result<()> {
        let mut records = self
            .records
            .lock()
            .map_err(|_| io::Error::other("ephemeral credential store poisoned"))?;
        if records.remove(key_id).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "ephemeral credential selector not found",
            ));
        }
        Ok(())
    }

    pub fn record_count(&self) -> io::Result<usize> {
        self.records
            .lock()
            .map(|records| records.len())
            .map_err(|_| io::Error::other("ephemeral credential store poisoned"))
    }
}

impl StationControlSecretStore for EphemeralStationControlSecretStore {
    fn load(&self, key_id: &str) -> io::Result<StoredStationControlCredential> {
        let records = self
            .records
            .lock()
            .map_err(|_| io::Error::other("ephemeral credential store poisoned"))?;
        let record = records.get(key_id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "ephemeral credential selector not found",
            )
        })?;
        Ok(StoredStationControlCredential::new(
            key_id.to_owned(),
            record.context.clone(),
            record.capability_digest,
            record.secret.clone(),
        ))
    }
}

/// Policy-enforcing credential provider shared by the UDS and Named Pipe
/// servers. It refuses caller-selected scope expansion and returns secret
/// bytes only after exact key ID + complete SessionContext + capability checks.
pub struct PinnedStationControlCredentialProvider {
    store: Arc<dyn StationControlSecretStore>,
}

impl PinnedStationControlCredentialProvider {
    pub fn new(store: Arc<dyn StationControlSecretStore>) -> Self {
        Self { store }
    }
}

impl StationControlCredentialProvider for PinnedStationControlCredentialProvider {
    fn resolve(
        &self,
        key_id: &str,
        requested: &SessionContext,
    ) -> io::Result<StationControlCredential> {
        if key_id.trim().is_empty()
            || key_id.len() > 128
            || key_id.bytes().any(|byte| byte.is_ascii_control())
            || requested.validate().is_err()
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invalid Station Control credential selector or scope",
            ));
        }

        let mut stored = self.store.load(key_id)?;
        if stored.key_id != key_id
            || stored.expected_context != *requested
            || stored.capability_digest.iter().all(|byte| *byte == 0)
            || stored.secret.len() < 32
            || stored.secret.len() > 4096
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Control credential scope or material rejected",
            ));
        }

        let secret = std::mem::take(&mut stored.secret);
        Ok(StationControlCredential::new(
            stored.expected_context.clone(),
            stored.capability_digest,
            secret,
        ))
    }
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
    let (verified, session_key) =
        perform_supervisor_handshake_with_key(stream, key_id, secret, context, replay_guard)?;
    drop(session_key);
    Ok(verified)
}

/// Complete the same mutual handshake while retaining the derived session key
/// for the authenticated AVCS request on this connection. The caller must keep
/// the key in zeroizing memory only and must never serialize or log it.
pub fn perform_supervisor_handshake_with_key<S: Read + Write>(
    stream: &mut S,
    key_id: &str,
    secret: Vec<u8>,
    context: SessionContext,
    replay_guard: &mut SessionReplayGuard,
) -> io::Result<(VerifiedSession, SessionKeyMaterial)> {
    if key_id.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty control key id",
        ));
    }
    let expected_context = context.clone();
    let (handshake, hello) = SupervisorHandshake::begin(key_id, secret, context).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot initialize Supervisor handshake",
        )
    })?;
    write_handshake_frame(
        stream,
        &hello.encode().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "cannot encode Supervisor Hello")
        })?,
    )?;

    let challenge_frame = read_handshake_frame(stream)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Runtime Challenge"))?;
    let challenge = HandshakeChallenge::decode(&challenge_frame).map_err(|_| {
        io::Error::new(io::ErrorKind::PermissionDenied, "invalid Runtime Challenge")
    })?;
    let (finish, pending) = handshake
        .accept_challenge(challenge, replay_guard)
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Runtime proof rejected or replayed",
            )
        })?;
    write_handshake_frame(
        stream,
        &finish.encode().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "cannot encode Supervisor Finish",
            )
        })?,
    )?;

    let confirm_frame = read_handshake_frame(stream)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Runtime Confirm"))?;
    let confirm = HandshakeConfirm::decode(&confirm_frame)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "invalid Runtime Confirm"))?;
    let (session_key, verified_session) = pending.accept_confirm(confirm).map_err(|_| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Runtime Confirm MAC rejected",
        )
    })?;
    if verified_session.context() != &expected_context || session_key.context() != &expected_context
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "handshake context mismatch",
        ));
    }
    Ok((verified_session, session_key))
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
    serve_authenticated_control_stream_until(
        stream,
        client,
        credentials,
        replay_guard,
        Instant::now() + timeout,
    )
}

/// Same handshake path with a caller-owned absolute deadline. This allows
/// platform transports to include accept/queue/OS-peer authentication time in
/// the exact same budget as handshake, key registration and control admission.
pub fn serve_authenticated_control_stream_until<S: Read + Write>(
    stream: &mut S,
    client: &StationRuntimeControlClient,
    credentials: &dyn StationControlCredentialProvider,
    replay_guard: &Arc<Mutex<SessionReplayGuard>>,
    deadline: Instant,
) -> io::Result<()> {
    if deadline <= Instant::now() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Station Control deadline expired",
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
        let mut guard = replay_guard
            .lock()
            .map_err(|_| io::Error::other("Station Runtime replay guard is poisoned"))?;
        runtime_handshake
            .accept_finish(finish, &mut guard)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Supervisor proof rejected or replayed",
                )
            })?
    };

    // Install the session in the single Runtime owner before confirming it
    // to the Supervisor. If registration fails, the peer never receives a
    // successful Confirm and no control frame can be admitted.
    let expected_context = session_key.context().clone();
    let transport_session_id = expected_context.session_id.clone();
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Station Control deadline expired before session registration",
        ));
    }
    client
        .register_session_key(
            session_key,
            expected_context,
            credential.capability_digest,
            remaining,
        )
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime refused session registration",
            )
        })?;
    let request_result = (|| -> io::Result<Option<Vec<u8>>> {
        write_handshake_frame(
            stream,
            &confirm.encode().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "cannot encode Runtime Confirm")
            })?,
        )?;

        let Some(control_frame) = read_control_stream_frame(stream)? else {
            return Ok(None);
        };
        let session_id = ControlEnvelope::peek_session_id(&control_frame)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid AVCS control frame"))?;
        if session_id != transport_session_id {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "control frame session does not match authenticated handshake",
            ));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Station Control deadline expired before control admission",
            ));
        }
        let (_, reply) = client.submit_frame(control_frame, remaining).map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime rejected control frame",
            )
        })?;
        Ok(Some(reply))
    })();

    // Every UDS connection authenticates one RPC. Release only its temporary
    // MAC/replay state after the owner has processed the request; the Worker
    // binding and its lease remain untouched.
    let cleanup_timeout = deadline.saturating_duration_since(Instant::now());
    let cleanup_result = if cleanup_timeout.is_zero() {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Station Control deadline expired before session cleanup",
        ))
    } else {
        client
            .unregister_session_key(transport_session_id, cleanup_timeout)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station Runtime refused control-session cleanup",
                )
            })
    };

    match (request_result, cleanup_result) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Ok(None), Ok(())) => Ok(()),
        (Ok(Some(reply)), Ok(())) => {
            write_control_stream_frame(stream, &reply)?;
            stream.flush()
        }
    }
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

#[cfg(all(test, unix))]
mod supervisor_client_tests {
    use super::*;
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::thread;

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-handshake-test".into(),
            worker_id: "worker-handshake-test".into(),
            driver_instance_id: "driver-handshake-test".into(),
            artifact_id: "artifact-handshake-test".into(),
            generation: 19,
            epoch: 0x1_0000_0007,
            session_id: "session-handshake-test-7".into(),
            lease_id: "lease-handshake-test-7".into(),
            control_revision: 23,
            protocol_version: 1,
        }
    }

    #[test]
    fn supervisor_client_completes_mutual_handshake_over_authenticated_stream() {
        let (mut supervisor_stream, mut runtime_stream) = UnixStream::pair().unwrap();
        let runtime_context = context();
        let runtime_thread = thread::spawn(move || -> io::Result<()> {
            let hello_frame = read_handshake_frame(&mut runtime_stream)?
                .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Hello"))?;
            let hello = HandshakeHello::decode(&hello_frame)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid Hello"))?;
            let (runtime, challenge) =
                RuntimeHandshake::accept_hello(hello, &runtime_context, vec![0x5a; 32]).map_err(
                    |_| io::Error::new(io::ErrorKind::PermissionDenied, "Hello rejected"),
                )?;
            write_handshake_frame(
                &mut runtime_stream,
                &challenge
                    .encode()
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid Challenge"))?,
            )?;

            let finish_frame = read_handshake_frame(&mut runtime_stream)?
                .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Finish"))?;
            let finish = HandshakeFinish::decode(&finish_frame)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid Finish"))?;
            let mut replay =
                SessionReplayGuard::new(16).map_err(|_| io::Error::other("replay guard"))?;
            let (confirm, _runtime_key) = runtime
                .accept_finish(finish, &mut replay)
                .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "Finish rejected"))?;
            write_handshake_frame(
                &mut runtime_stream,
                &confirm
                    .encode()
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid Confirm"))?,
            )?;
            Ok(())
        });

        let mut replay = SessionReplayGuard::new(16).unwrap();
        let verified = perform_supervisor_handshake(
            &mut supervisor_stream,
            "station-control-key",
            vec![0x5a; 32],
            context(),
            &mut replay,
        )
        .unwrap();
        assert_eq!(verified.context(), &context());
        assert_eq!(verified.key_id(), "station-control-key");
        supervisor_stream.shutdown(Shutdown::Both).unwrap();
        runtime_thread.join().unwrap().unwrap();
    }

    #[test]
    fn supervisor_client_rejects_runtime_proof_tampering() {
        let (mut supervisor_stream, mut runtime_stream) = UnixStream::pair().unwrap();
        let runtime_context = context();
        let runtime_thread = thread::spawn(move || -> io::Result<()> {
            let hello_frame = read_handshake_frame(&mut runtime_stream)?
                .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Hello"))?;
            let hello = HandshakeHello::decode(&hello_frame)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid Hello"))?;
            let (_runtime, mut challenge) =
                RuntimeHandshake::accept_hello(hello, &runtime_context, vec![0x5a; 32]).map_err(
                    |_| io::Error::new(io::ErrorKind::PermissionDenied, "Hello rejected"),
                )?;
            challenge.runtime_proof[0] ^= 0x80;
            write_handshake_frame(
                &mut runtime_stream,
                &challenge
                    .encode()
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid Challenge"))?,
            )?;
            Ok(())
        });

        let mut replay = SessionReplayGuard::new(16).unwrap();
        let result = perform_supervisor_handshake(
            &mut supervisor_stream,
            "station-control-key",
            vec![0x5a; 32],
            context(),
            &mut replay,
        );
        assert!(result.is_err());
        supervisor_stream.shutdown(Shutdown::Both).unwrap();
        runtime_thread.join().unwrap().unwrap();
    }

    #[test]
    fn supervisor_client_rejects_runtime_context_mismatch() {
        let (mut supervisor_stream, mut runtime_stream) = UnixStream::pair().unwrap();
        let mut wrong_context = context();
        wrong_context.epoch += 1;
        let runtime_thread = thread::spawn(move || -> io::Result<()> {
            let hello_frame = read_handshake_frame(&mut runtime_stream)?
                .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing Hello"))?;
            let hello = HandshakeHello::decode(&hello_frame)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid Hello"))?;
            RuntimeHandshake::accept_hello(hello, &wrong_context, vec![0x5a; 32])
                .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "context mismatch"))?;
            Ok(())
        });

        let mut replay = SessionReplayGuard::new(16).unwrap();
        let result = perform_supervisor_handshake(
            &mut supervisor_stream,
            "station-control-key",
            vec![0x5a; 32],
            context(),
            &mut replay,
        );
        assert!(result.is_err());
        supervisor_stream.shutdown(Shutdown::Both).unwrap();
        assert!(runtime_thread.join().unwrap().is_err());
    }
}

#[cfg(test)]
mod pinned_credential_provider_tests {
    use super::*;
    use std::sync::Mutex;

    struct MemorySecretStore {
        record: Mutex<Option<StoredStationControlCredential>>,
    }

    impl StationControlSecretStore for MemorySecretStore {
        fn load(&self, key_id: &str) -> io::Result<StoredStationControlCredential> {
            let mut record = self
                .record
                .lock()
                .map_err(|_| io::Error::other("test secret store poisoned"))?;
            let stored = record.take().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "test credential unavailable")
            })?;
            if stored.key_id != key_id {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "test credential key not found",
                ));
            }
            Ok(stored)
        }
    }

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-credential-test".into(),
            worker_id: "worker-credential-test".into(),
            driver_instance_id: "driver-credential-test".into(),
            artifact_id: "artifact-credential-test".into(),
            generation: 7,
            epoch: 11,
            session_id: "session-credential-test".into(),
            lease_id: "lease-credential-test".into(),
            control_revision: 13,
            protocol_version: 1,
        }
    }

    fn provider_for(expected_context: SessionContext) -> PinnedStationControlCredentialProvider {
        let record = StoredStationControlCredential::new(
            "station-control-key".into(),
            expected_context,
            [0xA5; 32],
            vec![0x5A; 32],
        );
        PinnedStationControlCredentialProvider::new(Arc::new(MemorySecretStore {
            record: Mutex::new(Some(record)),
        }))
    }

    #[test]
    fn provider_returns_only_exact_key_and_full_session_scope() {
        let requested = context();
        let provider = provider_for(requested.clone());
        let credential = provider.resolve("station-control-key", &requested).unwrap();
        assert_eq!(credential.expected_context, requested);
        assert_eq!(credential.capability_digest, [0xA5; 32]);
        assert_eq!(credential.secret.len(), 32);
    }

    #[test]
    fn provider_rejects_context_expansion_before_secret_is_released() {
        let provider = provider_for(context());
        let mut requested = context();
        requested.generation += 1;
        assert_eq!(
            provider
                .resolve("station-control-key", &requested)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn provider_rejects_unknown_key_id() {
        let provider = provider_for(context());
        assert_eq!(
            provider
                .resolve("attacker-selected-key", &context())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::NotFound
        );
    }
}

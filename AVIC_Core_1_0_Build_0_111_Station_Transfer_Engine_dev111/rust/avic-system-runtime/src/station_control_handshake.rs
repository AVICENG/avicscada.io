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
use crate::session_auth::{SessionContext, SessionDirection, SessionReplayGuard, SessionTransport};
use crate::session_handshake::{
    HandshakeChallenge, HandshakeConfirm, HandshakeFinish, HandshakeHello, RuntimeHandshake,
    SupervisorHandshake, MAX_HANDSHAKE_FRAME_BYTES,
};
use crate::station_control_service::StationRuntimeControlClient;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroize;

/// Supervisor-side mutual-authenticated client for the Station Runtime Control endpoint.
/// The caller supplies an already OS-authenticated, absolute-deadline transport stream;
/// this client never opens sockets or falls back to the legacy one-frame protocol.
pub struct SupervisorStationControlClient {
    key_id: String,
    secret: Vec<u8>,
    context: SessionContext,
    transport: SessionTransport,
    replay_guard: Mutex<SessionReplayGuard>,
}

impl SupervisorStationControlClient {
    pub fn new(
        key_id: String,
        secret: Vec<u8>,
        context: SessionContext,
        transport: SessionTransport,
        replay_capacity: usize,
    ) -> io::Result<Self> {
        let mut secret = secret;
        if key_id.trim().is_empty()
            || key_id.len() > 128
            || key_id.bytes().any(|byte| byte.is_ascii_control())
            || secret.len() < 32
            || secret.len() > 4096
        {
            secret.zeroize();
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Supervisor Station Control credential",
            ));
        }
        if context.validate().is_err() {
            secret.zeroize();
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Supervisor session context",
            ));
        }
        let replay_guard = match SessionReplayGuard::new(replay_capacity) {
            Ok(guard) => guard,
            Err(_) => {
                secret.zeroize();
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid Supervisor replay guard capacity",
                ));
            }
        };
        Ok(Self {
            key_id,
            secret,
            context,
            transport,
            replay_guard: Mutex::new(replay_guard),
        })
    }

    /// Complete V2 mutual authentication, send one authenticated control
    /// envelope and verify the correlated Runtime reply. The stream must have
    /// an absolute I/O deadline enforced by its platform adapter.
    pub fn execute<S: Read + Write>(
        &self,
        stream: &mut S,
        request: &ControlEnvelope,
        now_monotonic_ns: u64,
        timeout: Duration,
    ) -> io::Result<ControlEnvelope> {
        if timeout.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "control timeout is zero",
            ));
        }
        let (handshake, hello) = SupervisorHandshake::begin(
            self.key_id.clone(),
            self.secret.clone(),
            self.context.clone(),
            self.transport,
        )
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cannot initialize Supervisor handshake",
            )
        })?;
        write_handshake_frame(
            stream,
            &hello.encode().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "cannot encode Supervisor Hello")
            })?,
        )?;

        let challenge_frame = read_handshake_frame(stream)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "missing Runtime Challenge")
        })?;
        let challenge = HandshakeChallenge::decode(&challenge_frame).map_err(|_| {
            io::Error::new(io::ErrorKind::PermissionDenied, "invalid Runtime Challenge")
        })?;
        let (finish, pending) = {
            let mut replay = self
                .replay_guard
                .lock()
                .map_err(|_| io::Error::other("Supervisor replay guard is poisoned"))?;
            handshake
                .accept_challenge(challenge, &mut replay)
                .map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Runtime proof rejected or replayed",
                    )
                })?
        };
        write_handshake_frame(
            stream,
            &finish.encode().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "cannot encode Supervisor Finish",
                )
            })?,
        )?;

        let confirm_frame = read_handshake_frame(stream)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "missing Runtime Confirm")
        })?;
        let confirm = HandshakeConfirm::decode(&confirm_frame).map_err(|_| {
            io::Error::new(io::ErrorKind::PermissionDenied, "invalid Runtime Confirm")
        })?;
        let session_key = pending.accept_confirm(confirm).map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Runtime confirmation rejected",
            )
        })?;

        let request_frame = request
            .encode_authenticated(&session_key, SessionDirection::SupervisorToRuntime)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "control request does not match authenticated session",
                )
            })?;
        write_control_stream_frame(stream, &request_frame)?;
        stream.flush()?;

        let reply_frame = read_control_stream_frame(stream)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "missing Runtime control reply",
            )
        })?;
        let reply = ControlEnvelope::decode_authenticated(
            &reply_frame,
            &session_key,
            now_monotonic_ns,
            SessionDirection::RuntimeToSupervisor,
        )
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Runtime reply authentication or validation failed",
            )
        })?;
        if reply.session_id != self.context.session_id || reply.correlation_id != request.message_id
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Runtime reply correlation or session does not match request",
            ));
        }
        Ok(reply)
    }
}

impl Drop for SupervisorStationControlClient {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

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
        Self {
            expected_context,
            supervisor_epoch,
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

/// Authoritative, live view of the durable Supervisor epoch. Implementations
/// must query the Supervisor owner or a protected OS handoff on every resolve;
/// caching the value across Supervisor restarts is not permitted.
pub trait SupervisorEpochSource: Send + Sync {
    fn current_epoch(&self) -> io::Result<u64>;
}

impl<F> SupervisorEpochSource for F
where
    F: Fn() -> io::Result<u64> + Send + Sync,
{
    fn current_epoch(&self) -> io::Result<u64> {
        self()
    }
}

/// One credential provisioned by a trusted OS bootstrap channel. The context
/// template uses epoch=0 to mean "bind to the current Supervisor epoch".
/// Secret bytes are held only in memory and zeroized when the provider drops.
pub struct ProvisionedStationControlCredential {
    pub key_id: String,
    pub context_template: SessionContext,
    pub capability_digest: [u8; 32],
    secret: Vec<u8>,
}

impl ProvisionedStationControlCredential {
    pub fn new(
        key_id: String,
        mut context_template: SessionContext,
        capability_digest: [u8; 32],
        secret: Vec<u8>,
    ) -> io::Result<Self> {
        let mut secret = secret;
        let epoch_was_unbound = context_template.epoch == 0;
        context_template.epoch = 1;
        if !epoch_was_unbound
            || key_id.trim().is_empty()
            || key_id.len() > 128
            || key_id.bytes().any(|byte| byte.is_ascii_control())
            || !(32..=4096).contains(&secret.len())
            || context_template.validate().is_err()
            || capability_digest.iter().all(|byte| *byte == 0)
        {
            secret.zeroize();
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid provisioned Station Control credential",
            ));
        }
        context_template.epoch = 0;
        Ok(Self {
            key_id,
            context_template,
            capability_digest,
            secret,
        })
    }
}

impl Drop for ProvisionedStationControlCredential {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.capability_digest.zeroize();
    }
}

struct ProvisionedCredentialEntry {
    context_template: SessionContext,
    capability_digest: [u8; 32],
    secret: Vec<u8>,
}

impl Drop for ProvisionedCredentialEntry {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.capability_digest.zeroize();
    }
}

/// Concrete fail-closed credential provider for a Station Runtime. Secrets
/// arrive through trusted OS provisioning and are never loaded from an
/// application-controlled path or derived from the untrusted Hello frame.
/// The epoch source is consulted for every connection.
struct ProvisionedCredentialStore {
    station_id: String,
    artifact_id: String,
    generation: u64,
    entries: std::collections::BTreeMap<String, ProvisionedCredentialEntry>,
}

pub struct ProvisionedStationControlCredentialProvider {
    store: Mutex<ProvisionedCredentialStore>,
    epoch_source: Arc<dyn SupervisorEpochSource>,
}

const MAX_PROVISIONED_STATION_CONTROL_CREDENTIALS: usize = 1024;

fn build_provisioned_credential_store(
    provisions: Vec<ProvisionedStationControlCredential>,
) -> io::Result<ProvisionedCredentialStore> {
    if provisions.is_empty() || provisions.len() > MAX_PROVISIONED_STATION_CONTROL_CREDENTIALS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "provisioned Station Control credential count is outside 1..=1024",
        ));
    }
    let first = provisions.first().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "empty credential provision set")
    })?;
    let station_id = first.context_template.station_id.clone();
    let artifact_id = first.context_template.artifact_id.clone();
    let generation = first.context_template.generation;
    if generation == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "provisioned credential Generation must be nonzero",
        ));
    }

    let mut entries = std::collections::BTreeMap::new();
    for mut provision in provisions {
        // Provisioned templates intentionally use epoch=0 so the live
        // Supervisor epoch is bound on every resolve. Validate all other
        // SessionContext fields with a temporary nonzero epoch.
        let mut validated_context = provision.context_template.clone();
        validated_context.epoch = 1;
        if provision.key_id.trim().is_empty()
            || provision.key_id.len() > 128
            || provision.key_id.bytes().any(|byte| byte.is_ascii_control())
            || validated_context.validate().is_err()
            || provision.capability_digest.iter().all(|byte| *byte == 0)
            || provision.context_template.station_id != station_id
            || provision.context_template.artifact_id != artifact_id
            || provision.context_template.generation != generation
            || provision.context_template.epoch != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential provision set mixes Station, Artifact, Generation or bound Epoch",
            ));
        }
        let entry = ProvisionedCredentialEntry {
            context_template: provision.context_template.clone(),
            capability_digest: provision.capability_digest,
            secret: std::mem::take(&mut provision.secret),
        };
        if entries.insert(provision.key_id.clone(), entry).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "duplicate provisioned Station Control key ID",
            ));
        }
    }

    Ok(ProvisionedCredentialStore {
        station_id,
        artifact_id,
        generation,
        entries,
    })
}

impl ProvisionedStationControlCredentialProvider {
    pub fn new(
        provisions: Vec<ProvisionedStationControlCredential>,
        epoch_source: Arc<dyn SupervisorEpochSource>,
    ) -> io::Result<Self> {
        let store = build_provisioned_credential_store(provisions)?;
        Ok(Self {
            store: Mutex::new(store),
            epoch_source,
        })
    }

    /// Atomically replace the complete credential set. The new set must keep
    /// the Station/Artifact identity, advance Generation strictly, and be
    /// admitted under the currently live Supervisor Epoch. No partial key
    /// insertion/removal is observable by concurrent resolves.
    pub fn replace_all(
        &self,
        provisions: Vec<ProvisionedStationControlCredential>,
        expected_supervisor_epoch: u64,
    ) -> io::Result<()> {
        if expected_supervisor_epoch == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential replacement requires a nonzero Supervisor Epoch",
            ));
        }
        let replacement = build_provisioned_credential_store(provisions)?;
        let mut current = self.store.lock().map_err(|_| {
            io::Error::other("provisioned Station Control credential store is poisoned")
        })?;
        if replacement.station_id != current.station_id
            || replacement.artifact_id != current.artifact_id
            || replacement.generation <= current.generation
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential replacement must preserve Station/Artifact and advance Generation",
            ));
        }
        let live_epoch = self.epoch_source.current_epoch()?;
        if live_epoch == 0 || live_epoch != expected_supervisor_epoch {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential replacement Supervisor Epoch is stale or unavailable",
            ));
        }
        *current = replacement;
        Ok(())
    }
}

impl StationControlCredentialProvider for ProvisionedStationControlCredentialProvider {
    fn resolve(
        &self,
        key_id: &str,
        requested: &SessionContext,
    ) -> io::Result<StationControlCredential> {
        let entries = self.store.lock().map_err(|_| {
            io::Error::other("provisioned Station Control credential store is poisoned")
        })?;
        let epoch = self.epoch_source.current_epoch()?;
        if epoch == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Supervisor has no valid durable epoch",
            ));
        }
        let entry = entries.entries.get(key_id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Control key ID is not provisioned",
            )
        })?;
        let mut expected_context = entry.context_template.clone();
        expected_context.epoch = epoch;
        if requested.epoch != epoch || requested != &expected_context {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "requested Station Control scope does not match provisioned scope and live Supervisor epoch",
            ));
        }
        Ok(StationControlCredential::new(
            expected_context,
            epoch,
            entry.capability_digest,
            entry.secret.clone(),
        ))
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
    provisioned_credentials: Option<Arc<ProvisionedStationControlCredentialProvider>>,
    replay_guard: Arc<Mutex<SessionReplayGuard>>,
}

impl StationControlAdmission {
    pub fn new(
        credentials: Arc<dyn StationControlCredentialProvider>,
        replay_guard: SessionReplayGuard,
    ) -> Self {
        Self {
            credentials,
            provisioned_credentials: None,
            replay_guard: Arc::new(Mutex::new(replay_guard)),
        }
    }

    /// Build one shared admission authority directly from trusted startup
    /// provisions and a live Supervisor epoch source. The caller must supply
    /// provisions only after its protected OS bootstrap has authenticated.
    pub fn from_provisioned(
        provisions: Vec<ProvisionedStationControlCredential>,
        epoch_source: Arc<dyn SupervisorEpochSource>,
        replay_capacity: usize,
    ) -> io::Result<Self> {
        let credentials = Arc::new(ProvisionedStationControlCredentialProvider::new(
            provisions,
            epoch_source,
        )?);
        let replay_guard = SessionReplayGuard::new(replay_capacity).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Station Control replay capacity",
            )
        })?;
        Ok(Self {
            credentials: credentials.clone(),
            provisioned_credentials: Some(credentials),
            replay_guard: Arc::new(Mutex::new(replay_guard)),
        })
    }

    /// Atomically replace the complete provisioned credential set after a
    /// trusted bootstrap challenge has been consumed. The caller must consume
    /// the matching one-shot ticket before calling this method. Generic
    /// test/custom providers cannot be mutated through this operation.
    pub fn replace_provisioned_credentials(
        &self,
        provisions: Vec<ProvisionedStationControlCredential>,
        expected_supervisor_epoch: u64,
    ) -> io::Result<()> {
        let provider = self.provisioned_credentials.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Control Admission has no provisioned credential authority",
            )
        })?;
        provider.replace_all(provisions, expected_supervisor_epoch)
    }

    /// Consume a one-shot bootstrap ticket, then atomically replace the complete
    /// provision set. The caller must pass this only after the accepted stream
    /// has passed platform OS peer attestation and the payload decoder has
    /// zeroized its input frame. A failed apply consumes the ticket and requires
    /// a fresh challenge; it never falls back to partial credential mutation.
    pub fn apply_bootstrap_batch(
        &self,
        challenges: &crate::credential_bootstrap_challenge::BootstrapChallengeManager,
        batch: crate::credential_bootstrap_protocol::DecodedCredentialBootstrapBatch,
        now: Instant,
    ) -> io::Result<()> {
        let batch = challenges.consume(batch, now)?;
        self.replace_provisioned_credentials(batch.credentials, batch.supervisor_epoch)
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
    validate_credential_scope(&credential, &hello)?;

    // Clone the immutable context before taking the secret: the latter mutably
    // zeroizes the credential buffer and must not overlap an immutable borrow.
    let expected_context = credential.expected_context.clone();
    let secret = credential.take_secret();
    let (runtime_handshake, challenge) = RuntimeHandshake::accept_hello(
        hello,
        &expected_context,
        secret,
        transport,
    )
    .map_err(|_| {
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
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime refused session registration",
            )
        })?;
    write_handshake_frame(
        stream,
        &confirm.encode().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "cannot encode Runtime Confirm")
        })?,
    )?;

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

fn validate_credential_scope(
    credential: &StationControlCredential,
    hello: &HandshakeHello,
) -> io::Result<()> {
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(epoch: u64) -> SessionContext {
        SessionContext {
            station_id: "station-auth-test".into(),
            worker_id: "worker-auth-test".into(),
            driver_instance_id: "driver-auth-test".into(),
            artifact_id: "artifact-auth-test".into(),
            generation: 3,
            epoch,
            session_id: "session-auth-test".into(),
            control_revision: 1,
            protocol_version: 1,
        }
    }

    fn hello(epoch: u64) -> HandshakeHello {
        HandshakeHello {
            key_id: "key-auth-test".into(),
            context: context(epoch),
            supervisor_nonce: [0x11; 32],
        }
    }

    fn provisioned_context() -> SessionContext {
        let mut value = context(1);
        value.epoch = 0;
        value
    }


    #[test]
    fn provider_replace_all_is_atomic_and_advances_generation() {
        use std::sync::atomic::{AtomicU64, Ordering};

        let epoch = Arc::new(AtomicU64::new(9));
        let epoch_source = {
            let epoch = Arc::clone(&epoch);
            Arc::new(move || Ok(epoch.load(Ordering::Acquire))) as Arc<dyn SupervisorEpochSource>
        };
        let make = |generation: u64, key_id: &str, secret: u8| {
            let mut scope = provisioned_context();
            scope.generation = generation;
            ProvisionedStationControlCredential::new(
                key_id.into(),
                scope,
                [0x55; 32],
                vec![secret; 32],
            )
            .unwrap()
        };
        let provider = ProvisionedStationControlCredentialProvider::new(
            vec![make(3, "old-key", 0x31)],
            epoch_source,
        )
        .unwrap();

        provider.replace_all(vec![make(4, "new-key", 0x42)], 9).unwrap();
        let mut new = provider
            .resolve("new-key", &{
                let mut value = context(9);
                value.generation = 4;
                value
            })
            .unwrap();
        assert_eq!(new.take_secret(), vec![0x42; 32]);
        assert!(provider.resolve("old-key", &context(9)).is_err());
    }

    #[test]
    fn provider_replace_all_rejects_stale_epoch_rollback_and_mixed_scope_without_mutation() {
        use std::sync::atomic::{AtomicU64, Ordering};

        let epoch = Arc::new(AtomicU64::new(9));
        let epoch_source = {
            let epoch = Arc::clone(&epoch);
            Arc::new(move || Ok(epoch.load(Ordering::Acquire))) as Arc<dyn SupervisorEpochSource>
        };
        let make = |generation: u64, key_id: &str, station_id: &str| {
            let mut scope = provisioned_context();
            scope.generation = generation;
            scope.station_id = station_id.into();
            ProvisionedStationControlCredential::new(
                key_id.into(),
                scope,
                [0x55; 32],
                vec![0x5a; 32],
            )
            .unwrap()
        };
        let provider = ProvisionedStationControlCredentialProvider::new(
            vec![make(3, "stable-key", "station-auth-test")],
            epoch_source,
        )
        .unwrap();

        assert!(provider.replace_all(vec![make(4, "stale-key", "station-auth-test")], 8).is_err());
        assert!(provider.replace_all(vec![make(2, "rollback-key", "station-auth-test")], 9).is_err());
        assert!(provider.replace_all(vec![make(4, "foreign-key", "other-station")], 9).is_err());
        assert!(provider.resolve("stable-key", &context(9)).is_ok());
        assert!(provider.resolve("stale-key", &context(9)).is_err());
        assert!(provider.resolve("rollback-key", &context(9)).is_err());
        assert!(provider.resolve("foreign-key", &context(9)).is_err());
    }


    #[test]
    fn provider_replace_all_rejects_duplicate_or_invalid_candidate_without_partial_update() {
        let epoch_source: Arc<dyn SupervisorEpochSource> = Arc::new(|| Ok(9));
        let make = |generation: u64, key_id: &str| {
            let mut scope = provisioned_context();
            scope.generation = generation;
            ProvisionedStationControlCredential::new(
                key_id.into(),
                scope,
                [0x55; 32],
                vec![0x5a; 32],
            )
            .unwrap()
        };
        let provider = ProvisionedStationControlCredentialProvider::new(
            vec![make(3, "stable-key")],
            epoch_source,
        )
        .unwrap();
        assert!(provider
            .replace_all(
                vec![make(4, "duplicate-key"), make(4, "duplicate-key")],
                9
            )
            .is_err());
        assert!(provider.resolve("stable-key", &context(9)).is_ok());
        assert!(provider.resolve("duplicate-key", &context(9)).is_err());
    }

    #[test]
    fn provider_replace_all_fails_closed_when_epoch_source_changes() {
        use std::sync::atomic::{AtomicU64, Ordering};

        let epoch = Arc::new(AtomicU64::new(9));
        let epoch_source = {
            let epoch = Arc::clone(&epoch);
            Arc::new(move || Ok(epoch.load(Ordering::Acquire))) as Arc<dyn SupervisorEpochSource>
        };
        let make = |generation: u64, key_id: &str| {
            let mut scope = provisioned_context();
            scope.generation = generation;
            ProvisionedStationControlCredential::new(
                key_id.into(),
                scope,
                [0x55; 32],
                vec![0x5a; 32],
            )
            .unwrap()
        };
        let provider = ProvisionedStationControlCredentialProvider::new(
            vec![make(3, "stable-key")],
            epoch_source,
        )
        .unwrap();
        epoch.store(10, Ordering::Release);
        assert!(provider.replace_all(vec![make(4, "new-key")], 9).is_err());
        let mut requested = context(10);
        requested.generation = 3;
        assert!(provider.resolve("stable-key", &requested).is_ok());
        requested.generation = 4;
        assert!(provider.resolve("new-key", &requested).is_err());
    }

    #[test]
    fn provisioned_provider_binds_scope_to_live_supervisor_epoch_on_every_resolve() {
        use std::sync::atomic::{AtomicU64, Ordering};

        let epoch = Arc::new(AtomicU64::new(9));
        let epoch_source = {
            let epoch = Arc::clone(&epoch);
            Arc::new(move || Ok(epoch.load(Ordering::Acquire))) as Arc<dyn SupervisorEpochSource>
        };
        let provision = ProvisionedStationControlCredential::new(
            "key-auth-test".into(),
            provisioned_context(),
            [0x55; 32],
            vec![0x5a; 32],
        )
        .unwrap();
        let provider =
            ProvisionedStationControlCredentialProvider::new(vec![provision], epoch_source)
                .unwrap();

        let valid = provider.resolve("key-auth-test", &context(9)).unwrap();
        assert_eq!(valid.supervisor_epoch, 9);
        assert_eq!(valid.expected_context, context(9));

        epoch.store(10, Ordering::Release);
        assert_eq!(
            provider
                .resolve("key-auth-test", &context(9))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        let renewed = provider.resolve("key-auth-test", &context(10)).unwrap();
        assert_eq!(renewed.supervisor_epoch, 10);
        assert_eq!(renewed.expected_context, context(10));
    }

    #[test]
    fn provisioned_provider_rejects_unknown_key_and_cross_scope_context() {
        let epoch_source: Arc<dyn SupervisorEpochSource> = Arc::new(|| Ok(9));
        let provision = ProvisionedStationControlCredential::new(
            "key-auth-test".into(),
            provisioned_context(),
            [0x55; 32],
            vec![0x5a; 32],
        )
        .unwrap();
        let provider =
            ProvisionedStationControlCredentialProvider::new(vec![provision], epoch_source)
                .unwrap();

        assert_eq!(
            provider
                .resolve("unknown-key", &context(9))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        let mut other_station = context(9);
        other_station.station_id = "different-station".into();
        assert_eq!(
            provider
                .resolve("key-auth-test", &other_station)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn provisioned_provider_fails_closed_when_supervisor_epoch_source_is_unavailable() {
        let epoch_source: Arc<dyn SupervisorEpochSource> = Arc::new(|| Ok(0));
        let provision = ProvisionedStationControlCredential::new(
            "key-auth-test".into(),
            provisioned_context(),
            [0x55; 32],
            vec![0x5a; 32],
        )
        .unwrap();
        let provider =
            ProvisionedStationControlCredentialProvider::new(vec![provision], epoch_source)
                .unwrap();
        assert_eq!(
            provider
                .resolve("key-auth-test", &context(9))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn provisioned_provider_rejects_duplicate_keys_and_unbound_scope_errors() {
        let make = || {
            ProvisionedStationControlCredential::new(
                "duplicate-key".into(),
                provisioned_context(),
                [0x55; 32],
                vec![0x5a; 32],
            )
            .unwrap()
        };
        let epoch_source: Arc<dyn SupervisorEpochSource> = Arc::new(|| Ok(9));
        assert!(ProvisionedStationControlCredentialProvider::new(
            vec![make(), make()],
            epoch_source,
        )
        .is_err());

        assert!(ProvisionedStationControlCredential::new(
            "bound-epoch-is-not-allowed".into(),
            context(9),
            [0x55; 32],
            vec![0x5a; 32],
        )
        .is_err());
    }

    #[test]
    fn supervisor_client_requires_valid_secret_context_and_replay_capacity() {
        assert!(SupervisorStationControlClient::new(
            "key-client-test".into(),
            vec![0x5a; 32],
            context(9),
            SessionTransport::LinuxUds,
            16,
        )
        .is_ok());

        assert!(SupervisorStationControlClient::new(
            "key-client-test".into(),
            vec![0x5a; 31],
            context(9),
            SessionTransport::LinuxUds,
            16,
        )
        .is_err());

        assert!(SupervisorStationControlClient::new(
            "key-client-test".into(),
            vec![0x5a; 32],
            context(9),
            SessionTransport::LinuxUds,
            0,
        )
        .is_err());

        assert!(SupervisorStationControlClient::new(
            "key-client-test".into(),
            vec![0x5a; 32],
            context(0),
            SessionTransport::LinuxUds,
            16,
        )
        .is_err());
    }

    #[test]
    fn admission_exposes_atomic_replace_only_for_provisioned_provider() {
        let epoch_source: Arc<dyn SupervisorEpochSource> = Arc::new(|| Ok(9));
        let make = |generation: u64, key_id: &str, secret: u8| {
            let mut scope = provisioned_context();
            scope.generation = generation;
            ProvisionedStationControlCredential::new(
                key_id.into(),
                scope,
                [0x55; 32],
                vec![secret; 32],
            )
            .unwrap()
        };
        let admission = StationControlAdmission::from_provisioned(
            vec![make(3, "old-key", 0x31)],
            epoch_source,
            16,
        )
        .unwrap();
        admission
            .replace_provisioned_credentials(vec![make(4, "new-key", 0x42)], 9)
            .unwrap();

        let mut requested = context(9);
        requested.generation = 4;
        let mut new = admission.credentials.resolve("new-key", &requested).unwrap();
        assert_eq!(new.take_secret(), vec![0x42; 32]);
        assert!(admission.credentials.resolve("old-key", &requested).is_err());
    }

    #[test]
    fn admission_consumes_bootstrap_ticket_before_atomic_generation_swap() {
        let epoch_source: Arc<dyn SupervisorEpochSource> = Arc::new(|| Ok(9));
        let make = |generation: u64, key_id: &str, secret: u8| {
            let mut scope = provisioned_context();
            scope.generation = generation;
            ProvisionedStationControlCredential::new(
                key_id.into(),
                scope,
                [0x55; 32],
                vec![secret; 32],
            )
            .unwrap()
        };
        let admission = StationControlAdmission::from_provisioned(
            vec![make(3, "old-key", 0x31)],
            epoch_source,
            16,
        )
        .unwrap();
        let challenges = crate::credential_bootstrap_challenge::BootstrapChallengeManager::new();
        let now = Instant::now();
        let ticket = challenges
            .issue(
                crate::credential_bootstrap_protocol::BootstrapExpectedScope {
                    station_id: "station-auth-test".into(),
                    artifact_id: "artifact-auth-test".into(),
                    generation: 4,
                    supervisor_epoch: 9,
                },
                now,
                Duration::from_secs(5),
            )
            .unwrap();
        let batch = crate::credential_bootstrap_protocol::DecodedCredentialBootstrapBatch {
            transaction_id: ticket.transaction_id,
            challenge: ticket.challenge,
            supervisor_epoch: 9,
            artifact_generation: 4,
            credentials: vec![make(4, "new-key", 0x42)],
        };

        admission
            .apply_bootstrap_batch(&challenges, batch, now)
            .unwrap();
        let mut requested = context(9);
        requested.generation = 4;
        let mut credential = admission.credentials.resolve("new-key", &requested).unwrap();
        assert_eq!(credential.take_secret(), vec![0x42; 32]);
        assert!(admission.credentials.resolve("old-key", &requested).is_err());
        assert_eq!(challenges.consumed_count().unwrap(), 1);
    }

    #[test]
    fn generic_admission_cannot_replace_untyped_credentials() {
        struct RejectAll;
        impl StationControlCredentialProvider for RejectAll {
            fn resolve(
                &self,
                _key_id: &str,
                _requested: &SessionContext,
            ) -> io::Result<StationControlCredential> {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "rejected"))
            }
        }

        let admission = StationControlAdmission::new(
            Arc::new(RejectAll),
            SessionReplayGuard::new(16).unwrap(),
        );
        let provision = ProvisionedStationControlCredential::new(
            "key".into(),
            provisioned_context(),
            [0x55; 32],
            vec![0x44; 32],
        )
        .unwrap();
        assert_eq!(
            admission
                .replace_provisioned_credentials(vec![provision], 9)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn credential_scope_requires_nonzero_trusted_current_supervisor_epoch() {
        let valid = StationControlCredential::new(context(9), 9, [0x55; 32], vec![0x5a; 32]);
        assert!(validate_credential_scope(&valid, &hello(9)).is_ok());

        let stale = StationControlCredential::new(context(8), 9, [0x55; 32], vec![0x5a; 32]);
        assert_eq!(
            validate_credential_scope(&stale, &hello(8))
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );

        let zero = StationControlCredential::new(context(0), 0, [0x55; 32], vec![0x5a; 32]);
        assert_eq!(
            validate_credential_scope(&zero, &hello(0))
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn credential_scope_rejects_context_or_capability_substitution() {
        let wrong_context =
            StationControlCredential::new(context(9), 9, [0x55; 32], vec![0x5a; 32]);
        assert_eq!(
            validate_credential_scope(&wrong_context, &hello(10))
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        let empty_capability =
            StationControlCredential::new(context(9), 9, [0; 32], vec![0x5a; 32]);
        assert_eq!(
            validate_credential_scope(&empty_capability, &hello(9))
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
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

//! Cryptographic primitives for the Supervisor ↔ Station Runtime session handshake.
//!
//! This module deliberately does not generate entropy, access SecretStore, open IPC,
//! or activate bindings. Callers must supply CSPRNG nonces and a scoped secret obtained
//! through the platform secret provider. Transport identity and both protocol directions are included in the V2 transcript.

use getrandom::getrandom;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

const DOMAIN_TRANSCRIPT: &[u8] = b"AVIC/CONTROL-SESSION/V2/TRANSPORT-BOUND-TRANSCRIPT";
const DOMAIN_KEY: &[u8] = b"AVIC/CONTROL-SESSION/V2/KEY";
const DOMAIN_SUPERVISOR_PROOF: &[u8] = b"AVIC/CONTROL-SESSION/V2/PROOF/SUPERVISOR-TO-RUNTIME";
const DOMAIN_RUNTIME_PROOF: &[u8] = b"AVIC/CONTROL-SESSION/V2/PROOF/RUNTIME-TO-SUPERVISOR";
const DOMAIN_FRAME_MAC: &[u8] = b"AVIC/CONTROL-SESSION/V2/FRAME-MAC";
pub const MAX_AUTHENTICATED_FRAME_BYTES: usize = 1024 * 1024;

/// Authenticated local IPC transport; included in every session proof and key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SessionTransport {
    LinuxUds = 1,
    WindowsNamedPipe = 2,
}

/// Direction of an authenticated control message. Direction is included in
/// the frame MAC, not inferred from the socket or message type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SessionDirection {
    SupervisorToRuntime = 1,
    RuntimeToSupervisor = 2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionContext {
    pub station_id: String,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub artifact_id: String,
    pub generation: u64,
    pub epoch: u64,
    pub session_id: String,
    pub control_revision: u64,
    pub protocol_version: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionAuthError {
    InvalidContext,
    InvalidKeyId,
    InvalidSecret,
    InvalidNonce,
    KeyIdMismatch,
    TranscriptMismatch,
    InvalidProof,
    EntropyUnavailable,
    Replay,
    ReplayGuardFull,
    FrameTooLarge,
}

impl SessionContext {
    pub fn validate(&self) -> Result<(), SessionAuthError> {
        for value in [
            &self.station_id,
            &self.worker_id,
            &self.driver_instance_id,
            &self.artifact_id,
            &self.session_id,
        ] {
            if value.trim().is_empty()
                || value.len() > 128
                || value.bytes().any(|b| b.is_ascii_control())
            {
                return Err(SessionAuthError::InvalidContext);
            }
        }
        if self.generation == 0
            || self.epoch == 0
            || self.control_revision == 0
            || self.protocol_version == 0
        {
            return Err(SessionAuthError::InvalidContext);
        }
        Ok(())
    }

    fn transcript(
        &self,
        supervisor_nonce: &[u8; 32],
        runtime_nonce: &[u8; 32],
        transport: SessionTransport,
    ) -> Result<Vec<u8>, SessionAuthError> {
        self.validate()?;
        if supervisor_nonce.iter().all(|b| *b == 0)
            || runtime_nonce.iter().all(|b| *b == 0)
            || supervisor_nonce == runtime_nonce
        {
            return Err(SessionAuthError::InvalidNonce);
        }
        let mut out = Vec::with_capacity(520);
        out.extend_from_slice(DOMAIN_TRANSCRIPT);
        out.push(transport as u8);
        out.push(SessionDirection::SupervisorToRuntime as u8);
        out.push(SessionDirection::RuntimeToSupervisor as u8);
        out.extend_from_slice(&self.protocol_version.to_be_bytes());
        for value in [
            self.station_id.as_str(),
            self.worker_id.as_str(),
            self.driver_instance_id.as_str(),
            self.artifact_id.as_str(),
            self.session_id.as_str(),
        ] {
            let bytes = value.as_bytes();
            let len = u16::try_from(bytes.len()).map_err(|_| SessionAuthError::InvalidContext)?;
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(bytes);
        }
        out.extend_from_slice(&self.generation.to_be_bytes());
        out.extend_from_slice(&self.epoch.to_be_bytes());
        out.extend_from_slice(&self.control_revision.to_be_bytes());
        out.extend_from_slice(supervisor_nonce);
        out.extend_from_slice(runtime_nonce);
        Ok(out)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct VerifiedSession {
    key_id: String,
    context: SessionContext,
    transcript_sha256: [u8; 32],
}

impl VerifiedSession {
    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub fn context(&self) -> &SessionContext {
        &self.context
    }

    pub fn transcript_sha256(&self) -> &[u8; 32] {
        &self.transcript_sha256
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionProof {
    pub key_id: String,
    pub transcript_sha256: [u8; 32],
    pub proof: [u8; 32],
}

pub struct SessionKeyMaterial {
    key_id: String,
    bytes: [u8; 32],
    context: SessionContext,
    transcript_sha256: [u8; 32],
}

impl fmt::Debug for SessionKeyMaterial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionKeyMaterial")
            .field("key_id", &self.key_id)
            .field("bytes", &"[REDACTED]")
            .finish()
    }
}

impl Drop for SessionKeyMaterial {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

impl SessionKeyMaterial {
    /// Copy the key only into a caller-controlled protected IPC/OS secret handoff.
    /// Never pass the returned bytes to logs, ordinary JSON, argv or environment.
    pub fn with_key<T>(&self, operation: impl FnOnce(&[u8; 32]) -> T) -> T {
        operation(&self.bytes)
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    /// Immutable identity tuple cryptographically bound to this session key.
    pub fn context(&self) -> &SessionContext {
        &self.context
    }

    /// SHA-256 digest of the canonical transport- and direction-bound handshake transcript.
    pub fn transcript_sha256(&self) -> &[u8; 32] {
        &self.transcript_sha256
    }

    /// Authenticate the exact canonical frame bytes (excluding the MAC field).
    /// The derived key and transcript are already scoped to one session identity.
    pub fn authenticate_frame(
        &self,
        direction: SessionDirection,
        frame_without_mac: &[u8],
    ) -> Result<[u8; 32], SessionAuthError> {
        if frame_without_mac.len() > MAX_AUTHENTICATED_FRAME_BYTES {
            return Err(SessionAuthError::FrameTooLarge);
        }
        let mut message = Vec::with_capacity(
            DOMAIN_FRAME_MAC.len() + 1 + self.transcript_sha256.len() + frame_without_mac.len(),
        );
        message.extend_from_slice(DOMAIN_FRAME_MAC);
        message.push(direction as u8);
        message.extend_from_slice(&self.transcript_sha256);
        message.extend_from_slice(frame_without_mac);
        Ok(hmac_sha256(&self.bytes, &message))
    }

    pub fn verify_frame_mac(
        &self,
        direction: SessionDirection,
        frame_without_mac: &[u8],
        received_mac: &[u8; 32],
    ) -> Result<bool, SessionAuthError> {
        let expected = self.authenticate_frame(direction, frame_without_mac)?;
        Ok(constant_time_eq(&expected, received_mac))
    }
}

fn validate_key(key_id: &str, secret: &[u8]) -> Result<(), SessionAuthError> {
    if key_id.trim().is_empty()
        || key_id.len() > 128
        || key_id.bytes().any(|b| b.is_ascii_control())
    {
        return Err(SessionAuthError::InvalidKeyId);
    }
    if secret.len() < 32 {
        return Err(SessionAuthError::InvalidSecret);
    }
    Ok(())
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts keys of any length");
    mac.update(message);
    mac.finalize().into_bytes().into()
}

pub fn generate_nonce() -> Result<[u8; 32], SessionAuthError> {
    let mut nonce = [0u8; 32];
    getrandom(&mut nonce).map_err(|_| SessionAuthError::EntropyUnavailable)?;
    if nonce.iter().all(|byte| *byte == 0) {
        return Err(SessionAuthError::EntropyUnavailable);
    }
    Ok(nonce)
}

fn constant_time_eq(left: &[u8; 32], right: &[u8; 32]) -> bool {
    bool::from(left.ct_eq(right))
}

fn proof_for(secret: &[u8], domain: &[u8], transcript: &[u8]) -> [u8; 32] {
    let mut message = Vec::with_capacity(domain.len() + transcript.len());
    message.extend_from_slice(domain);
    message.extend_from_slice(transcript);
    hmac_sha256(secret, &message)
}

pub fn create_supervisor_proof(
    key_id: &str,
    secret: &[u8],
    context: &SessionContext,
    supervisor_nonce: &[u8; 32],
    runtime_nonce: &[u8; 32],
    transport: SessionTransport,
) -> Result<SessionProof, SessionAuthError> {
    validate_key(key_id, secret)?;
    let transcript = context.transcript(supervisor_nonce, runtime_nonce, transport)?;
    Ok(SessionProof {
        key_id: key_id.to_owned(),
        transcript_sha256: Sha256::digest(&transcript).into(),
        proof: proof_for(secret, DOMAIN_SUPERVISOR_PROOF, &transcript),
    })
}

pub fn verify_supervisor_proof(
    expected_key_id: &str,
    secret: &[u8],
    context: &SessionContext,
    supervisor_nonce: &[u8; 32],
    runtime_nonce: &[u8; 32],
    transport: SessionTransport,
    received: &SessionProof,
) -> Result<VerifiedSession, SessionAuthError> {
    if received.key_id != expected_key_id {
        return Err(SessionAuthError::KeyIdMismatch);
    }
    let expected = create_supervisor_proof(
        expected_key_id,
        secret,
        context,
        supervisor_nonce,
        runtime_nonce,
        transport,
    )?;
    if !constant_time_eq(&expected.transcript_sha256, &received.transcript_sha256) {
        return Err(SessionAuthError::TranscriptMismatch);
    }
    if !constant_time_eq(&expected.proof, &received.proof) {
        return Err(SessionAuthError::InvalidProof);
    }
    Ok(VerifiedSession {
        key_id: expected_key_id.to_owned(),
        context: context.clone(),
        transcript_sha256: expected.transcript_sha256,
    })
}

pub fn create_runtime_proof(
    key_id: &str,
    secret: &[u8],
    context: &SessionContext,
    supervisor_nonce: &[u8; 32],
    runtime_nonce: &[u8; 32],
    transport: SessionTransport,
) -> Result<SessionProof, SessionAuthError> {
    validate_key(key_id, secret)?;
    let transcript = context.transcript(supervisor_nonce, runtime_nonce, transport)?;
    Ok(SessionProof {
        key_id: key_id.to_owned(),
        transcript_sha256: Sha256::digest(&transcript).into(),
        proof: proof_for(secret, DOMAIN_RUNTIME_PROOF, &transcript),
    })
}

pub fn verify_runtime_proof(
    expected_key_id: &str,
    secret: &[u8],
    context: &SessionContext,
    supervisor_nonce: &[u8; 32],
    runtime_nonce: &[u8; 32],
    transport: SessionTransport,
    received: &SessionProof,
) -> Result<VerifiedSession, SessionAuthError> {
    if received.key_id != expected_key_id {
        return Err(SessionAuthError::KeyIdMismatch);
    }
    let expected = create_runtime_proof(
        expected_key_id,
        secret,
        context,
        supervisor_nonce,
        runtime_nonce,
        transport,
    )?;
    if !constant_time_eq(&expected.transcript_sha256, &received.transcript_sha256) {
        return Err(SessionAuthError::TranscriptMismatch);
    }
    if !constant_time_eq(&expected.proof, &received.proof) {
        return Err(SessionAuthError::InvalidProof);
    }
    Ok(VerifiedSession {
        key_id: expected_key_id.to_owned(),
        context: context.clone(),
        transcript_sha256: expected.transcript_sha256,
    })
}

pub fn derive_session_key(
    key_id: &str,
    secret: &[u8],
    context: &SessionContext,
    supervisor_nonce: &[u8; 32],
    runtime_nonce: &[u8; 32],
    transport: SessionTransport,
) -> Result<SessionKeyMaterial, SessionAuthError> {
    validate_key(key_id, secret)?;
    let transcript = context.transcript(supervisor_nonce, runtime_nonce, transport)?;
    let mut input = Vec::with_capacity(DOMAIN_KEY.len() + transcript.len());
    input.extend_from_slice(DOMAIN_KEY);
    input.extend_from_slice(&transcript);
    Ok(SessionKeyMaterial {
        key_id: key_id.to_owned(),
        bytes: hmac_sha256(secret, &input),
        context: context.clone(),
        transcript_sha256: Sha256::digest(&transcript).into(),
    })
}

/// Bounded in-memory replay guard. Persistent monotonic Epoch/session allocation
/// remains the responsibility of the Supervisor's durable epoch owner.
#[derive(Debug)]
pub struct SessionReplayGuard {
    capacity: usize,
    order: VecDeque<[u8; 32]>,
    seen: BTreeSet<[u8; 32]>,
    highest_epoch: u64,
}

impl SessionReplayGuard {
    pub fn new(capacity: usize) -> Result<Self, SessionAuthError> {
        if capacity == 0 || capacity > 65_536 {
            return Err(SessionAuthError::InvalidContext);
        }
        Ok(Self {
            capacity,
            order: VecDeque::with_capacity(capacity),
            seen: BTreeSet::new(),
            highest_epoch: 0,
        })
    }

    pub fn record(
        &mut self,
        context: &SessionContext,
        supervisor_nonce: &[u8; 32],
        runtime_nonce: &[u8; 32],
        transport: SessionTransport,
    ) -> Result<(), SessionAuthError> {
        let transcript = context.transcript(supervisor_nonce, runtime_nonce, transport)?;
        if context.epoch < self.highest_epoch {
            return Err(SessionAuthError::Replay);
        }
        if context.epoch > self.highest_epoch {
            // A strictly newer Supervisor epoch fences every prior epoch, so
            // its replay fingerprints can be retired without reopening them.
            self.order.clear();
            self.seen.clear();
            self.highest_epoch = context.epoch;
        }
        let fingerprint: [u8; 32] = Sha256::digest(&transcript).into();
        if self.seen.contains(&fingerprint) {
            return Err(SessionAuthError::Replay);
        }
        // Never evict a live-epoch fingerprint: eviction would make an old
        // handshake replayable. Fail closed until a newer Supervisor epoch.
        if self.order.len() == self.capacity {
            return Err(SessionAuthError::ReplayGuardFull);
        }
        self.order.push_back(fingerprint);
        self.seen.insert(fingerprint);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-01".into(),
            worker_id: "worker-bacnet-01".into(),
            driver_instance_id: "bacnet-device-1001".into(),
            artifact_id: "artifact-sha256-abc".into(),
            generation: 17,
            epoch: 9,
            session_id: "session-17-9".into(),
            control_revision: 44,
            protocol_version: 1,
        }
    }

    fn nonces() -> ([u8; 32], [u8; 32]) {
        ([0x11; 32], [0x22; 32])
    }

    #[test]
    fn os_nonce_generator_returns_nonzero_nonce_material() {
        let nonce = generate_nonce().unwrap();
        assert!(nonce.iter().any(|byte| *byte != 0));
    }

    #[test]
    fn supervisor_and_runtime_mutually_prove_the_same_transport_bound_transcript() {
        let secret = [0x5a; 32];
        let (supervisor_nonce, runtime_nonce) = nonces();
        let transport = SessionTransport::LinuxUds;
        let supervisor = create_supervisor_proof(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            transport,
        )
        .unwrap();
        let runtime = create_runtime_proof(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            transport,
        )
        .unwrap();
        verify_supervisor_proof(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            transport,
            &supervisor,
        )
        .unwrap();
        verify_runtime_proof(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            transport,
            &runtime,
        )
        .unwrap();
        assert_eq!(
            verify_runtime_proof(
                "key-1",
                &secret,
                &context(),
                &supervisor_nonce,
                &runtime_nonce,
                transport,
                &supervisor,
            ),
            Err(SessionAuthError::InvalidProof)
        );
        assert_eq!(
            verify_supervisor_proof(
                "key-1",
                &secret,
                &context(),
                &supervisor_nonce,
                &runtime_nonce,
                transport,
                &runtime,
            ),
            Err(SessionAuthError::InvalidProof)
        );
        assert_ne!(supervisor.proof, runtime.proof);
    }

    #[test]
    fn cross_transport_reflection_is_rejected_for_proofs_and_session_keys() {
        let secret = [0x5a; 32];
        let (supervisor_nonce, runtime_nonce) = nonces();
        let uds = create_supervisor_proof(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::LinuxUds,
        )
        .unwrap();
        assert_eq!(
            verify_supervisor_proof(
                "key-1",
                &secret,
                &context(),
                &supervisor_nonce,
                &runtime_nonce,
                SessionTransport::WindowsNamedPipe,
                &uds,
            ),
            Err(SessionAuthError::TranscriptMismatch)
        );
        let runtime_uds = create_runtime_proof(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::LinuxUds,
        )
        .unwrap();
        assert_eq!(
            verify_runtime_proof(
                "key-1",
                &secret,
                &context(),
                &supervisor_nonce,
                &runtime_nonce,
                SessionTransport::WindowsNamedPipe,
                &runtime_uds,
            ),
            Err(SessionAuthError::TranscriptMismatch)
        );
        let uds_key = derive_session_key(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::LinuxUds,
        )
        .unwrap();
        let pipe_key = derive_session_key(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::WindowsNamedPipe,
        )
        .unwrap();
        assert_ne!(uds_key.with_key(|key| *key), pipe_key.with_key(|key| *key));
    }

    #[test]
    fn wrong_secret_or_context_fails_authentication() {
        let secret = [0x5a; 32];
        let (supervisor_nonce, runtime_nonce) = nonces();
        let proof = create_supervisor_proof(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::LinuxUds,
        )
        .unwrap();
        assert_eq!(
            verify_supervisor_proof(
                "key-1",
                &[0x6b; 32],
                &context(),
                &supervisor_nonce,
                &runtime_nonce,
                SessionTransport::LinuxUds,
                &proof,
            ),
            Err(SessionAuthError::InvalidProof)
        );
        let mut changed = context();
        changed.epoch += 1;
        assert_eq!(
            verify_supervisor_proof(
                "key-1",
                &secret,
                &changed,
                &supervisor_nonce,
                &runtime_nonce,
                SessionTransport::LinuxUds,
                &proof,
            ),
            Err(SessionAuthError::TranscriptMismatch)
        );
    }

    #[test]
    fn key_id_and_nonce_validation_are_enforced() {
        let secret = [0x5a; 32];
        let (supervisor_nonce, runtime_nonce) = nonces();
        let proof = create_runtime_proof(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::LinuxUds,
        )
        .unwrap();
        assert_eq!(
            verify_runtime_proof(
                "key-2",
                &secret,
                &context(),
                &supervisor_nonce,
                &runtime_nonce,
                SessionTransport::LinuxUds,
                &proof,
            ),
            Err(SessionAuthError::KeyIdMismatch)
        );
        assert_eq!(
            create_runtime_proof(
                "key-1",
                &secret,
                &context(),
                &[0; 32],
                &runtime_nonce,
                SessionTransport::LinuxUds,
            ),
            Err(SessionAuthError::InvalidNonce)
        );
    }

    #[test]
    fn session_key_is_bound_to_generation_epoch_session_and_transport() {
        let secret = [0x5a; 32];
        let (supervisor_nonce, runtime_nonce) = nonces();
        let first = derive_session_key(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::LinuxUds,
        )
        .unwrap();
        let mut changed = context();
        changed.generation += 1;
        let second = derive_session_key(
            "key-1",
            &secret,
            &changed,
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::LinuxUds,
        )
        .unwrap();
        assert_ne!(first.with_key(|key| *key), second.with_key(|key| *key));
        let pipe = derive_session_key(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::WindowsNamedPipe,
        )
        .unwrap();
        assert_ne!(first.with_key(|key| *key), pipe.with_key(|key| *key));
    }

    #[test]
    fn session_key_authenticates_exact_bounded_frame_bytes() {
        let secret = [0x5a; 32];
        let (supervisor_nonce, runtime_nonce) = nonces();
        let key = derive_session_key(
            "key-1",
            &secret,
            &context(),
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::LinuxUds,
        )
        .unwrap();
        let frame = b"canonical-control-frame-v1";
        let mac = key
            .authenticate_frame(SessionDirection::SupervisorToRuntime, frame)
            .unwrap();
        assert!(key
            .verify_frame_mac(SessionDirection::SupervisorToRuntime, frame, &mac)
            .unwrap());
        assert!(!key
            .verify_frame_mac(SessionDirection::RuntimeToSupervisor, frame, &mac)
            .unwrap());
        assert!(!key
            .verify_frame_mac(
                SessionDirection::SupervisorToRuntime,
                b"tampered-control-frame",
                &mac,
            )
            .unwrap());
        let mut other_context = context();
        other_context.epoch += 1;
        let other_key = derive_session_key(
            "key-1",
            &secret,
            &other_context,
            &supervisor_nonce,
            &runtime_nonce,
            SessionTransport::LinuxUds,
        )
        .unwrap();
        assert!(!other_key
            .verify_frame_mac(SessionDirection::SupervisorToRuntime, frame, &mac)
            .unwrap());
        assert_eq!(
            key.authenticate_frame(
                SessionDirection::SupervisorToRuntime,
                &vec![0; MAX_AUTHENTICATED_FRAME_BYTES + 1],
            ),
            Err(SessionAuthError::FrameTooLarge)
        );
    }

    #[test]
    fn replay_guard_rejects_reused_handshake_transcript_and_is_bounded() {
        let (supervisor_nonce, runtime_nonce) = nonces();
        let mut guard = SessionReplayGuard::new(1).unwrap();
        guard
            .record(
                &context(),
                &supervisor_nonce,
                &runtime_nonce,
                SessionTransport::LinuxUds,
            )
            .unwrap();
        assert_eq!(
            guard.record(
                &context(),
                &supervisor_nonce,
                &runtime_nonce,
                SessionTransport::LinuxUds,
            ),
            Err(SessionAuthError::Replay)
        );
        let mut next = context();
        next.epoch += 1;
        guard
            .record(
                &next,
                &supervisor_nonce,
                &runtime_nonce,
                SessionTransport::LinuxUds,
            )
            .unwrap();
        assert_eq!(guard.order.len(), 1);
        assert_eq!(
            guard.record(
                &context(),
                &supervisor_nonce,
                &runtime_nonce,
                SessionTransport::LinuxUds,
            ),
            Err(SessionAuthError::Replay)
        );
        let mut same_epoch = next.clone();
        same_epoch.session_id.push_str("-next");
        assert_eq!(
            guard.record(
                &same_epoch,
                &supervisor_nonce,
                &runtime_nonce,
                SessionTransport::LinuxUds,
            ),
            Err(SessionAuthError::ReplayGuardFull)
        );
    }
}

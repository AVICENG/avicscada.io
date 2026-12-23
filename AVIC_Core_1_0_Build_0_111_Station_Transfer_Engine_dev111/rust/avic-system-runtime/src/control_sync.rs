//! Supervisor ↔ Station Runtime binding lifecycle state machine (DEV350A).
//!
//! This module is the single-writer admission model for control-to-data bindings.
//! It deliberately does NOT implement transport authentication, OS process inspection,
//! secret storage, or process termination. The transport/Host adapter must authenticate
//! the peer and supply a ProcessIdentity obtained from a verified OS process handle.
//! No telemetry payload passes through this control-plane module.

use crate::session_auth::{SessionContext, SessionKeyMaterial, VerifiedSession};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// OS process creation time / start token; PID alone is never an identity.
    pub start_token: u64,
    /// SHA-256 of the executable measured by the trusted launcher.
    pub executable_sha256: String,
}

impl ProcessIdentity {
    pub(crate) fn validate(&self) -> Result<(), ControlSyncError> {
        if self.pid == 0 || self.start_token == 0 {
            return Err(ControlSyncError::InvalidProcessIdentity);
        }
        if self.executable_sha256.len() != 64
            || !self
                .executable_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
        {
            return Err(ControlSyncError::InvalidProcessIdentity);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingDescriptor {
    pub station_id: String,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub artifact_id: String,
    pub capability_digest: [u8; 32],
    /// Compiled Station/Worker Artifact generation; echoed by Data Plane frames.
    pub generation: u64,
    /// Runtime process fence: exact WorkerGeneration::value() from Supervisor.
    pub epoch: u64,
    pub session_id: String,
    /// Opaque Supervisor-issued lease identity; distinct from the authenticated process session.
    pub lease_id: String,
    /// Monotonic control revision allocated by Supervisor.
    pub control_revision: u64,
    pub protocol_version: u16,
    /// Bounded lease duration; renewal uses a monotonic clock supplied by caller.
    pub lease_duration_ms: u64,
}

impl BindingDescriptor {
    fn validate(&self) -> Result<(), ControlSyncError> {
        for value in [
            &self.station_id,
            &self.worker_id,
            &self.driver_instance_id,
            &self.artifact_id,
            &self.session_id,
            &self.lease_id,
        ] {
            if value.trim().is_empty() || value.len() > 128 {
                return Err(ControlSyncError::InvalidDescriptor);
            }
        }
        if self.generation == 0
            || self.epoch == 0
            || self.control_revision == 0
            || self.protocol_version == 0
            || self.capability_digest.iter().all(|byte| *byte == 0)
            || self.lease_id == self.session_id
            || self.lease_duration_ms == 0
            || self.lease_duration_ms > 300_000
        {
            return Err(ControlSyncError::InvalidDescriptor);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingState {
    Prepared,
    Launching,
    Ready,
    Active,
    Expired,
    Revoking,
    Revoked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingSnapshot {
    pub descriptor: BindingDescriptor,
    pub state: BindingState,
    pub process_identity: Option<ProcessIdentity>,
    pub lease_deadline_ms: Option<u64>,
    pub lease_revision: u64,
    pub authenticated_key_id: Option<String>,
    pub authenticated_transcript_sha256: Option<[u8; 32]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlSyncError {
    InvalidDescriptor,
    InvalidProcessIdentity,
    StaleControlRevision {
        current: u64,
        received: u64,
    },
    EpochMustIncrease {
        current: u64,
        received: u64,
    },
    DriverInstanceBusy(String),
    UnknownSession(String),
    InvalidTransition {
        state: BindingState,
        operation: &'static str,
    },
    ProcessIdentityMismatch,
    LeaseExpired,
    SessionNotAuthenticated,
    SessionContextMismatch,
    SessionAlreadyAuthenticated,
    LeaseRevisionMustIncrease {
        current: u64,
        received: u64,
    },
    ArithmeticOverflow,
    InvalidControlMessage,
    ControlMessageIdConflict,
    StaleControlSequence {
        last: u64,
        received: u64,
    },
    ControlSequenceGap {
        expected: u64,
        received: u64,
    },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ControlMessageAcceptance {
    #[default]
    New,
    Duplicate,
}

/// Bounded control-message idempotency guard. A monotonic sequence high-water
/// mark continues to reject stale frames even after old IDs leave the cache.
#[derive(Debug)]
pub struct ControlMessageReplayGuard {
    capacity: usize,
    last_sequence: u64,
    order: VecDeque<[u8; 16]>,
    seen: BTreeMap<[u8; 16], (u64, [u8; 32])>,
}

impl ControlMessageReplayGuard {
    pub fn new(capacity: usize) -> Result<Self, ControlSyncError> {
        if capacity == 0 || capacity > 16_384 {
            return Err(ControlSyncError::InvalidControlMessage);
        }
        Ok(Self {
            capacity,
            last_sequence: 0,
            order: VecDeque::with_capacity(capacity),
            seen: BTreeMap::new(),
        })
    }

    pub fn classify(
        &self,
        sequence: u64,
        message_id: [u8; 16],
        canonical_digest: [u8; 32],
    ) -> Result<ControlMessageAcceptance, ControlSyncError> {
        if sequence == 0
            || message_id.iter().all(|byte| *byte == 0)
            || canonical_digest.iter().all(|byte| *byte == 0)
        {
            return Err(ControlSyncError::InvalidControlMessage);
        }
        if let Some((previous_sequence, previous_digest)) = self.seen.get(&message_id) {
            return if *previous_sequence == sequence && *previous_digest == canonical_digest {
                Ok(ControlMessageAcceptance::Duplicate)
            } else {
                Err(ControlSyncError::ControlMessageIdConflict)
            };
        }
        let expected = self
            .last_sequence
            .checked_add(1)
            .ok_or(ControlSyncError::ArithmeticOverflow)?;
        if sequence < expected {
            return Err(ControlSyncError::StaleControlSequence {
                last: self.last_sequence,
                received: sequence,
            });
        }
        if sequence > expected {
            return Err(ControlSyncError::ControlSequenceGap {
                expected,
                received: sequence,
            });
        }
        Ok(ControlMessageAcceptance::New)
    }

    /// Commit the replay record only after the caller has applied the message
    /// successfully. This lets a failed validation be retried without consuming
    /// the sequence number.
    pub fn record(
        &mut self,
        sequence: u64,
        message_id: [u8; 16],
        canonical_digest: [u8; 32],
    ) -> Result<ControlMessageAcceptance, ControlSyncError> {
        let classification = self.classify(sequence, message_id, canonical_digest)?;
        if classification == ControlMessageAcceptance::Duplicate {
            return Ok(classification);
        }
        if self.order.len() == self.capacity {
            if let Some(expired_id) = self.order.pop_front() {
                self.seen.remove(&expired_id);
            }
        }
        self.order.push_back(message_id);
        self.seen.insert(message_id, (sequence, canonical_digest));
        self.last_sequence = sequence;
        Ok(ControlMessageAcceptance::New)
    }

    pub fn accept(
        &mut self,
        sequence: u64,
        message_id: [u8; 16],
        canonical_digest: [u8; 32],
    ) -> Result<ControlMessageAcceptance, ControlSyncError> {
        self.record(sequence, message_id, canonical_digest)
    }

    pub fn last_sequence(&self) -> u64 {
        self.last_sequence
    }
}

#[derive(Debug, Default)]
pub struct ControlBindingRegistry {
    last_control_revision: u64,
    last_epoch_by_driver: BTreeMap<String, u64>,
    owner_by_driver: BTreeMap<String, String>,
    bindings_by_session: BTreeMap<String, BindingSnapshot>,
}

impl ControlBindingRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserve an exclusive driver instance. A previous owner remains fenced as
    /// owner until its process has been confirmed reaped; expiry alone is not reap.
    pub fn prepare(
        &mut self,
        descriptor: BindingDescriptor,
    ) -> Result<BindingSnapshot, ControlSyncError> {
        descriptor.validate()?;
        if descriptor.control_revision <= self.last_control_revision {
            return Err(ControlSyncError::StaleControlRevision {
                current: self.last_control_revision,
                received: descriptor.control_revision,
            });
        }
        if self
            .bindings_by_session
            .contains_key(&descriptor.session_id)
        {
            return Err(ControlSyncError::DriverInstanceBusy(
                descriptor.driver_instance_id,
            ));
        }
        if self
            .owner_by_driver
            .contains_key(&descriptor.driver_instance_id)
        {
            return Err(ControlSyncError::DriverInstanceBusy(
                descriptor.driver_instance_id,
            ));
        }
        let previous_epoch = self
            .last_epoch_by_driver
            .get(&descriptor.driver_instance_id)
            .copied()
            .unwrap_or(0);
        if descriptor.epoch <= previous_epoch {
            return Err(ControlSyncError::EpochMustIncrease {
                current: previous_epoch,
                received: descriptor.epoch,
            });
        }

        self.last_control_revision = descriptor.control_revision;
        let _ = self
            .last_epoch_by_driver
            .insert(descriptor.driver_instance_id.clone(), descriptor.epoch);
        let _ = self.owner_by_driver.insert(
            descriptor.driver_instance_id.clone(),
            descriptor.session_id.clone(),
        );
        let snapshot = BindingSnapshot {
            descriptor,
            state: BindingState::Prepared,
            process_identity: None,
            lease_deadline_ms: None,
            lease_revision: 0,
            authenticated_key_id: None,
            authenticated_transcript_sha256: None,
        };
        let _ = self
            .bindings_by_session
            .insert(snapshot.descriptor.session_id.clone(), snapshot.clone());
        Ok(snapshot)
    }

    /// Record a mutually verified Supervisor ↔ Runtime session proof. The
    /// VerifiedSession can only be produced by successful cryptographic proof
    /// verification; the context must exactly match the prepared binding.
    pub fn authenticate_session(
        &mut self,
        session_id: &str,
        verified: VerifiedSession,
    ) -> Result<(), ControlSyncError> {
        let binding = self.binding_mut(session_id)?;
        if binding.state != BindingState::Prepared {
            return Err(ControlSyncError::InvalidTransition {
                state: binding.state,
                operation: "authenticate_session",
            });
        }
        let expected = SessionContext {
            station_id: binding.descriptor.station_id.clone(),
            worker_id: binding.descriptor.worker_id.clone(),
            driver_instance_id: binding.descriptor.driver_instance_id.clone(),
            artifact_id: binding.descriptor.artifact_id.clone(),
            generation: binding.descriptor.generation,
            epoch: binding.descriptor.epoch,
            session_id: binding.descriptor.session_id.clone(),
            lease_id: binding.descriptor.lease_id.clone(),
            control_revision: binding.descriptor.control_revision,
            protocol_version: binding.descriptor.protocol_version,
        };
        if verified.context() != &expected {
            return Err(ControlSyncError::SessionContextMismatch);
        }
        if binding.authenticated_key_id.is_some() {
            return Err(ControlSyncError::SessionAlreadyAuthenticated);
        }
        binding.authenticated_key_id = Some(verified.key_id().to_owned());
        binding.authenticated_transcript_sha256 = Some(*verified.transcript_sha256());
        Ok(())
    }

    /// Accept session material only after the pre-session mutual handshake has
    /// completed and the identity tuple exactly matches the prepared binding.
    pub fn authenticate_session_key(
        &mut self,
        session_id: &str,
        key: &SessionKeyMaterial,
    ) -> Result<(), ControlSyncError> {
        let binding = self.binding_mut(session_id)?;
        if binding.state != BindingState::Prepared {
            return Err(ControlSyncError::InvalidTransition {
                state: binding.state,
                operation: "authenticate_session_key",
            });
        }
        let expected = SessionContext {
            station_id: binding.descriptor.station_id.clone(),
            worker_id: binding.descriptor.worker_id.clone(),
            driver_instance_id: binding.descriptor.driver_instance_id.clone(),
            artifact_id: binding.descriptor.artifact_id.clone(),
            generation: binding.descriptor.generation,
            epoch: binding.descriptor.epoch,
            session_id: binding.descriptor.session_id.clone(),
            lease_id: binding.descriptor.lease_id.clone(),
            control_revision: binding.descriptor.control_revision,
            protocol_version: binding.descriptor.protocol_version,
        };
        if key.context() != &expected
            || key.key_id().trim().is_empty()
            || binding
                .descriptor
                .capability_digest
                .iter()
                .all(|byte| *byte == 0)
        {
            return Err(ControlSyncError::SessionContextMismatch);
        }
        if binding.authenticated_key_id.is_some() {
            return Err(ControlSyncError::SessionAlreadyAuthenticated);
        }
        binding.authenticated_key_id = Some(key.key_id().to_owned());
        binding.authenticated_transcript_sha256 = Some(*key.transcript_sha256());
        Ok(())
    }

    /// Called only after Supervisor has spawned the process and verified its OS
    /// identity using a retained process handle / platform-specific start token.
    pub fn process_started(
        &mut self,
        session_id: &str,
        identity: ProcessIdentity,
    ) -> Result<(), ControlSyncError> {
        identity.validate()?;
        let binding = self.binding_mut(session_id)?;
        if binding.state != BindingState::Prepared {
            return Err(ControlSyncError::InvalidTransition {
                state: binding.state,
                operation: "process_started",
            });
        }
        if binding.authenticated_key_id.is_none() {
            return Err(ControlSyncError::SessionNotAuthenticated);
        }
        binding.process_identity = Some(identity);
        binding.state = BindingState::Launching;
        Ok(())
    }

    /// Accept READY only for the exact process identity verified by Supervisor.
    pub fn worker_ready(
        &mut self,
        session_id: &str,
        identity: &ProcessIdentity,
    ) -> Result<(), ControlSyncError> {
        let binding = self.binding_mut(session_id)?;
        if binding.state != BindingState::Launching {
            return Err(ControlSyncError::InvalidTransition {
                state: binding.state,
                operation: "worker_ready",
            });
        }
        if binding.authenticated_key_id.is_none() {
            return Err(ControlSyncError::SessionNotAuthenticated);
        }
        if binding.process_identity.as_ref() != Some(identity) {
            return Err(ControlSyncError::ProcessIdentityMismatch);
        }
        binding.state = BindingState::Ready;
        Ok(())
    }

    /// Activate only after authenticated READY and successful process identity
    /// verification. now_ms must come from a monotonic clock, not wall clock.
    pub fn activate(&mut self, session_id: &str, now_ms: u64) -> Result<(), ControlSyncError> {
        let binding = self.binding_mut(session_id)?;
        if binding.state != BindingState::Ready {
            return Err(ControlSyncError::InvalidTransition {
                state: binding.state,
                operation: "activate",
            });
        }
        let deadline = now_ms
            .checked_add(binding.descriptor.lease_duration_ms)
            .ok_or(ControlSyncError::ArithmeticOverflow)?;
        binding.lease_deadline_ms = Some(deadline);
        binding.lease_revision = 1;
        binding.state = BindingState::Active;
        Ok(())
    }

    /// Renew an ACTIVE binding using a strictly increasing renewal revision.
    pub fn renew_lease(
        &mut self,
        session_id: &str,
        renewal_revision: u64,
        now_ms: u64,
    ) -> Result<(), ControlSyncError> {
        let binding = self.binding_mut(session_id)?;
        if binding.state != BindingState::Active {
            return Err(ControlSyncError::InvalidTransition {
                state: binding.state,
                operation: "renew_lease",
            });
        }
        if binding
            .lease_deadline_ms
            .is_some_and(|deadline| now_ms >= deadline)
        {
            binding.state = BindingState::Expired;
            return Err(ControlSyncError::InvalidTransition {
                state: BindingState::Expired,
                operation: "renew_lease",
            });
        }
        if renewal_revision <= binding.lease_revision {
            return Err(ControlSyncError::LeaseRevisionMustIncrease {
                current: binding.lease_revision,
                received: renewal_revision,
            });
        }
        let deadline = now_ms
            .checked_add(binding.descriptor.lease_duration_ms)
            .ok_or(ControlSyncError::ArithmeticOverflow)?;
        binding.lease_revision = renewal_revision;
        binding.lease_deadline_ms = Some(deadline);
        Ok(())
    }

    /// Admission predicate for a data-plane frame. It binds worker, generation,
    /// epoch, session and lease; callers must additionally validate frame sequence.
    pub fn admits(
        &mut self,
        session_id: &str,
        worker_id: &str,
        generation: u64,
        epoch: u64,
        now_ms: u64,
    ) -> bool {
        let Some(binding) = self.bindings_by_session.get_mut(session_id) else {
            return false;
        };
        if binding.state == BindingState::Active
            && binding
                .lease_deadline_ms
                .is_some_and(|deadline| now_ms >= deadline)
        {
            binding.state = BindingState::Expired;
        }
        binding.state == BindingState::Active
            && binding.descriptor.worker_id == worker_id
            && binding.descriptor.generation == generation
            && binding.descriptor.epoch == epoch
            && binding
                .lease_deadline_ms
                .is_some_and(|deadline| now_ms < deadline)
    }

    /// Revoke immediately disables admission. The driver reservation is retained
    /// until confirm_process_reaped proves the old process can no longer publish.
    pub fn revoke(&mut self, session_id: &str) -> Result<(), ControlSyncError> {
        let binding = self.binding_mut(session_id)?;
        match binding.state {
            BindingState::Prepared
            | BindingState::Launching
            | BindingState::Ready
            | BindingState::Active
            | BindingState::Expired => binding.state = BindingState::Revoking,
            state => {
                return Err(ControlSyncError::InvalidTransition {
                    state,
                    operation: "revoke",
                });
            }
        }
        binding.authenticated_key_id = None;
        Ok(())
    }

    /// Release the exclusive driver reservation only after the OS process tree
    /// has been terminated and reaped by Supervisor.
    pub fn confirm_process_reaped(
        &mut self,
        session_id: &str,
        identity: &ProcessIdentity,
    ) -> Result<(), ControlSyncError> {
        let binding = self.binding_mut(session_id)?;
        if binding.state != BindingState::Revoking {
            return Err(ControlSyncError::InvalidTransition {
                state: binding.state,
                operation: "confirm_process_reaped",
            });
        }
        if binding.process_identity.as_ref() != Some(identity) {
            return Err(ControlSyncError::ProcessIdentityMismatch);
        }
        let driver_id = binding.descriptor.driver_instance_id.clone();
        binding.state = BindingState::Revoked;
        let _ = self.owner_by_driver.remove(&driver_id);
        Ok(())
    }

    /// Atomically transition every ACTIVE binding whose monotonic lease has
    /// expired to EXPIRED and return the exact snapshots for owner-side cleanup.
    /// The caller must revoke each returned session and invalidate its points.
    pub fn take_expired_active_bindings(&mut self, now_ms: u64) -> Vec<BindingSnapshot> {
        let mut expired = Vec::new();
        for binding in self.bindings_by_session.values_mut() {
            if binding.state == BindingState::Active
                && binding
                    .lease_deadline_ms
                    .is_some_and(|deadline| now_ms >= deadline)
            {
                binding.state = BindingState::Expired;
                expired.push(binding.clone());
            }
        }
        expired
    }

    pub fn snapshot(&self, session_id: &str) -> Option<BindingSnapshot> {
        self.bindings_by_session.get(session_id).cloned()
    }

    /// Resolve the one ACTIVE, unexpired binding for a Worker identity.
    ///
    /// This is a read-only lookup for the Station Runtime ingress adapter. It
    /// deliberately returns no result for expired, revoked, incomplete, or
    /// ambiguous Worker bindings. Callers must still revalidate admission at
    /// the point of enqueue/publication; this snapshot is not a lease token.
    pub fn active_binding_for_worker(
        &self,
        worker_id: &str,
        now_ms: u64,
    ) -> Option<BindingSnapshot> {
        let mut active = None;
        for binding in self.bindings_by_session.values() {
            if binding.descriptor.worker_id != worker_id
                || binding.state != BindingState::Active
                || binding.process_identity.is_none()
                || binding.authenticated_key_id.is_none()
                || binding
                    .lease_deadline_ms
                    .is_none_or(|deadline| now_ms >= deadline)
            {
                continue;
            }
            if active.is_some() {
                // Never guess when one Worker ID resolves to multiple sessions.
                return None;
            }
            active = Some(binding.clone());
        }
        active
    }

    pub fn last_control_revision(&self) -> u64 {
        self.last_control_revision
    }

    /// True while any binding still owns a process/driver reservation.
    /// Expired or REVOKING is still owned; only confirmed REVOKED is released.
    pub fn has_unreleased_bindings(&self) -> bool {
        self.bindings_by_session
            .values()
            .any(|binding| binding.state != BindingState::Revoked)
    }

    fn binding_mut(&mut self, session_id: &str) -> Result<&mut BindingSnapshot, ControlSyncError> {
        self.bindings_by_session
            .get_mut(session_id)
            .ok_or_else(|| ControlSyncError::UnknownSession(session_id.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(session: &str, revision: u64, epoch: u64) -> BindingDescriptor {
        BindingDescriptor {
            station_id: "station-a".into(),
            worker_id: "bacnet-a".into(),
            driver_instance_id: "bacnet-site-a".into(),
            artifact_id: "artifact-42".into(),
            capability_digest: [0x33; 32],
            generation: 42,
            epoch,
            session_id: session.into(),
            lease_id: format!("lease-{session}"),
            control_revision: revision,
            protocol_version: 1,
            lease_duration_ms: 1_000,
        }
    }

    fn process() -> ProcessIdentity {
        ProcessIdentity {
            pid: 1234,
            start_token: 99,
            executable_sha256: "a".repeat(64),
        }
    }

    fn verified_session(descriptor: &BindingDescriptor) -> VerifiedSession {
        let context = SessionContext {
            station_id: descriptor.station_id.clone(),
            worker_id: descriptor.worker_id.clone(),
            driver_instance_id: descriptor.driver_instance_id.clone(),
            artifact_id: descriptor.artifact_id.clone(),
            generation: descriptor.generation,
            epoch: descriptor.epoch,
            session_id: descriptor.session_id.clone(),
            lease_id: descriptor.lease_id.clone(),
            control_revision: descriptor.control_revision,
            protocol_version: descriptor.protocol_version,
        };
        let secret = [0x5a; 32];
        let supervisor_nonce = [0x11; 32];
        let runtime_nonce = [0x22; 32];
        let proof = crate::session_auth::create_supervisor_proof(
            "runtime-test-key-v1",
            &secret,
            &context,
            &supervisor_nonce,
            &runtime_nonce,
        )
        .unwrap();
        crate::session_auth::verify_supervisor_proof(
            "runtime-test-key-v1",
            &secret,
            &context,
            &supervisor_nonce,
            &runtime_nonce,
            &proof,
        )
        .unwrap()
    }

    fn activate(registry: &mut ControlBindingRegistry, session: &str) -> ProcessIdentity {
        let identity = process();
        let descriptor = descriptor(session, 1, 1);
        registry.prepare(descriptor.clone()).unwrap();
        registry
            .authenticate_session(session, verified_session(&descriptor))
            .unwrap();
        registry.process_started(session, identity.clone()).unwrap();
        registry.worker_ready(session, &identity).unwrap();
        registry.activate(session, 100).unwrap();
        identity
    }

    #[test]
    fn control_message_replay_guard_is_bounded_and_idempotent() {
        let mut guard = ControlMessageReplayGuard::new(2).unwrap();
        let first_id = [1u8; 16];
        let first_digest = [10u8; 32];
        assert_eq!(
            guard.accept(1, first_id, first_digest),
            Ok(ControlMessageAcceptance::New)
        );
        assert_eq!(
            guard.accept(1, first_id, first_digest),
            Ok(ControlMessageAcceptance::Duplicate)
        );
        assert_eq!(
            guard.accept(1, first_id, [11u8; 32]),
            Err(ControlSyncError::ControlMessageIdConflict)
        );
        assert_eq!(
            guard.accept(3, [3u8; 16], [30u8; 32]),
            Err(ControlSyncError::ControlSequenceGap {
                expected: 2,
                received: 3
            })
        );
        guard.accept(2, [2u8; 16], [20u8; 32]).unwrap();
        guard.accept(3, [3u8; 16], [30u8; 32]).unwrap();
        assert_eq!(guard.last_sequence(), 3);
        assert_eq!(
            guard.accept(1, first_id, first_digest),
            Err(ControlSyncError::StaleControlSequence {
                last: 3,
                received: 1
            })
        );
    }

    #[test]
    fn active_worker_lookup_returns_only_one_live_authenticated_binding() {
        let mut registry = ControlBindingRegistry::new();
        let identity = activate(&mut registry, "session-live");
        let active = registry
            .active_binding_for_worker("bacnet-a", 101)
            .expect("active unexpired binding must be discoverable");
        assert_eq!(active.descriptor.session_id, "session-live");
        assert_eq!(active.process_identity, Some(identity));
        assert!(
            registry
                .active_binding_for_worker("bacnet-a", 1_100)
                .is_none(),
            "expired leases must never be returned"
        );
        assert!(registry
            .active_binding_for_worker("unknown-worker", 101)
            .is_none());
        registry.revoke("session-live").unwrap();
        assert!(
            registry
                .active_binding_for_worker("bacnet-a", 101)
                .is_none(),
            "revoking bindings must not be returned"
        );
    }

    #[test]
    fn active_worker_lookup_fails_closed_on_ambiguous_worker_identity() {
        let mut registry = ControlBindingRegistry::new();
        let mut first = descriptor("session-one", 1, 1);
        first.driver_instance_id = "driver-one".into();
        registry.prepare(first.clone()).unwrap();
        registry
            .authenticate_session("session-one", verified_session(&first))
            .unwrap();
        let first_identity = process();
        registry
            .process_started("session-one", first_identity.clone())
            .unwrap();
        registry
            .worker_ready("session-one", &first_identity)
            .unwrap();
        registry.activate("session-one", 100).unwrap();

        let mut second = descriptor("session-two", 2, 1);
        second.driver_instance_id = "driver-two".into();
        registry.prepare(second.clone()).unwrap();
        registry
            .authenticate_session("session-two", verified_session(&second))
            .unwrap();
        let second_identity = ProcessIdentity {
            pid: 4321,
            ..process()
        };
        registry
            .process_started("session-two", second_identity.clone())
            .unwrap();
        registry
            .worker_ready("session-two", &second_identity)
            .unwrap();
        registry.activate("session-two", 100).unwrap();

        assert!(
            registry
                .active_binding_for_worker("bacnet-a", 101)
                .is_none(),
            "ambiguous Worker IDs must not select an arbitrary session"
        );
    }

    #[test]
    fn binding_requires_prepare_verified_process_ready_then_activate() {
        let mut registry = ControlBindingRegistry::new();
        let identity = process();
        let descriptor = descriptor("s1", 1, 1);
        registry.prepare(descriptor.clone()).unwrap();
        assert!(!registry.admits("s1", "bacnet-a", 42, 1, 101));
        assert_eq!(
            registry.process_started("s1", identity.clone()),
            Err(ControlSyncError::SessionNotAuthenticated)
        );
        registry
            .authenticate_session("s1", verified_session(&descriptor))
            .unwrap();
        registry.process_started("s1", identity.clone()).unwrap();
        assert!(!registry.admits("s1", "bacnet-a", 42, 1, 101));
        registry.worker_ready("s1", &identity).unwrap();
        assert!(!registry.admits("s1", "bacnet-a", 42, 1, 101));
        registry.activate("s1", 100).unwrap();
        assert!(registry.admits("s1", "bacnet-a", 42, 1, 101));
    }

    #[test]
    fn rejects_verified_session_bound_to_another_generation_or_session() {
        let mut registry = ControlBindingRegistry::new();
        let expected = descriptor("s1", 1, 1);
        registry.prepare(expected.clone()).unwrap();
        let mut wrong = descriptor("s1", 1, 1);
        wrong.epoch = 2;
        assert_eq!(
            registry.authenticate_session("s1", verified_session(&wrong)),
            Err(ControlSyncError::SessionContextMismatch)
        );
        let mut wrong_lease = expected.clone();
        wrong_lease.lease_id = "another-supervisor-lease".into();
        assert_eq!(
            registry.authenticate_session("s1", verified_session(&wrong_lease)),
            Err(ControlSyncError::SessionContextMismatch)
        );
        assert_eq!(
            registry.process_started("s1", process()),
            Err(ControlSyncError::SessionNotAuthenticated)
        );
    }

    #[test]
    fn duplicate_session_authentication_is_rejected() {
        let mut registry = ControlBindingRegistry::new();
        let descriptor = descriptor("s1", 1, 1);
        registry.prepare(descriptor.clone()).unwrap();
        registry
            .authenticate_session("s1", verified_session(&descriptor))
            .unwrap();
        assert_eq!(
            registry.authenticate_session("s1", verified_session(&descriptor)),
            Err(ControlSyncError::SessionAlreadyAuthenticated)
        );
    }

    #[test]
    fn rejects_wrong_process_identity_even_when_pid_matches() {
        let mut registry = ControlBindingRegistry::new();
        let identity = process();
        let descriptor = descriptor("s1", 1, 1);
        registry.prepare(descriptor.clone()).unwrap();
        registry
            .authenticate_session("s1", verified_session(&descriptor))
            .unwrap();
        registry.process_started("s1", identity.clone()).unwrap();
        let mut reused_pid = identity;
        reused_pid.start_token += 1;
        assert_eq!(
            registry.worker_ready("s1", &reused_pid),
            Err(ControlSyncError::ProcessIdentityMismatch)
        );
        assert_eq!(
            registry.snapshot("s1").unwrap().state,
            BindingState::Launching
        );
    }

    #[test]
    fn rejects_stale_control_revision_and_non_increasing_epoch() {
        let mut registry = ControlBindingRegistry::new();
        let identity = process();
        let first_descriptor = descriptor("s1", 5, 7);
        registry.prepare(first_descriptor.clone()).unwrap();
        registry
            .authenticate_session("s1", verified_session(&first_descriptor))
            .unwrap();
        registry.process_started("s1", identity.clone()).unwrap();
        assert!(matches!(
            registry.prepare(descriptor("s2", 5, 8)),
            Err(ControlSyncError::StaleControlRevision { .. })
        ));
        registry.revoke("s1").unwrap();
        registry.confirm_process_reaped("s1", &identity).unwrap();
        assert!(matches!(
            registry.prepare(descriptor("s2", 6, 7)),
            Err(ControlSyncError::EpochMustIncrease { .. })
        ));
    }

    #[test]
    fn lease_expiry_fences_frames_and_does_not_release_driver_reservation() {
        let mut registry = ControlBindingRegistry::new();
        let identity = activate(&mut registry, "s1");
        assert!(registry.admits("s1", "bacnet-a", 42, 1, 1_099));
        assert!(!registry.admits("s1", "bacnet-a", 42, 1, 1_100));
        assert_eq!(
            registry.snapshot("s1").unwrap().state,
            BindingState::Expired
        );
        assert!(matches!(
            registry.prepare(descriptor("s2", 2, 2)),
            Err(ControlSyncError::DriverInstanceBusy(_))
        ));
        registry.revoke("s1").unwrap();
        registry.confirm_process_reaped("s1", &identity).unwrap();
        registry.prepare(descriptor("s2", 2, 2)).unwrap();
    }

    #[test]
    fn owner_expiry_sweep_returns_binding_and_fences_it_until_reap() {
        let mut registry = ControlBindingRegistry::new();
        let identity = activate(&mut registry, "s1");
        assert!(registry.take_expired_active_bindings(1_099).is_empty());
        let expired = registry.take_expired_active_bindings(1_100);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].descriptor.session_id, "s1");
        assert_eq!(expired[0].state, BindingState::Expired);
        assert!(registry.take_expired_active_bindings(1_101).is_empty());
        registry.revoke("s1").unwrap();
        assert!(matches!(
            registry.prepare(descriptor("s2", 2, 2)),
            Err(ControlSyncError::DriverInstanceBusy(_))
        ));
        registry.confirm_process_reaped("s1", &identity).unwrap();
    }

    #[test]
    fn revoke_immediately_blocks_admission_but_keeps_exclusive_owner_until_reap() {
        let mut registry = ControlBindingRegistry::new();
        let identity = activate(&mut registry, "s1");
        registry.revoke("s1").unwrap();
        assert!(!registry.admits("s1", "bacnet-a", 42, 1, 101));
        assert!(matches!(
            registry.prepare(descriptor("s2", 2, 2)),
            Err(ControlSyncError::DriverInstanceBusy(_))
        ));
        registry.confirm_process_reaped("s1", &identity).unwrap();
        registry.prepare(descriptor("s2", 2, 2)).unwrap();
    }

    #[test]
    fn duplicate_and_stale_lease_renewals_are_rejected() {
        let mut registry = ControlBindingRegistry::new();
        activate(&mut registry, "s1");
        assert_eq!(
            registry.renew_lease("s1", 1, 200),
            Err(ControlSyncError::LeaseRevisionMustIncrease {
                current: 1,
                received: 1
            })
        );
        registry.renew_lease("s1", 2, 200).unwrap();
        assert!(registry.admits("s1", "bacnet-a", 42, 1, 1_199));
        assert!(!registry.admits("s1", "bacnet-a", 42, 1, 1_200));
    }

    #[test]
    fn unknown_session_and_invalid_descriptor_fail_closed() {
        let mut registry = ControlBindingRegistry::new();
        assert_eq!(
            registry.revoke("missing"),
            Err(ControlSyncError::UnknownSession("missing".into()))
        );
        let mut invalid = descriptor("s1", 1, 1);
        invalid.lease_duration_ms = 0;
        assert_eq!(
            registry.prepare(invalid),
            Err(ControlSyncError::InvalidDescriptor)
        );
        let mut reused_identity = descriptor("s2", 2, 2);
        reused_identity.lease_id = reused_identity.session_id.clone();
        assert_eq!(
            registry.prepare(reused_identity),
            Err(ControlSyncError::InvalidDescriptor)
        );
    }

    #[test]
    fn old_generation_and_epoch_are_never_admitted() {
        let mut registry = ControlBindingRegistry::new();
        activate(&mut registry, "s1");
        assert!(!registry.admits("s1", "bacnet-a", 41, 1, 101));
        assert!(!registry.admits("s1", "bacnet-a", 42, 0, 101));
        assert!(!registry.admits("s1", "other-worker", 42, 1, 101));
    }

    #[test]
    fn expired_lease_cannot_be_renewed_or_reactivated() {
        let mut registry = ControlBindingRegistry::new();
        activate(&mut registry, "s1");
        assert!(!registry.admits("s1", "bacnet-a", 42, 1, 1_100));
        assert!(matches!(
            registry.renew_lease("s1", 2, 1_101),
            Err(ControlSyncError::InvalidTransition {
                state: BindingState::Expired,
                operation: "renew_lease"
            })
        ));
        assert!(matches!(
            registry.activate("s1", 1_101),
            Err(ControlSyncError::InvalidTransition {
                state: BindingState::Expired,
                operation: "activate"
            })
        ));
    }

    #[test]
    fn lease_cannot_be_renewed_after_deadline_even_without_admission_probe() {
        let mut registry = ControlBindingRegistry::new();
        activate(&mut registry, "s1");
        assert!(matches!(
            registry.renew_lease("s1", 2, 1_100),
            Err(ControlSyncError::InvalidTransition {
                state: BindingState::Expired,
                operation: "renew_lease"
            })
        ));
        assert_eq!(
            registry.snapshot("s1").unwrap().state,
            BindingState::Expired
        );
    }

    #[test]
    fn process_reap_must_match_original_verified_identity() {
        let mut registry = ControlBindingRegistry::new();
        let identity = activate(&mut registry, "s1");
        registry.revoke("s1").unwrap();
        let mut different_process = identity.clone();
        different_process.pid += 1;
        assert_eq!(
            registry.confirm_process_reaped("s1", &different_process),
            Err(ControlSyncError::ProcessIdentityMismatch)
        );
        assert_eq!(
            registry.snapshot("s1").unwrap().state,
            BindingState::Revoking
        );
        registry.confirm_process_reaped("s1", &identity).unwrap();
    }
}

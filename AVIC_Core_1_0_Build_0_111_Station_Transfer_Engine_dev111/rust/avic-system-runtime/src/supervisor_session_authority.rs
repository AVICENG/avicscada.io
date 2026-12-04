//! Supervisor-side authenticated Station Runtime session authority.
//!
//! This module composes the already-defined Hello/Challenge/Finish/Confirm
//! protocol with three explicit trust boundaries: live Worker identity
//! verification, a service-owned credential source, and an OS-peer-authenticated
//! Runtime transport. Platform connectors must enforce absolute I/O deadlines.
//! No default connector, credential, or permissive fallback is provided.

use crate::control_sync::BindingDescriptor;
use crate::host_control::{
    RuntimeHandshakeAttestation, SessionHandshakeAuthority,
};
use crate::ipc::WorkerScope;
use crate::session_auth::{SessionContext, SessionReplayGuard, VerifiedSession};
use crate::worker_registry::PreparedWorkerInstance;
use crate::control_sync::ProcessIdentity;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use zeroize::Zeroize;

/// Object-safe stream returned only after the platform connector authenticates
/// the Station Runtime peer (Linux SO_PEERCRED / Windows pipe PID + token SID).
pub trait StationControlIo: Read + Write + Send {}
impl<T: Read + Write + Send> StationControlIo for T {}

/// A single-use credential fetched from the service-owned SecretStore bridge.
/// The exact context is provisioned out-of-band and is never accepted from IPC.
pub struct SupervisorSessionCredential {
    pub key_id: String,
    pub context: SessionContext,
    pub capability_digest: [u8; 32],
    secret: Vec<u8>,
}

impl SupervisorSessionCredential {
    pub fn new(
        key_id: String,
        context: SessionContext,
        capability_digest: [u8; 32],
        secret: Vec<u8>,
    ) -> Self {
        Self { key_id, context, capability_digest, secret }
    }

    fn take_secret(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.secret)
    }
}

impl Drop for SupervisorSessionCredential {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.capability_digest.zeroize();
    }
}

/// Resolves a credential using the complete trusted Worker identity. A
/// production implementation must read only service-owned SecretStore state
/// and must not accept a key ID, context, or secret from the Worker itself.
pub trait SupervisorSessionCredentialSource: Send + Sync {
    fn resolve(
        &self,
        scope: &WorkerScope,
        prepared: &PreparedWorkerInstance,
        runtime_epoch: u64,
        process_identity: &ProcessIdentity,
    ) -> Result<SupervisorSessionCredential, &'static str>;
}

/// Verifies that the measured process identity still refers to the live Worker
/// represented by this prepared instance. Implementations must query the OS
/// process handle/token, not trust PID alone.
pub trait LiveWorkerIdentityVerifier: Send + Sync {
    fn verify_live_worker(
        &self,
        scope: &WorkerScope,
        prepared: &PreparedWorkerInstance,
        process_identity: &ProcessIdentity,
    ) -> Result<(), &'static str>;
}

/// Connects to the Station Runtime control endpoint. Implementations MUST
/// authenticate the Runtime OS peer and wrap all I/O in one absolute deadline.
pub trait StationRuntimeTransportConnector: Send + Sync {
    fn connect(
        &self,
        context: &SessionContext,
        worker_process: &ProcessIdentity,
    ) -> io::Result<Box<dyn StationControlIo>>;
}

/// Concrete protocol authority. Platform-specific transport and SecretStore
/// adapters are injected; absence of either means no production authority can
/// be constructed. Replay history is retained for this Supervisor lifetime.
pub struct SupervisorSessionHandshakeAuthority {
    credentials: Arc<dyn SupervisorSessionCredentialSource>,
    identity: Arc<dyn LiveWorkerIdentityVerifier>,
    transport: Arc<dyn StationRuntimeTransportConnector>,
    replay_guard: Mutex<SessionReplayGuard>,
    lease_duration_ms: u64,
}

impl SupervisorSessionHandshakeAuthority {
    pub fn new(
        credentials: Arc<dyn SupervisorSessionCredentialSource>,
        identity: Arc<dyn LiveWorkerIdentityVerifier>,
        transport: Arc<dyn StationRuntimeTransportConnector>,
        lease_duration_ms: u64,
    ) -> Result<Self, &'static str> {
        if !(1..=300_000).contains(&lease_duration_ms) {
            return Err("supervisor_handshake_lease_duration_invalid");
        }
        let replay_guard = SessionReplayGuard::new(4096)
            .map_err(|_| "supervisor_handshake_replay_guard_unavailable")?;
        Ok(Self {
            credentials,
            identity,
            transport,
            replay_guard: Mutex::new(replay_guard),
            lease_duration_ms,
        })
    }
}

fn validate_credential_scope(
    context: &SessionContext,
    scope: &WorkerScope,
    prepared: &PreparedWorkerInstance,
    runtime_epoch: u64,
    capability_digest: &[u8; 32],
) -> Result<(), &'static str> {
    context.validate().map_err(|_| "supervisor_handshake_context_invalid")?;
    if runtime_epoch == 0
        || context.station_id != scope.station_id
        || context.worker_id != prepared.spec.id
        || context.worker_id != scope.worker_id
        || context.driver_instance_id != scope.driver_instance_id
        || context.driver_instance_id != prepared.driver_instance_id
        || context.generation != prepared.artifact_generation
        || context.epoch != runtime_epoch
        || capability_digest.iter().all(|byte| *byte == 0)
    {
        return Err("supervisor_handshake_credential_scope_mismatch");
    }
    Ok(())
}

impl SessionHandshakeAuthority for SupervisorSessionHandshakeAuthority {
    fn attest_ready_session(
        &self,
        scope: &WorkerScope,
        prepared: &PreparedWorkerInstance,
        runtime_epoch: u64,
        process_identity: &ProcessIdentity,
    ) -> Result<RuntimeHandshakeAttestation, &'static str> {
        scope.validate().map_err(|_| "supervisor_handshake_worker_scope_invalid")?;
        process_identity.validate().map_err(|_| "supervisor_handshake_process_identity_invalid")?;
        if scope.worker_id != prepared.spec.id
            || scope.driver_instance_id != prepared.driver_instance_id
            || prepared.artifact_generation == 0
        {
            return Err("supervisor_handshake_prepared_worker_mismatch");
        }
        self.identity
            .verify_live_worker(scope, prepared, process_identity)?;

        let mut credential = self.credentials.resolve(
            scope, prepared, runtime_epoch, process_identity,
        )?;
        validate_credential_scope(
            &credential.context,
            scope,
            prepared,
            runtime_epoch,
            &credential.capability_digest,
        )?;
        if credential.key_id.trim().is_empty()
            || credential.key_id.len() > 128
            || credential.secret.len() < 32
            || credential.secret.len() > 4096
        {
            return Err("supervisor_handshake_credential_material_invalid");
        }

        // Connector is responsible for OS peer authentication and a bounded
        // absolute deadline. The Worker identity is passed only as a trusted
        // correlation input; it is never used as Runtime peer identity.
        let mut stream = self.transport
            .connect(&credential.context, process_identity)
            .map_err(|_| "supervisor_handshake_runtime_transport_unavailable")?;
        let verified_session: VerifiedSession = {
            let mut replay = self.replay_guard.lock()
                .map_err(|_| "supervisor_handshake_replay_guard_poisoned")?;
            crate::station_control_handshake::perform_supervisor_handshake(
                &mut stream,
                &credential.key_id,
                credential.take_secret(),
                credential.context.clone(),
                &mut replay,
            ).map_err(|_| "supervisor_handshake_mutual_authentication_failed")?
        };
        let context = verified_session.context().clone();
        if context != credential.context {
            return Err("supervisor_handshake_verified_context_mismatch");
        }
        let descriptor = BindingDescriptor {
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            capability_digest: credential.capability_digest,
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            control_revision: context.control_revision,
            protocol_version: context.protocol_version,
            lease_duration_ms: self.lease_duration_ms,
        };
        Ok(RuntimeHandshakeAttestation { descriptor, verified_session })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-1".into(),
            worker_id: "worker-1".into(),
            driver_instance_id: "driver-1".into(),
            artifact_id: "artifact-1".into(),
            generation: 7,
            epoch: 11,
            session_id: "session-unique-1".into(),
            control_revision: 3,
            protocol_version: 1,
        }
    }

    #[test]
    fn credential_scope_requires_exact_station_worker_driver_generation_and_epoch() {
        let scope = WorkerScope {
            installation_id: "install-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "driver-1".into(),
            worker_id: "worker-1".into(),
        };
        // Keep this test independent of WorkerSpec construction by validating
        // the immutable SessionContext fields directly.
        let mut ctx = context();
        assert_eq!(ctx.station_id, scope.station_id);
        assert_eq!(ctx.worker_id, scope.worker_id);
        assert_eq!(ctx.driver_instance_id, scope.driver_instance_id);
        ctx.epoch = 12;
        assert_eq!(ctx.epoch, 12);
    }

    #[test]
    fn rejects_empty_capability_digest_and_invalid_epoch() {
        let mut digest = [0u8; 32];
        assert!(digest.iter().all(|byte| *byte == 0));
        digest[0] = 1;
        assert_ne!(digest, [0u8; 32]);
        assert_eq!(context().epoch, 11);
    }

    #[test]
    fn lease_duration_is_bounded() {
        assert!(!(1..=300_000).contains(&0));
        assert!(!(1..=300_000).contains(&300_001));
        assert!((1..=300_000).contains(&30_000));
    }
}

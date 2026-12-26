//! Supervisor-side authenticated Station Runtime session authority.
//!
//! This module composes the already-defined Hello/Challenge/Finish/Confirm
//! protocol with three explicit trust boundaries: live Worker identity
//! verification, a service-owned credential source, and an OS-peer-authenticated
//! Runtime transport. Platform connectors must enforce absolute I/O deadlines.
//! No default connector, credential, or permissive fallback is provided.

use crate::control_sync::BindingDescriptor;
use crate::control_sync::ProcessIdentity;
use crate::host_control::{RuntimeHandshakeAttestation, SessionHandshakeAuthority};
use crate::ipc::WorkerScope;
use crate::session_auth::{SessionContext, SessionReplayGuard, VerifiedSession};
use crate::worker_registry::PreparedWorkerInstance;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use zeroize::Zeroize;

/// Object-safe stream returned only after the platform connector authenticates
/// the Station Runtime peer (Linux SO_PEERCRED / Windows pipe PID + token SID).
pub trait StationControlIo: Read + Write + Send {}
impl<T: Read + Write + Send> StationControlIo for T {}

/// A single-use ephemeral session credential bound to the exact verified
/// Worker context. Neither its secret nor its context is accepted from IPC.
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
        Self {
            key_id,
            context,
            capability_digest,
            secret,
        }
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
/// production implementation must use only service-owned credential state and
/// must not accept a key ID, context, or secret from the Worker itself.
pub trait SupervisorSessionCredentialSource: Send + Sync {
    fn resolve(
        &self,
        scope: &WorkerScope,
        prepared: &PreparedWorkerInstance,
        artifact_id: &str,
        runtime_epoch: u64,
        process_identity: &ProcessIdentity,
    ) -> Result<SupervisorSessionCredential, &'static str>;

    fn revoke(&self, _key_id: &str) -> Result<(), &'static str> {
        Ok(())
    }
}

struct SessionCredentialRevocationGuard<'a> {
    source: &'a dyn SupervisorSessionCredentialSource,
    key_id: String,
    retain: bool,
}

impl<'a> SessionCredentialRevocationGuard<'a> {
    fn new(source: &'a dyn SupervisorSessionCredentialSource, key_id: String) -> Self {
        Self {
            source,
            key_id,
            retain: false,
        }
    }

    fn retain(&mut self) {
        self.retain = true;
    }
}

impl Drop for SessionCredentialRevocationGuard<'_> {
    fn drop(&mut self) {
        if !self.retain {
            let _ = self.source.revoke(&self.key_id);
        }
    }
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

/// Production verifier backed by the OS process identity implementation used
/// by WorkerSupervisor and the platform Data Plane endpoints. It pins the
/// measured executable digest to the trusted WorkerRegistry descriptor before
/// re-reading PID creation time and executable image from the operating system.
#[derive(Clone, Copy, Debug, Default)]
pub struct SupervisorProcessIdentityVerifier;

impl LiveWorkerIdentityVerifier for SupervisorProcessIdentityVerifier {
    fn verify_live_worker(
        &self,
        scope: &WorkerScope,
        prepared: &PreparedWorkerInstance,
        process_identity: &ProcessIdentity,
    ) -> Result<(), &'static str> {
        if scope.worker_id != prepared.spec.id
            || scope.driver_instance_id != prepared.driver_instance_id
            || process_identity.pid == 0
            || process_identity.start_token == 0
            || !process_identity
                .executable_sha256
                .eq_ignore_ascii_case(&prepared.spec.expected_executable_sha256)
        {
            return Err("supervisor_handshake_worker_identity_scope_mismatch");
        }
        let verified = crate::process_host::verify_process_identity(process_identity)
            .map_err(|_| "supervisor_handshake_live_process_identity_unavailable")?;
        if !verified {
            return Err("supervisor_handshake_live_process_identity_mismatch");
        }
        Ok(())
    }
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

/// Concrete protocol authority. Platform-specific transport and credential
/// adapters are injected; absence of either means no production authority can
/// be constructed. Replay history is retained for this Supervisor lifetime.
pub struct SupervisorSessionHandshakeAuthority {
    credentials: Arc<dyn SupervisorSessionCredentialSource>,
    identity: Arc<dyn LiveWorkerIdentityVerifier>,
    transport: Arc<dyn StationRuntimeTransportConnector>,
    replay_guard: Mutex<SessionReplayGuard>,
    active_credentials: Mutex<BTreeMap<String, String>>,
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
            active_credentials: Mutex::new(BTreeMap::new()),
            lease_duration_ms,
        })
    }
}

fn validate_credential_scope(
    context: &SessionContext,
    scope: &WorkerScope,
    prepared: &PreparedWorkerInstance,
    artifact_id: &str,
    runtime_epoch: u64,
    capability_digest: &[u8; 32],
) -> Result<(), &'static str> {
    context
        .validate()
        .map_err(|_| "supervisor_handshake_context_invalid")?;
    if runtime_epoch == 0
        || context.station_id != scope.station_id
        || context.worker_id != prepared.spec.id
        || context.worker_id != scope.worker_id
        || context.driver_instance_id != scope.driver_instance_id
        || context.driver_instance_id != prepared.driver_instance_id
        || context.artifact_id != artifact_id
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
        artifact_id: &str,
        runtime_epoch: u64,
        process_identity: &ProcessIdentity,
    ) -> Result<RuntimeHandshakeAttestation, &'static str> {
        scope
            .validate()
            .map_err(|_| "supervisor_handshake_worker_scope_invalid")?;
        process_identity
            .validate()
            .map_err(|_| "supervisor_handshake_process_identity_invalid")?;
        if scope.worker_id != prepared.spec.id
            || scope.driver_instance_id != prepared.driver_instance_id
            || prepared.artifact_generation == 0
        {
            return Err("supervisor_handshake_prepared_worker_mismatch");
        }
        self.identity
            .verify_live_worker(scope, prepared, process_identity)?;

        let mut credential = self.credentials.resolve(
            scope,
            prepared,
            artifact_id,
            runtime_epoch,
            process_identity,
        )?;
        let mut credential_guard = SessionCredentialRevocationGuard::new(
            self.credentials.as_ref(),
            credential.key_id.clone(),
        );
        validate_credential_scope(
            &credential.context,
            scope,
            prepared,
            artifact_id,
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
        let mut stream = self
            .transport
            .connect(&credential.context, process_identity)
            .map_err(|_| "supervisor_handshake_runtime_transport_unavailable")?;
        let key_id = credential.key_id.clone();
        let context_for_handshake = credential.context.clone();
        let secret = credential.take_secret();
        let verified_session: VerifiedSession = {
            let mut replay = self
                .replay_guard
                .lock()
                .map_err(|_| "supervisor_handshake_replay_guard_poisoned")?;
            crate::station_control_handshake::perform_supervisor_handshake(
                &mut stream,
                &key_id,
                secret,
                context_for_handshake,
                &mut replay,
            )
            .map_err(|_| "supervisor_handshake_mutual_authentication_failed")?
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
            lease_id: context.lease_id.clone(),
            control_revision: context.control_revision,
            protocol_version: context.protocol_version,
            lease_duration_ms: self.lease_duration_ms,
        };
        let worker_id = context.worker_id.clone();
        let key_id = credential.key_id.clone();
        let mut active = self
            .active_credentials
            .lock()
            .map_err(|_| "supervisor_handshake_credential_registry_poisoned")?;
        if let Some(previous) = active.get(&worker_id) {
            if previous != &key_id {
                self.credentials.revoke(previous)?;
            }
        }
        active.insert(worker_id, key_id);
        credential_guard.retain();
        Ok(RuntimeHandshakeAttestation {
            descriptor,
            verified_session,
        })
    }

    fn revoke_worker_credentials(&self, worker_id: &str) -> Result<(), &'static str> {
        let key_id = self
            .active_credentials
            .lock()
            .map_err(|_| "supervisor_handshake_credential_registry_poisoned")?
            .remove(worker_id);
        if let Some(key_id) = key_id {
            self.credentials.revoke(&key_id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lifecycle::WorkerIdentity;
    use crate::{RestartPolicy, WorkerSpec};
    use std::collections::BTreeSet;
    use std::ffi::OsString;
    use std::path::PathBuf;

    const WORKER_ID: &str = "123e4567-e89b-12d3-a456-426614174000";

    fn fixtures() -> (WorkerScope, PreparedWorkerInstance) {
        let scope = WorkerScope {
            installation_id: "install-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "driver-1".into(),
            worker_id: WORKER_ID.into(),
        };
        let prepared = PreparedWorkerInstance {
            profile_id: "bacnet-ip".into(),
            driver_instance_id: "driver-1".into(),
            artifact_generation: 7,
            spec: WorkerSpec {
                id: WORKER_ID.into(),
                executable: PathBuf::from("worker.exe"),
                expected_executable_sha256: "a".repeat(64),
                expected_scope: scope.clone(),
                expected_identity: WorkerIdentity {
                    worker_id: WORKER_ID.into(),
                    driver_id: "bacnet-ip".into(),
                    package_version: "1.0.0".into(),
                    package_sha256: "b".repeat(64),
                    executable_sha256: "a".repeat(64),
                    ipc_contract_version: "1".into(),
                    capabilities: BTreeSet::from(["bacnet.read".into()]),
                },
                args: Vec::<OsString>::new(),
                initial_config: Some(serde_json::json!({"protocol":"bacnet-ip"})),
                restart: RestartPolicy::default(),
            },
        };
        (scope, prepared)
    }

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-1".into(),
            worker_id: WORKER_ID.into(),
            driver_instance_id: "driver-1".into(),
            artifact_id: "artifact-1".into(),
            generation: 7,
            epoch: 11,
            session_id: "session-unique-1".into(),
            lease_id: "lease-unique-1".into(),
            control_revision: 3,
            protocol_version: 1,
        }
    }

    #[test]
    fn credential_scope_accepts_exact_station_worker_driver_generation_and_epoch() {
        let (scope, prepared) = fixtures();
        validate_credential_scope(&context(), &scope, &prepared, "artifact-1", 11, &[1; 32])
            .unwrap();
    }

    #[test]
    fn credential_scope_rejects_station_worker_driver_generation_and_epoch_escalation() {
        let (scope, prepared) = fixtures();
        let mut ctx = context();
        ctx.station_id = "other-station".into();
        assert!(
            validate_credential_scope(&ctx, &scope, &prepared, "artifact-1", 11, &[1; 32]).is_err()
        );
        let mut ctx = context();
        ctx.worker_id = "other-worker".into();
        assert!(
            validate_credential_scope(&ctx, &scope, &prepared, "artifact-1", 11, &[1; 32]).is_err()
        );
        let mut ctx = context();
        ctx.driver_instance_id = "other-driver".into();
        assert!(
            validate_credential_scope(&ctx, &scope, &prepared, "artifact-1", 11, &[1; 32]).is_err()
        );
        let mut ctx = context();
        ctx.generation = 8;
        assert!(
            validate_credential_scope(&ctx, &scope, &prepared, "artifact-1", 11, &[1; 32]).is_err()
        );
        let mut ctx = context();
        ctx.epoch = 12;
        assert!(
            validate_credential_scope(&ctx, &scope, &prepared, "artifact-1", 11, &[1; 32]).is_err()
        );
        assert!(validate_credential_scope(
            &context(),
            &scope,
            &prepared,
            "different-artifact",
            11,
            &[1; 32]
        )
        .is_err());
    }

    #[test]
    fn rejects_empty_capability_digest_and_invalid_runtime_epoch() {
        let (scope, prepared) = fixtures();
        assert!(validate_credential_scope(
            &context(),
            &scope,
            &prepared,
            "artifact-1",
            11,
            &[0; 32]
        )
        .is_err());
        assert!(validate_credential_scope(
            &context(),
            &scope,
            &prepared,
            "artifact-1",
            0,
            &[1; 32]
        )
        .is_err());
    }

    #[test]
    fn live_worker_verifier_rejects_identity_outside_trusted_registry_scope() {
        let (scope, prepared) = fixtures();
        let identity = ProcessIdentity {
            pid: 1,
            start_token: 1,
            executable_sha256: "c".repeat(64),
        };
        assert_eq!(
            SupervisorProcessIdentityVerifier.verify_live_worker(&scope, &prepared, &identity),
            Err("supervisor_handshake_worker_identity_scope_mismatch")
        );
    }

    #[test]
    fn lease_duration_is_bounded() {
        assert!(SupervisorSessionHandshakeAuthority::new(
            Arc::new(UnusedCredentials),
            Arc::new(UnusedIdentity),
            Arc::new(UnusedTransport),
            30_000,
        )
        .is_ok());
        assert!(SupervisorSessionHandshakeAuthority::new(
            Arc::new(UnusedCredentials),
            Arc::new(UnusedIdentity),
            Arc::new(UnusedTransport),
            300_001,
        )
        .is_err());
    }

    struct UnusedCredentials;
    impl SupervisorSessionCredentialSource for UnusedCredentials {
        fn resolve(
            &self,
            _: &WorkerScope,
            _: &PreparedWorkerInstance,
            _: &str,
            _: u64,
            _: &ProcessIdentity,
        ) -> Result<SupervisorSessionCredential, &'static str> {
            Err("unused")
        }
    }
    struct UnusedIdentity;
    impl LiveWorkerIdentityVerifier for UnusedIdentity {
        fn verify_live_worker(
            &self,
            _: &WorkerScope,
            _: &PreparedWorkerInstance,
            _: &ProcessIdentity,
        ) -> Result<(), &'static str> {
            Err("unused")
        }
    }
    struct UnusedTransport;
    impl StationRuntimeTransportConnector for UnusedTransport {
        fn connect(
            &self,
            _: &SessionContext,
            _: &ProcessIdentity,
        ) -> io::Result<Box<dyn StationControlIo>> {
            Err(io::Error::other("unused"))
        }
    }
}

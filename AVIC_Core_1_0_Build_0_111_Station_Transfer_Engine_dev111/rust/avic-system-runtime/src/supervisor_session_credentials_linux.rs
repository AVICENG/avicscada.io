//! Linux Supervisor credential source backed by the service-owned Station Control SecretStore.
//!
//! The key ID is a deterministic selector over the complete immutable Worker
//! scope and deployment generation. The stored record supplies the session ID,
//! control revision, capability digest and secret; none are accepted from IPC.
//! Deployment must provision the same record into the Station Runtime SecretStore
//! before staged activation is allowed to reach READY.

use crate::control_sync::ProcessIdentity;
use crate::host_control::{
    DriverAdmissionAuthority, HostControlProvisioningDeps, HostPlatformEndpointAdapter,
    SessionHandshakeAuthority,
};
use crate::ipc::WorkerScope;
use crate::station_control_handshake::StationControlSecretStore;
use crate::station_control_secret_store_linux::LinuxStationControlSecretStore;
use crate::station_control_service::HostStationRuntimeControlAdapter;
use crate::supervisor_session_authority::{
    LiveWorkerIdentityVerifier, SupervisorProcessIdentityVerifier, SupervisorSessionCredential,
    SupervisorSessionCredentialSource, SupervisorSessionHandshakeAuthority,
};
use crate::supervisor_station_transport_linux::{
    LinuxStationRuntimeTransportConfig, LinuxStationRuntimeTransportConnector,
};
use crate::worker_registry::PreparedWorkerInstance;
use crate::worker_uds::{
    WorkerUdsDataPlaneEndpointAdapter, WorkerUdsEndpointManager, WorkerUdsRuntimeDirectory,
};
use crate::station_artifact_resolver::TrustStoreConfig;
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use zeroize::Zeroize;

/// Immutable startup inputs for a complete Linux Host provisioning composition.
/// All filesystem roots and peer identities must be resolved by the service
/// launcher; none of these values may come from Host Control request bodies.
pub struct LinuxHostProvisioningConfig {
    pub trust_store: TrustStoreConfig,
    pub secret_store_root: PathBuf,
    pub secret_store_owner_uid: u32,
    pub runtime_transport: LinuxStationRuntimeTransportConfig,
    pub worker_runtime_directory: WorkerUdsRuntimeDirectory,
    pub lease_duration_ms: u64,
}

/// Compose the signed Station Artifact resolver, service-owned credential
/// source, OS-verified Runtime handshake, UDS endpoint manager and the exact
/// Station Runtime owner client into the production Host dependency bundle.
pub fn build_linux_host_control_provisioning_deps(
    config: LinuxHostProvisioningConfig,
    admission_authority: Box<dyn DriverAdmissionAuthority>,
    runtime_client: HostStationRuntimeControlAdapter,
) -> io::Result<HostControlProvisioningDeps> {
    let handshake_authority = build_linux_supervisor_session_handshake_authority(
        &config.secret_store_root,
        config.secret_store_owner_uid,
        config.runtime_transport,
        config.lease_duration_ms,
    )?;
    let endpoint_registry = Arc::new(Mutex::new(
        WorkerUdsEndpointManager::new_with_runtime_directory(
            config.worker_runtime_directory,
        ),
    ));
    let endpoint_manager = Box::new(HostPlatformEndpointAdapter::with_runtime_client(
        Box::new(WorkerUdsDataPlaneEndpointAdapter::new(endpoint_registry)),
        &runtime_client,
    ));
    HostControlProvisioningDeps::with_filesystem_manifest_trust(
        config.trust_store,
        admission_authority,
        handshake_authority,
        endpoint_manager,
        Box::new(runtime_client),
    )
    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

/// Derive the opaque SecretStore selector for one exact Worker Artifact epoch.
/// The digest prevents path characters or user-controlled identifiers from
/// becoming filesystem path components.
pub fn station_control_credential_key_id(
    scope: &WorkerScope,
    artifact_id: &str,
    artifact_generation: u64,
    runtime_epoch: u64,
) -> Result<String, &'static str> {
    if scope.validate().is_err()
        || artifact_id.trim().is_empty()
        || artifact_id.len() > 128
        || artifact_generation == 0
        || runtime_epoch == 0
    {
        return Err("supervisor_credential_selector_invalid");
    }
    let identity = serde_json::to_vec(&(
        &scope.installation_id,
        &scope.project_id,
        &scope.station_id,
        &scope.driver_instance_id,
        &scope.worker_id,
        artifact_id,
        artifact_generation,
        runtime_epoch,
    ))
    .map_err(|_| "supervisor_credential_selector_invalid")?;
    let digest = Sha256::digest(identity);
    let mut encoded = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        write!(&mut encoded, "{byte:02x}").map_err(|_| "supervisor_credential_selector_invalid")?;
    }
    Ok(format!("sctl-{encoded}"))
}

/// Service-owned Linux SecretStore lookup. It accepts only the key selector
/// derived from the verified Worker scope and checks every identity field in
/// the stored SessionContext before releasing any secret material.
pub struct LinuxSupervisorSessionCredentialSource {
    store: Arc<LinuxStationControlSecretStore>,
}

impl LinuxSupervisorSessionCredentialSource {
    pub fn new(store: Arc<LinuxStationControlSecretStore>) -> Self {
        Self { store }
    }
}

/// Construct the complete Linux Supervisor-side mutual-authentication
/// authority from service-pinned SecretStore and Runtime peer identity inputs.
/// The matching Station Runtime SecretStore must contain the same provisioned
/// key record; absent or mismatched records fail closed during READY.
pub fn build_linux_supervisor_session_handshake_authority(
    secret_store_root: impl AsRef<Path>,
    owner_uid: u32,
    transport_config: LinuxStationRuntimeTransportConfig,
    lease_duration_ms: u64,
) -> io::Result<Arc<dyn SessionHandshakeAuthority>> {
    let store = Arc::new(LinuxStationControlSecretStore::open(
        secret_store_root,
        owner_uid,
    )?);
    let credentials = Arc::new(LinuxSupervisorSessionCredentialSource::new(store));
    let identity: Arc<dyn LiveWorkerIdentityVerifier> = Arc::new(SupervisorProcessIdentityVerifier);
    let transport = Arc::new(LinuxStationRuntimeTransportConnector::new(
        transport_config,
    )?);
    let authority = SupervisorSessionHandshakeAuthority::new(
        credentials,
        identity,
        transport,
        lease_duration_ms,
    )
    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    Ok(Arc::new(authority))
}

impl SupervisorSessionCredentialSource for LinuxSupervisorSessionCredentialSource {
    fn resolve(
        &self,
        scope: &WorkerScope,
        prepared: &PreparedWorkerInstance,
        artifact_id: &str,
        runtime_epoch: u64,
        process_identity: &ProcessIdentity,
    ) -> Result<SupervisorSessionCredential, &'static str> {
        if scope.worker_id != prepared.spec.id
            || scope.driver_instance_id != prepared.driver_instance_id
            || scope != &prepared.spec.expected_scope
            || process_identity.pid == 0
            || process_identity.start_token == 0
            || !process_identity
                .executable_sha256
                .eq_ignore_ascii_case(&prepared.spec.expected_executable_sha256)
        {
            return Err("supervisor_credential_worker_scope_mismatch");
        }
        let key_id = station_control_credential_key_id(
            scope,
            artifact_id,
            prepared.artifact_generation,
            runtime_epoch,
        )?;
        let stored = self
            .store
            .load(&key_id)
            .map_err(|_| "supervisor_credential_not_provisioned")?;
        let (stored_key_id, context, mut capability_digest, mut secret) = stored.into_parts();
        if stored_key_id != key_id
            || context.station_id != scope.station_id
            || context.worker_id != scope.worker_id
            || context.driver_instance_id != scope.driver_instance_id
            || context.artifact_id != artifact_id
            || context.generation != prepared.artifact_generation
            || context.epoch != runtime_epoch
            || context.protocol_version != 1
            || capability_digest.iter().all(|byte| *byte == 0)
            || !(32..=4096).contains(&secret.len())
        {
            secret.zeroize();
            capability_digest.zeroize();
            return Err("supervisor_credential_context_mismatch");
        }
        Ok(SupervisorSessionCredential::new(
            stored_key_id,
            context,
            capability_digest,
            secret,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lifecycle::WorkerIdentity;
    use crate::{RestartPolicy, WorkerSpec};
    use std::collections::BTreeSet;
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> (WorkerScope, PreparedWorkerInstance, SessionContext) {
        let scope = WorkerScope {
            installation_id: "install-credential".into(),
            project_id: "project-credential".into(),
            station_id: "station-credential".into(),
            driver_instance_id: "driver-credential".into(),
            worker_id: "123e4567-e89b-12d3-a456-426614174000".into(),
        };
        let prepared = PreparedWorkerInstance {
            profile_id: "bacnet-ip".into(),
            driver_instance_id: scope.driver_instance_id.clone(),
            artifact_generation: 7,
            spec: WorkerSpec {
                id: scope.worker_id.clone(),
                executable: PathBuf::from("/opt/avic/bacnet-worker"),
                expected_executable_sha256: "ab".repeat(32),
                expected_scope: scope.clone(),
                expected_identity: WorkerIdentity {
                    worker_id: scope.worker_id.clone(),
                    driver_id: "bacnet-ip".into(),
                    package_version: "1.0.0".into(),
                    package_sha256: "cd".repeat(32),
                    executable_sha256: "ab".repeat(32),
                    ipc_contract_version: "worker-data-plane-v1".into(),
                    capabilities: BTreeSet::from(["bacnet.read".into()]),
                },
                args: Vec::<OsString>::new(),
                initial_config: Some(serde_json::json!({"protocol":"bacnet-ip"})),
                restart: RestartPolicy::default(),
            },
        };
        let context = SessionContext {
            station_id: scope.station_id.clone(),
            worker_id: scope.worker_id.clone(),
            driver_instance_id: scope.driver_instance_id.clone(),
            artifact_id: "artifact-credential".into(),
            generation: 7,
            epoch: 11,
            session_id: "session-credential".into(),
            control_revision: 13,
            protocol_version: 1,
        };
        (scope, prepared, context)
    }

    fn temporary_root() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "avic-supervisor-credentials-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn resolves_only_exact_artifact_worker_generation_and_runtime_epoch() {
        let (scope, prepared, context) = fixture();
        let root = temporary_root();
        let store = Arc::new(
            LinuxStationControlSecretStore::open(&root, unsafe { libc::geteuid() }).unwrap(),
        );
        let key_id = station_control_credential_key_id(
            &scope,
            &context.artifact_id,
            prepared.artifact_generation,
            context.epoch,
        )
        .unwrap();
        store
            .provision(&key_id, context.clone(), [0xA5; 32], vec![0x5A; 32])
            .unwrap();
        let source = LinuxSupervisorSessionCredentialSource::new(Arc::clone(&store));
        let identity = ProcessIdentity {
            pid: 1,
            start_token: 1,
            executable_sha256: prepared.spec.expected_executable_sha256.clone(),
        };
        let credential = source
            .resolve(
                &scope,
                &prepared,
                &context.artifact_id,
                context.epoch,
                &identity,
            )
            .unwrap();
        assert_eq!(credential.key_id, key_id);
        assert_eq!(credential.context, context);
        assert_eq!(credential.capability_digest, [0xA5; 32]);
        assert!(source
            .resolve(
                &scope,
                &prepared,
                "another-artifact",
                context.epoch,
                &identity,
            )
            .is_err());
        drop(credential);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

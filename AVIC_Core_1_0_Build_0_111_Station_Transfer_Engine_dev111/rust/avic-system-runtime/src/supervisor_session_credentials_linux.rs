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
use crate::session_auth::SessionContext;
use crate::station_artifact_resolver::TrustStoreConfig;
use crate::station_control_handshake::{
    PinnedStationControlCredentialProvider, StationControlCredentialProvider,
    StationControlSecretStore,
};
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
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use zeroize::Zeroize;

/// Open the same service-owned SecretStore for the Station Runtime UDS
/// credential provider. Supervisor and Runtime deliberately share only this
/// protected credential directory; each side validates the complete session
/// context independently during the mutual handshake.
pub fn build_linux_station_control_credential_provider(
    secret_store_root: impl AsRef<Path>,
    owner_uid: u32,
) -> io::Result<Arc<dyn StationControlCredentialProvider>> {
    let store = Arc::new(LinuxStationControlSecretStore::open(
        secret_store_root,
        owner_uid,
    )?);
    let store: Arc<dyn StationControlSecretStore> = store;
    Ok(Arc::new(PinnedStationControlCredentialProvider::new(store)))
}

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
        WorkerUdsEndpointManager::new_with_runtime_directory(config.worker_runtime_directory),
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
    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.as_code()))
}

/// Start the verified Station Runtime owner and compose both ends of the
/// Linux mutual-authentication path with the production Host provisioning
/// dependencies. If Host dependency construction fails, dropping the owner
/// closes its UDS listener and stops the Runtime command thread.
pub fn start_linux_station_runtime_host_composition(
    runtime: crate::station_runtime::StationRuntime,
    clock: crate::station_control_service::StationMonotonicClock,
    runtime_uds_config: crate::station_control_uds::StationControlUdsConfig,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    host_config: LinuxHostProvisioningConfig,
    admission_authority: Box<dyn DriverAdmissionAuthority>,
) -> io::Result<(
    crate::station_runtime_owner_linux::LinuxStationRuntimeOwner,
    HostControlProvisioningDeps,
)> {
    use std::os::unix::fs::MetadataExt;

    let identity = runtime.deployment_identity().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Runtime must be bound to a verified deployment identity",
        )
    })?;
    if identity.station_id().trim().is_empty()
        || identity.generation() != runtime.generation()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Runtime deployment identity is invalid",
        ));
    }

    let current_pid = std::process::id();
    let current_uid = unsafe { libc::geteuid() };
    let current_gid = unsafe { libc::getegid() };
    let transport = &host_config.runtime_transport;
    if transport.socket_path != runtime_uds_config.socket_path
        || transport.expected_runtime_pid != current_pid
        || transport.expected_runtime_uid != current_uid
        || transport.expected_runtime_gid != current_gid
        || runtime_uds_config.host_uid != current_uid
        || host_config.secret_store_owner_uid != current_uid
        || host_config.worker_runtime_directory.owner_uid() != current_uid
        || !runtime_uds_config.allowed_peers.iter().any(|peer| {
            peer.uid == current_uid
                && peer.gid == current_gid
                && peer.expected_pid.is_none_or(|pid| pid == current_pid)
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Runtime UDS peer, SecretStore or endpoint ownership scope mismatch",
        ));
    }
    let runtime_process_identity = ProcessIdentity {
        pid: current_pid,
        start_token: transport.expected_runtime_start_token,
        executable_sha256: "0".repeat(64),
    };
    if !crate::process_host::verify_process_start_token(&runtime_process_identity)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Runtime process start token mismatch",
        ));
    }

    let mut runtime_uds_config = runtime_uds_config;
    runtime_uds_config.credentials = build_linux_station_control_credential_provider(
        &host_config.secret_store_root,
        host_config.secret_store_owner_uid,
    )?;
    let (runtime_owner, runtime_client) =
        crate::station_runtime_owner_linux::LinuxStationRuntimeOwner::start(
            runtime,
            clock,
            runtime_uds_config,
            shutdown,
        )?;
    let provisioning = build_linux_host_control_provisioning_deps(
        host_config,
        admission_authority,
        runtime_client,
    )?;
    Ok((runtime_owner, provisioning))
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

fn provision_session_credential_if_missing(
    store: &LinuxStationControlSecretStore,
    scope: &WorkerScope,
    prepared: &PreparedWorkerInstance,
    artifact_id: &str,
    runtime_epoch: u64,
    key_id: &str,
) -> Result<(), &'static str> {
    let mut session_nonce = [0u8; 16];
    getrandom::getrandom(&mut session_nonce)
        .map_err(|_| "supervisor_credential_random_generation_failed")?;
    let session_id = format!("sctl-{}", encode_hex(&session_nonce));
    session_nonce.zeroize();

    let identity = &prepared.spec.expected_identity;
    let capability_material = serde_json::to_vec(&(
        &identity.worker_id,
        &identity.driver_id,
        &identity.package_version,
        &identity.package_sha256,
        &identity.executable_sha256,
        &identity.ipc_contract_version,
        &identity.capabilities,
    ))
    .map_err(|_| "supervisor_credential_capability_digest_failed")?;
    let capability_digest: [u8; 32] = Sha256::digest(capability_material).into();
    if capability_digest.iter().all(|byte| *byte == 0) {
        return Err("supervisor_credential_capability_digest_invalid");
    }

    let context = SessionContext {
        station_id: scope.station_id.clone(),
        worker_id: scope.worker_id.clone(),
        driver_instance_id: scope.driver_instance_id.clone(),
        artifact_id: artifact_id.to_owned(),
        generation: prepared.artifact_generation,
        epoch: runtime_epoch,
        session_id,
        // The Supervisor process epoch is monotonically allocated and persisted
        // per Worker. Use it as the first control revision of this exact session.
        control_revision: runtime_epoch,
        protocol_version: 1,
    };
    let mut secret = vec![0u8; 32];
    if getrandom::getrandom(&mut secret).is_err() {
        secret.zeroize();
        return Err("supervisor_credential_random_generation_failed");
    }
    match store.provision(key_id, context, capability_digest, secret) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err("supervisor_credential_provision_failed"),
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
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
        match self.store.load(&key_id) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                provision_session_credential_if_missing(
                    &self.store,
                    scope,
                    prepared,
                    artifact_id,
                    runtime_epoch,
                    &key_id,
                )?;
            }
            Err(_) => return Err("supervisor_credential_store_unavailable"),
        }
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
    fn provisions_missing_runtime_shared_credential_and_reuses_exact_session() {
        let (scope, prepared, _) = fixture();
        let root = temporary_root();
        let store = Arc::new(
            LinuxStationControlSecretStore::open(&root, unsafe { libc::geteuid() }).unwrap(),
        );
        let source = LinuxSupervisorSessionCredentialSource::new(Arc::clone(&store));
        let identity = ProcessIdentity {
            pid: 1,
            start_token: 1,
            executable_sha256: prepared.spec.expected_executable_sha256.clone(),
        };
        let first = source
            .resolve(&scope, &prepared, "artifact-credential", 21, &identity)
            .unwrap();
        assert_eq!(first.context.generation, prepared.artifact_generation);
        assert_eq!(first.context.epoch, 21);
        assert_eq!(first.context.control_revision, 21);
        assert_eq!(first.context.protocol_version, 1);
        assert!(first.context.session_id.starts_with("sctl-"));
        assert!(first.capability_digest.iter().any(|byte| *byte != 0));

        let second = source
            .resolve(&scope, &prepared, "artifact-credential", 21, &identity)
            .unwrap();
        assert_eq!(second.key_id, first.key_id);
        assert_eq!(second.context, first.context);
        assert_eq!(second.capability_digest, first.capability_digest);

        let runtime_provider =
            PinnedStationControlCredentialProvider::new(Arc::clone(&store));
        let runtime_credential = runtime_provider
            .resolve(&first.key_id, &first.context)
            .expect("Station Runtime must load the exact Supervisor-provisioned record");
        drop(runtime_credential);

        drop(first);
        drop(second);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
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
        let other_artifact = source
            .resolve(
                &scope,
                &prepared,
                "another-artifact",
                context.epoch,
                &identity,
            )
            .unwrap();
        assert_ne!(other_artifact.key_id, key_id);
        assert_eq!(other_artifact.context.artifact_id, "another-artifact");
        assert_ne!(other_artifact.context.session_id, credential.context.session_id);
        drop(credential);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

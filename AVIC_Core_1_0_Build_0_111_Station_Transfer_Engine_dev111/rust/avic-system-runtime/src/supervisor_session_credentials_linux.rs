//! Linux Supervisor and Station Runtime mutual-authentication composition.
//!
//! Per-epoch session keys live only in a shared zeroizing in-process store.
//! They are never persisted to files readable by same-UID Worker processes.

use crate::control_sync::ProcessIdentity;
use crate::host_control::{
    DriverAdmissionAuthority, HostControlProvisioningDeps, HostPlatformEndpointAdapter,
    SessionHandshakeAuthority,
};
use crate::ipc::WorkerScope;
use crate::session_auth::SessionContext;
use crate::station_artifact_resolver::TrustStoreConfig;
use crate::station_control_handshake::{
    EphemeralStationControlSecretStore, PinnedStationControlCredentialProvider,
    StationControlCredentialProvider, StationControlSecretStore,
};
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
use avic_security_core::{audit::AuditChain, identity_store::IdentityStore};
use sha2::{Digest, Sha256};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use zeroize::Zeroize;

/// Build the Runtime-side credential provider over the same ephemeral
/// in-process store used by the Supervisor. Worker processes never receive
/// the session secret and no session credential is written to disk.
fn build_linux_station_control_credential_provider(
    store: Arc<EphemeralStationControlSecretStore>,
) -> Arc<dyn StationControlCredentialProvider> {
    let store: Arc<dyn StationControlSecretStore> = store;
    Arc::new(PinnedStationControlCredentialProvider::new(store))
}

/// Return the kernel start-time token for the current process. The Host and
/// Station Runtime share this process in the Linux composition, so the value
/// pins the authenticated UDS peer against PID reuse before the endpoint starts.
pub fn current_linux_process_start_token() -> io::Result<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", std::process::id()))?;
    let close = stat.rfind(')').ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "process stat record is malformed",
        )
    })?;
    let token = stat[close + 1..]
        .split_whitespace()
        .nth(19)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "process start token is missing")
        })?
        .parse::<u64>()
        .map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "process start token is invalid")
        })?;
    if token == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "process start token must be nonzero",
        ));
    }
    Ok(token)
}

/// Immutable startup inputs for a complete Linux Host provisioning composition.
/// Filesystem roots and peer identities are resolved by the service launcher;
/// the ephemeral session-key store is created and shared by the composition.
pub struct LinuxHostProvisioningConfig {
    pub trust_store: TrustStoreConfig,
    /// Exact durable IdentityStore database also used by the Core login/session issuer.
    pub operator_identity_store_path: PathBuf,
    pub runtime_transport: LinuxStationRuntimeTransportConfig,
    pub worker_runtime_directory: WorkerUdsRuntimeDirectory,
    /// Persistent Station command-authority WAL, protected by the service state directory.
    pub command_authority_journal_path: PathBuf,
    /// Persistent hash-chained audit journal, protected by the service state directory.
    pub audit_journal_path: PathBuf,
    pub lease_duration_ms: u64,
}

/// Compose the signed Station Artifact resolver, ephemeral credential source,
/// OS-verified Runtime handshake, UDS endpoint manager and the exact Station
/// Runtime owner client into the production Host dependency bundle.
fn build_linux_host_control_provisioning_deps(
    config: LinuxHostProvisioningConfig,
    admission_authority: Box<dyn DriverAdmissionAuthority>,
    runtime_client: HostStationRuntimeControlAdapter,
    credential_store: Arc<EphemeralStationControlSecretStore>,
    bacnet_point_write_slot: Option<crate::host_control_runtime::HostControlClientSlot>,
) -> io::Result<HostControlProvisioningDeps> {
    let audit_chain = Arc::new(
        AuditChain::open(&config.audit_journal_path).map_err(|error| {
            io::Error::other(format!("Host audit journal recovery failed: {error}"))
        })?,
    );
    let handshake_authority = build_linux_supervisor_session_handshake_authority(
        credential_store,
        config.runtime_transport,
        config.lease_duration_ms,
    )?;
    // Share the exact bounded Station owner handle with point admission. The
    // signed Worker release catalog remains the provisioning approval source.
    let station_admission_client: Arc<dyn crate::host_control::StationRuntimeControlClient> =
        Arc::new(runtime_client.clone());
    let admission_authority: Box<dyn DriverAdmissionAuthority> = Box::new(
        crate::driver_admission::StationBackedDriverAdmissionAuthority::new(
            admission_authority,
            station_admission_client,
            Arc::clone(&audit_chain),
            5_000_000_000,
        )
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?,
    );
    let endpoint_registry = Arc::new(Mutex::new(
        WorkerUdsEndpointManager::new_with_runtime_directory(config.worker_runtime_directory),
    ));
    let endpoint_manager = Box::new(HostPlatformEndpointAdapter::with_runtime_client(
        Box::new(WorkerUdsDataPlaneEndpointAdapter::new(
            endpoint_registry,
            runtime_client.station_control_client(),
        )),
        &runtime_client,
    ));
    // The Host must attach to the already-provisioned Core identity database.
    // Do not let a typo silently create a new empty database that masks a split identity plane.
    let identity_store_path = config.operator_identity_store_path;
    let identity_store_metadata = std::fs::symlink_metadata(&identity_store_path)?;
    if !identity_store_metadata.file_type().is_file()
        || identity_store_metadata.file_type().is_symlink()
        || identity_store_path.canonicalize()?.as_path() != identity_store_path.as_path()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "operator IdentityStore must be an existing canonical regular file",
        ));
    }
    let operator_identity_store =
        Arc::new(IdentityStore::open(identity_store_path).map_err(|error| {
            io::Error::other(format!("operator identity store unavailable: {error}"))
        })?);
    let deps = HostControlProvisioningDeps::with_filesystem_manifest_trust(
        config.trust_store,
        operator_identity_store,
        audit_chain,
        admission_authority,
        handshake_authority,
        endpoint_manager,
        Box::new(runtime_client),
    )
    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.as_code()))?;
    Ok(match bacnet_point_write_slot {
        Some(slot) => deps.with_bacnet_point_write_slot(slot),
        None => deps,
    })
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
    station_admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
) -> io::Result<(
    crate::station_runtime_owner_linux::LinuxStationRuntimeOwner,
    HostControlProvisioningDeps,
)> {
    start_linux_station_runtime_host_composition_inner(
        runtime,
        clock,
        runtime_uds_config,
        shutdown,
        host_config,
        admission_authority,
        station_admission_authority,
        None,
        None,
    )
}

/// Production composition with Niagara-derived BACnet Server model and Station
/// dispatcher. The caller supplies the canonical Station device model and
/// live authority callbacks; this function installs them on the Station owner
/// thread before any Worker endpoint can be armed.
#[allow(clippy::too_many_arguments)]
pub fn start_linux_station_runtime_host_composition_with_bacnet_server(
    runtime: crate::station_runtime::StationRuntime,
    clock: crate::station_control_service::StationMonotonicClock,
    runtime_uds_config: crate::station_control_uds::StationControlUdsConfig,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    host_config: LinuxHostProvisioningConfig,
    admission_authority: Box<dyn DriverAdmissionAuthority>,
    station_admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
    dispatcher: Box<dyn crate::station_control_service::BacnetServerRpcDispatcher>,
    host_control_client_slot: crate::host_control_runtime::HostControlClientSlot,
) -> io::Result<(
    crate::station_runtime_owner_linux::LinuxStationRuntimeOwner,
    HostControlProvisioningDeps,
)> {
    start_linux_station_runtime_host_composition_inner(
        runtime,
        clock,
        runtime_uds_config,
        shutdown,
        host_config,
        admission_authority,
        station_admission_authority,
        Some(dispatcher),
        Some(host_control_client_slot),
    )
}

#[allow(clippy::too_many_arguments)]
fn start_linux_station_runtime_host_composition_inner(
    runtime: crate::station_runtime::StationRuntime,
    clock: crate::station_control_service::StationMonotonicClock,
    runtime_uds_config: crate::station_control_uds::StationControlUdsConfig,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    host_config: LinuxHostProvisioningConfig,
    admission_authority: Box<dyn DriverAdmissionAuthority>,
    station_admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
    dispatcher: Option<Box<dyn crate::station_control_service::BacnetServerRpcDispatcher>>,
    bacnet_point_write_slot: Option<crate::host_control_runtime::HostControlClientSlot>,
) -> io::Result<(
    crate::station_runtime_owner_linux::LinuxStationRuntimeOwner,
    HostControlProvisioningDeps,
)> {
    let identity = runtime.deployment_identity().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Runtime must be bound to a verified deployment identity",
        )
    })?;
    if identity.station_id().trim().is_empty() || identity.generation() != runtime.generation() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Runtime deployment identity is invalid",
        ));
    }

    let dispatcher = match (dispatcher, bacnet_point_write_slot.as_ref()) {
        (Some(mut dispatcher), Some(slot)) => {
            dispatcher
                .bind_host_control_client_slot(slot.clone())
                .map_err(|error| {
                    io::Error::new(io::ErrorKind::InvalidInput, error)
                })?;
            Some(dispatcher)
        }
        (Some(dispatcher), None) => Some(dispatcher),
        (None, Some(_)) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "BACnet Host point-write slot requires a BACnet Server dispatcher",
            ));
        }
        (None, None) => None,
    };

    let current_pid = std::process::id();
    let current_uid = unsafe { libc::geteuid() };
    let current_gid = unsafe { libc::getegid() };
    let transport = &host_config.runtime_transport;
    if transport.socket_path != runtime_uds_config.socket_path
        || transport.expected_runtime_pid != current_pid
        || transport.expected_runtime_uid != current_uid
        || transport.expected_runtime_gid != current_gid
        || runtime_uds_config.host_uid != current_uid
        || host_config.worker_runtime_directory.owner_uid() != current_uid
        || !runtime_uds_config.allowed_peers.iter().any(|peer| {
            peer.uid == current_uid
                && peer.gid == current_gid
                && peer.expected_pid.is_none_or(|pid| pid == current_pid)
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Station Runtime UDS peer or endpoint ownership scope mismatch",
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

    // Workers inherit the Host service UID today. Keep session credentials
    // in-process (not in a same-UID-readable file) and block same-UID ptrace
    // before any Worker can be launched.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let credential_store = Arc::new(EphemeralStationControlSecretStore::new());
    let mut runtime_uds_config = runtime_uds_config;
    runtime_uds_config.credentials =
        build_linux_station_control_credential_provider(Arc::clone(&credential_store));
    let command_authority = crate::command_authority::CommandAuthorityStore::open(
        &host_config.command_authority_journal_path,
        runtime.station_id(),
        runtime.generation(),
    )
    .map_err(|error| {
        io::Error::other(format!(
            "Station command authority WAL recovery failed: {error}"
        ))
    })?;
    let (runtime_owner, runtime_client) = match dispatcher {
        Some(dispatcher) =>
            crate::station_runtime_owner_linux::LinuxStationRuntimeOwner::start_with_bacnet_server_admission_and_command_authority(
                runtime,
                clock,
                runtime_uds_config,
                shutdown,
                dispatcher,
                station_admission_authority,
                command_authority,
            )?,
        None =>
            crate::station_runtime_owner_linux::LinuxStationRuntimeOwner::start_with_admission_and_command_authority(
                runtime,
                clock,
                runtime_uds_config,
                shutdown,
                station_admission_authority,
                command_authority,
            )?,
    };
    let provisioning = build_linux_host_control_provisioning_deps(
        host_config,
        admission_authority,
        runtime_client,
        credential_store,
        bacnet_point_write_slot,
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

/// Ephemeral session credential lookup. It accepts only the key selector
/// derived from the verified Worker scope and checks every identity field in
/// the stored SessionContext before releasing any secret material.
struct LinuxSupervisorSessionCredentialSource {
    store: Arc<EphemeralStationControlSecretStore>,
}

impl LinuxSupervisorSessionCredentialSource {
    fn new(store: Arc<EphemeralStationControlSecretStore>) -> Self {
        Self { store }
    }
}

/// Construct the complete Linux Supervisor-side mutual-authentication
/// authority from the shared ephemeral session store and pinned Runtime peer.
fn build_linux_supervisor_session_handshake_authority(
    store: Arc<EphemeralStationControlSecretStore>,
    transport_config: LinuxStationRuntimeTransportConfig,
    lease_duration_ms: u64,
) -> io::Result<Arc<dyn SessionHandshakeAuthority>> {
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
    store: &EphemeralStationControlSecretStore,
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
    let mut lease_nonce = [0u8; 16];
    getrandom::getrandom(&mut lease_nonce)
        .map_err(|_| "supervisor_credential_random_generation_failed")?;
    let lease_id = format!("lease-{}", encode_hex(&lease_nonce));
    lease_nonce.zeroize();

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
        lease_id,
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

    fn revoke(&self, key_id: &str) -> Result<(), &'static str> {
        self.store
            .revoke(key_id)
            .map_err(|_| "supervisor_credential_revoke_failed")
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

    #[test]
    fn current_process_start_token_is_nonzero_and_readable() {
        assert!(current_linux_process_start_token().unwrap() > 0);
    }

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
            lease_id: "lease-credential".into(),
            control_revision: 13,
            protocol_version: 1,
        };
        (scope, prepared, context)
    }

    #[test]
    fn provisions_ephemeral_runtime_shared_credential_and_reuses_exact_session() {
        let (scope, prepared, _) = fixture();
        let store = Arc::new(EphemeralStationControlSecretStore::new());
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
        assert!(first.context.lease_id.starts_with("lease-"));
        assert_ne!(first.context.lease_id, first.context.session_id);
        assert!(first.capability_digest.iter().any(|byte| *byte != 0));

        let second = source
            .resolve(&scope, &prepared, "artifact-credential", 21, &identity)
            .unwrap();
        assert_eq!(second.key_id, first.key_id);
        assert_eq!(second.context, first.context);
        assert_eq!(second.capability_digest, first.capability_digest);

        let runtime_provider = build_linux_station_control_credential_provider(Arc::clone(&store));
        let runtime_credential = runtime_provider
            .resolve(&first.key_id, &first.context)
            .expect("Station Runtime must load the exact Supervisor-provisioned record");
        drop(runtime_credential);

        assert_eq!(store.record_count().unwrap(), 1);
        store.revoke(&first.key_id).unwrap();
        assert_eq!(store.record_count().unwrap(), 0);
        drop(first);
        drop(second);
    }

    #[test]
    fn resolves_only_exact_artifact_worker_generation_and_runtime_epoch() {
        let (scope, prepared, context) = fixture();
        let store = Arc::new(EphemeralStationControlSecretStore::new());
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
        assert_ne!(
            other_artifact.context.session_id,
            credential.context.session_id
        );
        drop(credential);
        drop(other_artifact);
        drop(store);
    }
}

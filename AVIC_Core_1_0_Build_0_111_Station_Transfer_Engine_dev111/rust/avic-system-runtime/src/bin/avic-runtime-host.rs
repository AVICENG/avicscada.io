//! Standalone AVIC Runtime Host process.
//!
//! Service managers own OS startup/restart policy. This executable owns the
//! Supervisor epoch, trusted Worker registry, authenticated Host Control
//! listener and all Worker process lifecycles.

#[cfg(target_os = "linux")]
use avic_system_runtime::driver_admission::SignedDriverAdmissionAuthority;
#[cfg(target_os = "linux")]
use avic_system_runtime::host_control::HostControlProvisioningDeps;
use avic_system_runtime::host_control_runtime::HostControlRuntime;
#[cfg(target_os = "linux")]
use avic_system_runtime::station_artifact_resolver::{
    FsStationArtifactManifestResolver, TrustStoreConfig,
};
#[cfg(target_os = "linux")]
use avic_system_runtime::station_control_handshake::{
    EphemeralStationControlSecretStore, PinnedStationControlCredentialProvider,
    StationControlCredentialProvider, StationControlSecretStore,
};
#[cfg(target_os = "linux")]
use avic_system_runtime::station_control_service::StationMonotonicClock;
#[cfg(target_os = "linux")]
use avic_system_runtime::station_control_uds::{StationControlUdsConfig, StationUdsPeerPolicy};
#[cfg(target_os = "linux")]
use avic_system_runtime::station_runtime_bootstrap::{
    StationRuntimeBootstrapBundle, MAX_STATION_RUNTIME_BOOTSTRAP_BYTES,
};
#[cfg(target_os = "linux")]
use avic_system_runtime::supervisor_session_credentials_linux::{
    current_linux_process_start_token, start_linux_station_runtime_host_composition,
    start_linux_station_runtime_host_composition_with_bacnet_server, LinuxHostProvisioningConfig,
};
#[cfg(target_os = "linux")]
use avic_system_runtime::supervisor_station_transport_linux::LinuxStationRuntimeTransportConfig;
use avic_system_runtime::worker_registry::WorkerRegistry;
#[cfg(target_os = "linux")]
use avic_system_runtime::worker_uds::WorkerUdsRuntimeDirectory;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::atomic::AtomicPtr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_os = "linux")]
fn station_bacnet_file_modification_clock() -> (
    avic_engineering_core::bacnet_server_calendar::BacnetCalendarDate,
    avic_engineering_core::bacnet_server_calendar::BacnetTime,
) {
    use avic_engineering_core::bacnet_server_calendar::{BacnetCalendarDate, BacnetTime};

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let timestamp: libc::time_t = match now.as_secs().try_into() {
        Ok(value) => value,
        Err(_) => {
            return (
                BacnetCalendarDate {
                    year: 255,
                    month: 255,
                    day: 255,
                    weekday: 255,
                },
                BacnetTime {
                    hour: 255,
                    minute: 255,
                    second: 255,
                    hundredths: 255,
                },
            );
        }
    };
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&timestamp, &mut local) }.is_null() {
        return (
            BacnetCalendarDate {
                year: 255,
                month: 255,
                day: 255,
                weekday: 255,
            },
            BacnetTime {
                hour: 255,
                minute: 255,
                second: 255,
                hundredths: 255,
            },
        );
    }
    let date = BacnetCalendarDate {
        year: u8::try_from(local.tm_year).unwrap_or(255),
        month: u8::try_from(local.tm_mon + 1).unwrap_or(255),
        day: u8::try_from(local.tm_mday).unwrap_or(255),
        weekday: u8::try_from((local.tm_wday + 6).rem_euclid(7) + 1).unwrap_or(255),
    };
    let time = BacnetTime {
        hour: u8::try_from(local.tm_hour).unwrap_or(255),
        minute: u8::try_from(local.tm_min).unwrap_or(255),
        second: u8::try_from(local.tm_sec).unwrap_or(255),
        hundredths: (now.subsec_nanos() / 10_000_000) as u8,
    };
    (date, time)
}

static SHUTDOWN: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static IS_WINDOWS_SERVICE: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static WINDOWS_SERVICE_HANDLE: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

#[derive(Debug)]
struct Arguments {
    values: BTreeMap<String, String>,
}

impl Arguments {
    fn parse() -> io::Result<Self> {
        let mut values = BTreeMap::new();
        let mut args = std::env::args().skip(1);
        while let Some(key) = args.next() {
            if key == "--help" || key == "-h" {
                print_help();
                std::process::exit(0);
            }
            if key == "--console" {
                continue;
            }
            if !key.starts_with("--") {
                return Err(invalid(format!("unexpected argument: {key}")));
            }
            let value = args
                .next()
                .ok_or_else(|| invalid(format!("missing value for {key}")))?;
            if values.insert(key.clone(), value).is_some() {
                return Err(invalid(format!("duplicate argument: {key}")));
            }
        }
        Ok(Self { values })
    }

    fn required(&self, key: &str) -> io::Result<&str> {
        self.values
            .get(key)
            .map(String::as_str)
            .ok_or_else(|| invalid(format!("required argument {key} is missing")))
    }

    fn path(&self, key: &str) -> io::Result<PathBuf> {
        let path = PathBuf::from(self.required(key)?);
        if !path.is_absolute() {
            return Err(invalid(format!("{key} must be an absolute path")));
        }
        Ok(path)
    }

    #[cfg(target_os = "linux")]
    fn optional_path(&self, key: &str) -> io::Result<Option<PathBuf>> {
        self.values
            .get(key)
            .map(|value| {
                let path = PathBuf::from(value);
                if !path.is_absolute() {
                    return Err(invalid(format!("{key} must be an absolute path")));
                }
                Ok(path)
            })
            .transpose()
    }

    #[cfg(target_os = "linux")]
    fn number<T: std::str::FromStr>(&self, key: &str) -> io::Result<T> {
        self.required(key)?
            .parse()
            .map_err(|_| invalid(format!("{key} has an invalid number")))
    }
}

fn print_help() {
    println!(
        "AVIC Runtime Host\n\
         Required: --config PATH --config-sha256 HEX --state-dir PATH --runtime-dir PATH --installation-id ID\n\
         Linux: --station-bootstrap PATH --deployment-key-id ID --deployment-public-key-hex HEX\n\
         --trust-root PATH --manifest-key-ids ID[,ID] --admission-catalog PATH\n\
         --admission-key-id ID --admission-public-key-hex HEX --scan-period-ms N\n\
         --execution-budget-ms N --lease-duration-ms N --identity-store PATH --core-uid UID --core-gid GID\n\
         Optional Linux BACnet Server (read-only): --engineering-store-dir PATH\n\
         Windows:  --host-sid SID --core-sid SID\n\
         Linux opens the durable Station command-authority WAL in --state-dir before Host Control starts.\n\
         Host Control v1 is read-only; v2 is DriverInstance-scoped. Windows provisioning composition is not yet available."
    );
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn main() {
    #[cfg(windows)]
    let result = if std::env::args().any(|arg| arg == "--console") {
        run()
    } else {
        run_as_windows_service()
    };
    #[cfg(not(windows))]
    let result = run();

    if let Err(error) = result {
        eprintln!("AVIC Runtime Host startup/runtime failure: {error}");
        std::process::exit(1);
    }
}

fn run() -> io::Result<()> {
    let args = Arguments::parse()?;
    install_shutdown_handler()?;

    let config_path = args.path("--config")?;
    let state_dir = args.path("--state-dir")?;
    let runtime_dir = args.path("--runtime-dir")?;
    let config_digest = args.required("--config-sha256")?;
    let installation_id = args.required("--installation-id")?.to_owned();
    #[cfg(windows)]
    let host_sid = args.required("--host-sid")?.to_owned();

    prepare_private_directory(&state_dir, {
        #[cfg(windows)]
        {
            Some(host_sid.as_str())
        }
        #[cfg(not(windows))]
        {
            None
        }
    })?;
    prepare_private_directory(&runtime_dir, {
        #[cfg(windows)]
        {
            Some(host_sid.as_str())
        }
        #[cfg(not(windows))]
        {
            None
        }
    })?;
    #[cfg(windows)]
    let registry = WorkerRegistry::load_for_service(&config_path, config_digest, &host_sid)?;
    #[cfg(not(windows))]
    let registry = WorkerRegistry::load(&config_path, config_digest)?;
    eprintln!(
        "AVIC Runtime Host starting: registered_workers={} registry_digest_pinned=true",
        registry.len()
    );

    // Create the process shutdown signal before Supervisor startup so an
    // audit-journal failure can stop both the owner thread and IPC listener.
    let bridge = ShutdownBridge::start()?;
    let shutdown = bridge.shutdown.clone();
    let host_client_slot =
        avic_system_runtime::host_control_runtime::HostControlClientSlot::default();
    #[cfg(target_os = "linux")]
    let (host, runtime_owner) = {
        let (runtime_owner, provisioning) = build_linux_station_provisioning(
            &args,
            &state_dir,
            &runtime_dir,
            &installation_id,
            Arc::clone(&shutdown),
            host_client_slot.clone(),
        )?;
        let host = match HostControlRuntime::start_production_with_provisioning(
            &state_dir,
            registry,
            Arc::clone(&shutdown),
            provisioning,
        ) {
            Ok(host) => host,
            Err(error) => {
                let _ = runtime_owner.shutdown();
                return Err(error);
            }
        };
        (host, runtime_owner)
    };

    #[cfg(windows)]
    let host = HostControlRuntime::start_production(&state_dir, registry, Arc::clone(&shutdown))?;
    let client = host.client();
    host_client_slot.attach(client.clone()).map_err(|error| {
        io::Error::other(format!("Station BACnet Host bridge attach failed: {error}"))
    })?;

    #[cfg(target_os = "linux")]
    let result = {
        use avic_system_runtime::host_control_uds::{
            UdsHostControlConfig, UdsHostControlServer, UdsPeerCredentials,
        };
        use std::os::unix::fs::MetadataExt;
        let core_uid: u32 = args.number("--core-uid")?;
        let core_gid: u32 = args.number("--core-gid")?;
        let host_uid = unsafe { libc::geteuid() };
        let metadata = std::fs::symlink_metadata(&runtime_dir)?;
        if metadata.uid() != host_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "runtime directory owner does not match Host UID",
            ));
        }
        let server = UdsHostControlServer::bind(UdsHostControlConfig {
            socket_path: runtime_dir.join("runtime-host.sock"),
            host_uid,
            allowed_peers: vec![UdsPeerCredentials {
                uid: core_uid,
                gid: core_gid,
            }],
            connection_workers: 4,
            request_timeout: std::time::Duration::from_secs(5),
        })?;
        eprintln!("AVIC Runtime Host control endpoint ready: transport=linux-uds; signed_station_deployment=verified; driver_instance_provisioning=enabled");
        mark_windows_service_running()?;
        server.run(client, shutdown.clone())
    };

    #[cfg(windows)]
    let result = {
        use avic_system_runtime::host_control_named_pipe::{
            NamedPipeHostControlConfig, NamedPipeHostControlServer,
        };
        let core_sid = args.required("--core-sid")?.to_owned();
        let server = NamedPipeHostControlServer::bind(NamedPipeHostControlConfig {
            pipe_name: format!(r"\\.\pipe\avic-runtime-host-{installation_id}"),
            host_sid,
            allowed_client_sids: vec![core_sid],
            connection_workers: 4,
            request_timeout: std::time::Duration::from_secs(5),
        })?;
        eprintln!("AVIC Runtime Host control endpoint ready: transport=windows-named-pipe; driver_instance_provisioning=disabled; reason=windows_provisioning_composition_unavailable");
        mark_windows_service_running()?;
        server.run(client, shutdown.clone())
    };

    #[cfg(not(any(target_os = "linux", windows)))]
    let result: io::Result<()> = Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "AVIC Runtime Host currently supports Linux and Windows only",
    ));

    // A watchdog journal failure requests transport shutdown without an OS
    // stop signal. Return a failure so systemd/SCM can apply restart policy.
    let result = result.and_then(|()| {
        if shutdown.load(Ordering::Acquire) && !SHUTDOWN.load(Ordering::Acquire) {
            Err(io::Error::other(
                "watchdog audit journal failed; Host stopped fail-closed",
            ))
        } else {
            Ok(())
        }
    });
    drop(bridge);
    let shutdown_result = host
        .shutdown()
        .map_err(|_| io::Error::other("Supervisor owner thread panicked"));
    #[cfg(target_os = "linux")]
    let runtime_shutdown_result = runtime_owner.shutdown().map_err(|error| {
        io::Error::other(format!("Station Runtime owner shutdown failed: {error}"))
    });
    #[cfg(not(target_os = "linux"))]
    let runtime_shutdown_result: io::Result<()> = Ok(());
    result.and(shutdown_result).and(runtime_shutdown_result)
}

#[cfg(target_os = "linux")]
fn build_linux_station_provisioning(
    args: &Arguments,
    state_dir: &Path,
    runtime_dir: &Path,
    installation_id: &str,
    shutdown: Arc<AtomicBool>,
    host_client_slot: avic_system_runtime::host_control_runtime::HostControlClientSlot,
) -> io::Result<(
    avic_system_runtime::station_runtime_owner_linux::LinuxStationRuntimeOwner,
    HostControlProvisioningDeps,
)> {
    use ed25519_dalek::VerifyingKey;
    use std::io::Cursor;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    let bootstrap_path = args.path("--station-bootstrap")?;
    let bootstrap_bytes = read_service_file(&bootstrap_path, MAX_STATION_RUNTIME_BOOTSTRAP_BYTES)?;
    let bundle = StationRuntimeBootstrapBundle::read_from(Cursor::new(bootstrap_bytes)).map_err(
        |error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Station bootstrap rejected: {error:?}"),
            )
        },
    )?;
    if bundle.signed_deployment.envelope.payload.installation_id != installation_id {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "signed Station deployment installation does not match Host installation",
        ));
    }

    let deployment_key_id = args.required("--deployment-key-id")?;
    let deployment_key = decode_public_key(args.required("--deployment-public-key-hex")?)?;
    let mut deployment_keys = BTreeMap::new();
    if deployment_keys
        .insert(
            deployment_key_id.to_owned(),
            VerifyingKey::from_bytes(&deployment_key)
                .map_err(|_| invalid("deployment public key is invalid"))?,
        )
        .is_some()
    {
        return Err(invalid("duplicate deployment signing key"));
    }

    let trust_root = args.path("--trust-root")?;
    let manifest_key_ids = args
        .required("--manifest-key-ids")?
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let trust_store = TrustStoreConfig::new(&trust_root, manifest_key_ids).map_err(|error| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("manifest trust store rejected: {error:?}"),
        )
    })?;
    let resolver =
        FsStationArtifactManifestResolver::new(trust_store.clone()).map_err(|error| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("manifest resolver rejected: {error:?}"),
            )
        })?;
    let verified_deployment = bundle
        .resolve_verified_deployment(&deployment_keys, &resolver)
        .map_err(|error| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("signed Station deployment rejected: {error:?}"),
            )
        })?;

    let scan_period_ms: u64 = args.number("--scan-period-ms")?;
    let execution_budget_ms: u64 = args.number("--execution-budget-ms")?;
    let lease_duration_ms: u64 = args.number("--lease-duration-ms")?;
    if scan_period_ms == 0
        || scan_period_ms > 60_000
        || execution_budget_ms == 0
        || execution_budget_ms > scan_period_ms
        || lease_duration_ms == 0
        || lease_duration_ms > 60_000
    {
        return Err(invalid(
            "Station scan, execution budget, or lease duration is outside safe bounds",
        ));
    }
    let scan_period = Duration::from_millis(scan_period_ms);
    let execution_budget = Duration::from_millis(execution_budget_ms);
    let first_deadline = Instant::now()
        .checked_add(scan_period)
        .ok_or_else(|| invalid("Station first scan deadline overflow"))?;
    let mut runtime = verified_deployment
        .build_station_runtime(scan_period, first_deadline, execution_budget)
        .map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Station Runtime build rejected: {error:?}"),
            )
        })?;

    let clock = StationMonotonicClock::new();
    let bacnet_server_dispatcher = if let Some(engineering_store_dir) =
        args.optional_path("--engineering-store-dir")?
    {
        let engineering_store =
            avic_engineering_core::transactional_engineering_store::TransactionalEngineeringStore::open(
                &engineering_store_dir,
            )
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("BACnet Engineering Store rejected: {error:?}"),
                )
            })?;
        let station_id = runtime.station_id().to_owned();
        let station_generation = runtime.generation();
        let store_generation = engineering_store
            .load_current_station_generation()
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("BACnet Engineering Store generation recovery failed: {error:?}"),
                )
            })?;
        if store_generation != Some(station_generation) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "BACnet Engineering Store Station generation does not match verified Runtime",
            ));
        }
        engineering_store
            .load_bacnet_server_lifecycle_audit(&station_id)
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("BACnet Server lifecycle audit recovery failed: {error:?}"),
                )
            })?;
        engineering_store
            .load_bacnet_server_write_audit(&station_id)
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("BACnet Server WriteProperty audit recovery failed: {error:?}"),
                )
            })?;
        let device = engineering_store
            .load_bacnet_server_projection(&station_id)
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("BACnet Server projection recovery failed: {error:?}"),
                )
            })?
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "BACnet Server projection is not configured for the active Station",
                )
            })?;
        let peer_registry_store = Arc::new(
            avic_system_runtime::bacnet_peer_registry_store::BacnetPeerRegistryStore::open(
                state_dir.join("bacnet-peer-registry.json"),
                &station_id,
                station_generation,
            )
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("BACnet Peer Registry recovery failed: {error:?}"),
                )
            })?,
        );
        let dispatcher_clock = clock.clone();
        let file_authorization_clock = clock.clone();
        let file_peer_registry = peer_registry_store.shared_registry();
        let file_store =
            avic_system_runtime::station_bacnet_file_store::StationBacnetFileStore::open(
                state_dir.join("bacnet-files"),
            )
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("BACnet Station FileStore recovery failed: {error:?}"),
                )
            })?;
        let station_file_resources =
            avic_engineering_core::station_file_resource::StationFileResourceStore::open(
                engineering_store_dir.join("station-files"),
            )
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Station File Resource recovery failed: {error:?}"),
                )
            })?;
        Some(Box::new(
            avic_system_runtime::bacnet_server_dispatch::BacnetServerRuntimeDispatcher::new_read_only_with_owned_station_peer_registry_store(
                device,
                peer_registry_store,
                move || dispatcher_clock.now_ms(),
            )
            .with_write_authorizer({
                let expected_station_id = station_id.clone();
                move |authorization| {
                    if authorization.principal_id.trim().is_empty()
                        || authorization.station_id != expected_station_id
                        || authorization.station_generation != station_generation
                        || authorization.lease_epoch == 0
                        || authorization.point_id.trim().is_empty()
                    {
                        return Err("bacnet_server_host_write_principal_invalid".to_owned());
                    }
                    // The live peer grant is checked by the binding-aware
                    // registry authorizer. Actual point command authority,
                    // Worker dispatch, ACK/readback and admission audit remain
                    // exclusively in Host Control's LEASE → ARB → VALID path.
                    Ok(())
                }
            })
            .with_station_file_store_and_peer_registry(
                file_store,
                station_file_resources,
                file_peer_registry,
                move || file_authorization_clock.now_ms(),
                station_bacnet_file_modification_clock,
            )
            .with_host_control_client_slot(host_client_slot)
            .with_transactional_server_write_store(Arc::new(
                avic_engineering_core::transactional_engineering_store::TransactionalEngineeringStore::open(
                    &engineering_store_dir,
                )
                .map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("BACnet Server write store rejected: {error:?}"),
                    )
                })?,
            ))
            .with_station_generation_guard(engineering_store, station_generation),
        ) as Box<dyn avic_system_runtime::station_control_service::BacnetServerRpcDispatcher>)
    } else {
        None
    };
    runtime
        .attach_command_ledger(state_dir.join("command-ledger.log"))
        .map_err(|error| {
            io::Error::other(format!("Station command ledger recovery failed: {error:?}"))
        })?;
    runtime
        .attach_bacnet_cov_delivery_journal(
            state_dir.join("bacnet-cov-delivery.log"),
            clock.now_ms(),
        )
        .map_err(|error| {
            io::Error::other(format!("Station COV journal recovery failed: {error:?}"))
        })?;

    let admission_catalog_path = args.path("--admission-catalog")?;
    let admission_catalog = read_service_file(&admission_catalog_path, 1024 * 1024)?;
    let admission_authority = SignedDriverAdmissionAuthority::from_signed_catalog(
        &admission_catalog,
        args.required("--admission-key-id")?,
        decode_public_key(args.required("--admission-public-key-hex")?)?,
    )
    .map_err(|error| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("signed Worker admission catalog rejected: {error}"),
        )
    })?;

    // The owner service accepts only a Running Station Runtime. Both durable
    // journals and every signed trust input are ready before this activation.
    runtime.start().map_err(|error| {
        io::Error::other(format!("Station Runtime activation failed: {error:?}"))
    })?;

    let worker_runtime_dir = runtime_dir.join("workers");
    std::fs::create_dir_all(&worker_runtime_dir)?;
    std::fs::set_permissions(&worker_runtime_dir, std::fs::Permissions::from_mode(0o700))?;
    let worker_runtime_directory =
        WorkerUdsRuntimeDirectory::open(&worker_runtime_dir, unsafe { libc::geteuid() })?;

    let socket_path = runtime_dir.join("station-control.sock");
    let host_uid = unsafe { libc::geteuid() };
    let host_gid = unsafe { libc::getegid() };
    let host_pid = std::process::id();
    let credential_store = Arc::new(EphemeralStationControlSecretStore::new());
    let credential_store: Arc<dyn StationControlSecretStore> = credential_store;
    // The composition replaces this empty bootstrap provider with the shared
    // ephemeral credential store before binding the Station UDS listener.
    let credentials: Arc<dyn StationControlCredentialProvider> = Arc::new(
        PinnedStationControlCredentialProvider::new(credential_store),
    );
    let runtime_uds_config = StationControlUdsConfig {
        socket_path: socket_path.clone(),
        host_uid,
        allowed_peers: vec![StationUdsPeerPolicy {
            uid: host_uid,
            gid: host_gid,
            expected_pid: Some(host_pid),
        }],
        credentials,
        connection_workers: 4,
        request_timeout: Duration::from_secs(5),
    };
    let runtime_transport = LinuxStationRuntimeTransportConfig {
        socket_path,
        expected_runtime_pid: host_pid,
        expected_runtime_start_token: current_linux_process_start_token()?,
        expected_runtime_uid: host_uid,
        expected_runtime_gid: host_gid,
        absolute_deadline: Duration::from_secs(5),
    };
    let host_config = LinuxHostProvisioningConfig {
        trust_store,
        operator_identity_store_path: args.path("--identity-store")?,
        runtime_transport,
        worker_runtime_directory,
        command_authority_journal_path: state_dir.join("command-authority.wal"),
        audit_journal_path: state_dir.join("audit.wal"),
        lease_duration_ms,
    };
    match bacnet_server_dispatcher {
        Some(dispatcher) => start_linux_station_runtime_host_composition_with_bacnet_server(
            runtime,
            clock,
            runtime_uds_config,
            shutdown,
            host_config,
            Box::new(admission_authority.clone()),
            admission_authority,
            dispatcher,
        ),
        None => start_linux_station_runtime_host_composition(
            runtime,
            clock,
            runtime_uds_config,
            shutdown,
            host_config,
            Box::new(admission_authority.clone()),
            admission_authority,
        ),
    }
}

#[cfg(target_os = "linux")]
fn read_service_file(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let canonical = path.canonicalize()?;
    if canonical.as_path() != path {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "trusted Host input path must be canonical and must not traverse symlinks",
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || (metadata.uid() != unsafe { libc::geteuid() } && metadata.uid() != 0)
        || metadata.mode() & 0o022 != 0
        || metadata.len() > max_bytes as u64
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "trusted Host input file owner, type, permissions, or size is invalid",
        ));
    }
    let mut bytes = Vec::new();
    file.take((max_bytes + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > max_bytes {
        return Err(invalid(
            "trusted Host input file is empty or exceeds its size limit",
        ));
    }
    Ok(bytes)
}

#[cfg(target_os = "linux")]
fn decode_public_key(value: &str) -> io::Result<[u8; 32]> {
    if value.len() != 64 || !value.is_ascii() {
        return Err(invalid(
            "public key must be exactly 32 bytes encoded as 64 hex characters",
        ));
    }
    let mut output = [0u8; 32];
    for (index, chunk) in value.as_bytes().chunks_exact(2).enumerate() {
        let pair = std::str::from_utf8(chunk).map_err(|_| invalid("public key hex is invalid"))?;
        output[index] =
            u8::from_str_radix(pair, 16).map_err(|_| invalid("public key hex is invalid"))?;
    }
    Ok(output)
}

struct ShutdownBridge {
    shutdown: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl ShutdownBridge {
    fn start() -> io::Result<Self> {
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let join = std::thread::Builder::new()
            .name("avic-runtime-host-signal".to_owned())
            .spawn(move || {
                while !SHUTDOWN.load(Ordering::Acquire) && !thread_shutdown.load(Ordering::Acquire)
                {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                if SHUTDOWN.load(Ordering::Acquire) {
                    thread_shutdown.store(true, Ordering::Release);
                }
            })?;
        Ok(Self {
            shutdown,
            join: Some(join),
        })
    }
}

impl Drop for ShutdownBridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn prepare_private_directory(path: &Path, service_sid: Option<&str>) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    let canonical = path.canonicalize()?;
    if canonical != path {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Host directory path must be canonical and must not traverse symlinks",
        ));
    }
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Host directory must be a real directory",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != unsafe { libc::geteuid() } {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Host directory owner mismatch",
            ));
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    {
        let sid = service_sid.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Windows Host directory protection requires the configured service SID",
            )
        })?;
        avic_system_runtime::station_control_secret_store_windows::verify_host_object_acl(
            path, sid,
        )?;
    }
    #[cfg(not(windows))]
    let _ = service_sid;
    Ok(())
}

#[cfg(unix)]
fn install_shutdown_handler() -> io::Result<()> {
    extern "C" fn handle_signal(_: libc::c_int) {
        SHUTDOWN.store(true, Ordering::Release);
    }
    unsafe {
        if libc::signal(
            libc::SIGTERM,
            handle_signal as *const () as libc::sighandler_t,
        ) == libc::SIG_ERR
            || libc::signal(
                libc::SIGINT,
                handle_signal as *const () as libc::sighandler_t,
            ) == libc::SIG_ERR
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn install_shutdown_handler() -> io::Result<()> {
    if IS_WINDOWS_SERVICE.load(Ordering::Acquire) {
        return Ok(());
    }
    unsafe extern "system" fn handle_console(_: u32) -> windows_sys::Win32::Foundation::BOOL {
        SHUTDOWN.store(true, Ordering::Release);
        1
    }
    let installed = unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(handle_console), 1)
    };
    if installed == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(windows)]
fn run_as_windows_service() -> io::Result<()> {
    use windows_sys::Win32::System::Services::{StartServiceCtrlDispatcherW, SERVICE_TABLE_ENTRYW};
    let mut service_name: Vec<u16> = "AVICRuntimeHost".encode_utf16().chain(Some(0)).collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: service_name.as_mut_ptr(),
            lpServiceProc: Some(windows_service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: std::ptr::null_mut(),
            lpServiceProc: None,
        },
    ];
    let started = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
    if started == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(windows)]
unsafe extern "system" fn windows_service_main(_: u32, _: *mut windows_sys::core::PWSTR) {
    use windows_sys::Win32::System::Services::{
        RegisterServiceCtrlHandlerExW, SetServiceStatus, SERVICE_START_PENDING, SERVICE_STATUS,
        SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS,
    };
    IS_WINDOWS_SERVICE.store(true, Ordering::Release);
    let name: Vec<u16> = "AVICRuntimeHost".encode_utf16().chain(Some(0)).collect();
    let handle = unsafe {
        RegisterServiceCtrlHandlerExW(
            name.as_ptr(),
            Some(windows_service_control),
            std::ptr::null(),
        )
    };
    if handle.is_null() {
        return;
    }
    WINDOWS_SERVICE_HANDLE.store(handle, Ordering::Release);
    let mut status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: SERVICE_START_PENDING,
        dwControlsAccepted: 0,
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 1,
        dwWaitHint: 30_000,
    };
    unsafe { SetServiceStatus(handle, &status) };
    // Keep SCM in START_PENDING until the registry, Supervisor, critical
    // Workers and authenticated IPC listener have all initialized.
    let result = run();
    status.dwCurrentState = SERVICE_STOPPED;
    status.dwControlsAccepted = 0;
    status.dwWin32ExitCode = if result.is_ok() { 0 } else { 1 };
    unsafe { SetServiceStatus(handle, &status) };
}

#[cfg(windows)]
fn mark_windows_service_running() -> io::Result<()> {
    use windows_sys::Win32::System::Services::{
        SetServiceStatus, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_RUNNING,
        SERVICE_STATUS, SERVICE_WIN32_OWN_PROCESS,
    };
    let handle = WINDOWS_SERVICE_HANDLE.load(Ordering::Acquire);
    if handle.is_null() {
        return Ok(());
    }
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: SERVICE_RUNNING,
        dwControlsAccepted: SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 0,
    };
    if unsafe { SetServiceStatus(handle, &status) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn mark_windows_service_running() -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
unsafe extern "system" fn windows_service_control(
    control: u32,
    _: u32,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> u32 {
    use windows_sys::Win32::System::Services::{
        SetServiceStatus, SERVICE_STATUS, SERVICE_STOP_PENDING, SERVICE_WIN32_OWN_PROCESS,
    };
    match control {
        1 | 5 => {
            SHUTDOWN.store(true, Ordering::Release);
            let handle = WINDOWS_SERVICE_HANDLE.load(Ordering::Acquire);
            if !handle.is_null() {
                let status = SERVICE_STATUS {
                    dwServiceType: SERVICE_WIN32_OWN_PROCESS,
                    dwCurrentState: SERVICE_STOP_PENDING,
                    dwControlsAccepted: 0,
                    dwWin32ExitCode: 0,
                    dwServiceSpecificExitCode: 0,
                    dwCheckPoint: 1,
                    dwWaitHint: 15_000,
                };
                unsafe { SetServiceStatus(handle, &status) };
            }
            0
        }
        _ => 0,
    }
}

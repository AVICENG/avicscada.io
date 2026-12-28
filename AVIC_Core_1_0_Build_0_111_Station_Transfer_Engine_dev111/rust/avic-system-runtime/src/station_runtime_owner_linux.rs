//! Linux production owner for Station Runtime Control and its authenticated UDS endpoint.
//!
//! The StationRuntime must already be Running and bound to its verified
//! deployment identity. This owner keeps the Runtime command queue and UDS
//! listener alive together and exposes only the narrow Host adapter.

use crate::bacnet_device_handler_store::BacnetDeviceHandlerJournalStore;
use crate::bacnet_server_dispatch::BacnetServerRuntimeDispatcher;
use crate::command_authority::CommandAuthorityStore;
use crate::session_auth::SessionReplayGuard;
use crate::station_control_service::{
    HostStationRuntimeControlAdapter, StationMonotonicClock, StationRuntimeControlService,
};
use crate::station_control_uds::{StationControlUdsConfig, StationControlUdsServer};
use crate::station_runtime::StationRuntime;
use avic_engineering_core::bacnet_server_device::BacnetDeviceAuthorization;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

/// Owns the Station Runtime command thread and authenticated UDS listener as
/// one shutdown unit. The returned Host adapter shares the exact Runtime clock.
pub struct LinuxStationRuntimeOwner {
    service: Option<StationRuntimeControlService>,
    shutdown: Arc<AtomicBool>,
    server_join: Option<JoinHandle<io::Result<()>>>,
}

/// Attach the same durable command ledger used by the Station Node before
/// activation. Linux owner entrypoints must not silently fall back to an
/// in-memory command ledger when they enable BACnet command processing.
fn attach_command_ledger(
    runtime: &mut StationRuntime,
    journal_path: impl AsRef<std::path::Path>,
) -> io::Result<()> {
    let command_ledger_path = journal_path.as_ref().with_file_name("command-ledger.log");
    runtime
        .attach_command_ledger(&command_ledger_path)
        .map_err(|error| {
            io::Error::other(format!(
                "Station command ledger initialization failed: {error:?}"
            ))
        })?;
    Ok(())
}

impl LinuxStationRuntimeOwner {
    /// Start the production Station owner with its durable COV journal
    /// opened and recovered before the Runtime owner thread is created.
    pub fn start_with_cov_journal(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        journal_path: impl AsRef<std::path::Path>,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        attach_command_ledger(&mut runtime, &journal_path)?;
        runtime
            .attach_bacnet_cov_delivery_journal(journal_path, clock.now_ms())
            .map_err(|error| {
                io::Error::other(format!(
                    "Station COV journal initialization failed: {error:?}"
                ))
            })?;
        runtime.start().map_err(|error| {
            io::Error::other(format!("Station Runtime activation failed: {error:?}"))
        })?;
        Self::start_inner(runtime, clock, config, shutdown, None, None, None)
    }

    /// Start a real Station Runtime owner and its mutual-authentication UDS
    /// endpoint. The config credential provider must use the same service-owned
    /// SecretStore as the Supervisor credential source.
    pub fn start(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        Self::start_inner(runtime, clock, config, shutdown, None, None, None)
    }

    /// Start the production Station owner with durable BACnet COV state
    /// recovered from trusted Host configuration before the Runtime thread
    /// or authenticated UDS listener becomes active.
    pub fn start_with_bacnet_server_dispatcher_and_cov_journal(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        dispatcher: Box<dyn crate::station_control_service::BacnetServerRpcDispatcher>,
        journal_path: impl AsRef<std::path::Path>,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        attach_command_ledger(&mut runtime, &journal_path)?;
        runtime
            .attach_bacnet_cov_delivery_journal(journal_path, clock.now_ms())
            .map_err(|error| {
                io::Error::other(format!(
                    "Station COV journal initialization failed: {error:?}"
                ))
            })?;
        runtime.start().map_err(|error| {
            io::Error::other(format!("Station Runtime activation failed: {error:?}"))
        })?;
        Self::start_inner(
            runtime,
            clock,
            config,
            shutdown,
            Some(dispatcher),
            None,
            None,
        )
    }

    /// Production BACnet Server owner entrypoint. Both durable journals are
    /// recovered before the Station Runtime starts accepting BACnet RPCs; the
    /// DeviceHandler state/audit/outbox commit is therefore not a test-only hook.
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_bacnet_device_handler_journal<Authorize, VerifyPassword>(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        mut dispatcher: BacnetServerRuntimeDispatcher,
        cov_journal_path: impl AsRef<std::path::Path>,
        device_handler_journal_path: impl AsRef<std::path::Path>,
        authorize: Authorize,
        verify_password: VerifyPassword,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)>
    where
        Authorize: FnMut(
                &avic_engineering_core::bacnet_server_write::BacnetWritePrincipal,
                &BacnetDeviceAuthorization,
            ) -> Result<(), String>
            + Send
            + 'static,
        VerifyPassword: FnMut(
                &avic_engineering_core::bacnet_server_write::BacnetWritePrincipal,
                Option<&str>,
            ) -> Result<(), String>
            + Send
            + 'static,
    {
        attach_command_ledger(&mut runtime, &cov_journal_path)?;
        runtime
            .attach_bacnet_cov_delivery_journal(cov_journal_path, clock.now_ms())
            .map_err(|error| {
                io::Error::other(format!(
                    "Station COV journal initialization failed: {error:?}"
                ))
            })?;
        let device_handler_store = BacnetDeviceHandlerJournalStore::open(
            device_handler_journal_path,
            runtime.station_id(),
            runtime.generation(),
        )
        .map_err(|error| {
            io::Error::other(format!(
                "Station BACnet DeviceHandler journal recovery failed: {error}"
            ))
        })?;
        let device_handler_store = Arc::new(Mutex::new(device_handler_store));
        dispatcher = dispatcher
            .with_device_handler_journal(device_handler_store, authorize, verify_password, || {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
                    .map_err(|error| error.to_string())
            })
            .map_err(|error| {
                io::Error::other(format!(
                    "Station BACnet DeviceHandler dispatcher initialization failed: {error}"
                ))
            })?;
        runtime.start().map_err(|error| {
            io::Error::other(format!("Station Runtime activation failed: {error:?}"))
        })?;
        Self::start_inner(
            runtime,
            clock,
            config,
            shutdown,
            Some(Box::new(dispatcher)),
            None,
            None,
        )
    }

    /// Start the complete BACnet production composition under one Station owner.
    ///
    /// The command ledger, BACnet COV journal, command-authority WAL and
    /// DeviceHandler journal are all recovered before Runtime activation.
    /// WriteProperty/WPM are gated by the Station command-authority preflight;
    /// signed Worker admission, DeviceHandler state and BACnet dispatch share
    /// the same owner thread and generation.
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_bacnet_server_command_authority_journals<Authorize, VerifyPassword>(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        mut dispatcher: BacnetServerRuntimeDispatcher,
        admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
        cov_journal_path: impl AsRef<std::path::Path>,
        command_authority_journal_path: impl AsRef<std::path::Path>,
        device_handler_journal_path: impl AsRef<std::path::Path>,
        authorize: Authorize,
        verify_password: VerifyPassword,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)>
    where
        Authorize: FnMut(
                &avic_engineering_core::bacnet_server_write::BacnetWritePrincipal,
                &BacnetDeviceAuthorization,
            ) -> Result<(), String>
            + Send
            + 'static,
        VerifyPassword: FnMut(
                &avic_engineering_core::bacnet_server_write::BacnetWritePrincipal,
                Option<&str>,
            ) -> Result<(), String>
            + Send
            + 'static,
    {
        attach_command_ledger(&mut runtime, &cov_journal_path)?;
        runtime
            .attach_bacnet_cov_delivery_journal(&cov_journal_path, clock.now_ms())
            .map_err(|error| {
                io::Error::other(format!(
                    "Station BACnet COV journal recovery failed: {error:?}"
                ))
            })?;

        let command_authority = CommandAuthorityStore::open(
            command_authority_journal_path,
            runtime.station_id(),
            runtime.generation(),
        )
        .map_err(|error| {
            io::Error::other(format!(
                "Station BACnet command-authority WAL recovery failed: {error}"
            ))
        })?;

        let device_handler_store = BacnetDeviceHandlerJournalStore::open(
            device_handler_journal_path,
            runtime.station_id(),
            runtime.generation(),
        )
        .map_err(|error| {
            io::Error::other(format!(
                "Station BACnet DeviceHandler journal recovery failed: {error}"
            ))
        })?;
        let device_handler_store = Arc::new(Mutex::new(device_handler_store));

        dispatcher = dispatcher.with_command_authority_preflight_write_gate();
        dispatcher = dispatcher
            .with_device_handler_journal(device_handler_store, authorize, verify_password, || {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
                    .map_err(|error| error.to_string())
            })
            .map_err(|error| {
                io::Error::other(format!(
                    "Station BACnet DeviceHandler dispatcher initialization failed: {error}"
                ))
            })?;

        runtime.start().map_err(|error| {
            io::Error::other(format!("Station Runtime activation failed: {error:?}"))
        })?;
        Self::start_inner(
            runtime,
            clock,
            config,
            shutdown,
            Some(Box::new(dispatcher)),
            Some(admission_authority),
            Some(command_authority),
        )
    }

    /// Start the production BACnet Server with the shared Host Owner queue.
    ///
    /// The caller must pass clones of the same HostControlClientSlot to
    /// HostControlProvisioningDeps::with_bacnet_point_write_slot and this
    /// Station owner entrypoint. Host attaches its client during startup;
    /// the dispatcher then submits physical point writes through that exact
    /// Host owner instead of a disconnected or test-only callback.
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_bacnet_server_command_authority_journals_and_host_slot<
        Authorize,
        VerifyPassword,
    >(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        mut dispatcher: BacnetServerRuntimeDispatcher,
        admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
        cov_journal_path: impl AsRef<std::path::Path>,
        command_authority_journal_path: impl AsRef<std::path::Path>,
        device_handler_journal_path: impl AsRef<std::path::Path>,
        host_point_write_slot: crate::host_control_runtime::HostControlClientSlot,
        authorize: Authorize,
        verify_password: VerifyPassword,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)>
    where
        Authorize: FnMut(
                &avic_engineering_core::bacnet_server_write::BacnetWritePrincipal,
                &BacnetDeviceAuthorization,
            ) -> Result<(), String>
            + Send
            + 'static,
        VerifyPassword: FnMut(
                &avic_engineering_core::bacnet_server_write::BacnetWritePrincipal,
                Option<&str>,
            ) -> Result<(), String>
            + Send
            + 'static,
    {
        crate::station_control_service::BacnetServerRpcDispatcher::bind_host_control_client_slot(
            &mut dispatcher,
            host_point_write_slot,
        )
        .map_err(|error| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("BACnet Server Host Owner queue binding failed: {error}"),
            )
        })?;
        Self::start_with_bacnet_server_command_authority_journals(
            runtime,
            clock,
            config,
            shutdown,
            dispatcher,
            admission_authority,
            cov_journal_path,
            command_authority_journal_path,
            device_handler_journal_path,
            authorize,
            verify_password,
        )
    }

    /// Open the durable command authority WAL before Runtime activation and
    /// place it inside the same Station Owner queue as the Runtime itself.
    pub fn start_with_command_authority_journal(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        journal_path: impl AsRef<std::path::Path>,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        attach_command_ledger(&mut runtime, &journal_path)?;
        let authority_path = journal_path
            .as_ref()
            .with_file_name("command-authority.wal");
        let store = CommandAuthorityStore::open(
            &authority_path,
            runtime.station_id(),
            runtime.generation(),
        )
        .map_err(|error| {
            io::Error::other(format!(
                "Station command authority WAL initialization failed: {error}"
            ))
        })?;
        runtime.start().map_err(|error| {
            io::Error::other(format!("Station Runtime activation failed: {error:?}"))
        })?;
        Self::start_inner(runtime, clock, config, shutdown, None, None, Some(store))
    }

    /// Production BACnet composition: recover command authority before Runtime
    /// activation, then keep it in the sole owner alongside BACnet dispatch.
    pub fn start_with_bacnet_server_admission_and_command_authority_journal(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        dispatcher: Box<dyn crate::station_control_service::BacnetServerRpcDispatcher>,
        admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
        journal_path: impl AsRef<std::path::Path>,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        attach_command_ledger(&mut runtime, &journal_path)?;
        let authority_path = journal_path
            .as_ref()
            .with_file_name("command-authority.wal");
        let store = CommandAuthorityStore::open(
            &authority_path,
            runtime.station_id(),
            runtime.generation(),
        )
        .map_err(|error| {
            io::Error::other(format!(
                "Station command authority WAL initialization failed: {error}"
            ))
        })?;
        runtime.start().map_err(|error| {
            io::Error::other(format!("Station Runtime activation failed: {error:?}"))
        })?;
        Self::start_inner(
            runtime,
            clock,
            config,
            shutdown,
            Some(dispatcher),
            Some(admission_authority),
            Some(store),
        )
    }

    /// Attach an already recovered command-authority store to the running Station owner.
    pub fn start_with_admission_and_command_authority(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
        command_authority: CommandAuthorityStore,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        Self::start_inner(
            runtime,
            clock,
            config,
            shutdown,
            None,
            Some(admission_authority),
            Some(command_authority),
        )
    }

    /// BACnet Server and command authority share the same Station owner thread.
    pub fn start_with_bacnet_server_admission_and_command_authority(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        dispatcher: Box<dyn crate::station_control_service::BacnetServerRpcDispatcher>,
        admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
        command_authority: CommandAuthorityStore,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        Self::start_inner(
            runtime,
            clock,
            config,
            shutdown,
            Some(dispatcher),
            Some(admission_authority),
            Some(command_authority),
        )
    }

    /// Start the single Station owner with its BACnet Server dispatcher attached.
    pub fn start_with_bacnet_server_dispatcher(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        dispatcher: Box<dyn crate::station_control_service::BacnetServerRpcDispatcher>,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        Self::start_inner(
            runtime,
            clock,
            config,
            shutdown,
            Some(dispatcher),
            None,
            None,
        )
    }

    /// Start the single Station owner with a trusted signed admission catalog.
    pub fn start_with_admission_authority(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        Self::start_inner(
            runtime,
            clock,
            config,
            shutdown,
            None,
            Some(admission_authority),
            None,
        )
    }

    /// Start the Station owner with both BACnet Server dispatch and signed Worker admission.
    pub fn start_with_bacnet_server_dispatcher_and_admission_authority(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        dispatcher: Box<dyn crate::station_control_service::BacnetServerRpcDispatcher>,
        admission_authority: crate::driver_admission::SignedDriverAdmissionAuthority,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        Self::start_inner(
            runtime,
            clock,
            config,
            shutdown,
            Some(dispatcher),
            Some(admission_authority),
            None,
        )
    }

    fn start_inner(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
        dispatcher: Option<Box<dyn crate::station_control_service::BacnetServerRpcDispatcher>>,
        admission_authority: Option<crate::driver_admission::SignedDriverAdmissionAuthority>,
        command_authority: Option<CommandAuthorityStore>,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        if let Some(store) = command_authority.as_ref() {
            runtime
                .install_station_command_ownership(store.fencing_epoch())
                .map_err(|error| {
                    io::Error::other(format!(
                        "Station command-source registry initialization failed: {error:?}"
                    ))
                })?;
            runtime
                .register_station_command_source(
                    crate::station_command_ownership::StationCommandSource::Operator,
                    "*".to_owned(),
                )
                .map_err(|error| {
                    io::Error::other(format!(
                        "Station operator command-source registration failed: {error:?}"
                    ))
                })?;
        }
        let request_timeout = config.request_timeout;
        let server = StationControlUdsServer::bind(config)?;
        let service = match (dispatcher, admission_authority, command_authority) {
            (Some(dispatcher), Some(authority), Some(store)) => StationRuntimeControlService::start_with_bacnet_server_admission_and_command_authority(runtime, clock, dispatcher, authority, store)?,
            (None, None, Some(store)) => StationRuntimeControlService::start_with_command_authority(runtime, clock, store)?,
            (Some(dispatcher), Some(authority), None) => StationRuntimeControlService::start_with_bacnet_server_dispatcher_and_admission_authority(runtime, clock, dispatcher, authority)?,
            (None, Some(authority), None) => StationRuntimeControlService::start_with_admission_authority(runtime, clock, authority)?,
            (Some(dispatcher), None, None) => StationRuntimeControlService::start_with_bacnet_server_dispatcher(runtime, clock, dispatcher)?,
            (None, None, None) => StationRuntimeControlService::start(runtime, clock)?,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "unsupported Station owner authority composition")),
        };
        let adapter = HostStationRuntimeControlAdapter::new(service.client(), request_timeout)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Station Runtime Host adapter timeout is invalid",
                )
            })?;
        let replay_guard = Arc::new(Mutex::new(SessionReplayGuard::new(4096).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station Runtime replay guard capacity is invalid",
            )
        })?));
        let server_client = service.client();
        let server_shutdown = Arc::clone(&shutdown);
        let server_join = thread::Builder::new()
            .name("avic-station-control-uds-owner".to_owned())
            .spawn(move || server.run(server_client, server_shutdown, replay_guard))?;
        Ok((
            Self {
                service: Some(service),
                shutdown,
                server_join: Some(server_join),
            },
            adapter,
        ))
    }

    /// Stop accepting UDS sessions, join the listener workers, then stop the
    /// single Station Runtime owner. Errors are surfaced to service shutdown.
    pub fn shutdown(mut self) -> io::Result<()> {
        self.shutdown.store(true, Ordering::Release);
        let server_result = match self.server_join.take() {
            Some(join) => join
                .join()
                .map_err(|_| io::Error::other("Station Control UDS owner panicked"))?,
            None => Ok(()),
        };
        let service_result = match self.service.take() {
            Some(service) => service
                .shutdown()
                .map_err(|_| io::Error::other("Station Runtime owner panicked")),
            None => Ok(()),
        };
        server_result.and(service_result)
    }
}

impl Drop for LinuxStationRuntimeOwner {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(join) = self.server_join.take() {
            let _ = join.join();
        }
        // Dropping the service sends its terminal owner command and joins it.
        drop(self.service.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_control::StationRuntimeControlClient;
    use crate::session_auth::SessionContext;
    use crate::station_control_handshake::{
        StationControlCredential, StationControlCredentialProvider,
    };
    use crate::station_control_service::StationMonotonicClock;
    use crate::station_control_uds::StationUdsPeerPolicy;
    use crate::station_runtime::StationRuntime;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct RejectUnprovisionedCredentials;

    impl StationControlCredentialProvider for RejectUnprovisionedCredentials {
        fn resolve(
            &self,
            _key_id: &str,
            _requested: &SessionContext,
        ) -> io::Result<StationControlCredential> {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "test credential is not provisioned",
            ))
        }
    }

    #[test]
    fn starts_and_stops_real_station_runtime_owner_and_authenticated_uds_listener() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "avic-station-runtime-owner-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();

        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let socket_path = root.join("station-control.sock");
        let cov_journal_path = root.join("station-cov.wal");
        let config = StationControlUdsConfig {
            socket_path: socket_path.clone(),
            host_uid: uid,
            allowed_peers: vec![StationUdsPeerPolicy {
                uid,
                gid,
                expected_pid: Some(std::process::id()),
            }],
            credentials: Arc::new(RejectUnprovisionedCredentials),
            connection_workers: 1,
            request_timeout: std::time::Duration::from_secs(2),
        };
        let runtime = StationRuntime::new("station-owner-test", 1).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let (owner, adapter) = LinuxStationRuntimeOwner::start_with_cov_journal(
            runtime,
            StationMonotonicClock::new(),
            config,
            shutdown.clone(),
            &cov_journal_path,
        )
        .unwrap();

        assert!(socket_path.exists());
        assert!(cov_journal_path.exists());
        assert!(root.join("command-ledger.log").exists());
        assert!(adapter.monotonic_now_ms().is_ok());
        owner.shutdown().unwrap();
        assert!(shutdown.load(Ordering::Acquire));
        assert!(!socket_path.exists());
        assert!(std::fs::metadata(&cov_journal_path).unwrap().len() > 0);
        std::fs::remove_dir_all(root).unwrap();
    }
}

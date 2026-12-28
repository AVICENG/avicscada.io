//! Platform lifecycle wrapper for a Station Runtime Control endpoint.
//!
//! The Node starts the dedicated Runtime owner and exactly one platform control
//! transport. It does not launch protocol Workers (Supervisor-only), read
//! SecretStore, or claim that the Runtime Artifact/keys are production trusted.

use crate::session_auth::SessionReplayGuard;
use crate::station_control_service::{
    BacnetServerRpcDispatcher, StationMonotonicClock, StationRuntimeControlClient,
    StationRuntimeControlService,
};
use crate::station_deployment_identity::StationDeploymentIdentity;
use crate::station_runtime::StationRuntime;
#[cfg(target_os = "linux")]
use crate::station_runtime_bootstrap::{
    StationRuntimeBootstrapError, VerifiedStationRuntimeDeployment,
};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

pub struct StationRuntimeNode {
    shutdown: Arc<AtomicBool>,
    endpoint_join: Option<JoinHandle<io::Result<()>>>,
    service: Option<StationRuntimeControlService>,
    deployment_identity: StationDeploymentIdentity,
    _replay_guard: Arc<Mutex<SessionReplayGuard>>,
}

impl StationRuntimeNode {
    /// Start the Linux Station process from a deployment that has already
    /// crossed signature, manifest-set, Artifact-digest and FBD-IR validation.
    /// Journals are attached before Runtime activation and the UDS endpoint
    /// becomes visible only after the Station owner is running.
    #[cfg(target_os = "linux")]
    pub fn start_uds_from_verified_deployment(
        deployment: VerifiedStationRuntimeDeployment,
        clock: StationMonotonicClock,
        config: crate::station_control_uds::StationControlUdsConfig,
        journal_path: impl AsRef<std::path::Path>,
        scan_period: Duration,
        first_deadline: Instant,
        execution_budget: Duration,
    ) -> io::Result<Self> {
        let runtime = deployment
            .build_station_runtime(scan_period, first_deadline, execution_budget)
            .map_err(|error: StationRuntimeBootstrapError| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("verified Station deployment rejected: {error:?}"),
                )
            })?;
        Self::start_uds_with_cov_journal(runtime, clock, config, journal_path)
    }

    /// Production BACnet/IP server entrypoint: attach durable COV/command
    /// journals and move the Station-owned BACnet Server dispatcher into the
    /// same exclusive owner thread before the UDS endpoint becomes active.
    #[cfg(target_os = "linux")]
    pub fn start_uds_with_cov_journal_and_bacnet_server_dispatcher(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_uds::StationControlUdsConfig,
        journal_path: impl AsRef<std::path::Path>,
        dispatcher: Box<dyn BacnetServerRpcDispatcher>,
    ) -> io::Result<Self> {
        let command_ledger_path = journal_path.as_ref().with_file_name("command-ledger.log");
        runtime
            .attach_command_ledger(&command_ledger_path)
            .map_err(|error| {
                io::Error::other(format!(
                    "Station command ledger initialization failed: {error:?}"
                ))
            })?;
        if !runtime.has_durable_bacnet_client_cov_journal() {
            let client_cov_journal_path = journal_path
                .as_ref()
                .with_file_name("bacnet-client-cov.wal");
            runtime
                .attach_bacnet_client_cov_journal(&client_cov_journal_path)
                .map_err(|error| {
                    io::Error::other(format!(
                        "Station BACnet client COV WAL initialization failed: {error:?}"
                    ))
                })?;
        }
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
        Self::start_uds_with_dispatcher(runtime, clock, config, dispatcher)
    }

    /// Start a Station endpoint with the durable COV journal attached before
    /// ownership transfers to the Runtime thread. The path is trusted Host
    /// configuration; it is never accepted from a Worker or remote API.
    #[cfg(target_os = "linux")]
    pub fn start_uds_with_cov_journal(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_uds::StationControlUdsConfig,
        journal_path: impl AsRef<std::path::Path>,
    ) -> io::Result<Self> {
        let command_ledger_path = journal_path.as_ref().with_file_name("command-ledger.log");
        runtime
            .attach_command_ledger(&command_ledger_path)
            .map_err(|error| {
                io::Error::other(format!(
                    "Station command ledger initialization failed: {error:?}"
                ))
            })?;
        if !runtime.has_durable_bacnet_client_cov_journal() {
            let client_cov_journal_path = journal_path
                .as_ref()
                .with_file_name("bacnet-client-cov.wal");
            runtime
                .attach_bacnet_client_cov_journal(&client_cov_journal_path)
                .map_err(|error| {
                    io::Error::other(format!(
                        "Station BACnet client COV WAL initialization failed: {error:?}"
                    ))
                })?;
        }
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
        Self::start_uds(runtime, clock, config)
    }

    /// Windows production equivalent of the BACnet server UDS entrypoint.
    #[cfg(windows)]
    pub fn start_named_pipe_with_cov_journal_and_bacnet_server_dispatcher(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_named_pipe::StationControlNamedPipeConfig,
        journal_path: impl AsRef<std::path::Path>,
        dispatcher: Box<dyn BacnetServerRpcDispatcher>,
    ) -> io::Result<Self> {
        let command_ledger_path = journal_path.as_ref().with_file_name("command-ledger.log");
        runtime
            .attach_command_ledger(&command_ledger_path)
            .map_err(|error| {
                io::Error::other(format!(
                    "Station command ledger initialization failed: {error:?}"
                ))
            })?;
        if !runtime.has_durable_bacnet_client_cov_journal() {
            let client_cov_journal_path = journal_path
                .as_ref()
                .with_file_name("bacnet-client-cov.wal");
            runtime
                .attach_bacnet_client_cov_journal(&client_cov_journal_path)
                .map_err(|error| {
                    io::Error::other(format!(
                        "Station BACnet client COV WAL initialization failed: {error:?}"
                    ))
                })?;
        }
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
        Self::start_named_pipe_with_dispatcher(runtime, clock, config, dispatcher)
    }

    /// Windows equivalent of start_uds_with_cov_journal.
    #[cfg(windows)]
    pub fn start_named_pipe_with_cov_journal(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_named_pipe::StationControlNamedPipeConfig,
        journal_path: impl AsRef<std::path::Path>,
    ) -> io::Result<Self> {
        let command_ledger_path = journal_path.as_ref().with_file_name("command-ledger.log");
        runtime
            .attach_command_ledger(&command_ledger_path)
            .map_err(|error| {
                io::Error::other(format!(
                    "Station command ledger initialization failed: {error:?}"
                ))
            })?;
        if !runtime.has_durable_bacnet_client_cov_journal() {
            let client_cov_journal_path = journal_path
                .as_ref()
                .with_file_name("bacnet-client-cov.wal");
            runtime
                .attach_bacnet_client_cov_journal(&client_cov_journal_path)
                .map_err(|error| {
                    io::Error::other(format!(
                        "Station BACnet client COV WAL initialization failed: {error:?}"
                    ))
                })?;
        }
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
        Self::start_named_pipe(runtime, clock, config)
    }

    #[cfg(target_os = "linux")]
    pub fn start_uds(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_uds::StationControlUdsConfig,
    ) -> io::Result<Self> {
        Self::start_uds_with_optional_dispatcher(runtime, clock, config, None)
    }

    #[cfg(windows)]
    pub fn start_named_pipe(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_named_pipe::StationControlNamedPipeConfig,
    ) -> io::Result<Self> {
        Self::start_named_pipe_with_optional_dispatcher(runtime, clock, config, None)
    }

    #[cfg(target_os = "linux")]
    fn start_uds_with_optional_dispatcher(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_uds::StationControlUdsConfig,
        dispatcher: Option<Box<dyn BacnetServerRpcDispatcher>>,
    ) -> io::Result<Self> {
        // Every Linux Station endpoint gets a durable Point publication WAL,
        // not only the BACnet/COV-specialized entrypoint. The socket path is
        // trusted Host configuration and never comes from Worker/API payloads.
        if !runtime.has_durable_point_publication_journal() {
            let publication_journal_path =
                config.socket_path.with_extension("point-publications.wal");
            runtime
                .attach_point_publication_journal(&publication_journal_path)
                .map_err(|error| {
                    io::Error::other(format!(
                        "Station Point History WAL initialization failed: {error:?}"
                    ))
                })?;
        }
        let server = crate::station_control_uds::StationControlUdsServer::bind(config)?;
        Self::start_endpoint(
            runtime,
            clock,
            dispatcher,
            move |client, shutdown, replay_guard| server.run(client, shutdown, replay_guard),
        )
    }

    #[cfg(target_os = "linux")]
    pub fn start_uds_with_dispatcher(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_uds::StationControlUdsConfig,
        dispatcher: Box<dyn BacnetServerRpcDispatcher>,
    ) -> io::Result<Self> {
        Self::start_uds_with_optional_dispatcher(runtime, clock, config, Some(dispatcher))
    }

    #[cfg(windows)]
    fn start_named_pipe_with_optional_dispatcher(
        mut runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_named_pipe::StationControlNamedPipeConfig,
        dispatcher: Option<Box<dyn BacnetServerRpcDispatcher>>,
    ) -> io::Result<Self> {
        // Windows named-pipe Stations need the same durable publication WAL
        // as Linux UDS Stations; otherwise History consumers would ACK a
        // non-existent event journal and silently lose crash recovery.
        if !runtime.has_durable_point_publication_journal() {
            let program_data = std::env::var_os("ProgramData").ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "ProgramData is required for the Station Point History WAL",
                )
            })?;
            let station_component = runtime
                .station_id()
                .as_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            let directory = std::path::PathBuf::from(program_data)
                .join("AVIC")
                .join("StationRuntime")
                .join(station_component);
            std::fs::create_dir_all(&directory)?;
            let publication_journal_path = directory.join("point-publications.wal");
            runtime
                .attach_point_publication_journal(&publication_journal_path)
                .map_err(|error| {
                    io::Error::other(format!(
                        "Station Point History WAL initialization failed: {error:?}"
                    ))
                })?;
        }
        let server =
            crate::station_control_named_pipe::StationControlNamedPipeServer::bind(config)?;
        Self::start_endpoint(
            runtime,
            clock,
            dispatcher,
            move |client, shutdown, replay_guard| server.run(client, shutdown, replay_guard),
        )
    }

    #[cfg(windows)]
    pub fn start_named_pipe_with_dispatcher(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_named_pipe::StationControlNamedPipeConfig,
        dispatcher: Box<dyn BacnetServerRpcDispatcher>,
    ) -> io::Result<Self> {
        Self::start_named_pipe_with_optional_dispatcher(runtime, clock, config, Some(dispatcher))
    }

    fn start_endpoint<F>(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        dispatcher: Option<Box<dyn BacnetServerRpcDispatcher>>,
        serve: F,
    ) -> io::Result<Self>
    where
        F: FnOnce(
                crate::station_control_service::StationRuntimeControlClient,
                Arc<AtomicBool>,
                Arc<Mutex<SessionReplayGuard>>,
            ) -> io::Result<()>
            + Send
            + 'static,
    {
        let deployment_identity = runtime.deployment_identity().cloned().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station Runtime requires a sealed deployment identity before endpoint activation",
            )
        })?;
        if deployment_identity.station_artifact_id().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station Runtime endpoint requires an Artifact ID verified from a signed deployment envelope",
            ));
        }
        let service = match dispatcher {
            Some(dispatcher) => StationRuntimeControlService::start_with_bacnet_server_dispatcher(
                runtime, clock, dispatcher,
            )?,
            None => StationRuntimeControlService::start(runtime, clock)?,
        };
        let client = service.client();
        let replay_guard = Arc::new(Mutex::new(SessionReplayGuard::new(4096).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot initialize Station Runtime replay guard",
            )
        })?));
        let thread_replay_guard = Arc::clone(&replay_guard);
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let endpoint_join = match thread::Builder::new()
            .name("avic-station-runtime-endpoint".to_owned())
            .spawn(move || serve(client, thread_shutdown, thread_replay_guard))
        {
            Ok(join) => join,
            Err(error) => {
                let _ = service.shutdown();
                return Err(error);
            }
        };
        Ok(Self {
            shutdown,
            endpoint_join: Some(endpoint_join),
            service: Some(service),
            deployment_identity,
            _replay_guard: replay_guard,
        })
    }

    /// Clone the trusted in-process owner client for composition roots that
    /// publish this exact Station Runtime to the Engineering API registry.
    /// This is not an external transport client and must never cross a process
    /// boundary or replace the authenticated UDS/Named Pipe endpoint.
    pub fn control_client(&self) -> io::Result<StationRuntimeControlClient> {
        self.service
            .as_ref()
            .map(StationRuntimeControlService::client)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotConnected, "Station Runtime is stopped")
            })
    }

    /// Immutable deployment identity sealed before this Node became active.
    pub fn deployment_identity(&self) -> &StationDeploymentIdentity {
        &self.deployment_identity
    }

    pub fn shutdown(mut self) -> io::Result<()> {
        self.stop_inner()
    }

    fn stop_inner(&mut self) -> io::Result<()> {
        self.shutdown.store(true, Ordering::Release);
        let mut first_error = None;
        if let Some(endpoint) = self.endpoint_join.take() {
            match endpoint.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => first_error = Some(error),
                Err(_) => {
                    first_error =
                        Some(io::Error::other("Station Runtime endpoint thread panicked"));
                }
            }
        }
        if let Some(service) = self.service.take() {
            if service.shutdown().is_err() && first_error.is_none() {
                first_error = Some(io::Error::other("Station Runtime owner thread panicked"));
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for StationRuntimeNode {
    fn drop(&mut self) {
        let _ = self.stop_inner();
    }
}
#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;
    use crate::session_auth::SessionContext;
    use crate::station_control_handshake::{
        StationControlCredential, StationControlCredentialProvider,
    };
    use crate::station_control_uds::{StationControlUdsConfig, StationUdsPeerPolicy};
    use crate::station_deployment_identity::StationDeploymentIdentity;
    use std::sync::Arc;
    fn test_runtime_prepared() -> StationRuntime {
        let points = vec!["test.point".to_owned()];
        let digest = "a".repeat(64);
        let identity = StationDeploymentIdentity::from_verified_manifest_set(
            "install-test",
            "project-test",
            "station-node-test",
            1,
            [(
                "driver-test",
                "manifest-test",
                digest.as_str(),
                "worker:driver-test",
                points.as_slice(),
            )],
            1,
            1,
        );
        let identity = identity
            .with_verified_station_artifact_id(&format!("sta-{}", "a".repeat(64)))
            .unwrap();
        StationRuntime::new_with_deployment_identity(identity).unwrap()
    }

    fn test_runtime() -> StationRuntime {
        let mut runtime = test_runtime_prepared();
        runtime.start().unwrap();
        runtime
    }

    struct RejectAllCredentials;
    impl StationControlCredentialProvider for RejectAllCredentials {
        fn resolve(
            &self,
            _key_id: &str,
            _requested: &SessionContext,
        ) -> io::Result<StationControlCredential> {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "no provisioned test credential",
            ))
        }
    }
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn node_rejects_runtime_without_sealed_deployment_identity() {
        let runtime = StationRuntime::new("station-node-test", 1).unwrap();
        let result = StationRuntimeNode::start_endpoint(
            runtime,
            StationMonotonicClock::new(),
            None,
            |_client, _shutdown, _replay_guard| Ok(()),
        );
        assert!(matches!(
            result,
            Err(error) if error.kind() == io::ErrorKind::InvalidInput
        ));
    }

    struct TickObservedDispatcher(Arc<AtomicBool>);

    impl BacnetServerRpcDispatcher for TickObservedDispatcher {
        fn tick(&mut self, _runtime: &mut StationRuntime) {
            self.0.store(true, Ordering::Release);
        }

        fn dispatch(
            &mut self,
            _runtime: &mut StationRuntime,
            _request: &crate::bacnet_server_rpc::BacnetServerRpcRequest,
            _binding: &crate::worker_ingress::TrustedWorkerIngressBinding,
        ) -> crate::bacnet_server_rpc::BacnetServerRpcResponse {
            unreachable!("the Node wiring test only observes owner-thread maintenance")
        }

        fn dispatch_with_command_authority(
            &mut self,
            runtime: &mut StationRuntime,
            request: &crate::bacnet_server_rpc::BacnetServerRpcRequest,
            binding: &crate::worker_ingress::TrustedWorkerIngressBinding,
            _authority: Option<&crate::command_authority::CommandAuthorityStore>,
            _now_ns: u64,
        ) -> crate::bacnet_server_rpc::BacnetServerRpcResponse {
            self.dispatch(runtime, request, binding)
        }
    }

    #[test]
    fn node_runs_injected_bacnet_server_dispatcher_on_station_owner() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "avic-station-node-bacnet-test-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let config = StationControlUdsConfig {
            socket_path: directory.join("station-control.sock"),
            host_uid: uid,
            allowed_peers: vec![StationUdsPeerPolicy {
                uid,
                gid,
                expected_pid: None,
            }],
            credentials: Arc::new(RejectAllCredentials),
            connection_workers: 1,
            request_timeout: std::time::Duration::from_secs(2),
        };
        let observed = Arc::new(AtomicBool::new(false));
        let node = StationRuntimeNode::start_uds_with_cov_journal_and_bacnet_server_dispatcher(
            test_runtime_prepared(),
            StationMonotonicClock::new(),
            config,
            directory.join("cov-delivery.journal"),
            Box::new(TickObservedDispatcher(Arc::clone(&observed))),
        )
        .unwrap();

        for _ in 0..100 {
            if observed.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            observed.load(Ordering::Acquire),
            "BACnet server dispatcher must be ticked by the exclusive Station owner"
        );
        node.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn node_starts_and_stops_separate_uds_endpoint_and_runtime_owner() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "avic-station-node-test-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let config = StationControlUdsConfig {
            socket_path: directory.join("station-control.sock"),
            host_uid: uid,
            allowed_peers: vec![StationUdsPeerPolicy {
                uid,
                gid,
                expected_pid: None,
            }],
            credentials: Arc::new(RejectAllCredentials),
            connection_workers: 1,
            request_timeout: std::time::Duration::from_secs(2),
        };
        let runtime = test_runtime();
        let node =
            StationRuntimeNode::start_uds(runtime, StationMonotonicClock::new(), config).unwrap();
        assert!(directory
            .join("station-control.point-publications.wal")
            .exists());
        node.shutdown().unwrap();
        assert!(!directory.join("station-control.sock").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::session_auth::SessionContext;
    use crate::station_control_handshake::{
        StationControlCredential, StationControlCredentialProvider,
    };
    use crate::station_control_named_pipe::{
        StationControlNamedPipeConfig, StationNamedPipePeerPolicy,
    };
    use crate::station_deployment_identity::StationDeploymentIdentity;

    fn test_runtime() -> StationRuntime {
        let points = vec!["test.point".to_owned()];
        let digest = "a".repeat(64);
        let identity = StationDeploymentIdentity::from_verified_manifest_set(
            "install-test",
            "project-test",
            "station-node-test",
            1,
            [(
                "driver-test",
                "manifest-test",
                digest.as_str(),
                "station-source-test",
                points.as_slice(),
            )],
            1,
            1,
        );
        let identity = identity
            .with_verified_station_artifact_id(&format!("sta-{}", "a".repeat(64)))
            .unwrap();
        let mut runtime = StationRuntime::new_with_deployment_identity(identity).unwrap();
        runtime.start().unwrap();
        runtime
    }

    struct RejectAllCredentials;
    impl StationControlCredentialProvider for RejectAllCredentials {
        fn resolve(
            &self,
            _key_id: &str,
            _requested: &SessionContext,
        ) -> io::Result<StationControlCredential> {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "no provisioned test credential",
            ))
        }
    }

    #[test]
    fn node_starts_and_stops_separate_named_pipe_endpoint_and_runtime_owner() {
        let sid = crate::station_control_named_pipe::current_process_sid().unwrap();
        let config = StationControlNamedPipeConfig {
            pipe_name: format!(
                r"\\.\pipe\avic-station-control-node-test-{}",
                std::process::id()
            ),
            host_sid: sid.clone(),
            peer_policy: StationNamedPipePeerPolicy {
                expected_client_sid: sid,
                expected_client_pid: None,
            },
            credentials: Arc::new(RejectAllCredentials),
            connection_workers: 1,
            request_timeout: std::time::Duration::from_secs(2),
        };
        let runtime = test_runtime();
        let node =
            StationRuntimeNode::start_named_pipe(runtime, StationMonotonicClock::new(), config)
                .unwrap();
        node.shutdown().unwrap();
    }
}

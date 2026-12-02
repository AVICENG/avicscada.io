//! Platform lifecycle wrapper for a Station Runtime Control endpoint.
//!
//! The Node starts the dedicated Runtime owner and exactly one platform control
//! transport. It does not launch protocol Workers (Supervisor-only), read
//! SecretStore, or claim that the Runtime Artifact/keys are production trusted.

use crate::station_control_handshake::StationControlAdmission;
use crate::station_control_service::{StationMonotonicClock, StationRuntimeControlService};
use crate::station_runtime::StationRuntime;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

#[cfg(test)]
fn rejecting_test_admission() -> Arc<StationControlAdmission> {
    struct RejectAllCredentials;
    impl crate::station_control_handshake::StationControlCredentialProvider for RejectAllCredentials {
        fn resolve(
            &self,
            _key_id: &str,
            _requested: &crate::session_auth::SessionContext,
        ) -> io::Result<crate::station_control_handshake::StationControlCredential> {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "test admission intentionally rejects every credential",
            ))
        }
    }

    Arc::new(StationControlAdmission::new(
        Arc::new(RejectAllCredentials),
        crate::session_auth::SessionReplayGuard::new(16)
            .expect("fixed test replay capacity is valid"),
    ))
}

pub struct StationRuntimeNode {
    shutdown: Arc<AtomicBool>,
    endpoint_join: Option<JoinHandle<io::Result<()>>>,
    service: Option<StationRuntimeControlService>,
}

impl StationRuntimeNode {
    /// Production-oriented startup path: the caller must obtain provisions
    /// through the protected OS bootstrap and supply a live Supervisor epoch
    /// source. Empty/invalid provisions fail before the endpoint is bound.
    #[cfg(target_os = "linux")]
    pub fn start_uds_with_provisioned_credentials(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_uds::StationControlUdsConfig,
        provisions: Vec<crate::station_control_handshake::ProvisionedStationControlCredential>,
        epoch_source: Arc<dyn crate::station_control_handshake::SupervisorEpochSource>,
        replay_capacity: usize,
    ) -> io::Result<Self> {
        let admission = Arc::new(StationControlAdmission::from_provisioned(
            provisions,
            epoch_source,
            replay_capacity,
        )?);
        Self::start_uds(runtime, clock, config, admission)
    }

    #[cfg(target_os = "linux")]
    pub fn start_uds(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_uds::StationControlUdsConfig,
        admission: Arc<StationControlAdmission>,
    ) -> io::Result<Self> {
        let server = crate::station_control_uds::StationControlUdsServer::bind(config)?;
        Self::start_endpoint(runtime, clock, move |client, shutdown| {
            server.run(client, admission, shutdown)
        })
    }

    /// Windows counterpart of the provisioned startup path. The caller
    /// must obtain provisions through a protected OS bootstrap.
    #[cfg(windows)]
    pub fn start_named_pipe_with_provisioned_credentials(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_named_pipe::StationControlNamedPipeConfig,
        provisions: Vec<crate::station_control_handshake::ProvisionedStationControlCredential>,
        epoch_source: Arc<dyn crate::station_control_handshake::SupervisorEpochSource>,
        replay_capacity: usize,
    ) -> io::Result<Self> {
        let admission = Arc::new(StationControlAdmission::from_provisioned(
            provisions,
            epoch_source,
            replay_capacity,
        )?);
        Self::start_named_pipe(runtime, clock, config, admission)
    }

    #[cfg(windows)]
    pub fn start_named_pipe(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_named_pipe::StationControlNamedPipeConfig,
        admission: Arc<StationControlAdmission>,
    ) -> io::Result<Self> {
        let server =
            crate::station_control_named_pipe::StationControlNamedPipeServer::bind(config)?;
        Self::start_endpoint(runtime, clock, move |client, shutdown| {
            server.run(client, admission, shutdown)
        })
    }

    fn start_endpoint<F>(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        serve: F,
    ) -> io::Result<Self>
    where
        F: FnOnce(
                crate::station_control_service::StationRuntimeControlClient,
                Arc<AtomicBool>,
            ) -> io::Result<()>
            + Send
            + 'static,
    {
        let service = StationRuntimeControlService::start(runtime, clock)?;
        let client = service.client();
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let endpoint_join = match thread::Builder::new()
            .name("avic-station-runtime-endpoint".to_owned())
            .spawn(move || serve(client, thread_shutdown))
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
        })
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
    use crate::station_control_uds::{StationControlUdsConfig, StationUdsPeerCredentials};
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn provisioned_node_start_fails_before_binding_when_credentials_are_missing() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("avic-station-node-bootstrap-{nonce}"));
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let config = StationControlUdsConfig {
            socket_path: directory.join("station-control.sock"),
            host_uid: uid,
            allowed_peers: vec![StationUdsPeerCredentials { uid, gid }],
            connection_workers: 1,
            request_timeout: std::time::Duration::from_secs(2),
        };
        let epoch_source: Arc<dyn crate::station_control_handshake::SupervisorEpochSource> =
            Arc::new(|| Ok(1));
        let runtime = StationRuntime::new("station-node-bootstrap-test", 1).unwrap();
        let error = StationRuntimeNode::start_uds_with_provisioned_credentials(
            runtime,
            StationMonotonicClock::new(),
            config,
            Vec::new(),
            epoch_source,
            16,
        )
        .err()
        .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(!directory.exists());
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
            allowed_peers: vec![StationUdsPeerCredentials { uid, gid }],
            connection_workers: 1,
            request_timeout: std::time::Duration::from_secs(2),
        };
        let mut runtime = StationRuntime::new("station-node-test", 1).unwrap();
        runtime.start().unwrap();
        let node = StationRuntimeNode::start_uds(
            runtime,
            StationMonotonicClock::new(),
            config,
            rejecting_test_admission(),
        )
        .unwrap();
        node.shutdown().unwrap();
        assert!(!directory.join("station-control.sock").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::station_control_named_pipe::StationControlNamedPipeConfig;

    #[test]
    fn provisioned_named_pipe_node_fails_before_binding_when_credentials_are_missing() {
        let sid = crate::station_control_named_pipe::current_process_sid().unwrap();
        let config = StationControlNamedPipeConfig {
            pipe_name: format!(
                r"\\.\pipe\avic-station-control-bootstrap-test-{}",
                std::process::id()
            ),
            host_sid: sid.clone(),
            allowed_client_sids: vec![sid],
            connection_workers: 1,
            request_timeout: std::time::Duration::from_secs(2),
        };
        let epoch_source: Arc<dyn crate::station_control_handshake::SupervisorEpochSource> =
            Arc::new(|| Ok(1));
        let runtime = StationRuntime::new("station-node-bootstrap-test", 1).unwrap();
        let error = StationRuntimeNode::start_named_pipe_with_provisioned_credentials(
            runtime,
            StationMonotonicClock::new(),
            config,
            Vec::new(),
            epoch_source,
            16,
        )
        .err()
        .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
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
            allowed_client_sids: vec![sid],
            connection_workers: 1,
            request_timeout: std::time::Duration::from_secs(2),
        };
        let mut runtime = StationRuntime::new("station-node-test", 1).unwrap();
        runtime.start().unwrap();
        let node = StationRuntimeNode::start_named_pipe(
            runtime,
            StationMonotonicClock::new(),
            config,
            rejecting_test_admission(),
        )
        .unwrap();
        node.shutdown().unwrap();
    }
}

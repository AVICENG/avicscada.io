//! Linux production owner for Station Runtime Control and its authenticated UDS endpoint.
//!
//! The StationRuntime must already be Running and bound to its verified
//! deployment identity. This owner keeps the Runtime command queue and UDS
//! listener alive together and exposes only the narrow Host adapter.

use crate::session_auth::SessionReplayGuard;
use crate::station_control_service::{
    HostStationRuntimeControlAdapter, StationMonotonicClock, StationRuntimeControlService,
};
use crate::station_control_uds::{StationControlUdsConfig, StationControlUdsServer};
use crate::station_runtime::StationRuntime;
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

impl LinuxStationRuntimeOwner {
    /// Start a real Station Runtime owner and its mutual-authentication UDS
    /// endpoint. The config credential provider must use the same service-owned
    /// SecretStore as the Supervisor credential source.
    pub fn start(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: StationControlUdsConfig,
        shutdown: Arc<AtomicBool>,
    ) -> io::Result<(Self, HostStationRuntimeControlAdapter)> {
        let request_timeout = config.request_timeout;
        let server = StationControlUdsServer::bind(config)?;
        let service = StationRuntimeControlService::start(runtime, clock)?;
        let adapter = HostStationRuntimeControlAdapter::new(
            service.client(),
            request_timeout,
        )
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station Runtime Host adapter timeout is invalid",
            )
        })?;
        let replay_guard = Arc::new(Mutex::new(
            SessionReplayGuard::new(4096).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Station Runtime replay guard capacity is invalid",
                )
            })?,
        ));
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

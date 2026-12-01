//! Platform lifecycle wrapper for a Station Runtime Control endpoint.
//!
//! The Node starts the dedicated Runtime owner and exactly one platform control
//! transport. It does not launch protocol Workers (Supervisor-only), read
//! SecretStore, or claim that the Runtime Artifact/keys are production trusted.

use crate::station_control_service::{StationMonotonicClock, StationRuntimeControlService};
use crate::station_runtime::StationRuntime;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

pub struct StationRuntimeNode {
    shutdown: Arc<AtomicBool>,
    endpoint_join: Option<JoinHandle<io::Result<()>>>,
    service: Option<StationRuntimeControlService>,
}

impl StationRuntimeNode {
    #[cfg(target_os = "linux")]
    pub fn start_uds(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_uds::StationControlUdsConfig,
    ) -> io::Result<Self> {
        let server = crate::station_control_uds::StationControlUdsServer::bind(config)?;
        Self::start_endpoint(runtime, clock, move |client, shutdown| {
            server.run(client, shutdown)
        })
    }

    #[cfg(windows)]
    pub fn start_named_pipe(
        runtime: StationRuntime,
        clock: StationMonotonicClock,
        config: crate::station_control_named_pipe::StationControlNamedPipeConfig,
    ) -> io::Result<Self> {
        let server = crate::station_control_named_pipe::StationControlNamedPipeServer::bind(config)?;
        Self::start_endpoint(runtime, clock, move |client, shutdown| {
            server.run(client, shutdown)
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
                    first_error = Some(io::Error::other("Station Runtime endpoint thread panicked"));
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

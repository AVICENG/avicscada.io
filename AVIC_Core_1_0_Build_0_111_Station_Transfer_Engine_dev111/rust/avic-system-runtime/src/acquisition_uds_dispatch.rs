//! Bounded Linux AVAQ dispatch executor for one authenticated C Worker.
//!
//! This task owns blocking UDS accept/read/write outside the Station Runtime
//! owner loop. It registers exactly one bounded per-Worker dispatch receiver,
//! authenticates the OS peer through AcquisitionUdsEndpoint, installs the
//! resulting AVAQ session against the live Runtime control binding, and then
//! executes one dispatch at a time. A transport failure ends this task; the
//! Supervisor must reap/restart the Worker and provision a strictly newer
//! authenticated Epoch/Session before acquisition resumes.
//!
//! Shutdown waits for any in-progress socket operation to reach the endpoint's
//! configured I/O deadline. The endpoint timeout is bounded to 60 seconds.

use crate::acquisition_uds::{AcquisitionUdsEndpoint, AcquisitionUdsError};
use crate::station_control_service::{StationDataPlaneError, StationRuntimeControlClient};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

const DISPATCH_IDLE_POLL: Duration = Duration::from_millis(10);
const RUNTIME_BINDING_TIMEOUT: Duration = Duration::from_secs(2);

/// One dedicated blocking-I/O task for one Supervisor-pinned Worker process.
///
/// The receiver is per Worker, so one slow device/serial bus cannot consume
/// another Worker's dispatch queue. The Station Runtime owner remains the
/// sole owner of scheduler state and Point publication.
pub struct AcquisitionUdsDispatchTask {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<Result<(), AcquisitionUdsError>>>,
    ready: Receiver<Result<(), &'static str>>,
}

impl AcquisitionUdsDispatchTask {
    /// Start a transport task for an already-bound private UDS endpoint.
    ///
    /// The endpoint authenticates the connecting process before this task asks
    /// Runtime to install its acquisition session. worker_id must match the
    /// endpoint's pinned session identity; mismatch is rejected before dispatch.
    pub fn spawn(
        endpoint: AcquisitionUdsEndpoint,
        client: StationRuntimeControlClient,
        worker_id: impl Into<String>,
    ) -> Result<Self, AcquisitionUdsError> {
        let worker_id = worker_id.into();
        if worker_id.trim().is_empty() || worker_id.len() > 128 {
            return Err(AcquisitionUdsError::PeerIdentityMismatch);
        }

        let dispatches = client
            .register_acquisition_dispatch_worker(worker_id.clone())
            .map_err(map_runtime_error)?;
        let ingress = client.acquisition_ingress();
        let task_client = client.clone();
        let task_worker_id = worker_id.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let task_stop = Arc::clone(&stop);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);

        let join = match thread::Builder::new()
            .name(format!("avic-avaq-{}", worker_id))
            .spawn(move || {
                let result = run_worker_transport(
                    endpoint,
                    &task_client,
                    &task_worker_id,
                    dispatches,
                    &ingress,
                    &task_stop,
                    ready_tx.clone(),
                );
                if result.is_err() {
                    let _ = ready_tx.send(Err("avaq_worker_session_install_failed"));
                }
                let _ = task_client.unregister_acquisition_dispatch_worker(&task_worker_id);
                result
            })
        {
            Ok(join) => join,
            Err(error) => {
                let _ = client.unregister_acquisition_dispatch_worker(&worker_id);
                return Err(AcquisitionUdsError::Io(error.to_string()));
            }
        };

        Ok(Self {
            stop,
            join: Some(join),
            ready: ready_rx,
        })
    }

    /// Wait until the authenticated Worker peer has been installed in Station Runtime.
    pub fn wait_until_ready(&self, timeout: Duration) -> Result<(), &'static str> {
        if timeout.is_zero() {
            return Err("avaq_ready_timeout_invalid");
        }
        match self.ready.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("avaq_worker_session_ready_timeout"),
        }
    }

    /// Whether the dedicated transport thread has already exited.
    pub fn is_finished(&self) -> bool {
        self.join.as_ref().map_or(true, |join| join.is_finished())
    }

    /// Request shutdown and join the transport task.
    ///
    /// If a Worker is currently silent, join may wait until the endpoint's
    /// bounded read timeout expires. It never waits on the Station owner loop.
    pub fn shutdown(mut self) -> Result<(), AcquisitionUdsError> {
        self.stop_and_join()
    }

    fn stop_and_join(&mut self) -> Result<(), AcquisitionUdsError> {
        self.stop.store(true, Ordering::Release);
        match self.join.take() {
            Some(join) => match join.join() {
                Ok(result) => result,
                Err(_) => Err(AcquisitionUdsError::Io(
                    "AVAQ UDS dispatch task panicked".to_owned(),
                )),
            },
            None => Ok(()),
        }
    }
}

impl Drop for AcquisitionUdsDispatchTask {
    fn drop(&mut self) {
        let _ = self.stop_and_join();
    }
}

fn run_worker_transport(
    endpoint: AcquisitionUdsEndpoint,
    client: &StationRuntimeControlClient,
    worker_id: &str,
    dispatches: Receiver<crate::acquisition_runtime_owner::AcquisitionDispatchRequest>,
    ingress: &crate::acquisition_runtime_queue::AcquisitionRuntimeIngress,
    stop: &AtomicBool,
    ready: SyncSender<Result<(), &'static str>>,
) -> Result<(), AcquisitionUdsError> {
    let mut connection = endpoint.accept_authenticated()?;
    let acquisition_binding = connection.authenticated_binding().clone();
    if acquisition_binding.identity().worker_id != worker_id {
        return Err(AcquisitionUdsError::PeerIdentityMismatch);
    }

    let control_binding = client
        .active_ingress_binding(worker_id.to_owned(), RUNTIME_BINDING_TIMEOUT)
        .map_err(map_runtime_error)?
        .ok_or_else(|| {
            AcquisitionUdsError::Io(
                "no live Station Runtime control binding for authenticated Worker".to_owned(),
            )
        })?;

    client
        .install_acquisition_session(
            acquisition_binding,
            control_binding,
            RUNTIME_BINDING_TIMEOUT,
        )
        .map_err(map_runtime_error)?;
    let _ = ready.send(Ok(()));

    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }

        match dispatches.recv_timeout(DISPATCH_IDLE_POLL) {
            Ok(dispatch) => {
                // This call performs bounded AVAQ socket I/O only on this
                // dedicated task. Typed events return through bounded ingress.
                connection.serve_runtime_dispatch(dispatch, ingress)?;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

fn map_runtime_error(error: StationDataPlaneError) -> AcquisitionUdsError {
    AcquisitionUdsError::Io(format!("Station Runtime acquisition binding failed: {error:?}"))
}

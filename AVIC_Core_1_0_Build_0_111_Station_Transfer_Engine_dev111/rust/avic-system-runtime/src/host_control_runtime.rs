//! Single-owner, bounded command queue for the local Runtime Host control plane.
//!
//! This module deliberately does not open a socket or named pipe. Platform
//! transports must authenticate their peer, enforce ACLs, frame requests and
//! submit bounded bodies through this queue. The WorkerSupervisor is moved
//! into one dedicated thread and is never shared with connection threads.

use crate::host_control::{HostControlError, HostControlRequest, MAX_HOST_CONTROL_FRAME_BYTES};
use crate::WorkerSupervisor;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Maximum interval between autonomous Supervisor watchdog cycles.
pub const SUPERVISOR_WATCHDOG_INTERVAL: Duration = Duration::from_millis(100);

pub const HOST_CONTROL_QUEUE_CAPACITY: usize = 128;

enum Command {
    Request {
        body: Vec<u8>,
        response: SyncSender<Result<Vec<u8>, HostControlError>>,
    },
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostControlSubmitError {
    EmptyFrame,
    FrameTooLarge,
    QueueFull,
    ServiceStopped,
}

impl std::fmt::Display for HostControlSubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFrame => write!(f, "Host Control request frame is empty"),
            Self::FrameTooLarge => write!(f, "Host Control request frame is too large"),
            Self::QueueFull => write!(f, "Host Control command queue is full"),
            Self::ServiceStopped => write!(f, "Host Control dispatcher has stopped"),
        }
    }
}

impl std::error::Error for HostControlSubmitError {}

/// A cloneable submission handle. Clones share one bounded queue and one
/// Supervisor owner; they never obtain direct access to Supervisor state.
#[derive(Clone)]
pub struct HostControlClient {
    sender: SyncSender<Command>,
}

impl HostControlClient {
    /// Submit one bounded JSON request without waiting for queue capacity.
    /// The caller receives a one-shot response channel on success.
    pub fn submit(
        &self,
        body: Vec<u8>,
    ) -> Result<Receiver<Result<Vec<u8>, HostControlError>>, HostControlSubmitError> {
        if body.is_empty() {
            return Err(HostControlSubmitError::EmptyFrame);
        }
        if body.len() > MAX_HOST_CONTROL_FRAME_BYTES {
            return Err(HostControlSubmitError::FrameTooLarge);
        }

        let (response_tx, response_rx) = mpsc::sync_channel(1);
        let command = Command::Request {
            body,
            response: response_tx,
        };
        match self.sender.try_send(command) {
            Ok(()) => Ok(response_rx),
            Err(TrySendError::Full(_)) => Err(HostControlSubmitError::QueueFull),
            Err(TrySendError::Disconnected(_)) => Err(HostControlSubmitError::ServiceStopped),
        }
    }
}

/// Owns the dispatcher thread. Explicit shutdown (also used by Drop) places
/// a terminal command after already accepted work and joins the owner thread.
pub struct HostControlRuntime {
    client: HostControlClient,
    join: Option<JoinHandle<()>>,
}

impl HostControlRuntime {
    /// Construct the sole WorkerSupervisor inside its dedicated owner thread.
    /// The supervisor itself never crosses a thread boundary; this matters on
    /// Windows where it owns process HANDLEs that are intentionally !Send.
    pub fn start<F>(create_supervisor: F) -> std::io::Result<Self>
    where
        F: FnOnce() -> std::io::Result<WorkerSupervisor> + Send + 'static,
    {
        let (sender, receiver) = mpsc::sync_channel(HOST_CONTROL_QUEUE_CAPACITY);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("avic-runtime-host-control".to_owned())
            .spawn(move || match create_supervisor() {
                Ok(supervisor) => {
                    let _ = ready_tx.send(Ok(()));
                    run_dispatcher(supervisor, receiver);
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                }
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                client: HostControlClient { sender },
                join: Some(join),
            }),
            Ok(Err(error)) => {
                let _ = join.join();
                Err(error)
            }
            Err(_) => {
                let _ = join.join();
                Err(std::io::Error::other(
                    "Runtime Host dispatcher exited before initialization completed",
                ))
            }
        }
    }

    pub fn client(&self) -> HostControlClient {
        self.client.clone()
    }

    /// Stop accepting requests, process all previously accepted commands,
    /// then join the single owner thread.
    pub fn shutdown(mut self) -> std::thread::Result<()> {
        let _ = self.client.sender.send(Command::Shutdown);
        match self.join.take() {
            Some(join) => join.join(),
            None => Ok(()),
        }
    }
}

fn run_dispatcher(mut supervisor: WorkerSupervisor, receiver: Receiver<Command>) {
    loop {
        // Recovery ownership belongs to this one Supervisor owner thread.
        // Tick before handling each request so a continuously busy control
        // queue cannot starve process/heartbeat/startup watchdog work.
        let _watchdog_events = supervisor.watchdog_tick();

        match receiver.recv_timeout(SUPERVISOR_WATCHDOG_INTERVAL) {
            Ok(Command::Request { body, response }) => {
                let result = HostControlRequest::parse(&body)
                    .map(|request| request.dispatch(&mut supervisor));
                let _ = response.send(result);
            }
            Ok(Command::Shutdown) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Idle Host must still detect exits, missed heartbeats and
                // startup/response deadlines without Core polling.
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    // supervisor is dropped here, on its sole owner thread.
}

impl Drop for HostControlRuntime {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            let _ = self.client.sender.send(Command::Shutdown);
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn request(operation: &str, payload: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "contract": crate::host_control::HOST_CONTROL_CONTRACT,
            "version": crate::host_control::HOST_CONTROL_VERSION,
            "request_id": "queue-test-01",
            "operation": operation,
            "payload": payload
        }))
        .unwrap()
    }

    #[test]
    fn bounded_queue_dispatches_requests_from_cloned_clients() {
        let runtime = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let client_a = runtime.client();
        let client_b = runtime.client();

        let ping = client_a
            .submit(request("ping", json!({})))
            .unwrap()
            .recv()
            .unwrap()
            .unwrap();
        let ping: Value = serde_json::from_slice(&ping).unwrap();
        assert_eq!(ping["request_id"], "queue-test-01");
        assert_eq!(ping["ok"], true);

        let inventory = client_b
            .submit(request("list_workers", json!({})))
            .unwrap()
            .recv()
            .unwrap()
            .unwrap();
        let inventory: Value = serde_json::from_slice(&inventory).unwrap();
        assert_eq!(inventory["result"], json!([]));

        runtime.shutdown().unwrap();
    }

    #[test]
    fn supervisor_initialization_failure_is_returned_to_caller() {
        let result =
            HostControlRuntime::start(|| Err(std::io::Error::other("test initialization failure")));
        assert!(result.is_err());
    }

    #[test]
    fn rejects_empty_and_oversized_frames_before_queueing() {
        let runtime = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let client = runtime.client();
        assert_eq!(
            client.submit(Vec::new()).unwrap_err(),
            HostControlSubmitError::EmptyFrame
        );
        assert_eq!(
            client
                .submit(vec![b'x'; MAX_HOST_CONTROL_FRAME_BYTES + 1])
                .unwrap_err(),
            HostControlSubmitError::FrameTooLarge
        );
        runtime.shutdown().unwrap();
    }

    #[test]
    fn invalid_request_is_rejected_without_panicking_owner_thread() {
        let runtime = HostControlRuntime::start(|| Ok(WorkerSupervisor::new())).unwrap();
        let client = runtime.client();
        let result = client.submit(b"{".to_vec()).unwrap().recv().unwrap();
        assert_eq!(result, Err(HostControlError::InvalidJson));

        let next = client
            .submit(request("ping", json!({})))
            .unwrap()
            .recv()
            .unwrap()
            .unwrap();
        let response: Value = serde_json::from_slice(&next).unwrap();
        assert_eq!(response["ok"], true);
        runtime.shutdown().unwrap();
    }
}

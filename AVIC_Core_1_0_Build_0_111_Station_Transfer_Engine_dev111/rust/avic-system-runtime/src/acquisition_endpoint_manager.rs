//! Host-owned lifecycle registry for authenticated AVAQ acquisition endpoints.
//!
//! Platform endpoint construction/authentication remains in acquisition_uds and
//! acquisition_named_pipe. This manager owns the dispatch task and immutable
//! configure descriptor for each Worker, rejects duplicate registrations, and
//! joins the transport task before releasing the descriptor. It is deliberately
//! separate from the AVWK telemetry endpoint managers.

use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

use crate::station_control_service::StationRuntimeControlClient;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcquisitionEndpointIdentity {
    pub station_id: String,
    pub artifact_id: String,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub artifact_generation: u64,
    pub runtime_generation: u64,
    pub epoch: u64,
    pub session_id: String,
}

impl AcquisitionEndpointIdentity {
    fn validate(&self) -> Result<(), &'static str> {
        for value in [&self.station_id, &self.artifact_id, &self.worker_id, &self.driver_instance_id, &self.session_id] {
            if value.trim().is_empty() || value.len() > 128 {
                return Err("avaq_endpoint_identity_invalid");
            }
        }
        if self.artifact_generation == 0
            || self.runtime_generation == 0
            || self.epoch == 0
            || self.runtime_generation != self.epoch
        {
            return Err("avaq_endpoint_generation_invalid");
        }
        Ok(())
    }

    pub fn from_active_binding(
        binding: &crate::worker_ingress::TrustedWorkerIngressBinding,
    ) -> Self {
        Self {
            station_id: binding.station_id().to_owned(),
            artifact_id: binding.artifact_id().to_owned(),
            worker_id: binding.worker_id().to_owned(),
            driver_instance_id: binding.driver_instance_id().to_owned(),
            artifact_generation: binding.generation(),
            runtime_generation: binding.epoch(),
            epoch: binding.epoch(),
            session_id: binding.session_id().to_owned(),
        }
    }

    pub fn session_identity(&self) -> crate::acquisition_binding::AcquisitionSessionIdentity {
        crate::acquisition_binding::AcquisitionSessionIdentity {
            station_id: self.station_id.clone(),
            artifact_id: self.artifact_id.clone(),
            generation: self.artifact_generation,
            worker_id: self.worker_id.clone(),
            driver_instance_id: self.driver_instance_id.clone(),
            worker_epoch: self.epoch,
            worker_session_id: self.session_id.clone(),
        }
    }
}

/// Build a strict descriptor from Host-measured server identity and the
/// authenticated active Worker binding. The caller supplies only the private
/// endpoint address and bounded timeouts; PID/start token and OS credentials
/// are captured by this process, never accepted from Worker or IPC input.
pub fn build_acquisition_descriptor(
    identity: &AcquisitionEndpointIdentity,
    endpoint: &str,
    connect_timeout: Duration,
    io_timeout: Duration,
) -> Result<Value, &'static str> {
    identity.validate()?;
    if endpoint.trim().is_empty() || endpoint.len() > 240
        || connect_timeout.is_zero() || connect_timeout > Duration::from_secs(60)
        || io_timeout.is_zero() || io_timeout > Duration::from_secs(60)
    {
        return Err("avaq_endpoint_configuration_invalid");
    }
    let server = crate::process_host::current_process_identity()
        .map_err(|_| "avaq_host_process_identity_unavailable")?;
    let mut descriptor = serde_json::json!({
        "endpoint": endpoint,
        "expected_server_pid": server.pid,
        "expected_server_start_token": server.start_token,
        "connect_timeout_ms": connect_timeout.as_millis() as u64,
        "io_timeout_ms": io_timeout.as_millis() as u64,
        "station_id": identity.station_id,
        "artifact_id": identity.artifact_id,
        "worker_id": identity.worker_id,
        "driver_instance_id": identity.driver_instance_id,
        "generation": identity.artifact_generation,
        "runtime_generation": identity.runtime_generation,
        "epoch": identity.epoch,
        "session_id": identity.session_id
    });
    #[cfg(target_os = "linux")]
    {
        descriptor["expected_server_uid"] = serde_json::json!(unsafe { libc::geteuid() });
        descriptor["expected_server_gid"] = serde_json::json!(unsafe { libc::getegid() });
    }
    #[cfg(windows)]
    {
        let sid = crate::worker_named_pipe::current_process_sid()
            .map_err(|_| "avaq_host_sid_unavailable")?;
        descriptor["expected_server_sid"] = serde_json::json!(sid);
    }
    validate_acquisition_descriptor(&descriptor, identity)?;
    Ok(descriptor)
}

/// Validate the complete Host-generated descriptor before it is injected into
/// the C Worker Configure payload. OS credentials are never caller-provided.
pub fn validate_acquisition_descriptor(
    descriptor: &Value,
    identity: &AcquisitionEndpointIdentity,
) -> Result<(), &'static str> {
    identity.validate()?;
    let object = descriptor
        .as_object()
        .ok_or("avaq_endpoint_descriptor_not_object")?;

    let mut allowed = vec![
        "endpoint",
        "expected_server_pid",
        "expected_server_start_token",
        "connect_timeout_ms",
        "io_timeout_ms",
        "station_id",
        "artifact_id",
        "worker_id",
        "driver_instance_id",
        "generation",
        "runtime_generation",
        "epoch",
        "session_id",
    ];
    #[cfg(windows)]
    allowed.push("expected_server_sid");
    #[cfg(unix)]
    {
        allowed.push("expected_server_uid");
        allowed.push("expected_server_gid");
    }

    if object.len() != allowed.len() || object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("avaq_endpoint_descriptor_fields_invalid");
    }
    object
        .get("endpoint")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty() && value.len() <= 240)
        .ok_or("avaq_endpoint_path_invalid")?;
    object
        .get("expected_server_pid")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0 && *value <= u32::MAX as u64)
        .ok_or("avaq_endpoint_server_pid_invalid")?;
    object
        .get("expected_server_start_token")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .ok_or("avaq_endpoint_server_start_token_invalid")?;
    for key in ["connect_timeout_ms", "io_timeout_ms"] {
        object
            .get(key)
            .and_then(Value::as_u64)
            .filter(|value| (1..=60_000).contains(value))
            .ok_or("avaq_endpoint_timeout_invalid")?;
    }
    #[cfg(unix)]
    for key in ["expected_server_uid", "expected_server_gid"] {
        object
            .get(key)
            .and_then(Value::as_u64)
            .filter(|value| *value <= u32::MAX as u64)
            .ok_or("avaq_endpoint_os_identity_invalid")?;
    }
    #[cfg(windows)]
    object
        .get("expected_server_sid")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty() && value.len() <= 183)
        .ok_or("avaq_endpoint_os_identity_invalid")?;

    if object.get("station_id").and_then(Value::as_str) != Some(identity.station_id.as_str())
        || object.get("artifact_id").and_then(Value::as_str) != Some(identity.artifact_id.as_str())
        || object.get("worker_id").and_then(Value::as_str) != Some(identity.worker_id.as_str())
        || object.get("driver_instance_id").and_then(Value::as_str) != Some(identity.driver_instance_id.as_str())
        || object.get("generation").and_then(Value::as_u64)
            != Some(identity.artifact_generation)
        || object.get("runtime_generation").and_then(Value::as_u64)
            != Some(identity.runtime_generation)
        || object.get("epoch").and_then(Value::as_u64) != Some(identity.epoch)
        || object.get("session_id").and_then(Value::as_str) != Some(identity.session_id.as_str())
    {
        return Err("avaq_endpoint_descriptor_identity_mismatch");
    }
    Ok(())
}

enum RunningAcquisitionTask {
    #[cfg(target_os = "linux")]
    Uds(crate::acquisition_uds_dispatch::AcquisitionUdsDispatchTask),
    #[cfg(windows)]
    NamedPipe(crate::acquisition_named_pipe::AcquisitionNamedPipeDispatchTask),
}

impl RunningAcquisitionTask {
    fn is_finished(&self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Self::Uds(task) => task.is_finished(),
            #[cfg(windows)]
            Self::NamedPipe(task) => task.is_finished(),
        }
    }

    fn wait_until_ready(&self, timeout: Duration) -> Result<(), &'static str> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Uds(task) => task.wait_until_ready(timeout),
            #[cfg(windows)]
            Self::NamedPipe(task) => task.wait_until_ready(timeout),
        }
    }

    fn shutdown(self) -> Result<(), String> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Uds(task) => task.shutdown().map_err(|error| format!("{error:?}")),
            #[cfg(windows)]
            Self::NamedPipe(task) => task.shutdown().map_err(|error| format!("{error:?}")),
        }
    }
}

struct ManagedEndpoint {
    identity: AcquisitionEndpointIdentity,
    descriptor: Value,
    task: RunningAcquisitionTask,
}

/// Owns AVAQ transport task lifetimes independently from AVWK telemetry.
///
/// The platform listener is created and bound before attach_* is called. The
/// dispatch task takes ownership of that listener, authenticates the Worker,
/// and installs the session with Station Runtime. A successful attach means
/// only that the task was created; it does NOT mean the Worker has connected.
/// The caller must still await the lifecycle AVAQ-session-ready acknowledgement
/// before allowing Worker START.
#[derive(Default)]
pub struct AcquisitionEndpointManager {
    endpoints: BTreeMap<String, ManagedEndpoint>,
}

impl AcquisitionEndpointManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind the Linux AVAQ listener directly from a live, opaque ACTIVE
    /// Runtime binding. The socket directory must already be provisioned by
    /// the Host with owner-only permissions; this method never creates it.
    #[cfg(target_os = "linux")]
    pub fn bind_and_attach_uds(
        &mut self,
        socket_directory: &std::path::Path,
        binding: &crate::worker_ingress::TrustedWorkerIngressBinding,
        runtime_client: StationRuntimeControlClient,
        connect_timeout: Duration,
        io_timeout: Duration,
    ) -> Result<Value, &'static str> {
        let identity = AcquisitionEndpointIdentity::from_active_binding(binding);
        identity.validate()?;
        if !identity.worker_id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)) {
            return Err("avaq_worker_id_not_path_safe");
        }
        let socket_path = socket_directory.join(format!("{}-{}.sock", identity.worker_id, identity.epoch));
        let (worker_uid, worker_gid) = crate::process_host::process_user_ids(binding.process_identity())
            .map_err(|_| "avaq_worker_os_identity_unavailable")?;
        let endpoint = crate::acquisition_uds::AcquisitionUdsEndpoint::bind(
            &socket_path,
            binding.process_identity().clone(),
            worker_uid,
            worker_gid,
            identity.session_identity(),
            io_timeout,
        )
        .map_err(|_| "avaq_uds_endpoint_bind_failed")?;
        let descriptor = build_acquisition_descriptor(
            &identity,
            socket_path.to_str().ok_or("avaq_endpoint_path_not_utf8")?,
            connect_timeout,
            io_timeout,
        )?;
        self.attach_uds(identity, descriptor.clone(), endpoint, runtime_client)?;
        Ok(descriptor)
    }

    #[cfg(windows)]
    pub fn bind_and_attach_named_pipe(
        &mut self,
        binding: &crate::worker_ingress::TrustedWorkerIngressBinding,
        runtime_client: StationRuntimeControlClient,
        connect_timeout: Duration,
        io_timeout: Duration,
    ) -> Result<Value, &'static str> {
        let identity = AcquisitionEndpointIdentity::from_active_binding(binding);
        identity.validate()?;
        if !identity.worker_id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b)) {
            return Err("avaq_worker_id_not_pipe_safe");
        }
        let worker_sid = crate::process_host::process_user_sid(binding.process_identity())
            .map_err(|_| "avaq_worker_sid_unavailable")?;
        let host_sid = crate::worker_named_pipe::current_process_sid()
            .map_err(|_| "avaq_host_sid_unavailable")?;
        let pipe_name = format!(r"\\.\pipe\avic-avaq-{}", identity.worker_id);
        let endpoint = crate::acquisition_named_pipe::AcquisitionNamedPipeEndpoint::bind(
            crate::acquisition_named_pipe::AcquisitionNamedPipeConfig {
                pipe_name: pipe_name.clone(),
                host_sid,
                worker_sid,
                process_identity: binding.process_identity().clone(),
                session_identity: identity.session_identity(),
                io_timeout,
            },
        )
        .map_err(|_| "avaq_named_pipe_bind_failed")?;
        let descriptor = build_acquisition_descriptor(&identity, &pipe_name, connect_timeout, io_timeout)?;
        self.attach_named_pipe(identity, descriptor.clone(), endpoint, runtime_client)?;
        Ok(descriptor)
    }

    #[cfg(target_os = "linux")]
    pub fn attach_uds(
        &mut self,
        identity: AcquisitionEndpointIdentity,
        descriptor: Value,
        endpoint: crate::acquisition_uds::AcquisitionUdsEndpoint,
        runtime_client: StationRuntimeControlClient,
    ) -> Result<(), &'static str> {
        validate_acquisition_descriptor(&descriptor, &identity)?;
        if self.endpoints.contains_key(&identity.worker_id) {
            return Err("avaq_endpoint_worker_already_registered");
        }
        let task = crate::acquisition_uds_dispatch::AcquisitionUdsDispatchTask::spawn(
            endpoint,
            runtime_client,
            identity.worker_id.clone(),
        )
        .map_err(|_| "avaq_endpoint_dispatch_task_start_failed")?;
        self.endpoints.insert(
            identity.worker_id.clone(),
            ManagedEndpoint {
                identity,
                descriptor,
                task: RunningAcquisitionTask::Uds(task),
            },
        );
        Ok(())
    }

    #[cfg(windows)]
    pub fn attach_named_pipe(
        &mut self,
        identity: AcquisitionEndpointIdentity,
        descriptor: Value,
        endpoint: crate::acquisition_named_pipe::AcquisitionNamedPipeEndpoint,
        runtime_client: StationRuntimeControlClient,
    ) -> Result<(), &'static str> {
        validate_acquisition_descriptor(&descriptor, &identity)?;
        if self.endpoints.contains_key(&identity.worker_id) {
            return Err("avaq_endpoint_worker_already_registered");
        }
        let task = crate::acquisition_named_pipe::AcquisitionNamedPipeDispatchTask::spawn(
            endpoint,
            runtime_client,
            identity.worker_id.clone(),
        )
        .map_err(|_| "avaq_endpoint_dispatch_task_start_failed")?;
        self.endpoints.insert(
            identity.worker_id.clone(),
            ManagedEndpoint {
                identity,
                descriptor,
                task: RunningAcquisitionTask::NamedPipe(task),
            },
        );
        Ok(())
    }

    pub fn descriptor(&self, worker_id: &str) -> Option<&Value> {
        self.endpoints.get(worker_id).map(|entry| &entry.descriptor)
    }

    pub fn identity(&self, worker_id: &str) -> Option<&AcquisitionEndpointIdentity> {
        self.endpoints.get(worker_id).map(|entry| &entry.identity)
    }

    /// Wait for kernel peer authentication and successful Station Runtime
    /// acquisition-session installation. This is the gate to Worker START.
    pub fn wait_until_ready(
        &self,
        worker_id: &str,
        timeout: Duration,
    ) -> Result<(), &'static str> {
        if timeout.is_zero() {
            return Err("avaq_ready_timeout_invalid");
        }
        self.endpoints
            .get(worker_id)
            .ok_or("avaq_endpoint_worker_not_registered")?
            .task
            .wait_until_ready(timeout)
    }

    /// Finished tasks remain registered until Supervisor explicitly reaps and
    /// releases their Worker session; this method is diagnostic, not cleanup.
    pub fn task_finished(&self, worker_id: &str) -> Option<bool> {
        self.endpoints.get(worker_id).map(|entry| entry.task.is_finished())
    }

    /// Remove the endpoint descriptor only after its transport thread has been
    /// joined. The caller must revoke the matching Runtime binding and reap the
    /// Worker process as part of the surrounding Supervisor transaction.
    pub fn stop_worker(&mut self, worker_id: &str) -> Result<bool, String> {
        let Some(entry) = self.endpoints.remove(worker_id) else {
            return Ok(false);
        };
        entry.task.shutdown()?;
        Ok(true)
    }

    pub fn stop_all(&mut self) -> Vec<(String, Result<(), String>)> {
        let endpoints = std::mem::take(&mut self.endpoints);
        endpoints
            .into_iter()
            .map(|(worker_id, entry)| (worker_id, entry.task.shutdown()))
            .collect()
    }

    pub fn registered_workers(&self) -> Vec<String> {
        self.endpoints.keys().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.endpoints.len()
    }

    pub fn is_empty(&self) -> bool {
        self.endpoints.is_empty()
    }

    /// Maximum transport join wait is bounded by the endpoint's configured
    /// I/O deadline (1..=60 s); this is not a process-reap confirmation.
    pub fn maximum_join_wait(io_timeout_ms: u64) -> Result<Duration, &'static str> {
        if !(1..=60_000).contains(&io_timeout_ms) {
            return Err("avaq_endpoint_timeout_invalid");
        }
        Ok(Duration::from_millis(io_timeout_ms))
    }
}

impl Drop for AcquisitionEndpointManager {
    fn drop(&mut self) {
        let _ = self.stop_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> AcquisitionEndpointIdentity {
        AcquisitionEndpointIdentity {
            station_id: "station-1".into(),
            artifact_id: "artifact-1".into(),
            worker_id: "worker-1".into(),
            driver_instance_id: "driver-1".into(),
            artifact_generation: 7,
            runtime_generation: 12,
            epoch: 12,
            session_id: "session-12".into(),
        }
    }

    fn descriptor() -> Value {
        let mut value = serde_json::json!({
            "endpoint": "/run/avic/avaq/worker-1.sock",
            "expected_server_pid": 100,
            "expected_server_start_token": 123456,
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "station_id": "station-1",
            "artifact_id": "artifact-1",
            "worker_id": "worker-1",
            "driver_instance_id": "driver-1",
            "generation": 7,
            "runtime_generation": 12,
            "epoch": 12,
            "session_id": "session-12"
        });
        #[cfg(unix)]
        {
            value["expected_server_uid"] = serde_json::json!(1000);
            value["expected_server_gid"] = serde_json::json!(1000);
        }
        #[cfg(windows)]
        {
            value["expected_server_sid"] = serde_json::json!("S-1-5-21-100");
        }
        value
    }

    #[test]
    fn accepts_exact_descriptor_for_active_worker_session() {
        validate_acquisition_descriptor(&descriptor(), &identity()).unwrap();
    }

    #[test]
    fn descriptor_is_built_from_measured_host_process_identity() {
        let value = build_acquisition_descriptor(
            &identity(),
            "/run/avic/avaq/worker-1-12.sock",
            Duration::from_secs(1),
            Duration::from_secs(2),
        ).unwrap();
        validate_acquisition_descriptor(&value, &identity()).unwrap();
        assert_eq!(
            value["expected_server_pid"].as_u64(),
            Some(std::process::id() as u64)
        );
        assert!(value["expected_server_start_token"].as_u64().unwrap_or(0) > 0);
    }

    #[test]
    fn rejects_station_artifact_and_driver_scope_mismatch() {
        for (field, replacement) in [
            ("station_id", "station-other"),
            ("artifact_id", "artifact-other"),
            ("driver_instance_id", "driver-other"),
        ] {
            let mut value = descriptor();
            value[field] = serde_json::json!(replacement);
            assert_eq!(
                validate_acquisition_descriptor(&value, &identity()),
                Err("avaq_endpoint_descriptor_identity_mismatch")
            );
        }
    }

    #[test]
    fn rejects_worker_generation_epoch_and_session_mismatch() {
        let mut value = descriptor();
        value["worker_id"] = serde_json::json!("worker-other");
        assert_eq!(
            validate_acquisition_descriptor(&value, &identity()),
            Err("avaq_endpoint_descriptor_identity_mismatch")
        );

        let mut value = descriptor();
        value["epoch"] = serde_json::json!(11);
        assert_eq!(
            validate_acquisition_descriptor(&value, &identity()),
            Err("avaq_endpoint_descriptor_identity_mismatch")
        );

        let mut value = descriptor();
        value["session_id"] = serde_json::json!("old-session");
        assert_eq!(
            validate_acquisition_descriptor(&value, &identity()),
            Err("avaq_endpoint_descriptor_identity_mismatch")
        );
    }

    #[test]
    fn rejects_unknown_fields_and_unbounded_timeouts() {
        let mut value = descriptor();
        value["caller_supplied_pid"] = serde_json::json!(100);
        assert_eq!(
            validate_acquisition_descriptor(&value, &identity()),
            Err("avaq_endpoint_descriptor_fields_invalid")
        );

        let mut value = descriptor();
        value["io_timeout_ms"] = serde_json::json!(60_001);
        assert_eq!(
            validate_acquisition_descriptor(&value, &identity()),
            Err("avaq_endpoint_timeout_invalid")
        );
    }

    #[test]
    fn server_process_start_token_is_mandatory() {
        let mut value = descriptor();
        value["expected_server_start_token"] = serde_json::json!(0);
        assert_eq!(
            validate_acquisition_descriptor(&value, &identity()),
            Err("avaq_endpoint_server_start_token_invalid")
        );
    }

    #[test]
    fn runtime_generation_must_equal_epoch() {
        let mut value = identity();
        value.runtime_generation = 13;
        assert_eq!(
            validate_acquisition_descriptor(&descriptor(), &value),
            Err("avaq_endpoint_generation_invalid")
        );
    }

    #[test]
    fn join_deadline_is_bounded() {
        assert_eq!(
            AcquisitionEndpointManager::maximum_join_wait(60_000),
            Ok(Duration::from_secs(60))
        );
        assert_eq!(
            AcquisitionEndpointManager::maximum_join_wait(0),
            Err("avaq_endpoint_timeout_invalid")
        );
        assert_eq!(
            AcquisitionEndpointManager::maximum_join_wait(60_001),
            Err("avaq_endpoint_timeout_invalid")
        );
    }
}

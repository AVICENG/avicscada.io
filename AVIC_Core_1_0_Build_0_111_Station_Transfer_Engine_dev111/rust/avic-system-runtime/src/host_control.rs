// Host Control mirrors the versioned RPC contract; its typed payloads and
// explicit argument lists intentionally remain visible at this trust boundary.
#![allow(
    clippy::type_complexity,
    clippy::too_many_arguments,
    clippy::needless_borrow,
    clippy::let_and_return,
    clippy::clone_on_copy
)]

//! Strict, versioned local control-plane request envelope.
//!
//! DEV340-B starts with read-only operations. Mutations are gated until the
//! trusted driver catalog, client authentication and platform ACL layers exist.

#[cfg(test)]
use crate::command_admission::PointContract;
use crate::command_admission::{
    admit_bacnet_command, admit_command, AccessLease, ArbitrationSnapshot, CommandOperation,
    CommandPriority, CommandRequest, CommandValue,
};
use crate::command_channel::{
    BacnetWriteValue, CommandDispatchFrame, ProtocolWrite, TrustedCommandBinding,
    COMMAND_CHANNEL_MAJOR, COMMAND_CHANNEL_MINOR,
};
use crate::control_sync::{BindingDescriptor, ProcessIdentity};
use crate::driver_admission::{DriverAdmissionApproval, DriverProtocol};
use crate::driver_instance::DriverInstanceDescriptor;
use crate::host_generation_ledger::HostGenerationLedger;
use crate::host_instance_table::{ActiveRuntimeSession, HostInstanceState, HostInstanceTable};
use crate::ipc::WorkerScope;
use crate::session_auth::VerifiedSession;
use crate::station_control_service::StationMonotonicClock;
use crate::station_runtime::{PointQuality, StationPointCommandSnapshot};
use crate::worker_ingress::{EndpointBindingIdentity, TrustedWorkerIngressBinding};
use crate::worker_registry::{PreparedWorkerInstance, WorkerRegistry};
use avic_engineering_core::bacnet_manager_contract::{
    bacnet_schedule_reference_property_asn_types, infer_bacnet_schedule_value_kind_with_references,
    niagara_split_failed_poll_list, BacnetScheduleTypeEvidence, BacnetScheduleValueKind,
    NiagaraPollFrequency, NiagaraPollList, NiagaraRpmCapability, NiagaraRpmRecovery,
    NiagaraRpmReject,
};
pub use avic_engineering_core::bacnet_port_contract::BacnetPointPortBinding;
use avic_engineering_core::bacnet_schedule_import::{
    BacnetCalendarEntry, BacnetSpecialEvent, BacnetWeeklySchedule,
};
use avic_engineering_core::station_model::DeviceOrigin;
use avic_security_core::{
    audit::{AuditChain, AuditEvent},
    identity_store::IdentityStore,
    rbac::Scope,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(test)]
pub(crate) fn test_audit_chain() -> Arc<AuditChain> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "avic-host-audit-test-{}-{id}.wal",
        std::process::id()
    ));
    Arc::new(AuditChain::open(path).expect("open test audit chain"))
}

#[cfg(test)]
pub(crate) fn test_identity_store() -> Arc<IdentityStore> {
    let directory = tempfile::tempdir().expect("create test identity directory");
    let path = directory.path().join("identity.json");
    let _ = Box::leak(Box::new(directory));
    Arc::new(IdentityStore::open(path).expect("open test identity store"))
}

pub const HOST_CONTROL_CONTRACT: &str = "avic.runtime.host";
pub const HOST_CONTROL_VERSION: u64 = 1;
pub const HOST_CONTROL_MUTATION_VERSION: u64 = 2;
pub const MAX_HOST_CONTROL_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_HOST_CONTROL_RESPONSE_BYTES: usize = 64 * 1024;
pub const MAX_HOST_CONTROL_WORKERS_PER_RESPONSE: usize = 128;

/// Verified point manifest returned only by the trusted Station Artifact resolver.
/// The client-provided Host Control request never carries point bindings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FbdInputBinding {
    pub point_id: String,
    pub block_id: String,
}

/// Identity extracted from a digest- and signature-verified Station Manifest.
/// The artifact ID is populated only by the filesystem resolver that selected
/// the immutable artifact directory; parsing unverified bytes cannot mint it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedStationArtifactIdentity {
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub driver_instance_id: String,
    pub artifact_id: String,
    pub generation: u64,
}

#[derive(Clone, Debug)]
pub struct ResolvedPointManifest {
    /// Present only when produced by a TrustedManifestResolver after signature verification.
    pub identity: Option<VerifiedStationArtifactIdentity>,
    /// Exact manifest digest returned only by a resolver after signature verification.
    pub verified_manifest_sha256: Option<String>,
    /// Immutable Station Artifact generation, distinct from process/runtime generation.
    pub artifact_generation: u64,
    pub protocol: DriverProtocol,
    pub source_id: String,
    pub point_ids: Vec<String>,
    pub point_bindings: Value,
    /// Signed Station Artifact mapping from protocol Points to FBD external inputs.
    pub fbd_input_bindings: Vec<FbdInputBinding>,
    /// Canonical enabled BACnet Network link ports, including each port's Network Number.
    pub bacnet_port_dispatches:
        Vec<avic_engineering_core::bacnet_port_contract::BacnetPortDispatch>,
    /// Exact Point → Device → physical port mapping from the signed Station manifest.
    pub bacnet_point_ports: Vec<BacnetPointPortBinding>,
    /// Legacy signed serial settings for Modbus RTU/BACnet MS/TP artifacts.
    pub serial_config: Option<Value>,
}

fn merge_signed_serial_config(
    worker_config: &mut serde_json::Map<String, Value>,
    serial: &Value,
) -> Result<String, &'static str> {
    let serial = serial
        .as_object()
        .ok_or("driver_instance_serial_config_invalid")?;
    let endpoint = serial
        .get("endpoint")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty() && value.len() <= 255)
        .ok_or("driver_instance_serial_endpoint_missing")?;

    // The immutable signed manifest is authoritative. A worker's pre-filled
    // values may only agree with it; unsigned config can never override a port.
    for (worker_key, signed_key) in [
        ("serial_port", "endpoint"),
        ("baud_rate", "baud_rate"),
        ("parity", "parity"),
        ("data_bits", "data_bits"),
        ("stop_bits", "stop_bits"),
        ("rts_mode", "rts_mode"),
        ("timeout", "timeout"),
    ] {
        let signed_value = serial
            .get(signed_key)
            .ok_or("driver_instance_serial_config_invalid")?;
        if worker_config
            .get(worker_key)
            .is_some_and(|existing| existing != signed_value)
        {
            return Err("driver_instance_serial_config_mismatch");
        }
        worker_config.insert(worker_key.to_owned(), signed_value.clone());
    }

    if serial
        .get("baud_rate")
        .and_then(Value::as_u64)
        .is_none_or(|value| value == 0)
        || !matches!(serial.get("data_bits").and_then(Value::as_u64), Some(7 | 8))
        || !matches!(serial.get("stop_bits").and_then(Value::as_u64), Some(1 | 2))
        || !matches!(
            serial.get("parity").and_then(Value::as_str),
            Some("N" | "E" | "O")
        )
        || !serial
            .get("timeout")
            .and_then(Value::as_f64)
            .is_some_and(|value| value.is_finite() && value > 0.0)
    {
        return Err("driver_instance_serial_config_invalid");
    }
    let rts_mode = serial
        .get("rts_mode")
        .and_then(Value::as_str)
        .ok_or("driver_instance_serial_config_invalid")?;
    if !matches!(rts_mode, "none" | "rts" | "rtscts" | "xonxoff") {
        return Err("driver_instance_serial_config_invalid");
    }

    Ok(endpoint.to_owned())
}

/// Match Niagara BBacnetNetworkLayer routerEntryLifetime semantics before
/// starting the native worker: default remains owned by the C worker (24h),
/// configured values are non-negative integer milliseconds, and values below
/// five minutes are clamped rather than creating an aggressively purged table.
/// The C worker repeats this validation at its IPC trust boundary.
fn normalize_bacnet_router_entry_lifetime(
    worker_config: &mut serde_json::Map<String, Value>,
) -> Result<(), &'static str> {
    const MIN_LIFETIME_MS: u64 = 5 * 60 * 1000;
    const CONFIG_KEY: &str = "router_entry_lifetime_ms";
    let Some(configured) = worker_config.get(CONFIG_KEY) else {
        // Preserve Niagara's one-day default in the C Network Layer.
        return Ok(());
    };
    let configured_ms = configured
        .as_i64()
        .filter(|value| *value >= 0)
        .ok_or("driver_instance_bacnet_router_lifetime_invalid")? as u64;
    worker_config.insert(
        CONFIG_KEY.to_owned(),
        Value::from(configured_ms.max(MIN_LIFETIME_MS)),
    );
    Ok(())
}

fn merge_bacnet_port_dispatches_config(
    worker_config: &mut serde_json::Map<String, Value>,
    dispatches: &[avic_engineering_core::bacnet_port_contract::BacnetPortDispatch],
) -> Result<Vec<String>, &'static str> {
    use avic_engineering_core::bacnet_port_contract::{
        BacnetPortTransport, BacnetPortWorkerBackend, MstpNodeRole, Rs485DirectionControl,
    };
    if dispatches.is_empty() {
        return Err("driver_instance_bacnet_network_ports_missing");
    }
    normalize_bacnet_router_entry_lifetime(worker_config)?;
    let network_id = dispatches[0].network_id.as_str();
    if network_id.trim().is_empty() {
        return Err("driver_instance_bacnet_network_port_invalid");
    }
    let ip_network_number = worker_config.get("network_number").and_then(Value::as_u64);
    let mut ip_count = 0usize;
    let mut ip_port_id: Option<String> = None;
    let mut port_ids: Vec<&str> = Vec::new();
    let mut network_numbers: Vec<u16> = Vec::new();
    let mut endpoints: Vec<String> = Vec::new();
    let mut mstp_ports = Vec::new();

    for dispatch in dispatches {
        if dispatch.network_id.as_str() != network_id
            || dispatch.port_id.trim().is_empty()
            || dispatch.port_id.len() > 128
            || dispatch.backend != BacnetPortWorkerBackend::BacnetCWorker
            || port_ids.contains(&dispatch.port_id.as_str())
            || dispatch.network_number == 0
            || dispatch.network_number == u16::MAX
            || network_numbers.contains(&dispatch.network_number)
        {
            return Err("driver_instance_bacnet_network_port_invalid");
        }
        port_ids.push(dispatch.port_id.as_str());
        network_numbers.push(dispatch.network_number);

        match dispatch.transport {
            BacnetPortTransport::Ip => {
                if dispatch.mstp.is_some()
                    || ip_network_number != Some(dispatch.network_number as u64)
                    || ip_port_id.is_some()
                {
                    return Err("driver_instance_bacnet_ip_port_mismatch");
                }
                ip_count += 1;
                ip_port_id = Some(dispatch.port_id.clone());
            }
            BacnetPortTransport::Mstp => {
                let mstp = dispatch
                    .mstp
                    .as_ref()
                    .ok_or("driver_instance_bacnet_mstp_config_missing")?;
                if mstp.serial_port.trim().is_empty()
                    || mstp.serial_port.len() >= 256
                    || mstp.baud_rate == 0
                    || match mstp.node_role {
                        MstpNodeRole::Master => mstp.station_mac > 127,
                        MstpNodeRole::Slave => !(128..=254).contains(&mstp.station_mac),
                    }
                    || mstp.max_master == 0
                    || mstp.max_master > 127
                    || (mstp.node_role == MstpNodeRole::Master
                        && mstp.station_mac > mstp.max_master)
                    || mstp.max_info_frames == 0
                    || endpoints
                        .iter()
                        .any(|endpoint| endpoint == &mstp.serial_port)
                {
                    return Err("driver_instance_bacnet_mstp_config_invalid");
                }
                let node_role = match mstp.node_role {
                    MstpNodeRole::Master => "master",
                    MstpNodeRole::Slave => "slave",
                };
                let direction_control = match mstp.direction_control {
                    Rs485DirectionControl::None => "none",
                    Rs485DirectionControl::RtsActiveHigh => "rts_active_high",
                    Rs485DirectionControl::RtsActiveLow => "rts_active_low",
                    Rs485DirectionControl::KernelManaged => "kernel_rs485",
                };
                endpoints.push(mstp.serial_port.clone());
                mstp_ports.push(serde_json::json!({
                    "port_id": dispatch.port_id,
                    "network_number": dispatch.network_number,
                    "serial_port": mstp.serial_port,
                    "baud_rate": mstp.baud_rate,
                    "node_role": node_role,
                    "station_mac": mstp.station_mac,
                    "max_master": mstp.max_master,
                    "max_info_frames": mstp.max_info_frames,
                    "data_bits": 8,
                    "stop_bits": 1,
                    "parity": "N",
                    "direction_control": direction_control
                }));
            }
        }
    }
    /* WorkerProcess currently inherits at most 32 serial handles on both
     * Unix and Windows. Reject oversized signed topologies here, before lease
     * acquisition or process creation, rather than failing late in spawn. */
    if ip_count > 1 || endpoints.len() + ip_count != dispatches.len() || endpoints.len() > 32 {
        return Err("driver_instance_bacnet_network_topology_invalid");
    }
    let normalized = Value::Array(mstp_ports);
    if let Some(existing) = worker_config.get("ports") {
        let existing_ports = existing
            .as_array()
            .ok_or("driver_instance_serial_config_mismatch")?;
        let normalized_ports = normalized
            .as_array()
            .ok_or("driver_instance_serial_config_mismatch")?;
        if !existing_ports.is_empty() && existing_ports.len() != normalized_ports.len() {
            return Err("driver_instance_serial_config_mismatch");
        }
        for (existing_port, expected_port) in existing_ports.iter().zip(normalized_ports) {
            for key in [
                "port_id",
                "network_number",
                "serial_port",
                "baud_rate",
                "node_role",
                "station_mac",
                "max_master",
                "max_info_frames",
                "data_bits",
                "stop_bits",
                "parity",
                "direction_control",
            ] {
                if existing_port.get(key).is_some()
                    && existing_port.get(key) != expected_port.get(key)
                {
                    return Err("driver_instance_serial_config_mismatch");
                }
            }
        }
    }
    if ip_count == 1 {
        let ip_port_id = ip_port_id.ok_or("driver_instance_bacnet_ip_port_missing")?;
        if worker_config.get("ip_port_id").is_some_and(|existing| {
            existing
                .as_str()
                .is_some_and(|value| value != "ip/default" && value != ip_port_id.as_str())
        }) {
            return Err("driver_instance_bacnet_ip_port_mismatch");
        }
        worker_config.insert("ip_port_id".to_owned(), Value::String(ip_port_id));
    } else {
        /* The signed Network Port dispatches are authoritative. Remove any
         * stale IP-only template fields so the single C Worker starts in
         * MS/TP-only mode instead of synthesizing an IP uplink. */
        for key in ["ip_port_id", "host", "port", "local_port", "network_number"] {
            worker_config.remove(key);
        }
    }
    worker_config.insert("ports".to_owned(), normalized.clone());
    if let Some(Value::Object(first)) = normalized
        .as_array()
        .and_then(|ports| ports.first())
        .cloned()
    {
        for key in [
            "serial_port",
            "baud_rate",
            "node_role",
            "station_mac",
            "max_master",
            "max_info_frames",
            "data_bits",
            "stop_bits",
            "parity",
            "direction_control",
        ] {
            if let Some(value) = first.get(key) {
                if worker_config
                    .get(key)
                    .is_some_and(|existing| existing != value)
                {
                    return Err("driver_instance_serial_config_mismatch");
                }
                worker_config.insert(key.to_owned(), value.clone());
            }
        }
    }
    Ok(endpoints)
}

fn driver_protocol_for_id(driver_id: &str) -> Option<DriverProtocol> {
    match driver_id {
        "bacnet-ip" => Some(DriverProtocol::BacnetIp),
        "knxnet-ip" => Some(DriverProtocol::KnxNetIp),
        "modbus-tcp" => Some(DriverProtocol::ModbusTcp),
        "modbus-rtu" => Some(DriverProtocol::ModbusRtu),
        _ => None,
    }
}

fn is_bacnet_driver_id(driver_id: &str) -> bool {
    matches!(
        driver_protocol_for_id(driver_id),
        Some(DriverProtocol::BacnetIp)
    )
}

fn stop_can_skip_endpoint_fence(
    state: &crate::host_instance_table::HostInstanceState,
    runtime_session_present: bool,
    endpoint_descriptor_attached: bool,
) -> bool {
    *state == crate::host_instance_table::HostInstanceState::Quarantined
        && !runtime_session_present
        && !endpoint_descriptor_attached
}

/// Resolves and verifies the exact immutable Station Artifact before any Host
/// resource or Runtime lane is mutated.
pub trait TrustedManifestResolver: Send + Sync {
    fn resolve(
        &self,
        scope: &WorkerScope,
        profile_id: &str,
        manifest_id: &str,
        manifest_sha256: &str,
    ) -> Result<ResolvedPointManifest, &'static str>;
}

/// Production admission authority. Implementations must derive driver
/// provisioning evidence from the trusted WorkerRegistry and current production
/// CI/release evidence. Physical point writes additionally require a fresh
/// LEASE/ARB/VALID context; the default command-admission method denies writes.
#[derive(Clone, Debug)]
pub struct PointCommandAdmissionRequest {
    pub command_id: String,
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub driver_instance_id: String,
    pub principal_id: String,
    pub worker_id: String,
    pub artifact_id: String,
    /// Ephemeral authenticated Worker session; distinct from the operator AccessLease.
    pub worker_session_id: String,
    pub generation: u64,
    pub fencing_epoch: u64,
    pub point_id: String,
    pub device_instance: u64,
    pub object_type: u64,
    pub object_instance: u64,
    pub property_id: u64,
    pub bacnet_priority: u64,
    pub value: CommandValue,
    pub deadline_ns: u64,
    pub now_ns: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointCommandAdmissionContext {
    pub lease: AccessLease,
    pub arbitration: ArbitrationSnapshot,
    /// Owner-consistent contract and signed ProxyExt read from Station Runtime.
    pub station_point: StationPointCommandSnapshot,
    pub trusted_priority: CommandPriority,
}

pub trait DriverAdmissionAuthority: Send + Sync {
    fn approve(
        &self,
        prepared: &PreparedWorkerInstance,
        protocol: &DriverProtocol,
    ) -> Result<DriverAdmissionApproval, &'static str>;

    /// Resolve the trusted LEASE, ARB and VALID evidence for one physical point
    /// command. Every implementation must bind the authenticated principal and
    /// persist an audit decision keyed by command_id before returning. There is
    /// deliberately no default implementation: provisioning approval is not
    /// command authority.
    fn point_command_admission(
        &self,
        request: &PointCommandAdmissionRequest,
    ) -> Result<PointCommandAdmissionContext, &'static str>;
}

/// A mutually authenticated Supervisor <-> Station Runtime session. The
/// descriptor and VerifiedSession are returned as one indivisible attestation.
#[derive(Debug)]
pub struct RuntimeHandshakeAttestation {
    pub descriptor: BindingDescriptor,
    pub verified_session: VerifiedSession,
}

impl RuntimeHandshakeAttestation {
    /// Re-check the cryptographic session context at the Host boundary. This
    /// does not replace the authority's OS ProcessIdentity verification.
    pub fn validate_against(
        &self,
        scope: &WorkerScope,
        prepared: &PreparedWorkerInstance,
        expected_runtime_epoch: u64,
        expected_artifact_id: &str,
    ) -> Result<(), &'static str> {
        let ctx = self.verified_session.context();
        if expected_runtime_epoch == 0
            || self.descriptor.station_id != scope.station_id
            || self.descriptor.worker_id != prepared.spec.id
            || self.descriptor.worker_id != scope.worker_id
            || self.descriptor.driver_instance_id != scope.driver_instance_id
            || self.descriptor.driver_instance_id != prepared.driver_instance_id
            || self.descriptor.generation != prepared.artifact_generation
            || self.descriptor.artifact_id != expected_artifact_id
            || self.descriptor.epoch != expected_runtime_epoch
            || self.descriptor.session_id.trim().is_empty()
            || self.descriptor.control_revision == 0
        {
            return Err("handshake_attestation_descriptor_mismatch");
        }

        if ctx.station_id != self.descriptor.station_id
            || ctx.worker_id != self.descriptor.worker_id
            || ctx.driver_instance_id != self.descriptor.driver_instance_id
            || ctx.artifact_id != self.descriptor.artifact_id
            || ctx.generation != self.descriptor.generation
            || ctx.epoch != self.descriptor.epoch
            || ctx.session_id != self.descriptor.session_id
            || ctx.control_revision != self.descriptor.control_revision
            || ctx.protocol_version != self.descriptor.protocol_version
        {
            return Err("handshake_attestation_context_mismatch");
        }
        Ok(())
    }
}

/// Production authority backed by service-pinned SecretStore material and a
/// mutually authenticated Hello/Challenge/Finish/Confirm exchange. It must
/// validate the live OS ProcessIdentity before issuing an attestation.
pub trait SessionHandshakeAuthority: Send + Sync {
    fn attest_ready_session(
        &self,
        scope: &WorkerScope,
        prepared: &PreparedWorkerInstance,
        artifact_id: &str,
        runtime_epoch: u64,
        process_identity: &ProcessIdentity,
    ) -> Result<RuntimeHandshakeAttestation, &'static str>;

    /// Revoke the ephemeral session credential after the Runtime binding and
    /// OS endpoint have been fenced. Test authorities may keep the default.
    fn revoke_worker_credentials(&self, _worker_id: &str) -> Result<(), &'static str> {
        Ok(())
    }
}

/// Non-overridable Host-side gate. Keep this outside the trait so a production
/// authority implementation cannot bypass epoch, OS identity, or context checks.
fn attest_ready_session_checked(
    authority: &dyn SessionHandshakeAuthority,
    scope: &WorkerScope,
    prepared: &PreparedWorkerInstance,
    artifact_id: &str,
    runtime_epoch: u64,
    process_identity: &ProcessIdentity,
) -> Result<RuntimeHandshakeAttestation, &'static str> {
    if artifact_id.trim().is_empty() {
        return Err("handshake_artifact_id_invalid");
    }
    if runtime_epoch == 0 {
        return Err("handshake_runtime_epoch_invalid");
    }
    process_identity
        .validate()
        .map_err(|_| "handshake_process_identity_invalid")?;
    verify_measured_worker_executable(&prepared.spec.expected_executable_sha256, process_identity)?;
    let attestation = authority.attest_ready_session(
        scope,
        prepared,
        artifact_id,
        runtime_epoch,
        process_identity,
    )?;
    attestation.validate_against(scope, prepared, runtime_epoch, artifact_id)?;
    Ok(attestation)
}

/// Bind the admission-approved executable digest to the digest measured from
/// the live OS process handle. Registry metadata alone is not proof that the
/// image which actually reached READY is the approved binary.
fn verify_measured_worker_executable(
    expected_sha256: &str,
    process_identity: &ProcessIdentity,
) -> Result<(), &'static str> {
    if expected_sha256.len() != 64
        || !expected_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !process_identity
            .executable_sha256
            .eq_ignore_ascii_case(expected_sha256)
    {
        return Err("handshake_worker_executable_digest_mismatch");
    }
    Ok(())
}

/// A lease owns a bound platform endpoint. Explicit cleanup reports failure;
/// Drop is only a best-effort last resort and is not the normal commit path.
pub trait DataPlaneEndpointLease: Send {
    /// Descriptor must contain only Host-measured server identity and the
    /// manager-created endpoint; never accept PID/UID/GID/SID from the request.
    fn descriptor(&self) -> Value;
    fn cleanup(self: Box<Self>) -> Result<(), &'static str>;
}

/// Creates platform-authenticated endpoints and retains committed leases until
/// the matching Worker is stopped/reaped. Implementations derive Host PID and
/// OS credentials internally; callers cannot supply peer/server identity.
pub trait DataPlaneEndpointManager: Send + Sync {
    /// Return the Host/Station-shared monotonic time base used by binding leases.
    /// Production adapters must override this; the default fails closed.
    fn now_monotonic_ms(&self) -> Result<u64, &'static str> {
        Err("endpoint_monotonic_clock_unavailable")
    }

    /// Prepare a disarmed OS endpoint configuration after READY and measured
    /// process identity, but before Station Runtime binding activation.
    /// Implementations must verify the live OS identity and fail closed.
    fn prepare_endpoint_config(
        &self,
        _worker_id: &str,
        _source_id: &str,
        _process_identity: &ProcessIdentity,
    ) -> Result<(), &'static str> {
        Err("endpoint_config_prepare_not_implemented")
    }

    /// Release a prepared configuration after the endpoint is disarmed/revoked.
    /// Idempotent for a Worker with no prepared configuration.
    fn release_endpoint_config(&self, _worker_id: &str) -> Result<(), &'static str> {
        Err("endpoint_config_release_not_implemented")
    }

    /// Atomically create and arm the platform listener for one already-ACTIVE
    /// Station Runtime binding. This is called only after activate_binding().
    /// Implementations must validate worker id, artifact generation, runtime
    /// generation (= binding epoch), process identity and live lease before
    /// binding the OS endpoint. A failed bind must leave no listener behind.
    fn create_and_arm_endpoint(
        &self,
        prepared: &PreparedWorkerInstance,
        runtime_generation: u64,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<Box<dyn DataPlaneEndpointLease>, &'static str>;

    /// Close the listener/connection path before Supervisor stop or restart.
    /// This operation must be idempotent for an unknown/already-disarmed Worker;
    /// the last identity must be retained so the same epoch cannot be revived.
    fn disarm(&self, _worker_id: &str) -> Result<(), &'static str> {
        Err("endpoint_disarm_not_implemented")
    }

    /// Terminally revoke one exact endpoint session. A later process requires
    /// rearm_for_new_session with a strictly newer epoch.
    fn revoke(
        &self,
        _worker_id: &str,
        _identity: &EndpointBindingIdentity,
    ) -> Result<(), &'static str> {
        Err("endpoint_revoke_not_implemented")
    }

    /// Ownership transfer after durable table attach. This operation must be
    /// infallible (e.g. insertion into an owner-thread map); it must not bind,
    /// allocate, or perform I/O.
    fn commit(&self, worker_id: &str, lease: Box<dyn DataPlaneEndpointLease>);
}

/// Platform-neutral Host adapter. It wraps the platform-specific UDS or
/// Named Pipe manager while sharing the exact Station Runtime monotonic clock
/// used to create and validate binding lease deadlines.
pub struct HostPlatformEndpointAdapter {
    inner: Box<dyn DataPlaneEndpointManager>,
    clock: StationMonotonicClock,
}

impl HostPlatformEndpointAdapter {
    pub fn new(inner: Box<dyn DataPlaneEndpointManager>, clock: StationMonotonicClock) -> Self {
        Self { inner, clock }
    }

    /// Bind the endpoint adapter to the exact monotonic clock owned by the
    /// Station Runtime control client; do not create an independent clock origin.
    pub fn with_runtime_client(
        inner: Box<dyn DataPlaneEndpointManager>,
        runtime_client: &crate::station_control_service::HostStationRuntimeControlAdapter,
    ) -> Self {
        Self::new(inner, runtime_client.monotonic_clock())
    }

    /// Build the Unix adapter around the single-owner UDS endpoint manager.
    #[cfg(target_os = "linux")]
    pub fn unix_uds(
        manager: Arc<std::sync::Mutex<crate::worker_uds::WorkerUdsEndpointManager>>,
        runtime_client: &crate::station_control_service::HostStationRuntimeControlAdapter,
    ) -> Self {
        Self::with_runtime_client(
            Box::new(crate::worker_uds::WorkerUdsDataPlaneEndpointAdapter::new(
                manager,
                runtime_client.station_control_client(),
            )),
            runtime_client,
        )
    }

    /// Build the Windows adapter around the single-owner Named Pipe manager.
    #[cfg(windows)]
    pub fn windows_named_pipe(
        manager: Arc<std::sync::Mutex<crate::worker_named_pipe::WorkerNamedPipeEndpointManager>>,
        clock: StationMonotonicClock,
    ) -> Self {
        Self::new(
            Box::new(
                crate::worker_named_pipe::WorkerNamedPipeDataPlaneEndpointAdapter::new(manager),
            ),
            clock,
        )
    }

    #[cfg(windows)]
    pub fn windows_named_pipe_with_runtime_client(
        manager: Arc<std::sync::Mutex<crate::worker_named_pipe::WorkerNamedPipeEndpointManager>>,
        runtime_client: &crate::station_control_service::HostStationRuntimeControlAdapter,
    ) -> Self {
        Self::with_runtime_client(
            Box::new(
                crate::worker_named_pipe::WorkerNamedPipeDataPlaneEndpointAdapter::new_with_station_client(
                    manager, runtime_client.station_control_client(),
                ),
            ),
            runtime_client,
        )
    }

    pub fn now_monotonic_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// Explicit cleanup closes the listener and releases the committed lease.
    pub fn cleanup(&self, worker_id: &str) -> Result<(), &'static str> {
        self.inner.disarm(worker_id)?;
        self.inner.release_endpoint_config(worker_id)
    }
}

impl DataPlaneEndpointManager for HostPlatformEndpointAdapter {
    fn now_monotonic_ms(&self) -> Result<u64, &'static str> {
        Ok(self.clock.now_ms())
    }

    fn prepare_endpoint_config(
        &self,
        worker_id: &str,
        source_id: &str,
        process_identity: &ProcessIdentity,
    ) -> Result<(), &'static str> {
        self.inner
            .prepare_endpoint_config(worker_id, source_id, process_identity)
    }

    fn release_endpoint_config(&self, worker_id: &str) -> Result<(), &'static str> {
        self.inner.release_endpoint_config(worker_id)
    }

    fn create_and_arm_endpoint(
        &self,
        prepared: &PreparedWorkerInstance,
        runtime_generation: u64,
        binding: &TrustedWorkerIngressBinding,
        _caller_now_monotonic_ms: u64,
    ) -> Result<Box<dyn DataPlaneEndpointLease>, &'static str> {
        let now_monotonic_ms = self.clock.now_ms();
        binding
            .validate_endpoint_activation(
                &prepared.spec.id,
                prepared.artifact_generation,
                runtime_generation,
                now_monotonic_ms,
            )
            .map_err(|_| "host_endpoint_binding_or_lease_invalid")?;
        self.inner
            .create_and_arm_endpoint(prepared, runtime_generation, binding, now_monotonic_ms)
    }

    fn disarm(&self, worker_id: &str) -> Result<(), &'static str> {
        self.inner.disarm(worker_id)
    }

    fn revoke(
        &self,
        worker_id: &str,
        identity: &EndpointBindingIdentity,
    ) -> Result<(), &'static str> {
        self.inner.revoke(worker_id, identity)
    }

    fn commit(&self, worker_id: &str, lease: Box<dyn DataPlaneEndpointLease>) {
        self.inner.commit(worker_id, lease)
    }
}

/// Narrow adapter over the single Station Runtime owner. No mutable Runtime or
/// WorkerIngressHub reference is exposed to Host Control.
pub trait StationRuntimeControlClient: Send + Sync {
    /// Read a bounded, owner-consistent page of explicitly selected Points.
    /// The caller validates station identity and Generation before publishing it.
    // Test adapters may omit the Station owner, but omission always denies.
    #[cfg(test)]
    fn point_snapshot_page(
        &self,
        _point_ids: Vec<String>,
    ) -> Result<crate::station_control_service::StationPointSnapshotBatch, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn point_snapshot_page(
        &self,
        point_ids: Vec<String>,
    ) -> Result<crate::station_control_service::StationPointSnapshotBatch, &'static str>;

    /// Obtain the signed ProxyExt and live Point contract from the sole Station
    /// owner. The Station owner evaluates configured interlocks against current,
    /// good-quality, fresh, current-generation Point Runtime observations.
    #[cfg(test)]
    fn bacnet_point_command_snapshot(
        &self,
        _point_id: &str,
        _now_ns: u64,
        _max_age_ns: u64,
    ) -> Result<Option<StationPointCommandSnapshot>, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn bacnet_point_command_snapshot(
        &self,
        point_id: &str,
        now_ns: u64,
        max_age_ns: u64,
    ) -> Result<Option<StationPointCommandSnapshot>, &'static str>;

    /// Resolve the generic Station ARB owner from the same owner thread and
    /// durable command-authority journal. Incomplete source registration denies.
    #[cfg(test)]
    fn station_command_arbitration_snapshot(
        &self,
        _point_id: &str,
        _operation: &str,
        _now_ns: u64,
    ) -> Result<ArbitrationSnapshot, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn station_command_arbitration_snapshot(
        &self,
        _point_id: &str,
        _operation: &str,
        _now_ns: u64,
    ) -> Result<ArbitrationSnapshot, &'static str>;

    /// Read the durable LEASE/ARB journal from the same Station owner turn.
    /// Implementations without a configured journal fail closed.
    #[cfg(test)]
    fn command_authority_snapshot(
        &self,
        _lease_id: &str,
        _point_id: &str,
        _now_ns: u64,
    ) -> Result<crate::command_authority::CommandAuthoritySnapshot, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn command_authority_snapshot(
        &self,
        _lease_id: &str,
        _point_id: &str,
        _now_ns: u64,
    ) -> Result<crate::command_authority::CommandAuthoritySnapshot, &'static str>;

    /// Station-admin metadata lookup; unlike admission snapshots this includes
    /// expired leases, but excludes records from a fenced generation/epoch.
    /// Callers must complete Station-scoped authorization before using it.
    #[cfg(test)]
    fn station_admin_lease(
        &self,
        _lease_id: &str,
        _point_id: &str,
    ) -> Result<Option<crate::command_authority::CommandLease>, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn station_admin_lease(
        &self,
        _lease_id: &str,
        _point_id: &str,
    ) -> Result<Option<crate::command_authority::CommandLease>, &'static str>;

    /// Resolve a unique active write lease using the authenticated principal
    /// already bound to this Host Control request. Implementations must deny when no unique lease exists.
    #[cfg(test)]
    fn command_authority_snapshot_for_principal(
        &self,
        _principal_id: &str,
        _point_id: &str,
        _operation: &str,
        _now_ns: u64,
    ) -> Result<crate::command_authority::CommandAuthoritySnapshot, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn command_authority_snapshot_for_principal(
        &self,
        _principal_id: &str,
        _point_id: &str,
        _operation: &str,
        _now_ns: u64,
    ) -> Result<crate::command_authority::CommandAuthoritySnapshot, &'static str>;

    /// Mutate the Station-owned BACnet command lease journal. Audit callbacks
    /// execute on the Station owner thread before the durable authority WAL append.
    #[cfg(test)]
    fn grant_command_lease(
        &self,
        _lease: crate::command_authority::CommandLease,
        _now_ns: u64,
        _audit: Box<dyn FnOnce(&crate::command_authority::CommandLease) -> Result<(), ()> + Send>,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn grant_command_lease(
        &self,
        _lease: crate::command_authority::CommandLease,
        _now_ns: u64,
        _audit: Box<dyn FnOnce(&crate::command_authority::CommandLease) -> Result<(), ()> + Send>,
    ) -> Result<(), &'static str>;

    #[cfg(test)]
    fn renew_command_lease(
        &self,
        _lease_id: String,
        _expires_at_ns: u64,
        _now_ns: u64,
        _audit: Box<dyn FnOnce(&crate::command_authority::CommandLease) -> Result<(), ()> + Send>,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn renew_command_lease(
        &self,
        _lease_id: String,
        _expires_at_ns: u64,
        _now_ns: u64,
        _audit: Box<dyn FnOnce(&crate::command_authority::CommandLease) -> Result<(), ()> + Send>,
    ) -> Result<(), &'static str>;

    #[cfg(test)]
    fn revoke_command_lease(
        &self,
        _lease_id: String,
        _audit: Box<dyn FnOnce(&str) -> Result<(), ()> + Send>,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn revoke_command_lease(
        &self,
        _lease_id: String,
        _audit: Box<dyn FnOnce(&str) -> Result<(), ()> + Send>,
    ) -> Result<(), &'static str>;

    /// Acquire exclusive Station ownership for a point command. The audit
    /// callback is executed by the Station owner before the WAL transition.
    #[cfg(test)]
    fn acquire_command_owner(
        &self,
        _owner: crate::command_authority::PointCommandOwner,
        _now_ns: u64,
        _audit: Box<
            dyn FnOnce(&crate::command_authority::PointCommandOwner) -> Result<(), ()> + Send,
        >,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn acquire_command_owner(
        &self,
        _owner: crate::command_authority::PointCommandOwner,
        _now_ns: u64,
        _audit: Box<
            dyn FnOnce(&crate::command_authority::PointCommandOwner) -> Result<(), ()> + Send,
        >,
    ) -> Result<(), &'static str>;

    /// Legacy owner release is deliberately fail-closed. A command id and
    /// audit callback are not proof that the remote BACnet slot is NULL.
    #[cfg(test)]
    fn release_command_owner(
        &self,
        _point_id: String,
        _command_id: String,
        _audit: Box<
            dyn FnOnce(&crate::command_authority::PointCommandOwner) -> Result<(), ()> + Send,
        >,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn release_command_owner(
        &self,
        _point_id: String,
        _command_id: String,
        _audit: Box<
            dyn FnOnce(&crate::command_authority::PointCommandOwner) -> Result<(), ()> + Send,
        >,
    ) -> Result<(), &'static str>;
    /// Release only with Station-fenced, independently verified Worker readback.
    #[cfg(test)]
    fn release_command_owner_after_readback(
        &self,
        _proof: crate::command_authority::BacnetOwnerReadbackProof,
        _audit: Box<
            dyn FnOnce(
                    &crate::command_authority::PointCommandOwner,
                    &crate::command_authority::BacnetOwnerReadbackProof,
                ) -> Result<(), ()>
                + Send,
        >,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn release_command_owner_after_readback(
        &self,
        _proof: crate::command_authority::BacnetOwnerReadbackProof,
        _audit: Box<
            dyn FnOnce(
                    &crate::command_authority::PointCommandOwner,
                    &crate::command_authority::BacnetOwnerReadbackProof,
                ) -> Result<(), ()>
                + Send,
        >,
    ) -> Result<(), &'static str>;
    /// Release only when the trusted Host abort path proves dispatch was never attempted.
    #[cfg(test)]
    fn release_command_owner_before_dispatch(
        &self,
        _proof: crate::command_authority::PreDispatchOwnerReleaseProof,
        _audit: Box<
            dyn FnOnce(
                    &crate::command_authority::PointCommandOwner,
                    &crate::command_authority::PreDispatchOwnerReleaseProof,
                ) -> Result<(), ()>
                + Send,
        >,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn release_command_owner_before_dispatch(
        &self,
        _proof: crate::command_authority::PreDispatchOwnerReleaseProof,
        _audit: Box<
            dyn FnOnce(
                    &crate::command_authority::PointCommandOwner,
                    &crate::command_authority::PreDispatchOwnerReleaseProof,
                ) -> Result<(), ()>
                + Send,
        >,
    ) -> Result<(), &'static str>;
    /// Atomically transfer ownership from the exact current command to a new command.
    #[cfg(test)]
    fn transfer_command_owner(
        &self,
        _previous: crate::command_authority::PointCommandOwner,
        _owner: crate::command_authority::PointCommandOwner,
        _now_ns: u64,
        _audit: Box<
            dyn FnOnce(
                    &crate::command_authority::PointCommandOwner,
                    &crate::command_authority::PointCommandOwner,
                ) -> Result<(), ()>
                + Send,
        >,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn transfer_command_owner(
        &self,
        _previous: crate::command_authority::PointCommandOwner,
        _owner: crate::command_authority::PointCommandOwner,
        _now_ns: u64,
        _audit: Box<
            dyn FnOnce(
                    &crate::command_authority::PointCommandOwner,
                    &crate::command_authority::PointCommandOwner,
                ) -> Result<(), ()>
                + Send,
        >,
    ) -> Result<(), &'static str>;

    /// Station-owner admission for outbound client COV subscriptions.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn begin_bacnet_client_cov(
        &self,
        key: crate::bacnet_client_cov::CovKey,
        operation: crate::bacnet_client_cov::CovOperation,
        confirmed: bool,
        lifetime_seconds: u32,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<crate::bacnet_client_cov::CovCommand, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn begin_bacnet_client_cov(
        &self,
        key: crate::bacnet_client_cov::CovKey,
        operation: crate::bacnet_client_cov::CovOperation,
        confirmed: bool,
        lifetime_seconds: u32,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<crate::bacnet_client_cov::CovCommand, &'static str>;

    /// Same Station-owned admission path with an optional BACnet REAL
    /// COV_Increment. Every adapter must persist the increment with desired state.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn begin_bacnet_client_cov_with_increment(
        &self,
        key: crate::bacnet_client_cov::CovKey,
        operation: crate::bacnet_client_cov::CovOperation,
        confirmed: bool,
        lifetime_seconds: u32,
        cov_increment: Option<crate::bacnet_client_cov::CovIncrement>,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<crate::bacnet_client_cov::CovCommand, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn begin_bacnet_client_cov_with_increment(
        &self,
        key: crate::bacnet_client_cov::CovKey,
        operation: crate::bacnet_client_cov::CovOperation,
        confirmed: bool,
        lifetime_seconds: u32,
        cov_increment: Option<crate::bacnet_client_cov::CovIncrement>,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<crate::bacnet_client_cov::CovCommand, &'static str>;

    #[allow(unused_variables)]
    #[cfg(test)]
    fn acknowledge_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        request_id: u8,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn acknowledge_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        request_id: u8,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<(), &'static str>;

    #[allow(unused_variables)]
    #[cfg(test)]
    fn fail_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        request_id: u8,
        reason: &str,
        worker_epoch: u64,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn fail_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        request_id: u8,
        reason: &str,
        worker_epoch: u64,
    ) -> Result<(), &'static str>;

    /// Reconcile durable COV intent after the Supervisor has attached a new
    /// Ready Worker session. Returned commands are still Station-correlated.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn restart_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<Vec<crate::bacnet_client_cov::CovCommand>, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn restart_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<Vec<crate::bacnet_client_cov::CovCommand>, &'static str>;

    /// Advance Station-owned client COV renewals, timeouts, and retry backoff.
    /// The Host dispatcher is the only layer allowed to dispatch returned I/O.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn tick_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<Vec<crate::bacnet_client_cov::CovCommand>, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn tick_bacnet_client_cov(
        &self,
        driver_instance_id: &str,
        now_monotonic_ms: u64,
        worker_epoch: u64,
    ) -> Result<Vec<crate::bacnet_client_cov::CovCommand>, &'static str>;

    /// Publish a point-scoped communication loss for a BACnet poll failure.
    /// Station verifies that every requested Point belongs to this live Worker lane.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn mark_bacnet_poll_points_quality(
        &self,
        worker_id: &str,
        point_ids: Vec<String>,
        quality: PointQuality,
    ) -> Result<usize, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn mark_bacnet_poll_points_quality(
        &self,
        worker_id: &str,
        point_ids: Vec<String>,
        quality: PointQuality,
    ) -> Result<usize, &'static str>;

    /// Drain due Niagara BACnet PollLists from the Station-owned bounded outbox.
    /// The Host owner remains responsible for resolving an exact active Worker
    /// session and dispatching each batch; Station Runtime never performs I/O.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn take_due_bacnet_poll_lists(
        &self,
        max_items: usize,
    ) -> Result<Vec<(Option<NiagaraPollFrequency>, NiagaraPollList)>, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn take_due_bacnet_poll_lists(
        &self,
        max_items: usize,
    ) -> Result<Vec<(Option<NiagaraPollFrequency>, NiagaraPollList)>, &'static str>;

    /// Return a temporarily undispatchable PollList to the Station DIBS queue.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn requeue_bacnet_poll_list(&self, list: NiagaraPollList) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn requeue_bacnet_poll_list(&self, list: NiagaraPollList) -> Result<(), &'static str>;

    #[allow(unused_variables)]
    #[cfg(test)]
    fn record_bacnet_poll_duration(
        &self,
        frequency: NiagaraPollFrequency,
        duration_ms: u64,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn record_bacnet_poll_duration(
        &self,
        frequency: NiagaraPollFrequency,
        duration_ms: u64,
    ) -> Result<(), &'static str>;

    #[allow(unused_variables)]
    #[cfg(test)]
    fn bacnet_rpm_capability(
        &self,
        network_number: u16,
        device_instance: u32,
        advertised_max_apdu: u32,
    ) -> Result<NiagaraRpmCapability, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn bacnet_rpm_capability(
        &self,
        network_number: u16,
        device_instance: u32,
        advertised_max_apdu: u32,
    ) -> Result<NiagaraRpmCapability, &'static str>;

    #[allow(unused_variables)]
    #[cfg(test)]
    fn update_bacnet_rpm_remote_max_apdu(
        &self,
        network_number: u16,
        device_instance: u32,
        remote_max_apdu: u32,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn update_bacnet_rpm_remote_max_apdu(
        &self,
        network_number: u16,
        device_instance: u32,
        remote_max_apdu: u32,
    ) -> Result<(), &'static str>;

    #[allow(unused_variables)]
    #[cfg(test)]
    fn record_bacnet_rpm_reject(
        &self,
        network_number: u16,
        device_instance: u32,
        reject: NiagaraRpmReject,
    ) -> Result<NiagaraRpmRecovery, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn record_bacnet_rpm_reject(
        &self,
        network_number: u16,
        device_instance: u32,
        reject: NiagaraRpmReject,
    ) -> Result<NiagaraRpmRecovery, &'static str>;

    /// Registration is atomic: Err guarantees that no lane was installed.
    #[cfg(test)]
    fn register_worker_lane(
        &self,
        _approval: DriverAdmissionApproval,
        _source_id: &str,
        _allowed_point_ids: Vec<String>,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn register_worker_lane(
        &self,
        approval: DriverAdmissionApproval,
        source_id: &str,
        allowed_point_ids: Vec<String>,
    ) -> Result<(), &'static str>;

    #[cfg(test)]
    fn unregister_worker_lane(&self, _worker_id: &str) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn unregister_worker_lane(&self, worker_id: &str) -> Result<(), &'static str>;

    #[cfg(test)]
    fn prepare_binding(
        &self,
        _descriptor: BindingDescriptor,
        _verified_session: VerifiedSession,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn prepare_binding(
        &self,
        descriptor: BindingDescriptor,
        verified_session: VerifiedSession,
    ) -> Result<(), &'static str>;
    #[cfg(test)]
    fn worker_ready(
        &self,
        _session_id: &str,
        _process_identity: ProcessIdentity,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn worker_ready(
        &self,
        session_id: &str,
        process_identity: ProcessIdentity,
    ) -> Result<(), &'static str>;
    #[cfg(test)]
    fn activate_binding(
        &self,
        _session_id: &str,
    ) -> Result<TrustedWorkerIngressBinding, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn activate_binding(
        &self,
        session_id: &str,
    ) -> Result<TrustedWorkerIngressBinding, &'static str>;
    #[cfg(test)]
    fn revoke_binding(&self, _session_id: &str) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn revoke_binding(&self, session_id: &str) -> Result<(), &'static str>;

    /// Read the Station Runtime owner's monotonic clock used for lease deadlines.
    /// Host-local Instant origins are not interchangeable with this clock.
    #[cfg(test)]
    fn monotonic_now_ms(&self) -> Result<u64, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn monotonic_now_ms(&self) -> Result<u64, &'static str>;

    /// Confirm Supervisor's completed OS process-tree reap against the exact
    /// ProcessIdentity previously accepted by WorkerReady.
    #[cfg(test)]
    fn confirm_process_reaped(
        &self,
        _session_id: &str,
        _process_identity: ProcessIdentity,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn confirm_process_reaped(
        &self,
        session_id: &str,
        process_identity: ProcessIdentity,
    ) -> Result<(), &'static str>;

    /// Revoke the current ACTIVE session before stopping or restarting its Worker.
    /// The Station owner must serialize this with enqueue and publication.
    #[cfg(test)]
    fn revoke_worker_binding(&self, _worker_id: &str) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn revoke_worker_binding(&self, _worker_id: &str) -> Result<(), &'static str>;

    /// Renew the active Worker lease through the Station Runtime owner. The
    /// caller supplies a monotonically increasing revision for this session.
    #[cfg(test)]
    fn renew_worker_binding_lease(
        &self,
        _session_id: &str,
        _renewal_revision: u64,
    ) -> Result<(), &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn renew_worker_binding_lease(
        &self,
        _session_id: &str,
        _renewal_revision: u64,
    ) -> Result<(), &'static str>;

    /// The Station owner durably reserves the exact command and current lease
    /// before Host Control can write to a protocol Worker.
    #[cfg(test)]
    fn reserve_command_before_dispatch(
        &self,
        _frame: CommandDispatchFrame,
        _binding: TrustedCommandBinding,
    ) -> Result<u64, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn reserve_command_before_dispatch(
        &self,
        _frame: CommandDispatchFrame,
        _binding: TrustedCommandBinding,
    ) -> Result<u64, &'static str>;

    /// Persist the Niagara lastWriteLevel transition before the physical BACnet write.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn begin_bacnet_priority_write(
        &self,
        point_id: &str,
        command_id: &str,
        requested_priority: u8,
        requested_value: crate::bacnet_priority::BacnetPriorityWriteValue,
    ) -> Result<crate::bacnet_priority::PriorityTransition, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn begin_bacnet_priority_write(
        &self,
        point_id: &str,
        command_id: &str,
        requested_priority: u8,
        requested_value: crate::bacnet_priority::BacnetPriorityWriteValue,
    ) -> Result<crate::bacnet_priority::PriorityTransition, &'static str>;

    #[allow(unused_variables)]
    #[cfg(test)]
    fn begin_bacnet_priority_relinquish(
        &self,
        point_id: &str,
        command_id: &str,
        priority: u8,
    ) -> Result<crate::bacnet_priority::PriorityTransition, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn begin_bacnet_priority_relinquish(
        &self,
        point_id: &str,
        command_id: &str,
        priority: u8,
    ) -> Result<crate::bacnet_priority::PriorityTransition, &'static str>;
    #[allow(unused_variables)]
    #[cfg(test)]
    fn pending_bacnet_priority_transition(
        &self,
        point_id: &str,
    ) -> Result<Option<crate::bacnet_priority::PriorityTransition>, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn pending_bacnet_priority_transition(
        &self,
        point_id: &str,
    ) -> Result<Option<crate::bacnet_priority::PriorityTransition>, &'static str>;

    /// Confirm only after the C Worker independently reads the requested slot.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn confirm_bacnet_priority_new_slot(
        &self,
        token: u64,
    ) -> Result<crate::bacnet_priority::PriorityTransition, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn confirm_bacnet_priority_new_slot(
        &self,
        token: u64,
    ) -> Result<crate::bacnet_priority::PriorityTransition, &'static str>;

    /// Confirm only after the previous slot is independently read back as NULL.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn confirm_bacnet_priority_previous_relinquished(
        &self,
        token: u64,
    ) -> Result<crate::bacnet_priority::PriorityTransition, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn confirm_bacnet_priority_previous_relinquished(
        &self,
        token: u64,
    ) -> Result<crate::bacnet_priority::PriorityTransition, &'static str>;

    /// Block the point after any ambiguous Worker outcome until Priority_Array reconciliation.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn mark_bacnet_priority_uncertain(
        &self,
        token: u64,
    ) -> Result<crate::bacnet_priority::PriorityTransition, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn mark_bacnet_priority_uncertain(
        &self,
        token: u64,
    ) -> Result<crate::bacnet_priority::PriorityTransition, &'static str>;

    /// Clear the fail-closed gate only from a fresh independent Priority_Array observation.
    #[allow(unused_variables)]
    #[cfg(test)]
    fn reconcile_bacnet_priority(
        &self,
        point_id: &str,
        observations: Vec<crate::bacnet_priority::PrioritySlotObservation>,
    ) -> Result<Option<crate::bacnet_priority::PriorityTransition>, &'static str> {
        Err("station_runtime_not_configured")
    }
    #[cfg(not(test))]
    fn reconcile_bacnet_priority(
        &self,
        point_id: &str,
        observations: Vec<crate::bacnet_priority::PrioritySlotObservation>,
    ) -> Result<Option<crate::bacnet_priority::PriorityTransition>, &'static str>;
}

/// Dependencies are constructed by the Runtime Host owner thread and never
/// supplied by a Host Control IPC caller.
/// Dependencies are constructed by the Runtime Host owner thread and never
/// supplied by a Host Control IPC caller.
pub struct HostControlProvisioningDeps {
    /// Durable hash-chained audit journal owned by the Runtime Host process.
    /// Lease mutations must append here before touching the Station authority WAL.
    pub audit_chain: Arc<AuditChain>,
    /// Shared durable Core identity database; session tokens are validated here at the Host boundary.
    pub operator_identity_store: Arc<IdentityStore>,
    pub manifest_resolver: Box<dyn TrustedManifestResolver>,
    pub admission_authority: Box<dyn DriverAdmissionAuthority>,
    /// Required production authority; absence is a construction-time failure.
    pub handshake_authority: Arc<dyn SessionHandshakeAuthority>,
    pub endpoint_manager: Box<dyn DataPlaneEndpointManager>,
    pub runtime_client: Box<dyn StationRuntimeControlClient>,
    /// The exact shared slot installed in the Station BACnet dispatcher.
    /// Host startup attaches its sole owner client before reporting readiness.
    pub bacnet_point_write_slot: Option<crate::host_control_runtime::HostControlClientSlot>,
}

/// Record rejected BACnet command admission attempts as durably as successful ones.
/// This is intentionally called at the admission boundary, before reservation or Worker dispatch.
fn audit_bacnet_point_admission_denied(
    deps: &HostControlProvisioningDeps,
    request: &PointCommandAdmissionRequest,
    reason: &str,
) -> Result<(), &'static str> {
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "bacnet_point_admission_audit_clock_unavailable")?
        .as_secs();
    let seed = format!(
        "{}:bacnet-point-admission:{}:{}:{}",
        request.command_id, request.principal_id, request.station_id, request.point_id
    );
    let digest = Sha256::digest(seed.as_bytes());
    let event_id = format!(
        "bacnet-admission-{}",
        digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
    );
    deps.audit_chain
        .append(AuditEvent {
            event_id,
            occurred_at: format!("unix-seconds:{now_unix}"),
            actor_id: if request.principal_id.trim().is_empty() {
                "unauthenticated".to_owned()
            } else {
                request.principal_id.clone()
            },
            action: "bacnet.point_command.admission".to_owned(),
            resource_type: "station_point".to_owned(),
            resource_id: if request.point_id.trim().is_empty() {
                "invalid-point".to_owned()
            } else {
                request.point_id.clone()
            },
            outcome: "denied".to_owned(),
            details: serde_json::json!({
                "command_id": request.command_id,
                "station_id": request.station_id,
                "driver_instance_id": request.driver_instance_id,
                "worker_id": request.worker_id,
                "artifact_id": request.artifact_id,
                "worker_session_id": request.worker_session_id,
                "generation": request.generation,
                "fencing_epoch": request.fencing_epoch,
                "device_instance": request.device_instance,
                "object_type": request.object_type,
                "object_instance": request.object_instance,
                "property_id": request.property_id,
                "priority": request.bacnet_priority,
                "reason": reason,
            }),
        })
        .map(|_| ())
        .map_err(|_| "bacnet_point_admission_audit_failed")
}

/// Resolve BACnet LEASE → ARB → VALID from the durable Station owner.
/// This is the production admission path: provisioning approval alone never
/// grants a point command, and no APDU-supplied identity is used as authority.
fn station_backed_bacnet_point_command_admission(
    deps: &HostControlProvisioningDeps,
    request: &PointCommandAdmissionRequest,
) -> Result<PointCommandAdmissionContext, &'static str> {
    if request.command_id.trim().is_empty()
        || request.principal_id.trim().is_empty()
        || request.station_id.trim().is_empty()
        || request.point_id.trim().is_empty()
        || request.now_ns == 0
        || request.deadline_ns <= request.now_ns
        || request.generation == 0
        || request.fencing_epoch == 0
        || !(1..=16).contains(&request.bacnet_priority)
    {
        return Err("bacnet_point_admission_request_invalid");
    }

    let operation = if matches!(request.value, CommandValue::Null) {
        "relinquish"
    } else {
        "write"
    };
    let authority = deps
        .runtime_client
        .command_authority_snapshot_for_principal(
            &request.principal_id,
            &request.point_id,
            operation,
            request.now_ns,
        )
        .map_err(|_| "station_command_authority_unavailable")?;
    if authority.generation != request.generation
        || authority.fencing_epoch != request.fencing_epoch
    {
        return Err("bacnet_point_admission_generation_fenced");
    }
    let durable_lease = authority
        .lease
        .as_ref()
        .ok_or("station_command_lease_missing_or_expired")?;
    if durable_lease.principal_id != request.principal_id
        || durable_lease.station_id != request.station_id
        || durable_lease.generation != request.generation
        || durable_lease.fencing_epoch != request.fencing_epoch
        || durable_lease.expires_at_ns <= request.now_ns
        || !durable_lease.point_scope.contains(&request.point_id)
        || !durable_lease.operations.contains(operation)
        || (operation == "write"
            && !durable_lease
                .allowed_bacnet_priorities
                .contains(&(request.bacnet_priority as u8)))
    {
        return Err("station_command_authority_lease_mismatch");
    }

    let station_point = deps
        .runtime_client
        .bacnet_point_command_snapshot(
            &request.point_id,
            request.now_ns,
            crate::station_runtime::BACNET_POINT_COMMAND_MAX_AGE_NS,
        )
        .map_err(|_| "station_runtime_bacnet_command_snapshot_unavailable")?
        .ok_or("station_runtime_bacnet_command_snapshot_missing")?;
    if station_point.station_id != request.station_id
        || station_point.point_id != request.point_id
        || station_point.driver_id != request.driver_instance_id
        || station_point.generation != request.generation
        || !station_point.matches_bacnet_target(
            request.device_instance,
            request.object_type,
            request.object_instance,
            request.property_id,
            request.bacnet_priority,
        )
    {
        return Err("bacnet_point_command_station_binding_mismatch");
    }

    let operations = durable_lease
        .operations
        .iter()
        .map(|value| match value.as_str() {
            "write" => Ok(CommandOperation::Write),
            "relinquish" => Ok(CommandOperation::Relinquish),
            "start" => Ok(CommandOperation::Start),
            "stop" => Ok(CommandOperation::Stop),
            _ => Err("station_command_lease_operation_unsupported"),
        })
        .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
    let lease = AccessLease {
        lease_id: durable_lease.lease_id.clone(),
        principal_id: durable_lease.principal_id.clone(),
        station_id: durable_lease.station_id.clone(),
        point_scope: durable_lease.point_scope.clone(),
        operations,
        allowed_bacnet_priorities: durable_lease.allowed_bacnet_priorities.clone(),
        expires_at_ns: durable_lease.expires_at_ns,
        revoked: false,
    };
    let arbitration = ArbitrationSnapshot {
        active_generation: authority.generation,
        active_fencing_epoch: authority.fencing_epoch,
        owner: authority
            .owner
            .as_ref()
            .map(|owner| crate::command_admission::CommandOwner {
                command_id: owner.command_id.clone(),
                principal_id: owner.principal_id.clone(),
                priority: owner.command_priority,
            }),
    };

    // Persist the admission decision before returning trusted evidence to the
    // caller. Duplicate command IDs fail closed through the hash-chained audit
    // journal instead of silently reusing a previous authorization.
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "bacnet_point_admission_audit_clock_unavailable")?
        .as_secs();
    let seed = format!(
        "{}:bacnet-point-admission:{}:{}:{}",
        request.command_id, request.principal_id, request.station_id, request.point_id
    );
    let digest = Sha256::digest(seed.as_bytes());
    let event_id = format!(
        "bacnet-admission-{}",
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    deps.audit_chain
        .append(AuditEvent {
            event_id,
            occurred_at: format!("unix-seconds:{now_unix}"),
            actor_id: request.principal_id.clone(),
            action: "bacnet.point_command.admission".to_owned(),
            resource_type: "station_point".to_owned(),
            resource_id: request.point_id.clone(),
            outcome: "authorized".to_owned(),
            details: serde_json::json!({
                "command_id": request.command_id,
                "station_id": request.station_id,
                "driver_instance_id": request.driver_instance_id,
                "worker_id": request.worker_id,
                "artifact_id": request.artifact_id,
                "worker_session_id": request.worker_session_id,
                "generation": request.generation,
                "fencing_epoch": request.fencing_epoch,
                "lease_id": lease.lease_id,
                "operation": operation,
                "bacnet_device_instance": request.device_instance,
                "bacnet_object_type": request.object_type,
                "bacnet_object_instance": request.object_instance,
                "property_id": request.property_id,
                "priority": request.bacnet_priority,
                "point_revision": station_point.point_revision,
            }),
        })
        .map_err(|_| "bacnet_point_admission_audit_failed")?;

    Ok(PointCommandAdmissionContext {
        lease,
        arbitration,
        station_point,
        trusted_priority: CommandPriority::Operator,
    })
}

impl HostControlProvisioningDeps {
    /// Build production provisioning dependencies with the service-pinned
    /// filesystem trust store. The TrustStoreConfig is created by the Host
    /// startup path and is never accepted from an IPC request.
    pub fn with_filesystem_manifest_trust(
        trust_store: crate::station_artifact_resolver::TrustStoreConfig,
        operator_identity_store: Arc<IdentityStore>,
        audit_chain: Arc<AuditChain>,
        admission_authority: Box<dyn DriverAdmissionAuthority>,
        handshake_authority: Arc<dyn SessionHandshakeAuthority>,
        endpoint_manager: Box<dyn DataPlaneEndpointManager>,
        runtime_client: Box<dyn StationRuntimeControlClient>,
    ) -> Result<Self, crate::station_artifact_resolver::ArtifactResolveError> {
        let manifest_resolver =
            crate::station_artifact_resolver::FsStationArtifactManifestResolver::new(trust_store)?;
        Ok(Self {
            audit_chain,
            operator_identity_store,
            manifest_resolver: Box::new(manifest_resolver),
            admission_authority,
            handshake_authority,
            endpoint_manager,
            runtime_client,
            bacnet_point_write_slot: None,
        })
    }

    /// Bind the Station BACnet dispatcher to this Host's single owner queue.
    /// The same slot must already be installed in the Station-side dispatcher.
    pub fn with_bacnet_point_write_slot(
        mut self,
        slot: crate::host_control_runtime::HostControlClientSlot,
    ) -> Self {
        self.bacnet_point_write_slot = Some(slot);
        self
    }
}

/// Revoke the Station session first, then close the OS endpoint. This ordering
/// fences already queued batches before any process stop/restart is requested.
pub(crate) fn fence_worker_data_plane(
    deps: &HostControlProvisioningDeps,
    worker_id: &str,
) -> Result<(), &'static str> {
    let revoke_result = deps.runtime_client.revoke_worker_binding(worker_id);
    // Always close the OS endpoint and revoke the session key even if the
    // Runtime owner is unavailable.
    let disarm_result = deps.endpoint_manager.disarm(worker_id);
    let release_result = deps.endpoint_manager.release_endpoint_config(worker_id);
    let credential_result = deps
        .handshake_authority
        .revoke_worker_credentials(worker_id);
    revoke_result?;
    disarm_result?;
    release_result?;
    credential_result
}

/// Fence a Worker after the Supervisor watchdog has synchronously terminated
/// and reaped its process. The exact READY ProcessIdentity is required before
/// the Station owner may release the exclusive DriverInstance reservation.
pub(crate) fn fence_reaped_worker_data_plane(
    deps: &HostControlProvisioningDeps,
    session: &ActiveRuntimeSession,
) -> Result<(), &'static str> {
    fence_worker_data_plane(deps, &session.worker_id)?;
    deps.runtime_client
        .confirm_process_reaped(&session.session_id, session.process_identity.clone())?;
    Ok(())
}

/// Fence a watchdog-observed Worker transition. Only these four events are
/// emitted after watchdog_observe has synchronously terminated and waited for
/// the old child; only then may Station release its exact process reservation.
pub(crate) fn fence_watchdog_worker_data_plane(
    deps: &HostControlProvisioningDeps,
    table: &HostInstanceTable,
    event: &crate::WatchdogEvent,
) -> Result<(), &'static str> {
    let process_reaped = matches!(
        event.action,
        crate::WatchdogAction::ProcessExited
            | crate::WatchdogAction::StartupTimedOut
            | crate::WatchdogAction::HeartbeatTimedOut
            | crate::WatchdogAction::ResponseDeadlineExpired
    );
    let session = table
        .active_runtime_sessions()
        .into_iter()
        .find(|session| session.worker_id == event.worker_id);
    match (process_reaped, session) {
        (true, Some(session)) => fence_reaped_worker_data_plane(deps, &session),
        _ => fence_worker_data_plane(deps, &event.worker_id),
    }
}

/// Run Provision on the Host owner thread. Resolve and admission are read-only;
/// this transaction registers the Runtime lane and stores an in-memory manifest
/// projection only. It must not create/arm an endpoint or inject a data-plane
/// descriptor; those belong to staged Start after Runtime binding activation.
/// If manifest attachment fails after lane registration, unregister is the sole
/// compensation and an uncertain compensation durably quarantines the instance.
#[allow(clippy::too_many_arguments)] // Station identity and artifact selector are explicit transaction inputs.
pub fn provision_driver_instance_transaction(
    table: &mut HostInstanceTable,
    ledger: &mut HostGenerationLedger,
    deps: &HostControlProvisioningDeps,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    manifest_id: &str,
    manifest_sha256: &str,
) -> Result<Value, &'static str> {
    let (prepared, profile_id, artifact_generation) = {
        let record = table
            .get(installation_id, project_id, station_id, driver_instance_id)
            .ok_or("driver_instance_not_registered")?;
        if record.state != HostInstanceState::Prepared {
            return Err("driver_instance_not_prepared");
        }
        if table.data_plane_provisioned(installation_id, project_id, station_id, driver_instance_id)
        {
            return Err("driver_instance_already_provisioned");
        }
        (
            record.prepared.clone(),
            record.prepared.profile_id.clone(),
            record.prepared.artifact_generation,
        )
    };

    let resolved = deps
        .manifest_resolver
        .resolve(
            &prepared.spec.expected_scope,
            &profile_id,
            manifest_id,
            manifest_sha256,
        )
        .map_err(|_| "driver_instance_manifest_rejected")?;
    if resolved.source_id.trim().is_empty()
        || resolved.point_ids.is_empty()
        || resolved.point_ids.len() > 4_096
    {
        return Err("driver_instance_manifest_rejected");
    }

    // Do not let a resolver return valid point bindings attached to a different
    // Station, Project, Worker or immutable Artifact directory.
    let identity = resolved
        .identity
        .as_ref()
        .ok_or("driver_instance_manifest_identity_missing")?;
    if identity.installation_id != installation_id
        || identity.project_id != project_id
        || identity.station_id != station_id
        || identity.driver_instance_id != driver_instance_id
        || identity.artifact_id != manifest_id
        || identity.generation != resolved.artifact_generation
    {
        return Err("driver_instance_manifest_identity_mismatch");
    }

    // The signed Station Artifact must target the exact generation prepared
    // by the trusted WorkerRegistry. Reject stale/future artifacts before
    // admission authority or any endpoint/Runtime resource is touched.
    if resolved.artifact_generation == 0
        || resolved.artifact_generation != prepared.artifact_generation
    {
        return Err("driver_instance_artifact_generation_mismatch");
    }

    // The artifact resolver is trusted, but its result must agree with the
    // immutable Worker identity selected by the Host registry.
    let expected_protocol = match prepared.spec.expected_identity.driver_id.as_str() {
        "modbus-tcp" => Some(DriverProtocol::ModbusTcp),
        "modbus-rtu" => Some(DriverProtocol::ModbusRtu),
        "bacnet-ip" => Some(DriverProtocol::BacnetIp),
        "knxnet-ip" => Some(DriverProtocol::KnxNetIp),
        _ => None,
    };
    if expected_protocol.as_ref() != Some(&resolved.protocol) {
        return Err("driver_instance_protocol_profile_mismatch");
    }
    if resolved.protocol != DriverProtocol::BacnetIp && !resolved.bacnet_port_dispatches.is_empty()
    {
        return Err("driver_instance_unexpected_bacnet_port_dispatches");
    }
    match (&resolved.protocol, &resolved.serial_config) {
        (DriverProtocol::ModbusRtu, Some(config)) if config.is_object() => {}
        (DriverProtocol::ModbusRtu, _) => {
            return Err("driver_instance_serial_config_missing");
        }
        (DriverProtocol::BacnetIp, Some(_)) => {
            return Err("driver_instance_unexpected_serial_config");
        }
        (_, None) => {}
        (_, Some(_)) => return Err("driver_instance_unexpected_serial_config"),
    }
    // The Runtime lane allowlist and the Worker's injected binding manifest
    // must describe exactly the same point set before either resource is created.
    let mut resolved_ids = resolved.point_ids.clone();
    resolved_ids.sort();
    let mut binding_ids = resolved
        .point_bindings
        .as_array()
        .ok_or("driver_instance_manifest_rejected")?
        .iter()
        .map(|binding| {
            binding
                .get("point_id")
                .and_then(Value::as_str)
                .filter(|point_id| !point_id.trim().is_empty())
                .map(str::to_owned)
                .ok_or("driver_instance_manifest_rejected")
        })
        .collect::<Result<Vec<_>, _>>()?;
    binding_ids.sort();
    if resolved_ids != binding_ids || resolved_ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err("driver_instance_manifest_rejected");
    }

    let approval = deps
        .admission_authority
        .approve(&prepared, &resolved.protocol)
        .map_err(|_| "driver_instance_admission_rejected")?;
    if approval.worker_id() != prepared.spec.id.as_str()
        || approval.protocol() != &resolved.protocol
    {
        return Err("driver_instance_admission_scope_mismatch");
    }

    // Provision records the trusted manifest only. Endpoint activation and the
    // final descriptor are deferred until the staged READY/Runtime binding handshake.
    if deps
        .runtime_client
        .register_worker_lane(approval, &resolved.source_id, resolved.point_ids.clone())
        .is_err()
    {
        return Err("driver_instance_runtime_lane_registration_failed");
    }

    let manifest = crate::host_instance_table::ProvisionedManifestState {
        verified_identity: identity.clone(),
        manifest_id: manifest_id.to_owned(),
        manifest_sha256: manifest_sha256.to_owned(),
        source_id: resolved.source_id,
        point_bindings: resolved.point_bindings,
        point_ids: resolved.point_ids.clone(),
        fbd_input_bindings: resolved.fbd_input_bindings,
        bacnet_port_dispatches: resolved.bacnet_port_dispatches,
        bacnet_point_ports: resolved.bacnet_point_ports,
        serial_config: resolved.serial_config,
    };
    if table
        .attach_manifest_provisioning(
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            manifest,
        )
        .is_err()
    {
        if deps
            .runtime_client
            .unregister_worker_lane(&prepared.spec.id)
            .is_err()
        {
            quarantine_after_rollback_failure(
                table,
                ledger,
                installation_id,
                project_id,
                station_id,
                driver_instance_id,
            )?;
            return Err("driver_instance_rollback_quarantined");
        }
        return Err("driver_instance_manifest_attach_failed");
    }

    Ok(serde_json::json!({
        "disposition": "provisioned",
        "worker_id": prepared.spec.id,
        "manifest_id": manifest_id,
        "manifest_sha256": manifest_sha256,
        "artifact_generation": artifact_generation,
        "point_count": resolved.point_ids.len()
    }))
}

fn rollback_compensators_confirmed(
    endpoint_cleanup_ok: bool,
    binding_revoke_ok: bool,
    os_reap_confirmed: bool,
    binding_reaped: bool,
) -> bool {
    endpoint_cleanup_ok && binding_revoke_ok && os_reap_confirmed && binding_reaped
}

fn quarantine_after_rollback_failure(
    table: &mut HostInstanceTable,
    ledger: &mut HostGenerationLedger,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
) -> Result<(), &'static str> {
    table
        .transition_durable(
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            HostInstanceState::Quarantined,
            ledger,
        )
        .map_err(|_| "driver_instance_quarantine_persistence_failed")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StagedStartPhase {
    AwaitReady,
    AwaitRunning,
}

/// One non-blocking staged Start transaction owned by HostControlRuntime.
/// Each dispatcher tick advances at most one lifecycle boundary.
pub(crate) struct StagedStartDriverInstance {
    request_id: String,
    version: u64,
    installation_id: String,
    project_id: String,
    station_id: String,
    driver_instance_id: String,
    prepared: PreparedWorkerInstance,
    manifest: crate::host_instance_table::ProvisionedManifestState,
    runtime_epoch: u64,
    ready_deadline: std::time::Instant,
    running_deadline: Option<std::time::Instant>,
    phase: StagedStartPhase,
    session_id: Option<String>,
    process_identity: Option<ProcessIdentity>,
    /// Station-issued ACTIVE token retained through endpoint activation and durable Host attach.
    active_binding: Option<TrustedWorkerIngressBinding>,
    binding_prepare_attempted: bool,
    /// A bounded PrepareBinding reply timeout is ambiguous: the owner may still apply it.
    /// Keep the exact-session compensation path active; quarantine if revoke/reap
    /// cannot positively prove that the late owner command has been neutralized.
    binding_prepare_uncertain: bool,
    worker_ready_confirmed: bool,
    active_session_attached: bool,
    endpoint_config_prepare_attempted: bool,
    endpoint_activation_attempted: bool,
    active_persistence_uncertain: bool,
    endpoint_lease: Option<Box<dyn DataPlaneEndpointLease>>,
    endpoint_descriptor: Option<Value>,
}

impl StagedStartDriverInstance {
    #[cfg(test)]
    pub(crate) fn set_ready_deadline_for_test(&mut self, deadline: std::time::Instant) {
        self.ready_deadline = deadline;
    }

    #[cfg(test)]
    pub(crate) fn process_identity_for_test(&self) -> Option<ProcessIdentity> {
        self.process_identity.clone()
    }

    #[cfg(test)]
    pub(crate) fn session_id_for_test(&self) -> Option<String> {
        self.session_id.clone()
    }

    #[cfg(test)]
    pub(crate) fn binding_prepare_attempted_for_test(&self) -> bool {
        self.binding_prepare_attempted
    }

    #[cfg(test)]
    pub(crate) fn binding_prepare_uncertain_for_test(&self) -> bool {
        self.binding_prepare_uncertain
    }

    #[cfg(test)]
    pub(crate) fn prepared_for_test(&self) -> &PreparedWorkerInstance {
        &self.prepared
    }

    #[cfg(test)]
    pub(crate) fn runtime_epoch_for_test(&self) -> u64 {
        self.runtime_epoch
    }

    #[cfg(test)]
    pub(crate) fn staged_start_phase_for_test(&self) -> String {
        format!("{:?}", self.phase)
    }

    #[allow(clippy::too_many_arguments)] // Staged-start retains the full immutable request context.
    pub(crate) fn begin(
        supervisor: &mut crate::WorkerSupervisor,
        table: &mut HostInstanceTable,
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        request_id: String,
        version: u64,
        deps: &HostControlProvisioningDeps,
        ledger: &mut HostGenerationLedger,
    ) -> Result<Self, &'static str> {
        let (mut prepared, manifest) = {
            let record = table
                .get(
                    &installation_id,
                    &project_id,
                    &station_id,
                    &driver_instance_id,
                )
                .ok_or("driver_instance_not_registered")?;
            if !matches!(
                record.state,
                HostInstanceState::Prepared | HostInstanceState::Stopped
            ) {
                return Err("driver_instance_not_prepared");
            }
            if record.active_session.is_some() {
                return Err("driver_instance_runtime_session_already_active");
            }
            (
                record.prepared.clone(),
                record
                    .provisioned_manifest
                    .clone()
                    .ok_or("driver_instance_manifest_not_provisioned")?,
            )
        };
        if table.endpoint_descriptor_attached(
            &installation_id,
            &project_id,
            &station_id,
            &driver_instance_id,
        ) {
            return Err("driver_instance_stale_endpoint_provisioning");
        }
        if supervisor
            .lifecycle_state(&prepared.spec.id)
            .is_ok_and(|state| state != crate::WorkerLifecycleState::Stopped)
        {
            return Err("driver_instance_worker_already_started");
        }
        if prepared.artifact_generation == 0
            || manifest.manifest_id.trim().is_empty()
            || manifest.manifest_sha256.len() != 64
            || !manifest
                .manifest_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || manifest.point_ids.is_empty()
            || manifest.point_bindings.as_array().is_none()
            || prepared
                .spec
                .initial_config
                .as_ref()
                .and_then(Value::as_object)
                .is_none()
        {
            return Err("driver_instance_staged_start_input_invalid");
        }
        let protocol = driver_protocol_for_id(prepared.spec.expected_identity.driver_id.as_str())
            .ok_or("driver_instance_protocol_profile_mismatch")?;
        let protocol_name = match protocol {
            DriverProtocol::BacnetIp => "bacnet-ip",
            DriverProtocol::KnxNetIp => "knxnet-ip",
            DriverProtocol::ModbusTcp => "modbus-tcp",
            DriverProtocol::ModbusRtu => "modbus-rtu",
            _ => return Err("driver_instance_protocol_profile_mismatch"),
        };
        if prepared
            .spec
            .initial_config
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|config| config.get("protocol"))
            .and_then(Value::as_str)
            != Some(protocol_name)
        {
            return Err("driver_instance_protocol_profile_mismatch");
        }
        let approval = deps
            .admission_authority
            .approve(&prepared, &protocol)
            .map_err(|_| "driver_instance_admission_rejected")?;
        if approval.worker_id() != prepared.spec.id.as_str() || approval.protocol() != &protocol {
            return Err("driver_instance_admission_scope_mismatch");
        }

        let serial_endpoints = if protocol == DriverProtocol::BacnetIp
            && !manifest.bacnet_port_dispatches.is_empty()
        {
            let config = prepared
                .spec
                .initial_config
                .as_mut()
                .and_then(Value::as_object_mut)
                .ok_or("driver_instance_staged_start_input_invalid")?;
            Some(merge_bacnet_port_dispatches_config(
                config,
                &manifest.bacnet_port_dispatches,
            )?)
        } else if protocol == DriverProtocol::ModbusRtu {
            let serial = manifest
                .serial_config
                .as_ref()
                .ok_or("driver_instance_serial_config_missing")?;
            let config = prepared
                .spec
                .initial_config
                .as_mut()
                .and_then(Value::as_object_mut)
                .ok_or("driver_instance_staged_start_input_invalid")?;
            Some(vec![merge_signed_serial_config(config, serial)?])
        } else {
            None
        };
        let start_result = match serial_endpoints.as_deref() {
            Some(endpoints)
                if matches!(protocol, DriverProtocol::BacnetIp) && endpoints.len() > 1 =>
            {
                supervisor.start_deferred_for_verified_artifact_with_serial_endpoints(
                    &manifest.verified_identity,
                    &manifest.manifest_id,
                    prepared.artifact_generation,
                    prepared.spec.clone(),
                    endpoints,
                )
            }
            Some(endpoints) => supervisor.start_deferred_for_verified_artifact(
                &manifest.verified_identity,
                &manifest.manifest_id,
                prepared.artifact_generation,
                prepared.spec.clone(),
                endpoints.first().map(String::as_str),
            ),
            None => supervisor.start_deferred_for_verified_artifact(
                &manifest.verified_identity,
                &manifest.manifest_id,
                prepared.artifact_generation,
                prepared.spec.clone(),
                None,
            ),
        };
        if start_result.is_err() {
            let reaped = match supervisor.lifecycle_state(&prepared.spec.id) {
                Err(crate::SupervisorError::UnknownWorker(_)) => true,
                Ok(crate::WorkerLifecycleState::Stopped) => true,
                Ok(_) => matches!(
                    supervisor.stop(&prepared.spec.id),
                    Ok(status) if status.state == crate::WorkerState::Stopped
                ),
                Err(_) => false,
            };
            if !reaped {
                if table
                    .transition_durable(
                        &installation_id,
                        &project_id,
                        &station_id,
                        &driver_instance_id,
                        HostInstanceState::Quarantined,
                        ledger,
                    )
                    .is_err()
                {
                    let _ = table.mark_quarantined(
                        &installation_id,
                        &project_id,
                        &station_id,
                        &driver_instance_id,
                    );
                    return Err("driver_instance_quarantine_persistence_failed");
                }
                return Err("driver_instance_deferred_spawn_quarantined");
            }
            return Err("driver_instance_deferred_spawn_failed");
        }
        let runtime_epoch = match supervisor.generation(&prepared.spec.id) {
            Ok(epoch) if epoch > 0 => epoch,
            _ => {
                let reaped = matches!(
                    supervisor.stop(&prepared.spec.id),
                    Ok(status) if status.state == crate::WorkerState::Stopped
                );
                if !reaped {
                    if table
                        .transition_durable(
                            &installation_id,
                            &project_id,
                            &station_id,
                            &driver_instance_id,
                            HostInstanceState::Quarantined,
                            ledger,
                        )
                        .is_err()
                    {
                        let _ = table.mark_quarantined(
                            &installation_id,
                            &project_id,
                            &station_id,
                            &driver_instance_id,
                        );
                        return Err("driver_instance_quarantine_persistence_failed");
                    }
                    return Err("driver_instance_generation_unavailable_worker_quarantined");
                }
                return Err("driver_instance_runtime_epoch_unavailable");
            }
        };
        Ok(Self {
            request_id,
            version,
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            prepared,
            manifest,
            runtime_epoch,
            ready_deadline: std::time::Instant::now() + std::time::Duration::from_secs(10),
            running_deadline: None,
            phase: StagedStartPhase::AwaitReady,
            session_id: None,
            process_identity: None,
            active_binding: None,
            binding_prepare_attempted: false,
            binding_prepare_uncertain: false,
            worker_ready_confirmed: false,
            active_session_attached: false,
            endpoint_config_prepare_attempted: false,
            endpoint_activation_attempted: false,
            active_persistence_uncertain: false,
            endpoint_lease: None,
            endpoint_descriptor: None,
        })
    }

    pub(crate) fn worker_id(&self) -> &str {
        &self.prepared.spec.id
    }

    pub(crate) fn abort(
        &mut self,
        supervisor: &mut crate::WorkerSupervisor,
        table: &mut HostInstanceTable,
        ledger: &mut HostGenerationLedger,
        deps: &HostControlProvisioningDeps,
    ) -> Vec<u8> {
        self.rollback(
            supervisor,
            table,
            ledger,
            deps,
            "driver_instance_start_aborted_by_host_shutdown",
        )
    }

    pub(crate) fn advance(
        &mut self,
        supervisor: &mut crate::WorkerSupervisor,
        table: &mut HostInstanceTable,
        ledger: &mut HostGenerationLedger,
        deps: &HostControlProvisioningDeps,
    ) -> Option<Vec<u8>> {
        match supervisor.generation(self.worker_id()) {
            Ok(epoch) if epoch == self.runtime_epoch => {}
            _ => {
                return Some(self.rollback(
                    supervisor,
                    table,
                    ledger,
                    deps,
                    "driver_instance_runtime_epoch_changed_during_start",
                ))
            }
        }
        match self.phase {
            StagedStartPhase::AwaitReady => {
                if std::time::Instant::now() >= self.ready_deadline {
                    return Some(self.rollback(
                        supervisor,
                        table,
                        ledger,
                        deps,
                        "driver_instance_ready_timeout",
                    ));
                }
                let state = match supervisor.lifecycle_state(self.worker_id()) {
                    Ok(state) => state,
                    Err(_) => {
                        return Some(self.rollback(
                            supervisor,
                            table,
                            ledger,
                            deps,
                            "driver_instance_ready_state_unavailable",
                        ))
                    }
                };
                match state {
                    crate::WorkerLifecycleState::Ready => {
                        if let Err(code) = self.provision_ready(supervisor, deps) {
                            return Some(self.rollback(supervisor, table, ledger, deps, code));
                        }
                        None
                    }
                    crate::WorkerLifecycleState::Quarantined
                    | crate::WorkerLifecycleState::Stopped
                    | crate::WorkerLifecycleState::Exited
                    | crate::WorkerLifecycleState::Backoff => Some(self.rollback(
                        supervisor,
                        table,
                        ledger,
                        deps,
                        "driver_instance_authenticated_ready_failed",
                    )),
                    _ => None,
                }
            }
            StagedStartPhase::AwaitRunning => {
                if self
                    .running_deadline
                    .is_some_and(|deadline| std::time::Instant::now() >= deadline)
                {
                    return Some(self.rollback(
                        supervisor,
                        table,
                        ledger,
                        deps,
                        "driver_instance_running_timeout",
                    ));
                }
                let status = match supervisor.status(self.worker_id()) {
                    Ok(status) => status,
                    Err(_) => {
                        return Some(self.rollback(
                            supervisor,
                            table,
                            ledger,
                            deps,
                            "driver_instance_running_state_unavailable",
                        ))
                    }
                };
                match status.state {
                    crate::WorkerState::Running => {
                        if let Err(code) = self.commit_active(table, ledger, deps) {
                            return Some(self.rollback(supervisor, table, ledger, deps, code));
                        }

                        // The dispatcher owns COV reconciliation. Activation must
                        // not synchronously replay subscriptions here: the periodic
                        // pump observes this newly ACTIVE session on its next cycle.
                        let cov_recovery =
                            if self.prepared.spec.expected_identity.driver_id == "bacnet-ip" {
                                serde_json::json!({"state": "scheduled"})
                            } else {
                                serde_json::json!({"state": "not_applicable"})
                            };

                        Some(host_control_success_response_bytes(
                            &self.request_id,
                            self.version,
                            serde_json::json!({
                                "worker_id": self.prepared.spec.id,
                                "state": "running",
                                "bacnet_cov_recovery": cov_recovery
                            }),
                        ))
                    }
                    crate::WorkerState::Quarantined
                    | crate::WorkerState::Exited
                    | crate::WorkerState::RestartLimitReached
                    | crate::WorkerState::Stopped
                    | crate::WorkerState::Backoff => Some(self.rollback(
                        supervisor,
                        table,
                        ledger,
                        deps,
                        "driver_instance_running_not_confirmed",
                    )),
                    _ => None,
                }
            }
        }
    }

    fn provision_ready(
        &mut self,
        supervisor: &mut crate::WorkerSupervisor,
        deps: &HostControlProvisioningDeps,
    ) -> Result<(), &'static str> {
        let process_identity = supervisor
            .ready_process_identity(self.worker_id())
            .map_err(|_| "driver_instance_ready_process_identity_unavailable")?;
        process_identity
            .validate()
            .map_err(|_| "driver_instance_ready_process_identity_invalid")?;
        self.process_identity = Some(process_identity.clone());

        // The signed source identity and measured OS process identity are the
        // only inputs to endpoint configuration. This remains disarmed until
        // Station Runtime confirms the exact binding ACTIVE.
        self.endpoint_config_prepare_attempted = true;
        deps.endpoint_manager
            .prepare_endpoint_config(
                self.worker_id(),
                &self.manifest.source_id,
                &process_identity,
            )
            .map_err(|_| "driver_instance_endpoint_config_prepare_failed")?;

        let scope = &self.prepared.spec.expected_scope;
        let attestation = attest_ready_session_checked(
            deps.handshake_authority.as_ref(),
            scope,
            &self.prepared,
            &self.manifest.verified_identity.artifact_id,
            self.runtime_epoch,
            &process_identity,
        )?;
        let session_id = attestation.descriptor.session_id.clone();
        self.session_id = Some(session_id.clone());
        // A bounded owner IPC timeout makes the prepare result uncertain.
        // Revoke the exact session even if prepare_binding returns an error.
        self.binding_prepare_attempted = true;
        if let Err(error) = deps
            .runtime_client
            .prepare_binding(attestation.descriptor, attestation.verified_session)
        {
            self.binding_prepare_uncertain = error == "station_runtime_binding_prepare_timeout";
            return Err(if self.binding_prepare_uncertain {
                "driver_instance_runtime_binding_prepare_timeout"
            } else {
                "driver_instance_runtime_binding_prepare_failed"
            });
        }

        deps.runtime_client
            .worker_ready(&session_id, process_identity.clone())
            .map_err(|_| "driver_instance_runtime_worker_ready_failed")?;
        self.worker_ready_confirmed = true;
        let binding = deps
            .runtime_client
            .activate_binding(&session_id)
            .map_err(|_| "driver_instance_runtime_binding_activation_failed")?;
        if binding.worker_id() != self.prepared.spec.id
            || binding.session_id() != session_id
            || binding.generation() != self.prepared.artifact_generation
            || binding.epoch() != self.runtime_epoch
            || binding.process_identity() != &process_identity
        {
            return Err("driver_instance_runtime_binding_identity_mismatch");
        }
        let now_monotonic_ms = deps
            .runtime_client
            .monotonic_now_ms()
            .map_err(|_| "driver_instance_runtime_clock_unavailable")?;
        self.endpoint_activation_attempted = true;
        let lease = deps
            .endpoint_manager
            .create_and_arm_endpoint(
                &self.prepared,
                self.runtime_epoch,
                &binding,
                now_monotonic_ms,
            )
            .map_err(|_| "driver_instance_endpoint_activation_failed")?;
        let descriptor = lease.descriptor();
        self.endpoint_descriptor = Some(descriptor.clone());
        self.endpoint_lease = Some(lease);
        let descriptor_matches_binding = descriptor.as_object().is_some_and(|object| {
            object
                .get("endpoint")
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
                && object.get("worker_id").and_then(Value::as_str)
                    == Some(self.prepared.spec.id.as_str())
                && object.get("generation").and_then(Value::as_u64)
                    == Some(self.prepared.artifact_generation)
                && object.get("runtime_generation").and_then(Value::as_u64)
                    == Some(self.runtime_epoch)
                && object.get("epoch").and_then(Value::as_u64) == Some(self.runtime_epoch)
                && object.get("session_id").and_then(Value::as_str) == Some(session_id.as_str())
                && object.get("expected_server_pid").and_then(Value::as_u64)
                    == Some(std::process::id() as u64)
        });
        if !descriptor_matches_binding {
            return Err("driver_instance_endpoint_descriptor_identity_mismatch");
        }
        self.active_binding = Some(binding.clone());

        let mut configured = self.prepared.clone();
        let point_ids = configured
            .inject_data_plane_provisioning(descriptor, self.manifest.point_bindings.clone())
            .map_err(|_| "driver_instance_configure_payload_rejected")?;
        let mut expected_point_ids = self.manifest.point_ids.clone();
        expected_point_ids.sort();
        if point_ids != expected_point_ids {
            return Err("driver_instance_configure_point_manifest_mismatch");
        }
        let config = configured
            .spec
            .initial_config
            .ok_or("driver_instance_configure_payload_missing")?;
        supervisor
            .inject_config_before_configure(self.worker_id(), config)
            .map_err(|_| "driver_instance_configure_injection_failed")?;
        supervisor
            .resume_startup(self.worker_id())
            .map_err(|_| "driver_instance_startup_resume_failed")?;
        self.running_deadline =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(10));
        self.phase = StagedStartPhase::AwaitRunning;
        Ok(())
    }

    fn commit_active(
        &mut self,
        table: &mut HostInstanceTable,
        ledger: &mut HostGenerationLedger,
        deps: &HostControlProvisioningDeps,
    ) -> Result<(), &'static str> {
        let descriptor = self
            .endpoint_descriptor
            .clone()
            .ok_or("driver_instance_endpoint_descriptor_missing")?;
        let session_id = self
            .session_id
            .clone()
            .ok_or("driver_instance_session_id_missing")?;
        let process_identity = self
            .process_identity
            .clone()
            .ok_or("driver_instance_process_identity_missing")?;

        let point_ids = table
            .attach_data_plane_provisioning_for_manifest(
                &self.installation_id,
                &self.project_id,
                &self.station_id,
                &self.driver_instance_id,
                &self.manifest.manifest_sha256,
                descriptor.clone(),
                self.manifest.point_bindings.clone(),
            )
            .map_err(|_| "driver_instance_data_plane_table_attach_failed")?;
        let mut expected_point_ids = self.manifest.point_ids.clone();
        expected_point_ids.sort();
        if point_ids != expected_point_ids {
            return Err("driver_instance_table_point_manifest_mismatch");
        }

        let binding = self
            .active_binding
            .as_ref()
            .ok_or("driver_instance_active_runtime_binding_missing")?;
        if binding.worker_id() != self.prepared.spec.id
            || binding.station_id() != self.station_id
            || binding.driver_instance_id() != self.driver_instance_id
            || binding.artifact_id() != self.manifest.verified_identity.artifact_id
            || binding.session_id() != session_id
            || binding.generation() != self.prepared.artifact_generation
            || binding.epoch() != self.runtime_epoch
            || binding.process_identity() != &process_identity
        {
            return Err("driver_instance_active_runtime_binding_changed");
        }
        let now_monotonic_ms = deps
            .runtime_client
            .monotonic_now_ms()
            .map_err(|_| "driver_instance_runtime_clock_unavailable")?;
        if !binding.lease_is_live_at(now_monotonic_ms) {
            return Err("driver_instance_active_runtime_lease_expired");
        }

        table
            .attach_active_runtime_session(
                &self.installation_id,
                &self.project_id,
                &self.station_id,
                &self.driver_instance_id,
                crate::host_instance_table::ActiveRuntimeSession {
                    runtime_generation: binding.runtime_generation(),
                    generation: binding.generation(),
                    worker_id: binding.worker_id().to_owned(),
                    station_id: binding.station_id().to_owned(),
                    driver_instance_id: binding.driver_instance_id().to_owned(),
                    artifact_id: binding.artifact_id().to_owned(),
                    lease_id: binding.lease_id().to_owned(),
                    session_id,
                    epoch: binding.epoch(),
                    process_identity,
                    data_plane_descriptor: descriptor,
                },
            )
            .map_err(|_| "driver_instance_active_session_attach_failed")?;
        self.active_session_attached = true;

        if table
            .transition_durable(
                &self.installation_id,
                &self.project_id,
                &self.station_id,
                &self.driver_instance_id,
                HostInstanceState::Active,
                ledger,
            )
            .is_err()
        {
            self.active_persistence_uncertain = true;
            return Err("driver_instance_active_persistence_failed");
        }

        let lease = self
            .endpoint_lease
            .take()
            .ok_or("driver_instance_endpoint_lease_missing")?;
        deps.endpoint_manager.commit(self.worker_id(), lease);
        Ok(())
    }

    fn rollback(
        &mut self,
        supervisor: &mut crate::WorkerSupervisor,
        table: &mut HostInstanceTable,
        ledger: &mut HostGenerationLedger,
        deps: &HostControlProvisioningDeps,
        cause: &'static str,
    ) -> Vec<u8> {
        // C: cleanup the exact lease; if creation was attempted but no lease
        // returned, still disarm to cover partial platform resource creation.
        let lease_cleanup_ok = match self.endpoint_lease.take() {
            Some(lease) => lease.cleanup().is_ok(),
            None => true,
        };
        let endpoint_disarm_ok = if self.endpoint_activation_attempted {
            deps.endpoint_manager.disarm(self.worker_id()).is_ok()
        } else {
            true
        };
        let endpoint_config_release_ok = if self.endpoint_config_prepare_attempted {
            deps.endpoint_manager
                .release_endpoint_config(self.worker_id())
                .is_ok()
        } else {
            true
        };
        let endpoint_cleanup_ok =
            lease_cleanup_ok && endpoint_disarm_ok && endpoint_config_release_ok;
        // If PrepareBinding timed out after enqueue, the owner may have
        // applied it while the Host saw no ACK. Queue WorkerReady before
        // Revoke: when Prepare exists this records the exact measured process
        // identity so ConfirmProcessReaped can release the reservation; when
        // Prepare was never applied this command is a harmless UnknownSession.
        if self.binding_prepare_attempted && !self.worker_ready_confirmed {
            if let (Some(session_id), Some(identity)) =
                (self.session_id.as_deref(), self.process_identity.clone())
            {
                let _ = deps.runtime_client.worker_ready(session_id, identity);
            }
        }

        // B: revoke the exact prepared/active binding.
        let binding_revoke_ok = if self.binding_prepare_attempted {
            self.session_id
                .as_deref()
                .is_some_and(|session_id| deps.runtime_client.revoke_binding(session_id).is_ok())
        } else {
            true
        };
        // A: STOP must confirm Supervisor's OS process-tree reap.
        let os_reap_confirmed = matches!(
            supervisor.stop(self.worker_id()),
            Ok(status) if status.state == crate::WorkerState::Stopped
        );
        // Runtime owner separately acknowledges reap against the original
        // ProcessIdentity; PID reuse alone can never satisfy this gate.
        let binding_reaped =
            if self.binding_prepare_attempted && binding_revoke_ok && os_reap_confirmed {
                match (self.session_id.as_deref(), self.process_identity.clone()) {
                    (Some(session_id), Some(identity)) => deps
                        .runtime_client
                        .confirm_process_reaped(session_id, identity)
                        .is_ok(),
                    _ => false,
                }
            } else {
                !self.binding_prepare_attempted
            };

        // C2 is not merely guarded by booleans passed into the table API:
        // do not invoke either table-clear operation until every external
        // compensator has positively completed. This prevents a failed
        // disarm/revoke/STOP/Runtime reap from even attempting to erase the
        // in-memory evidence needed for quarantine and recovery.
        let prior_compensation_confirmed = rollback_compensators_confirmed(
            endpoint_cleanup_ok,
            binding_revoke_ok,
            os_reap_confirmed,
            binding_reaped,
        );
        let mut table_cleanup_ok = true;
        if self.active_session_attached {
            if prior_compensation_confirmed {
                table_cleanup_ok &= table
                    .clear_active_runtime_session(
                        &self.installation_id,
                        &self.project_id,
                        &self.station_id,
                        &self.driver_instance_id,
                        true,
                        true,
                    )
                    .is_ok();
            } else {
                table_cleanup_ok = false;
            }
        }
        if table.endpoint_descriptor_attached(
            &self.installation_id,
            &self.project_id,
            &self.station_id,
            &self.driver_instance_id,
        ) {
            if prior_compensation_confirmed && table_cleanup_ok {
                table_cleanup_ok &= table
                    .clear_data_plane_provisioning(
                        &self.installation_id,
                        &self.project_id,
                        &self.station_id,
                        &self.driver_instance_id,
                        true,
                        true,
                    )
                    .is_ok();
            } else {
                table_cleanup_ok = false;
            }
        }

        if endpoint_cleanup_ok
            && binding_revoke_ok
            && binding_reaped
            && os_reap_confirmed
            && table_cleanup_ok
            && !self.active_persistence_uncertain
        {
            return host_control_error_response_bytes(&self.request_id, self.version, cause);
        }

        if table
            .transition_durable(
                &self.installation_id,
                &self.project_id,
                &self.station_id,
                &self.driver_instance_id,
                HostInstanceState::Quarantined,
                ledger,
            )
            .is_err()
        {
            let _ = table.mark_quarantined(
                &self.installation_id,
                &self.project_id,
                &self.station_id,
                &self.driver_instance_id,
            );
            return host_control_error_response_bytes(
                &self.request_id,
                self.version,
                "driver_instance_quarantine_persistence_failed",
            );
        }
        host_control_error_response_bytes(
            &self.request_id,
            self.version,
            if self.binding_prepare_uncertain {
                "driver_instance_runtime_binding_prepare_timeout_quarantined"
            } else {
                "driver_instance_start_rollback_quarantined"
            },
        )
    }
}

pub(crate) fn host_control_error_response_bytes(
    request_id: &str,
    version: u64,
    code: &'static str,
) -> Vec<u8> {
    serde_json::to_vec(&host_control_error_response(request_id, version, code))
        .unwrap_or_else(|_| b"{}".to_vec())
}

pub(crate) fn host_control_success_response_bytes(
    request_id: &str,
    version: u64,
    value: Value,
) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": version,
        "request_id": request_id,
        "ok": true,
        "result": value
    }))
    .unwrap_or_else(|_| b"{}".to_vec())
}

/// Execute one fail-closed READY → Runtime binding → endpoint → CONFIGURE →
/// RUNNING transaction. All rollback compensators are attempted in the fixed
/// C1 → B → A → B2 → C2 order; uncertain compensation durably quarantines.
#[derive(Clone, Debug, PartialEq)]
pub enum HostControlOperation {
    Ping,
    ListWorkers,
    StationPointSnapshotPage {
        station_id: String,
        point_ids: Vec<String>,
    },
    StationWorkerInventory {
        installation_id: String,
        project_id: String,
        station_id: String,
    },
    WorkerStatus {
        worker_id: String,
    },
    StartWorker {
        worker_id: String,
    },
    StopWorker {
        worker_id: String,
    },
    RegisterDriverInstance {
        descriptor: DriverInstanceDescriptor,
    },
    /// Request Host-owned Data Plane provisioning from a trusted compiled
    /// Station manifest. Raw point bindings are never accepted over Host IPC.
    ProvisionDriverInstance {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        manifest_id: String,
        manifest_sha256: String,
    },
    DiscoverDriverInstance {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        probe: Value,
    },
    WhoHasBacnetObjects {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        probe: Value,
    },
    /// Niagara OWS GetEventInformation / GetAlarmSummary query, read-only.
    BacnetOwsEventQuery {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        operation: String,
        probe: Value,
    },
    /// Niagara Event Log ReadRange page; read-only and generation-fenced by
    /// the owning Station/Worker binding.
    BacnetEventLogReadRange {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        probe: Value,
    },
    /// Explicit Device Manager TimeSynchronization; never scheduled implicitly.
    TimeSynchronizeBacnetDevice {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        session_token: String,
        probe: Value,
    },
    /// Niagara Device Manager Change Device ID batch, requiring an authenticated
    /// Station operator and an explicit audit record.
    ChangeBacnetDeviceIds {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        session_token: String,
        probe: Value,
    },
    LearnBacnetPoints {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        device_instance: u64,
        timeout_ms: u64,
        offset: u64,
        limit: u64,
    },
    DiscoverBacnetPoint {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        device_instance: u64,
        object_type: u64,
        object_instance: u64,
        timeout_ms: u64,
    },
    DiscoverBacnetSchedules {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        device_instance: u64,
        timeout_ms: u64,
        offset: u64,
        limit: u64,
    },
    ReadBacnetScheduleDetails {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        device_instance: u64,
        object_instance: u64,
        timeout_ms: u64,
        exception_offset: u64,
        exception_limit: u64,
    },
    ReadBacnetCalendarDetails {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        device_instance: u64,
        object_instance: u64,
        timeout_ms: u64,
        offset: u64,
        limit: u64,
    },
    ReadBacnetPoint {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        device_instance: u64,
        object_type: u64,
        object_instance: u64,
        property_id: u64,
        array_index: u64,
        timeout_ms: u64,
    },
    /// Station-owned outbound BACnet client COV subscription operation.
    BacnetCovSubscription {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        session_token: String,
        request_id: u64,
        operation: String,
        device_instance: u64,
        object_type: u64,
        object_instance: u64,
        process_identifier: u64,
        property_id: Option<u64>,
        array_index: Option<u64>,
        cov_increment: Option<crate::bacnet_client_cov::CovIncrement>,
        confirmed: bool,
        lifetime_seconds: u64,
        timeout_ms: u64,
    },
    BacnetCovSubscriptionStatus {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        session_token: String,
        request_id: u64,
    },
    GrantBacnetCommandLease {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        session_token: String,
        point_ids: Vec<String>,
        allowed_priorities: Vec<u8>,
        duration_ms: u64,
    },
    RenewBacnetCommandLease {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        session_token: String,
        lease_id: String,
        point_id: String,
        duration_ms: u64,
    },
    RevokeBacnetCommandLease {
        installation_id: String,
        project_id: String,
        station_id: String,
        session_token: String,
        lease_id: String,
        point_id: String,
    },
    WriteBacnetPoint {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        session_token: String,
        point_id: String,
        device_instance: u64,
        object_type: u64,
        object_instance: u64,
        property_id: u64,
        array_index: u64,
        priority: u64,
        value: Value,
        timeout_ms: u64,
    },
    PollBacnetBatch {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        network_number: u16,
        device_instance: u64,
        use_rpm: bool,
        items: Vec<Value>,
        timeout_ms: u64,
    },
    DiscoverBacnetPointArrayElements {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        device_instance: u64,
        object_type: u64,
        object_instance: u64,
        property_id: u64,
        timeout_ms: u64,
    },
    DiscoverBacnetPointFacets {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        device_instance: u64,
        object_type: u64,
        object_instance: u64,
        timeout_ms: u64,
    },
    CheckBacnetPriorityArray {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        device_instance: u64,
        object_type: u64,
        object_instance: u64,
        timeout_ms: u64,
    },
    ReadBacnetHistory {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
        device_instance: u64,
        object_type: u64,
        object_instance: u64,
        first_sequence: u64,
        count: u64,
        range_mode: String,
        reference_time: Option<Value>,
        timeout_ms: u64,
    },
    StartDriverInstance {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
    },
    StopDriverInstance {
        installation_id: String,
        project_id: String,
        station_id: String,
        driver_instance_id: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostControlRequest {
    pub version: u64,
    pub request_id: String,
    pub operation: HostControlOperation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostControlError {
    FrameTooLarge,
    InvalidJson,
    InvalidEnvelope,
    UnsupportedContract,
    UnsupportedVersion,
    InvalidRequestId,
    UnknownOperation,
    InvalidPayload,
}

fn validate_discovery_probe(probe: &Value) -> Result<(), HostControlError> {
    let object = probe.as_object().ok_or(HostControlError::InvalidPayload)?;
    let unsigned = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_u64)
            .ok_or(HostControlError::InvalidPayload)
    };
    if let Some(protocol) = object.get("protocol").and_then(Value::as_str) {
        if !matches!(protocol, "modbus-tcp" | "modbus-rtu")
            || object.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "protocol" | "unit_ids" | "function" | "address" | "count"
                )
            })
            || !["protocol", "function", "address", "count"]
                .iter()
                .all(|key| object.contains_key(*key))
        {
            return Err(HostControlError::InvalidPayload);
        }
        let function = unsigned("function")?;
        let address = unsigned("address")?;
        let count = unsigned("count")?;
        let maximum = if function <= 2 { 2000 } else { 125 };
        if !(1..=4).contains(&function)
            || address > 65535
            || count == 0
            || count > maximum
            || address.saturating_add(count) > 65536
        {
            return Err(HostControlError::InvalidPayload);
        }
        if let Some(units) = object.get("unit_ids") {
            let units = units.as_array().ok_or(HostControlError::InvalidPayload)?;
            if units.len() != 1 {
                return Err(HostControlError::InvalidPayload);
            }
            let mut seen = std::collections::BTreeSet::new();
            for unit in units {
                let unit = unit.as_u64().ok_or(HostControlError::InvalidPayload)?;
                if !(1..=247).contains(&unit) || !seen.insert(unit) {
                    return Err(HostControlError::InvalidPayload);
                }
            }
        }
        return Ok(());
    }

    if object.len() != 4
        || ![
            "low_device_instance",
            "high_device_instance",
            "timeout_ms",
            "max_devices",
        ]
        .iter()
        .all(|key| object.contains_key(*key))
    {
        return Err(HostControlError::InvalidPayload);
    }
    let low = unsigned("low_device_instance")?;
    let high = unsigned("high_device_instance")?;
    let timeout = unsigned("timeout_ms")?;
    let maximum = unsigned("max_devices")?;
    if low > high
        || high > 4_194_303
        || !(100..=10_000).contains(&timeout)
        || !(1..=128).contains(&maximum)
    {
        return Err(HostControlError::InvalidPayload);
    }
    Ok(())
}

fn validate_bacnet_event_log_read_range_probe(
    probe: &Value,
) -> Result<(), HostControlError> {
    let object = probe.as_object().ok_or(HostControlError::InvalidPayload)?;
    const KEYS: [&str; 8] = [
        "device_instance", "object_type", "object_instance", "property_id",
        "first_sequence", "count", "range_mode", "timeout_ms",
    ];
    if object.len() != KEYS.len() || object.keys().any(|key| !KEYS.contains(&key.as_str())) {
        return Err(HostControlError::InvalidPayload);
    }
    let unsigned = |key: &str| object.get(key).and_then(Value::as_u64)
        .ok_or(HostControlError::InvalidPayload);
    let device = unsigned("device_instance")?;
    let object_type = unsigned("object_type")?;
    let instance = unsigned("object_instance")?;
    let property = unsigned("property_id")?;
    let first = unsigned("first_sequence")?;
    let count = unsigned("count")?;
    let timeout = unsigned("timeout_ms")?;
    if device > 4_194_302 || object_type != 25 || instance > 4_194_302
        || property != 131 || first == 0 || first > u32::MAX as u64
        || !(1..=512).contains(&count) || !(100..=30_000).contains(&timeout)
        || object.get("range_mode").and_then(Value::as_str) != Some("sequence")
    {
        return Err(HostControlError::InvalidPayload);
    }
    Ok(())
}

fn validate_bacnet_ows_event_query_probe(
    probe: &Value,
    operation: &str,
) -> Result<(), HostControlError> {
    let object = probe.as_object().ok_or(HostControlError::InvalidPayload)?;
    let allow_continuation = operation == "ows_get_event_information";
    if !matches!(operation, "ows_get_event_information" | "ows_get_alarm_summary")
        || object.keys().any(|key| !matches!(
            key.as_str(),
            "device_instance" | "timeout_ms" | "last_received_object_identifier"
        ))
        || (allow_continuation && object.len() > 3)
        || (!allow_continuation && object.len() != 2)
    {
        return Err(HostControlError::InvalidPayload);
    }
    let device = object.get("device_instance").and_then(Value::as_u64)
        .ok_or(HostControlError::InvalidPayload)?;
    let timeout = object.get("timeout_ms").and_then(Value::as_u64)
        .ok_or(HostControlError::InvalidPayload)?;
    if device > 4_194_302 || !(100..=30_000).contains(&timeout) {
        return Err(HostControlError::InvalidPayload);
    }
    if let Some(continuation) = object.get("last_received_object_identifier") {
        let identity = continuation.as_object().ok_or(HostControlError::InvalidPayload)?;
        if !allow_continuation || identity.len() != 2
            || identity.keys().any(|key| !matches!(key.as_str(), "object_type" | "instance"))
            || identity.get("object_type").and_then(Value::as_u64).is_none_or(|value| value > 1_023)
            || identity.get("instance").and_then(Value::as_u64).is_none_or(|value| value > 4_194_302)
        {
            return Err(HostControlError::InvalidPayload);
        }
    }
    Ok(())
}

fn validate_bacnet_time_sync_probe(probe: &Value) -> Result<(), HostControlError> {
    let object = probe.as_object().ok_or(HostControlError::InvalidPayload)?;
    if object.len() != 2
        || object
            .keys()
            .any(|key| !matches!(key.as_str(), "mode" | "scope"))
        || !matches!(
            object.get("mode").and_then(Value::as_str),
            Some("local" | "utc")
        )
        || !matches!(
            object.get("scope").and_then(Value::as_str),
            Some("local_network_ports" | "global_broadcast")
        )
    {
        return Err(HostControlError::InvalidPayload);
    }
    Ok(())
}

fn validate_bacnet_change_device_ids_probe(probe: &Value) -> Result<(), HostControlError> {
    let object = probe.as_object().ok_or(HostControlError::InvalidPayload)?;
    if object.len() != 3
        || object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "current_device_instances" | "new_device_instances" | "timeout_ms"
            )
        })
        || object.get("timeout_ms").and_then(Value::as_u64) != Some(5_000)
    {
        return Err(HostControlError::InvalidPayload);
    }
    let current = object
        .get("current_device_instances")
        .and_then(Value::as_array)
        .ok_or(HostControlError::InvalidPayload)?;
    let targets = object
        .get("new_device_instances")
        .and_then(Value::as_array)
        .ok_or(HostControlError::InvalidPayload)?;
    if current.is_empty() || current.len() > 128 || current.len() != targets.len() {
        return Err(HostControlError::InvalidPayload);
    }
    let mut sources = std::collections::BTreeSet::new();
    let mut destinations = std::collections::BTreeSet::new();
    for (source, target) in current.iter().zip(targets) {
        let source = source
            .as_u64()
            .filter(|value| *value <= 4_194_302)
            .ok_or(HostControlError::InvalidPayload)?;
        let target = target
            .as_u64()
            .filter(|value| *value <= 4_194_302)
            .ok_or(HostControlError::InvalidPayload)?;
        if source == target || !sources.insert(source) || !destinations.insert(target) {
            return Err(HostControlError::InvalidPayload);
        }
    }
    Ok(())
}

fn validate_bacnet_who_has_probe(probe: &Value) -> Result<(), HostControlError> {
    let object = probe.as_object().ok_or(HostControlError::InvalidPayload)?;
    if object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "object_identifier"
                | "object_name"
                | "low_device_instance"
                | "high_device_instance"
                | "response_window_ms"
        )
    }) {
        return Err(HostControlError::InvalidPayload);
    }
    let has_identifier = object
        .get("object_identifier")
        .is_some_and(Value::is_object);
    let has_name = object.get("object_name").is_some_and(Value::is_string);
    if has_identifier == has_name {
        return Err(HostControlError::InvalidPayload);
    }
    if let Some(name) = object.get("object_name").and_then(Value::as_str) {
        if name.trim().is_empty() || name.len() > 255 || name.chars().any(char::is_control) {
            return Err(HostControlError::InvalidPayload);
        }
    }
    if let Some(identity) = object.get("object_identifier").and_then(Value::as_object) {
        if identity.len() != 2
            || identity
                .keys()
                .any(|key| !matches!(key.as_str(), "object_type" | "object_instance"))
            || identity
                .get("object_type")
                .and_then(Value::as_u64)
                .is_none_or(|v| v > 1023)
            || identity
                .get("object_instance")
                .and_then(Value::as_u64)
                .is_none_or(|v| v > 4_194_302)
        {
            return Err(HostControlError::InvalidPayload);
        }
    }
    let low = object.get("low_device_instance").and_then(Value::as_u64);
    let high = object.get("high_device_instance").and_then(Value::as_u64);
    match (low, high) {
        (None, None)
            if object.get("low_device_instance").is_none_or(Value::is_null)
                && object
                    .get("high_device_instance")
                    .is_none_or(Value::is_null) => {}
        (Some(low), Some(high)) if low <= high && high <= 4_194_302 => {}
        _ => return Err(HostControlError::InvalidPayload),
    }
    if object
        .get("response_window_ms")
        .and_then(Value::as_u64)
        .is_none_or(|v| !(100..=30_000).contains(&v))
    {
        return Err(HostControlError::InvalidPayload);
    }
    Ok(())
}

fn validate_bacnet_point_probe(
    device_instance: u64,
    timeout_ms: u64,
    object_type: Option<u64>,
    object_instance: Option<u64>,
) -> Result<(), HostControlError> {
    if device_instance > 4_194_303 || !(100..=30_000).contains(&timeout_ms) {
        return Err(HostControlError::InvalidPayload);
    }
    match (object_type, object_instance) {
        (None, None) => Ok(()),
        (Some(object_type), Some(object_instance))
            if object_type < 64 && object_instance <= 4_194_303 =>
        {
            Ok(())
        }
        _ => Err(HostControlError::InvalidPayload),
    }
}

/// Niagara Reject reason 9 is the one automatic RPM-to-ReadProperty fallback.
fn validate_bacnet_history_reference_time(value: &Value) -> Result<(), HostControlError> {
    let object = value.as_object().ok_or(HostControlError::InvalidPayload)?;
    let fields = [
        "year",
        "month",
        "day",
        "hour",
        "minute",
        "second",
        "hundredths",
    ];
    if object.len() != fields.len() || fields.iter().any(|field| !object.contains_key(*field)) {
        return Err(HostControlError::InvalidPayload);
    }
    let number = |field: &str| {
        object
            .get(field)
            .and_then(Value::as_u64)
            .ok_or(HostControlError::InvalidPayload)
    };
    let year = number("year")?;
    let month = number("month")?;
    let day = number("day")?;
    let hour = number("hour")?;
    let minute = number("minute")?;
    let second = number("second")?;
    let hundredths = number("hundredths")?;
    let leap_year =
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let maximum_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap_year => 29,
        2 => 28,
        _ => 0,
    };
    if !(1900..=2155).contains(&year)
        || day == 0
        || day > maximum_day
        || hour > 23
        || minute > 59
        || second > 59
        || hundredths > 99
    {
        return Err(HostControlError::InvalidPayload);
    }
    Ok(())
}

fn bacnet_rpm_unrecognized_service(result: &Value) -> bool {
    result
        .get("batch_error")
        .and_then(|error| error.get("code"))
        .and_then(Value::as_str)
        == Some("BACNET_REJECT")
        && result
            .get("batch_error")
            .and_then(|error| error.get("reject_reason"))
            .and_then(Value::as_u64)
            == Some(9)
}

fn run_niagara_rpm_with_reject9_fallback<F>(
    use_rpm: bool,
    mut poll: F,
) -> Result<Value, &'static str>
where
    F: FnMut(bool) -> Result<Value, &'static str>,
{
    let first = poll(use_rpm)?;
    if use_rpm && bacnet_rpm_unrecognized_service(&first) {
        poll(false)
    } else {
        Ok(first)
    }
}

// Keep the full scoped IPC contract explicit at this trust boundary: each
// identifier and expected response kind is independently validated below.
fn bacnet_worker_command_timeout(command_kind: &str, worker_payload: &Value) -> Duration {
    // Status is a read-only lookup in the Worker's in-memory COV transaction
    // table; it must not inherit the 17-second floor used by BACnet APDUs.
    if command_kind == "cov_subscription_status" {
        return Duration::from_millis(500);
    }
    const MINIMUM_COMMAND_TIMEOUT_MS: u64 = 17_000;
    const WORKER_TIMEOUT_GRACE_MS: u64 = 5_000;
    let worker_timeout_ms = worker_payload
        .get("timeout_ms")
        .or_else(|| worker_payload.get("response_window_ms"))
        .and_then(Value::as_u64)
        .unwrap_or(MINIMUM_COMMAND_TIMEOUT_MS.saturating_sub(WORKER_TIMEOUT_GRACE_MS));
    // Schedule discovery reads Object_List entries plus up to four properties
    // and Object_Name per Schedule. Detail pages read fixed properties plus
    // each Exception_Schedule element. Calendar pages read bounded array items.
    let read_count = match command_kind {
        "change_device_ids" => worker_payload
            .get("current_device_instances")
            .and_then(Value::as_array)
            .map(|instances| (instances.len() as u64).saturating_mul(3))
            .unwrap_or(1),
        "discover_schedules" => worker_payload
            .get("limit")
            .and_then(Value::as_u64)
            .map(|limit| limit.saturating_mul(6).saturating_add(2))
            .unwrap_or(1),
        "read_schedule_details" => worker_payload
            .get("exception_limit")
            .and_then(Value::as_u64)
            .map(|limit| limit.saturating_add(6))
            .unwrap_or(1),
        "read_calendar_details" => worker_payload
            .get("limit")
            .and_then(Value::as_u64)
            .map(|limit| limit.saturating_add(2))
            .unwrap_or(1),
        _ => 1,
    };
    Duration::from_millis(
        worker_timeout_ms
            .saturating_mul(read_count)
            .saturating_add(WORKER_TIMEOUT_GRACE_MS)
            .max(MINIMUM_COMMAND_TIMEOUT_MS),
    )
}

fn bacnet_learn_primary_value_property_id(object_type: u64) -> u64 {
    match object_type {
        8 => 112,
        9 => 36,
        10 => 42,
        15 => 17,
        16 => 92,
        18 => 125,
        20 | 25 | 27 => 141,
        29 => 208,
        _ => 85,
    }
}

fn bacnet_learn_property_record_matches(
    record: &Value,
    object: &Value,
    expected_property_id: u64,
) -> bool {
    let status = record.get("status").and_then(Value::as_str);
    let record_object = record.get("object");
    let object_identity_matches = record_object.is_some_and(|record_object| {
        record_object.get("object_type") == object.get("object_type")
            && record_object.get("object_instance") == object.get("object_instance")
    });
    object_identity_matches
        && record.get("property_id").and_then(Value::as_u64) == Some(expected_property_id)
        && matches!(status, Some("success" | "read_error"))
        && (status == Some("read_error") || record.get("typed_value").is_some_and(Value::is_object))
}

#[allow(clippy::too_many_arguments)]
#[derive(Clone, Debug)]
struct BacnetPriorityReadback {
    generation: u64,
    typed_value: Value,
    worker_id: String,
    sequence: u64,
    observed_at_ns: u64,
}

/// A Priority_Array proof is valid only when every read came from the exact
/// active Worker session generation. Equal artifact generations alone are not
/// sufficient to join observations across a Worker restart.
fn validate_bacnet_priority_readback_identity(
    readback: &BacnetPriorityReadback,
    expected_worker_id: &str,
    expected_runtime_generation: u64,
) -> Result<(), &'static str> {
    if expected_worker_id.trim().is_empty() || readback.worker_id != expected_worker_id {
        return Err("bacnet_priority_recovery_readback_worker_mismatch");
    }
    if expected_runtime_generation == 0 || readback.generation != expected_runtime_generation {
        return Err("bacnet_priority_worker_generation_changed");
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn read_bacnet_priority_slot(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    device_instance: u64,
    object_type: u64,
    object_instance: u64,
    array_index: u64,
    timeout_ms: u64,
) -> Result<BacnetPriorityReadback, &'static str> {
    let response = run_bacnet_point_worker_command(
        supervisor,
        table,
        installation_id,
        project_id,
        station_id,
        driver_instance_id,
        "read",
        "read_result",
        serde_json::json!({
            "device_instance": device_instance,
            "object_type": object_type,
            "object_instance": object_instance,
            "property_id": 87,
            "array_index": array_index,
            "timeout_ms": timeout_ms
        }),
        Some((object_type, object_instance)),
    )?;
    let generation = response
        .get("runtime_generation")
        .and_then(Value::as_u64)
        .filter(|generation| *generation > 0)
        .ok_or("bacnet_priority_read_generation_missing")?;
    let worker_id = response
        .get("worker_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or("bacnet_priority_read_worker_missing")?
        .to_owned();
    let result = response
        .get("result")
        .ok_or("bacnet_priority_read_result_missing")?;
    let typed_value = result
        .get("typed_value")
        .cloned()
        .ok_or("bacnet_priority_read_value_missing")?;
    let sequence = result
        .get("readback_sequence")
        .and_then(Value::as_u64)
        .filter(|sequence| *sequence > 0)
        .ok_or("bacnet_priority_read_sequence_missing")?;
    let observed_at_ns = result
        .get("readback_observed_at_ns")
        .and_then(Value::as_u64)
        .filter(|observed| *observed > 0)
        .ok_or("bacnet_priority_read_timestamp_missing")?;
    Ok(BacnetPriorityReadback {
        generation,
        typed_value,
        worker_id,
        sequence,
        observed_at_ns,
    })
}

// The transition carries independent Station, Worker and authorization context.
#[allow(clippy::too_many_arguments)]
fn reconcile_bacnet_priority_before_write(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    deps: &HostControlProvisioningDeps,
    request_id: &str,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    principal_id: &str,
    point_id: &str,
    device_instance: u64,
    object_type: u64,
    object_instance: u64,
    property_id: u64,
    timeout_ms: u64,
    transition: crate::bacnet_priority::PriorityTransition,
) -> Result<(), &'static str> {
    if transition.phase != crate::bacnet_priority::TransitionPhase::ReconciliationRequired
        || property_id != 85
    {
        return Err("bacnet_priority_transition_not_reconcilable");
    }
    let record = table
        .get(installation_id, project_id, station_id, driver_instance_id)
        .ok_or("driver_instance_not_registered")?;
    if record.state != HostInstanceState::Active {
        return Err("driver_instance_not_active");
    }
    let manifest = record
        .provisioned_manifest
        .as_ref()
        .ok_or("driver_instance_manifest_not_provisioned")?;
    let exact_binding_exists = manifest
        .point_ids
        .iter()
        .any(|candidate| candidate == point_id)
        && manifest.point_bindings.as_array().is_some_and(|bindings| {
            bindings.iter().any(|binding| {
                binding.get("point_id").and_then(Value::as_str) == Some(point_id)
                    && binding.get("device_instance").and_then(Value::as_u64)
                        == Some(device_instance)
                    && binding.get("object_type").and_then(Value::as_u64) == Some(object_type)
                    && binding.get("object_instance").and_then(Value::as_u64)
                        == Some(object_instance)
                    && binding.get("property_id").and_then(Value::as_u64) == Some(property_id)
                    && binding.get("array_index").is_none()
            })
        });
    if !exact_binding_exists {
        return Err("bacnet_write_target_does_not_match_station_point_binding");
    }
    let active = record
        .active_session
        .as_ref()
        .ok_or("driver_instance_active_session_missing")?;
    let worker_id = record.prepared.spec.id.clone();
    let worker_binding = supervisor
        .runtime_binding(&worker_id)
        .map_err(|_| "supervisor_runtime_binding_unavailable")?;
    if worker_binding.generation != active.runtime_generation
        || worker_binding.lifecycle_state != crate::WorkerLifecycleState::Ready
        || active.worker_id() != worker_id
        || active.station_id() != station_id
        || active.driver_instance_id() != driver_instance_id
        || active.artifact_id() != manifest.manifest_id
    {
        return Err("bacnet_write_worker_generation_mismatch");
    }
    let array_length = read_bacnet_priority_slot(
        supervisor,
        table,
        installation_id,
        project_id,
        station_id,
        driver_instance_id,
        device_instance,
        object_type,
        object_instance,
        0,
        timeout_ms,
    )?;
    validate_bacnet_priority_readback_identity(
        &array_length,
        active.worker_id(),
        worker_binding.generation,
    )?;
    let generation = array_length.generation;
    if array_length
        .typed_value
        .get("value_type")
        .and_then(Value::as_str)
        != Some("unsigned")
        || array_length
            .typed_value
            .get("value")
            .and_then(Value::as_u64)
            != Some(16)
    {
        return Err("bacnet_priority_array_length_invalid");
    }
    let requested_readback = read_bacnet_priority_slot(
        supervisor,
        table,
        installation_id,
        project_id,
        station_id,
        driver_instance_id,
        device_instance,
        object_type,
        object_instance,
        u64::from(transition.requested_priority),
        timeout_ms,
    )?;
    validate_bacnet_priority_readback_identity(
        &requested_readback,
        active.worker_id(),
        generation,
    )?;
    let mut observations = vec![crate::bacnet_priority::PrioritySlotObservation {
        priority: transition.requested_priority,
        typed_value: requested_readback.typed_value.clone(),
    }];
    if let Some(previous_priority) = transition
        .previous_priority
        .filter(|old| *old != transition.requested_priority)
    {
        let previous_readback = read_bacnet_priority_slot(
            supervisor,
            table,
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            device_instance,
            object_type,
            object_instance,
            u64::from(previous_priority),
            timeout_ms,
        )?;
        validate_bacnet_priority_readback_identity(
            &previous_readback,
            active.worker_id(),
            generation,
        )?;
        observations.push(crate::bacnet_priority::PrioritySlotObservation {
            priority: previous_priority,
            typed_value: previous_readback.typed_value,
        });
    }
    let release = deps
        .runtime_client
        .reconcile_bacnet_priority(point_id, observations)
        .map_err(|_| "station_runtime_bacnet_priority_reconcile_failed")?;

    // If no follow-up NULL write is needed, the independent Priority_Array
    // readback must itself prove the currently-owned slot is NULL before the
    // stale owner can be retired.
    if release.is_none() {
        let slot_is_null = requested_readback
            .typed_value
            .get("value_type")
            .and_then(Value::as_str)
            == Some("null")
            && requested_readback
                .typed_value
                .get("value")
                .is_some_and(Value::is_null);
        if !slot_is_null {
            return Err("bacnet_priority_recovery_owner_slot_not_null");
        }
        if requested_readback.worker_id != active.worker_id()
            || requested_readback.generation != generation
        {
            return Err("bacnet_priority_recovery_readback_worker_mismatch");
        }
        let authority_now_ns = deps
            .runtime_client
            .monotonic_now_ms()
            .map_err(|_| "station_runtime_clock_unavailable")?
            .saturating_mul(1_000_000);
        let authority = deps
            .runtime_client
            .command_authority_snapshot_for_principal(
                principal_id,
                point_id,
                "write",
                authority_now_ns,
            )
            .map_err(|_| "station_runtime_command_authority_unavailable")?;
        if let Some(owner) = authority.owner.as_ref().cloned() {
            validate_bacnet_owner_release_snapshot(
                &authority,
                principal_id,
                station_id,
                point_id,
                transition.requested_priority,
                record.prepared.artifact_generation,
                active.epoch,
                authority_now_ns,
            )?;
            let readback_command_id = format!(
                "priority-array-readback-{}-{}",
                requested_readback.worker_id, requested_readback.sequence,
            );
            let proof =
                crate::command_authority::BacnetOwnerReadbackProof::from_verified_worker_readback(
                    point_id.to_owned(),
                    owner.command_id.clone(),
                    readback_command_id.clone(),
                    requested_readback.worker_id.clone(),
                    record.prepared.artifact_generation,
                    active.epoch,
                    transition.requested_priority,
                    true,
                    requested_readback.sequence,
                    requested_readback.observed_at_ns,
                )
                .map_err(|_| "bacnet_priority_recovery_readback_proof_invalid")?;
            let expected_owner = owner.clone();
            let expected_proof = proof.clone();
            let audit = deps.audit_chain.clone();
            let audit_request_id = request_id.to_owned();
            let audit_actor_id = principal_id.to_owned();
            let audit_station_id = station_id.to_owned();
            let audit_point_id = point_id.to_owned();
            let audit_worker_id = requested_readback.worker_id.clone();
            let audit_sequence = requested_readback.sequence;
            let audit_observed_at_ns = requested_readback.observed_at_ns;
            deps.runtime_client.release_command_owner_after_readback(
                proof,
                Box::new(move |released, proof| {
                    if released != &expected_owner || proof != &expected_proof { return Err(()); }
                    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| ())?.as_secs();
                    let seed = format!(
                        "{audit_request_id}:priority_reconciliation_owner_release:{}:{audit_sequence}:{audit_actor_id}",
                        released.command_id
                    );
                    let digest = Sha256::digest(seed.as_bytes());
                    let event_id = format!(
                        "bacnet-owner-{}",
                        digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
                    );
                    audit.append(AuditEvent {
                        event_id,
                        occurred_at: format!("unix-seconds:{now}"),
                        actor_id: audit_actor_id,
                        action: "bacnet.point_owner.reconciliation_release".to_owned(),
                        resource_type: "bacnet_point_command_owner".to_owned(),
                        resource_id: released.command_id.clone(),
                        outcome: "reconciled_after_null_readback".to_owned(),
                        details: serde_json::json!({
                            "station_id": audit_station_id,
                            "point_id": audit_point_id,
                            "lease_id": released.lease_id,
                            "priority": released.priority,
                            "generation": released.generation,
                            "fencing_epoch": released.fencing_epoch,
                            "transition_token": transition.token,
                            "readback_command_id": readback_command_id,
                            "readback_sequence": audit_sequence,
                            "readback_observed_at_ns": audit_observed_at_ns,
                            "worker_id": audit_worker_id,
                            "slot_is_null": true,
                        }),
                    }).map(|_| ()).map_err(|_| ())
                }),
            ).map_err(|_| "bacnet_priority_recovery_owner_release_failed")?;
        }
    }
    if let Some(release) = release {
        if release.phase != crate::bacnet_priority::TransitionPhase::RelinquishPreviousSlot {
            return Err("station_runtime_bacnet_priority_reconcile_phase_invalid");
        }
        let previous_priority = release
            .previous_priority
            .ok_or("station_runtime_bacnet_previous_priority_missing")?;
        let seed = format!(
            "{request_id}:priority-recovery:{}:{previous_priority}",
            release.token
        );
        let digest = Sha256::digest(seed.as_bytes());
        let digest_hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let relinquish_request_id = format!("bacnet-recovery-{digest_hex}");
        if !matches!(
            run_bacnet_point_write_command_once(
                supervisor,
                table,
                deps,
                &relinquish_request_id,
                installation_id,
                project_id,
                station_id,
                driver_instance_id,
                principal_id,
                point_id,
                device_instance,
                object_type,
                object_instance,
                85,
                u64::from(u32::MAX),
                u64::from(previous_priority),
                serde_json::json!({"kind": "null", "value": null}),
                timeout_ms,
                false,
            ),
            Ok((_, None))
        ) {
            let _ = deps
                .runtime_client
                .mark_bacnet_priority_uncertain(release.token);
            return Err("bacnet_priority_previous_relinquish_recovery_failed");
        }
        // Reconciliation proved the new slot is active and the old slot
        // still needs NULL. Keep the owner bound to the new active slot.
        if deps
            .runtime_client
            .confirm_bacnet_priority_previous_relinquished(release.token)
            .is_err()
        {
            let _ = deps
                .runtime_client
                .mark_bacnet_priority_uncertain(release.token);
            return Err("station_runtime_bacnet_priority_recovery_confirmation_failed");
        }
    }
    Ok(())
}
// Keep the full command path explicit: each reference belongs to a separate authority boundary.
#[allow(clippy::too_many_arguments)]
fn run_bacnet_point_write_command(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    deps: &HostControlProvisioningDeps,
    request_id: &str,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    session_token: &str,
    point_id: &str,
    device_instance: u64,
    object_type: u64,
    object_instance: u64,
    property_id: u64,
    array_index: u64,
    priority: u64,
    value: Value,
    timeout_ms: u64,
) -> Result<Value, &'static str> {
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "operator_session_clock_unavailable")?
        .as_secs();
    let principal_id = deps
        .operator_identity_store
        .validate_session_read_only(session_token, now_unix)
        .map_err(|_| "operator_session_validation_failed")?
        .ok_or("operator_session_invalid_or_expired")?;
    run_bacnet_point_write_command_for_principal(
        supervisor,
        table,
        deps,
        request_id,
        installation_id,
        project_id,
        station_id,
        driver_instance_id,
        &principal_id,
        point_id,
        device_instance,
        object_type,
        object_instance,
        property_id,
        array_index,
        priority,
        value,
        timeout_ms,
    )
}

fn bacnet_lease_audit_callback(
    deps: &HostControlProvisioningDeps,
    request_id: String,
    actor_id: String,
    action: &'static str,
    station_id: String,
    point_id: String,
) -> Box<dyn FnOnce(&crate::command_authority::CommandLease) -> Result<(), ()> + Send> {
    let audit = deps.audit_chain.clone();
    Box::new(move |lease| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ())?
            .as_secs();
        let seed = format!("{request_id}:{action}:{}:{actor_id}", lease.lease_id);
        let digest = Sha256::digest(seed.as_bytes());
        let event_id = format!(
            "bacnet-lease-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let details = serde_json::json!({
            "station_id": station_id, "point_id": point_id, "lease_id": lease.lease_id,
            "expires_at_ns": lease.expires_at_ns, "generation": lease.generation,
            "fencing_epoch": lease.fencing_epoch, "operations": lease.operations,
            "allowed_bacnet_priorities": lease.allowed_bacnet_priorities,
            "point_scope": lease.point_scope,
        });
        audit
            .append(AuditEvent {
                event_id,
                occurred_at: format!("unix-seconds:{now}"),
                actor_id,
                action: action.to_owned(),
                resource_type: "bacnet_command_lease".to_owned(),
                resource_id: lease.lease_id.clone(),
                outcome: "authorized".to_owned(),
                details,
            })
            .map(|_| ())
            .map_err(|_| ())
    })
}

fn bacnet_lease_revoke_audit_callback(
    deps: &HostControlProvisioningDeps,
    request_id: String,
    actor_id: String,
    station_id: String,
    lease_id: String,
    point_id: String,
) -> Box<dyn FnOnce(&str) -> Result<(), ()> + Send> {
    let audit = deps.audit_chain.clone();
    Box::new(move |revoked_id| {
        if revoked_id != lease_id {
            return Err(());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ())?
            .as_secs();
        let seed = format!("{request_id}:bacnet_lease_revoke:{revoked_id}:{actor_id}");
        let digest = Sha256::digest(seed.as_bytes());
        let event_id = format!(
            "bacnet-lease-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        audit.append(AuditEvent {
            event_id, occurred_at: format!("unix-seconds:{now}"), actor_id,
            action: "bacnet.lease.revoke".to_owned(),
            resource_type: "bacnet_command_lease".to_owned(), resource_id: revoked_id.to_owned(),
            outcome: "authorized".to_owned(),
            details: serde_json::json!({"station_id":station_id,"point_id":point_id,"lease_id":revoked_id}),
        }).map(|_| ()).map_err(|_| ())
    })
}

fn run_bacnet_time_synchronize(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    deps: &HostControlProvisioningDeps,
    request_id: &str,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    session_token: &str,
    probe: Value,
) -> Result<Value, &'static str> {
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "operator_session_clock_unavailable")?
        .as_secs();
    let principal_id = deps
        .operator_identity_store
        .validate_session_read_only(session_token, now_unix)
        .map_err(|_| "operator_session_validation_failed")?
        .ok_or("operator_session_invalid_or_expired")?;
    let principal = deps
        .operator_identity_store
        .principal_for_user(&principal_id)
        .map_err(|_| "operator_identity_unavailable")?;
    principal
        .require(
            "bacnet.time_sync",
            Scope::Station,
            Some(installation_id),
            Some(project_id),
            Some(station_id),
        )
        .map_err(|_| "operator_bacnet_time_sync_scope_denied")?;

    let mode = probe
        .get("mode")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or("bacnet_time_sync_mode_missing")?;
    let scope = probe
        .get("scope")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or("bacnet_time_sync_scope_missing")?;
    let audit_event = |phase: &str, outcome: &str| -> Result<(), &'static str> {
        let seed = format!("{request_id}:bacnet-time-sync:{phase}:{principal_id}");
        let digest = Sha256::digest(seed.as_bytes());
        let event_id = format!(
            "bacnet-time-sync-{}",
            digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "audit_clock_unavailable")?
            .as_secs();
        deps.audit_chain
            .append(AuditEvent {
                event_id,
                occurred_at: format!("unix-seconds:{now}"),
                actor_id: principal_id.clone(),
                action: "bacnet.device.time_synchronize".to_owned(),
                resource_type: "bacnet_device_manager".to_owned(),
                resource_id: driver_instance_id.to_owned(),
                outcome: outcome.to_owned(),
                details: serde_json::json!({
                    "station_id": station_id,
                    "driver_instance_id": driver_instance_id,
                    "mode": mode,
                    "scope": scope,
                    "phase": phase,
                    "request_id": request_id,
                }),
            })
            .map(|_| ())
            .map_err(|_| "audit_append_failed")
    };

    audit_event("requested", "requested")?;
    let result = run_bacnet_point_worker_command(
        supervisor,
        table,
        installation_id,
        project_id,
        station_id,
        driver_instance_id,
        "time_synchronize",
        "time_synchronized",
        probe,
        None,
    );
    match result {
        Ok(value) => {
            audit_event("completed", "sent")?;
            Ok(value)
        }
        Err(error) => {
            audit_event("failed", error)?;
            Err(error)
        }
    }
}

fn run_bacnet_change_device_ids(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    deps: &HostControlProvisioningDeps,
    request_id: &str,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    session_token: &str,
    probe: Value,
) -> Result<Value, &'static str> {
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "operator_session_clock_unavailable")?
        .as_secs();
    let principal_id = deps
        .operator_identity_store
        .validate_session_read_only(session_token, now_unix)
        .map_err(|_| "operator_session_validation_failed")?
        .ok_or("operator_session_invalid_or_expired")?;
    let principal = deps
        .operator_identity_store
        .principal_for_user(&principal_id)
        .map_err(|_| "operator_identity_unavailable")?;
    principal
        .require(
            "bacnet.change_device_id",
            Scope::Station,
            Some(installation_id),
            Some(project_id),
            Some(station_id),
        )
        .map_err(|_| "operator_bacnet_change_device_id_scope_denied")?;

    let current = probe
        .get("current_device_instances")
        .cloned()
        .ok_or("bacnet_change_device_id_probe_invalid")?;
    let targets = probe
        .get("new_device_instances")
        .cloned()
        .ok_or("bacnet_change_device_id_probe_invalid")?;
    let audit_event = |phase: &str, outcome: &str| -> Result<(), &'static str> {
        let seed = format!("{request_id}:bacnet-change-device-id:{phase}:{principal_id}");
        let digest = Sha256::digest(seed.as_bytes());
        let event_id = format!(
            "bacnet-change-device-id-{}",
            digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "audit_clock_unavailable")?
            .as_secs();
        deps.audit_chain
            .append(AuditEvent {
                event_id,
                occurred_at: format!("unix-seconds:{now}"),
                actor_id: principal_id.clone(),
                action: "bacnet.device.change_id".to_owned(),
                resource_type: "bacnet_device_manager".to_owned(),
                resource_id: driver_instance_id.to_owned(),
                outcome: outcome.to_owned(),
                details: serde_json::json!({
                    "station_id": station_id,
                    "driver_instance_id": driver_instance_id,
                    "current_device_instances": current.clone(),
                    "new_device_instances": targets.clone(),
                    "phase": phase,
                    "request_id": request_id,
                }),
            })
            .map(|_| ())
            .map_err(|_| "audit_append_failed")
    };

    audit_event("requested", "requested")?;
    let result = run_bacnet_point_worker_command(
        supervisor,
        table,
        installation_id,
        project_id,
        station_id,
        driver_instance_id,
        "change_device_ids",
        "change_device_ids_result",
        probe,
        None,
    );
    match result {
        Ok(value) => {
            let outcome = if value
                .get("result")
                .and_then(|result| result.get("all_writes_acknowledged"))
                .and_then(Value::as_bool)
                == Some(true)
            {
                "completed"
            } else {
                "partial_reconciliation_required"
            };
            audit_event("completed", outcome)?;
            Ok(value)
        }
        Err(error) => {
            audit_event("failed", error)?;
            Err(error)
        }
    }
}

fn authenticate_bacnet_lease_operator(
    deps: &HostControlProvisioningDeps,
    session_token: &str,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
) -> Result<String, &'static str> {
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "operator_session_clock_unavailable")?
        .as_secs();
    let principal_id = deps
        .operator_identity_store
        .validate_session_read_only(session_token, now_unix)
        .map_err(|_| "operator_session_validation_failed")?
        .ok_or("operator_session_invalid_or_expired")?;
    let principal = deps
        .operator_identity_store
        .principal_for_user(&principal_id)
        .map_err(|_| "operator_identity_unavailable")?;
    principal
        .require_bacnet_lease_authority(installation_id, project_id, station_id)
        .map_err(|_| "operator_bacnet_lease_scope_denied")?;
    Ok(principal_id)
}

fn station_now_ns(deps: &HostControlProvisioningDeps) -> Result<u64, &'static str> {
    deps.runtime_client
        .monotonic_now_ms()
        .map_err(|_| "station_runtime_clock_unavailable")?
        .checked_mul(1_000_000)
        .filter(|value| *value > 0)
        .ok_or("station_runtime_clock_invalid")
}

fn run_grant_bacnet_command_lease(
    table: &HostInstanceTable,
    deps: &HostControlProvisioningDeps,
    request_id: &str,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    session_token: &str,
    point_ids: Vec<String>,
    allowed_priorities: Vec<u8>,
    duration_ms: u64,
) -> Result<Value, &'static str> {
    let principal_id = authenticate_bacnet_lease_operator(
        deps,
        session_token,
        installation_id,
        project_id,
        station_id,
    )?;
    let record = table
        .get(installation_id, project_id, station_id, driver_instance_id)
        .ok_or("driver_instance_not_registered")?;
    if record.state != HostInstanceState::Active {
        return Err("driver_instance_not_active");
    }
    let manifest = record
        .provisioned_manifest
        .as_ref()
        .ok_or("driver_instance_manifest_not_provisioned")?;
    if point_ids.is_empty()
        || point_ids
            .iter()
            .any(|id| !manifest.point_ids.iter().any(|candidate| candidate == id))
    {
        return Err("bacnet_lease_point_outside_station_artifact");
    }
    let now_ns = station_now_ns(deps)?;
    let first_point = point_ids
        .first()
        .cloned()
        .ok_or("bacnet_lease_point_scope_empty")?;
    let snapshot = deps
        .runtime_client
        .command_authority_snapshot_for_principal(&principal_id, &first_point, "write", now_ns)
        .map_err(|_| "station_command_authority_unavailable")?;
    if snapshot.lease.is_some() {
        return Err("bacnet_lease_already_active_for_point");
    }
    // A multi-point lease is one Station-fenced grant. Inspect every scoped
    // Point before issuing it; checking only the first Point could overlap an
    // existing lease on another Point in the requested scope.
    for point_id in point_ids.iter().skip(1) {
        let point_snapshot = deps
            .runtime_client
            .command_authority_snapshot_for_principal(&principal_id, point_id, "write", now_ns)
            .map_err(|_| "station_command_authority_unavailable")?;
        if point_snapshot.lease.is_some() {
            return Err("bacnet_lease_already_active_for_point");
        }
        if point_snapshot.generation != snapshot.generation
            || point_snapshot.fencing_epoch != snapshot.fencing_epoch
        {
            return Err("station_command_authority_fence_mismatch");
        }
    }
    let expires_at_ns = now_ns
        .checked_add(duration_ms.saturating_mul(1_000_000))
        .ok_or("bacnet_lease_expiry_overflow")?;
    let digest = Sha256::digest(request_id.as_bytes());
    let lease_id = format!(
        "bacnet-lease-{}",
        digest
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let lease = crate::command_authority::CommandLease {
        lease_id: lease_id.clone(),
        principal_id: principal_id.clone(),
        station_id: station_id.to_owned(),
        point_scope: point_ids.into_iter().collect(),
        // A write lease must also authorize relinquishing the exact
        // Priority_Array slot it owns. This does not grant a new write or
        // bypass owner/principal/slot checks in the relinquish path.
        operations: ["write".to_owned(), "relinquish".to_owned()]
            .into_iter()
            .collect(),
        allowed_bacnet_priorities: allowed_priorities.into_iter().collect(),
        expires_at_ns,
        generation: snapshot.generation,
        fencing_epoch: snapshot.fencing_epoch,
    };
    let audit = bacnet_lease_audit_callback(
        deps,
        request_id.to_owned(),
        principal_id,
        "bacnet.lease.grant",
        station_id.to_owned(),
        first_point,
    );
    deps.runtime_client
        .grant_command_lease(lease, now_ns, audit)
        .map_err(|_| "station_command_lease_grant_failed")?;
    Ok(
        serde_json::json!({"lease_id":lease_id,"station_id":station_id,"expires_at_ns":expires_at_ns,"generation":snapshot.generation,"fencing_epoch":snapshot.fencing_epoch}),
    )
}

fn run_renew_bacnet_command_lease(
    table: &HostInstanceTable,
    deps: &HostControlProvisioningDeps,
    request_id: &str,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    session_token: &str,
    lease_id: &str,
    point_id: &str,
    duration_ms: u64,
) -> Result<Value, &'static str> {
    let principal_id = authenticate_bacnet_lease_operator(
        deps,
        session_token,
        installation_id,
        project_id,
        station_id,
    )?;
    let record = table
        .get(installation_id, project_id, station_id, driver_instance_id)
        .ok_or("driver_instance_not_registered")?;
    if record.state != HostInstanceState::Active {
        return Err("driver_instance_not_active");
    }
    let manifest = record
        .provisioned_manifest
        .as_ref()
        .ok_or("driver_instance_manifest_not_provisioned")?;
    if !manifest
        .point_ids
        .iter()
        .any(|candidate| candidate == point_id)
    {
        return Err("bacnet_lease_point_outside_station_artifact");
    }
    let now_ns = station_now_ns(deps)?;
    let current = deps
        .runtime_client
        .station_admin_lease(lease_id, point_id)
        .map_err(|_| "station_command_authority_unavailable")?
        .ok_or("bacnet_lease_not_found_or_fenced")?;
    if current.lease_id != lease_id
        || current.station_id != station_id
        || current.principal_id != principal_id
        || !current.point_scope.contains(point_id)
    {
        return Err("bacnet_lease_not_found_or_fenced");
    }
    if current.expires_at_ns <= now_ns {
        return Err("bacnet_lease_expired_cannot_renew");
    }
    let expires_at_ns = now_ns
        .checked_add(duration_ms.saturating_mul(1_000_000))
        .filter(|expiry| *expiry > current.expires_at_ns)
        .ok_or("bacnet_lease_expiry_not_increasing")?;
    let audit = bacnet_lease_audit_callback(
        deps,
        request_id.to_owned(),
        principal_id,
        "bacnet.lease.renew",
        station_id.to_owned(),
        point_id.to_owned(),
    );
    deps.runtime_client
        .renew_command_lease(lease_id.to_owned(), expires_at_ns, now_ns, audit)
        .map_err(|_| "station_command_lease_renew_failed")?;
    Ok(serde_json::json!({"lease_id":lease_id,"expires_at_ns":expires_at_ns}))
}

fn run_revoke_bacnet_command_lease(
    deps: &HostControlProvisioningDeps,
    request_id: &str,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    session_token: &str,
    lease_id: &str,
    point_id: &str,
) -> Result<Value, &'static str> {
    let principal_id = authenticate_bacnet_lease_operator(
        deps,
        session_token,
        installation_id,
        project_id,
        station_id,
    )?;
    let current = deps
        .runtime_client
        .station_admin_lease(lease_id, point_id)
        .map_err(|_| "station_command_authority_unavailable")?
        .ok_or("bacnet_lease_not_found_or_fenced")?;
    if current.lease_id != lease_id
        || current.station_id != station_id
        || current.principal_id != principal_id
        || !current.point_scope.contains(point_id)
    {
        return Err("bacnet_lease_not_found_or_fenced");
    }
    // A lease cannot be released while its point still has a Station-owned
    // command. Otherwise the operator would lose the authority needed to
    // perform the required BACnet NULL relinquish and strand the priority slot.
    let now_ns = station_now_ns(deps)?;
    let authority = deps
        .runtime_client
        .command_authority_snapshot(lease_id, point_id, now_ns)
        .map_err(|_| "station_command_authority_unavailable")?;
    if authority.owner.is_some() {
        return Err("bacnet_lease_has_owned_priority_slot");
    }
    let audit = bacnet_lease_revoke_audit_callback(
        deps,
        request_id.to_owned(),
        principal_id,
        station_id.to_owned(),
        lease_id.to_owned(),
        point_id.to_owned(),
    );
    deps.runtime_client
        .revoke_command_lease(lease_id.to_owned(), audit)
        .map_err(|_| "station_command_lease_revoke_failed")?;
    Ok(serde_json::json!({"lease_id":lease_id,"revoked":true}))
}

/// Shared Host-owned BACnet write pipeline for an identity already authenticated
/// by a trusted Station-side peer resolver. The caller must additionally prove
/// that its server Worker ingress binding is still active before invoking this.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_bacnet_point_write_command_for_principal(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    deps: &HostControlProvisioningDeps,
    request_id: &str,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    principal_id: &str,
    point_id: &str,
    device_instance: u64,
    object_type: u64,
    object_instance: u64,
    property_id: u64,
    array_index: u64,
    priority: u64,
    value: Value,
    timeout_ms: u64,
) -> Result<Value, &'static str> {
    let principal = deps
        .operator_identity_store
        .principal_for_user(principal_id)
        .map_err(|_| "operator_identity_unavailable")?;
    principal
        .require(
            "point.write",
            Scope::Station,
            Some(installation_id),
            Some(project_id),
            Some(station_id),
        )
        .map_err(|_| "operator_point_write_scope_denied")?;

    if let Some(pending) = deps
        .runtime_client
        .pending_bacnet_priority_transition(point_id)
        .map_err(|_| "station_runtime_bacnet_priority_inspect_failed")?
    {
        if pending.phase != crate::bacnet_priority::TransitionPhase::ReconciliationRequired {
            return Err("bacnet_priority_transition_in_progress");
        }
        reconcile_bacnet_priority_before_write(
            supervisor,
            table,
            deps,
            request_id,
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            &principal_id,
            point_id,
            device_instance,
            object_type,
            object_instance,
            property_id,
            timeout_ms,
            pending,
        )?;
    }

    let (mut result, transition) = run_bacnet_point_write_command_once(
        supervisor,
        table,
        deps,
        request_id,
        installation_id,
        project_id,
        station_id,
        driver_instance_id,
        &principal_id,
        point_id,
        device_instance,
        object_type,
        object_instance,
        property_id,
        array_index,
        priority,
        value,
        timeout_ms,
        true,
    )?;

    let transition = transition.ok_or("station_runtime_bacnet_priority_transition_missing")?;
    // Revalidate the exact Host DriverInstance after the physical write and
    // before relinquish/owner release. A Worker replacement during the command
    // must not let an old command retire ownership in a newer epoch.
    let (write_generation, write_epoch, write_worker_id) = {
        let record = table
            .get(installation_id, project_id, station_id, driver_instance_id)
            .ok_or("driver_instance_not_registered")?;
        if record.state != HostInstanceState::Active {
            return Err("driver_instance_not_active");
        }
        let active = record
            .active_session
            .as_ref()
            .ok_or("driver_instance_active_session_missing")?;
        let binding = supervisor
            .runtime_binding(&record.prepared.spec.id)
            .map_err(|_| "supervisor_runtime_binding_unavailable")?;
        if binding.generation != active.runtime_generation
            || binding.lifecycle_state != crate::WorkerLifecycleState::Ready
        {
            return Err("bacnet_write_worker_generation_mismatch");
        }
        (
            record.prepared.artifact_generation,
            active.epoch,
            active.worker_id().to_owned(),
        )
    };
    if transition.phase == crate::bacnet_priority::TransitionPhase::RelinquishPreviousSlot {
        let previous_priority = transition
            .previous_priority
            .ok_or("station_runtime_bacnet_previous_priority_missing")?;
        let seed = format!("{request_id}:priority-relinquish:{previous_priority}");
        let digest = Sha256::digest(seed.as_bytes());
        let digest_hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let relinquish_request_id = format!("bacnet-relinquish-{digest_hex}");

        let relinquish_result = match run_bacnet_point_write_command_once(
            supervisor,
            table,
            deps,
            &relinquish_request_id,
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            &principal_id,
            point_id,
            device_instance,
            object_type,
            object_instance,
            property_id,
            array_index,
            u64::from(previous_priority),
            serde_json::json!({"kind": "null", "value": null}),
            timeout_ms,
            false,
        ) {
            Ok((relinquish_result, None)) => relinquish_result,
            _ => {
                let _ = deps
                    .runtime_client
                    .mark_bacnet_priority_uncertain(transition.token);
                return Err("bacnet_previous_priority_relinquish_failed");
            }
        };

        // This was a priority switch, not a user relinquish: the new slot
        // remains active and its owner must stay held. Only confirm that the
        // old slot is NULL; owner retirement is reserved for explicit
        // relinquish of the currently owned slot below.
        if deps
            .runtime_client
            .confirm_bacnet_priority_previous_relinquished(transition.token)
            .is_err()
        {
            let _ = deps
                .runtime_client
                .mark_bacnet_priority_uncertain(transition.token);
            return Err("station_runtime_bacnet_priority_relinquish_confirmation_failed");
        }
        if let Some(object) = result.as_object_mut() {
            object.insert(
                "relinquished_priority".to_owned(),
                Value::from(previous_priority),
            );
            object.insert("relinquish_result".to_owned(), relinquish_result);
        }
    } else if transition.phase != crate::bacnet_priority::TransitionPhase::Complete {
        let _ = deps
            .runtime_client
            .mark_bacnet_priority_uncertain(transition.token);
        return Err("station_runtime_bacnet_priority_transition_incomplete");
    } else if transition.operation == crate::bacnet_priority::PriorityOperation::Relinquish {
        release_confirmed_bacnet_point_owner(BacnetOwnerReleaseRequest {
            deps,
            request_id,
            principal_id: &principal_id,
            station_id,
            point_id,
            expected_priority: transition.requested_priority,
            generation: write_generation,
            fencing_epoch: write_epoch,
            expected_worker_id: write_worker_id.as_str(),
            readback_command_id: request_id,
            worker_result: &result,
        })?;
    }

    Ok(result)
}
#[allow(clippy::too_many_arguments)]
fn validate_bacnet_owner_release_snapshot(
    authority: &crate::command_authority::CommandAuthoritySnapshot,
    principal_id: &str,
    station_id: &str,
    point_id: &str,
    expected_priority: u8,
    generation: u64,
    fencing_epoch: u64,
    now_ns: u64,
) -> Result<(), &'static str> {
    let owner = authority
        .owner
        .as_ref()
        .ok_or("station_command_authority_owner_missing_after_relinquish")?;
    if let Some(lease) = authority.lease.as_ref() {
        if lease.principal_id != principal_id
            || lease.station_id != station_id
            || !lease.point_scope.contains(point_id)
            || !(lease.operations.contains("write") || lease.operations.contains("relinquish"))
            || lease.generation != generation
            || lease.fencing_epoch != fencing_epoch
            || lease.expires_at_ns <= now_ns
            || owner.lease_id != lease.lease_id
        {
            return Err("station_command_authority_release_lease_mismatch");
        }
    }
    if authority.generation != generation
        || authority.fencing_epoch != fencing_epoch
        || owner.point_id != point_id
        || owner.principal_id != principal_id
        || owner.command_priority != crate::command_admission::CommandPriority::Operator
        || owner.priority != expected_priority
        // The owner may be from an earlier Station fence. Only the current
        // authenticated NULL readback proof may retire that stale tombstone.
        || owner.generation > generation
        || owner.fencing_epoch > fencing_epoch
    {
        return Err("station_command_authority_owner_mismatch_after_relinquish");
    }
    Ok(())
}

/// Inputs required to retire a BACnet point owner after verified NULL readback.
struct BacnetOwnerReleaseRequest<'a> {
    deps: &'a HostControlProvisioningDeps,
    request_id: &'a str,
    principal_id: &'a str,
    station_id: &'a str,
    point_id: &'a str,
    expected_priority: u8,
    generation: u64,
    fencing_epoch: u64,
    expected_worker_id: &'a str,
    readback_command_id: &'a str,
    worker_result: &'a Value,
}

/// Retire the durable point owner only after the Station has confirmed that
/// the previous BACnet Priority_Array slot was relinquished and read back.
fn release_confirmed_bacnet_point_owner(
    request: BacnetOwnerReleaseRequest<'_>,
) -> Result<(), &'static str> {
    let BacnetOwnerReleaseRequest {
        deps,
        request_id,
        principal_id,
        station_id,
        point_id,
        expected_priority,
        generation,
        fencing_epoch,
        expected_worker_id,
        readback_command_id,
        worker_result,
    } = request;
    let now_ns = deps
        .runtime_client
        .monotonic_now_ms()
        .map_err(|_| "station_runtime_clock_unavailable")?
        .saturating_mul(1_000_000);
    let authority = deps
        .runtime_client
        .command_authority_snapshot_for_principal(principal_id, point_id, "write", now_ns)
        .map_err(|_| "station_command_authority_unavailable")?;
    validate_bacnet_owner_release_snapshot(
        &authority,
        principal_id,
        station_id,
        point_id,
        expected_priority,
        generation,
        fencing_epoch,
        now_ns,
    )?;
    let owner = authority
        .owner
        .ok_or("station_command_authority_owner_missing_after_relinquish")?;

    // The Worker response is already authenticated by Supervisor and validated
    // by run_bacnet_point_worker_write_command. Re-check the exact NULL slot and
    // correlate the readback to the relinquish request before creating proof.
    if worker_result.get("worker_id").and_then(Value::as_str) != Some(expected_worker_id) {
        return Err("bacnet_owner_readback_worker_mismatch");
    }
    let payload = worker_result
        .get("result")
        .ok_or("bacnet_owner_readback_payload_missing")?;
    if payload.get("command_id").and_then(Value::as_str) != Some(readback_command_id)
        || payload.get("acknowledged").and_then(Value::as_bool) != Some(true)
    {
        return Err("bacnet_owner_readback_command_mismatch");
    }
    let reservation_sequence = payload
        .get("reservation_sequence")
        .and_then(Value::as_u64)
        .filter(|sequence| *sequence > 0)
        .ok_or("bacnet_owner_readback_reservation_sequence_missing")?;
    let readback_sequence = payload
        .get("readback_sequence")
        .and_then(Value::as_u64)
        .filter(|sequence| *sequence > 0)
        .ok_or("bacnet_owner_readback_sequence_missing")?;
    // This timestamp belongs to the Worker monotonic clock. Do not compare
    // it with Host Instant: Windows and Unix monotonic epochs are not portable.
    let observed_at_ns = payload
        .get("readback_observed_at_ns")
        .and_then(Value::as_u64)
        .filter(|observed| *observed > 0)
        .ok_or("bacnet_owner_readback_timestamp_invalid")?;
    if reservation_sequence == 0
        || readback_sequence == 0
        || !bacnet_owner_readback_slot_is_null(payload, expected_priority)
    {
        return Err("bacnet_owner_readback_not_null_or_unmatched");
    }

    let proof = crate::command_authority::BacnetOwnerReadbackProof::from_verified_worker_readback(
        point_id.to_owned(),
        owner.command_id.clone(),
        readback_command_id.to_owned(),
        expected_worker_id.to_owned(),
        generation,
        fencing_epoch,
        expected_priority,
        true,
        readback_sequence,
        observed_at_ns,
    )
    .map_err(|_| "bacnet_owner_readback_proof_invalid")?;

    let expected_owner = owner.clone();
    let expected_proof = proof.clone();
    let audit = deps.audit_chain.clone();
    let request_id = request_id.to_owned();
    let actor_id = principal_id.to_owned();
    let station_id = station_id.to_owned();
    let point_id = point_id.to_owned();
    let audit_readback_command_id = readback_command_id.to_owned();
    let audit_worker_id = expected_worker_id.to_owned();
    deps.runtime_client
        .release_command_owner_after_readback(
            proof,
            Box::new(move |released, proof| {
                if released != &expected_owner || proof != &expected_proof {
                    return Err(());
                }
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| ())?
                    .as_secs();
                let seed = format!(
                    "{request_id}:bacnet_point_owner_release_after_relinquish:{}:{}:{actor_id}",
                    released.command_id, readback_sequence
                );
                let digest = Sha256::digest(seed.as_bytes());
                let event_id = format!(
                    "bacnet-owner-{}",
                    digest
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                );
                audit
                    .append(AuditEvent {
                        event_id,
                        occurred_at: format!("unix-seconds:{now}"),
                        actor_id,
                        action: "bacnet.point_owner.release_after_relinquish".to_owned(),
                        resource_type: "bacnet_point_command_owner".to_owned(),
                        resource_id: released.command_id.clone(),
                        outcome: "completed".to_owned(),
                        details: serde_json::json!({
                            "station_id": station_id,
                            "point_id": point_id,
                            "lease_id": released.lease_id,
                            "priority": released.priority,
                            "generation": released.generation,
                            "fencing_epoch": released.fencing_epoch,
                            "readback_command_id": audit_readback_command_id,
                            "readback_sequence": readback_sequence,
                            "readback_observed_at_ns": observed_at_ns,
                            "worker_id": audit_worker_id,
                            "slot_is_null": true,
                        }),
                    })
                    .map(|_| ())
                    .map_err(|_| ())
            }),
        )
        .map_err(|_| "station_command_authority_owner_readback_release_failed")
}

fn bacnet_owner_readback_slot_is_null(payload: &Value, expected_priority: u8) -> bool {
    payload.get("priority").and_then(Value::as_u64) == Some(u64::from(expected_priority))
        && payload.get("priority_slot").is_some_and(|slot| {
            slot.get("value_type").and_then(Value::as_str) == Some("null")
                && slot.get("value").is_some_and(Value::is_null)
        })
}

fn bacnet_priority_write_value(
    value: &BacnetWriteValue,
) -> Result<crate::bacnet_priority::BacnetPriorityWriteValue, &'static str> {
    let (kind, value) = match value {
        BacnetWriteValue::Boolean(value) => ("boolean", serde_json::Value::from(*value)),
        BacnetWriteValue::Signed(value) => ("signed", serde_json::Value::from(*value)),
        BacnetWriteValue::Unsigned(value) => ("unsigned", serde_json::Value::from(*value)),
        BacnetWriteValue::Real(value) if value.is_finite() => ("real", serde_json::json!(value)),
        BacnetWriteValue::Enumerated(value) => ("enumerated", serde_json::Value::from(*value)),
        BacnetWriteValue::Null => ("null", serde_json::Value::Null),
        BacnetWriteValue::Real(_) => return Err("bacnet_priority_real_value_invalid"),
    };
    Ok(crate::bacnet_priority::BacnetPriorityWriteValue {
        kind: kind.to_owned(),
        value,
    })
}
/// Revalidate the complete command contract against the latest Station
/// snapshot immediately before the C Worker write. The caller must first prove
/// that any current owner is the exact durable owner for this command.
#[allow(clippy::too_many_arguments)]
fn admit_final_bacnet_point_command(
    request: &CommandRequest,
    lease: &AccessLease,
    arbitration: &ArbitrationSnapshot,
    point: &crate::command_admission::PointContract,
    trusted_priority: CommandPriority,
    bacnet_priority: u64,
    now_ns: u64,
    is_relinquish: bool,
) -> Result<crate::command_admission::AdmittedCommand, crate::command_admission::AdmissionFailure> {
    let arbitration_without_verified_self_owner = ArbitrationSnapshot {
        active_generation: arbitration.active_generation,
        active_fencing_epoch: arbitration.active_fencing_epoch,
        owner: None,
    };
    if is_relinquish {
        admit_command(
            request,
            Some(lease),
            &arbitration_without_verified_self_owner,
            point,
            trusted_priority,
            now_ns,
        )
    } else {
        admit_bacnet_command(
            request,
            Some(lease),
            &arbitration_without_verified_self_owner,
            point,
            trusted_priority,
            bacnet_priority,
            now_ns,
        )
    }
}

// This low-level step deliberately receives each validated scope and transition explicitly.
#[allow(clippy::too_many_arguments)]
fn run_bacnet_point_write_command_once(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    deps: &HostControlProvisioningDeps,
    request_id: &str,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    principal_id: &str,
    point_id: &str,
    device_instance: u64,
    object_type: u64,
    object_instance: u64,
    property_id: u64,
    array_index: u64,
    priority: u64,
    value: Value,
    timeout_ms: u64,
    manage_priority: bool,
) -> Result<(Value, Option<crate::bacnet_priority::PriorityTransition>), &'static str> {
    let record = table
        .get(installation_id, project_id, station_id, driver_instance_id)
        .ok_or("driver_instance_not_registered")?;
    if record.state != HostInstanceState::Active {
        return Err("driver_instance_not_active");
    }
    let manifest = record
        .provisioned_manifest
        .as_ref()
        .ok_or("driver_instance_manifest_not_provisioned")?;
    if !manifest
        .point_ids
        .iter()
        .any(|candidate| candidate == point_id)
    {
        return Err("bacnet_write_point_not_in_station_artifact");
    }
    let exact_binding_exists = manifest.point_bindings.as_array().is_some_and(|bindings| {
        bindings.iter().any(|binding| {
            binding.get("point_id").and_then(Value::as_str) == Some(point_id)
                && binding.get("device_instance").and_then(Value::as_u64) == Some(device_instance)
                && binding.get("object_type").and_then(Value::as_u64) == Some(object_type)
                && binding.get("object_instance").and_then(Value::as_u64) == Some(object_instance)
                && binding.get("property_id").and_then(Value::as_u64) == Some(property_id)
                && binding.get("array_index").is_none()
        })
    });
    if !exact_binding_exists {
        return Err("bacnet_write_target_does_not_match_station_point_binding");
    }
    let active = record
        .active_session
        .as_ref()
        .ok_or("driver_instance_active_session_missing")?;
    let worker_id = record.prepared.spec.id.clone();
    let worker_binding = supervisor
        .runtime_binding(&worker_id)
        .map_err(|_| "supervisor_runtime_binding_unavailable")?;
    if worker_binding.generation != active.runtime_generation
        || worker_binding.lifecycle_state != crate::WorkerLifecycleState::Ready
    {
        return Err("bacnet_write_worker_generation_mismatch");
    }

    let kind = value
        .get("kind")
        .and_then(Value::as_str)
        .ok_or("bacnet_write_value_kind_missing")?;
    let raw_value = value.get("value").ok_or("bacnet_write_value_missing")?;
    let protocol_value = match kind {
        "null" if raw_value.is_null() => BacnetWriteValue::Null,
        "real" => {
            let value = raw_value
                .as_f64()
                .filter(|value| value.is_finite() && (*value as f32).is_finite())
                .ok_or("bacnet_write_real_invalid")?;
            BacnetWriteValue::Real(value)
        }
        "boolean" => {
            BacnetWriteValue::Boolean(raw_value.as_bool().ok_or("bacnet_write_boolean_invalid")?)
        }
        "signed" => {
            BacnetWriteValue::Signed(raw_value.as_i64().ok_or("bacnet_write_signed_invalid")?)
        }
        "unsigned" => {
            BacnetWriteValue::Unsigned(raw_value.as_u64().ok_or("bacnet_write_unsigned_invalid")?)
        }
        "enumerated" => BacnetWriteValue::Enumerated(
            u32::try_from(
                raw_value
                    .as_u64()
                    .ok_or("bacnet_write_enumerated_invalid")?,
            )
            .map_err(|_| "bacnet_write_enumerated_invalid")?,
        ),
        _ => return Err("bacnet_write_value_kind_unsupported"),
    };
    let expected_point_value_kind = match object_type {
        1 | 2 => "real",
        4 | 5 => "boolean",
        14 | 19 => "enumerated",
        _ => return Err("bacnet_write_object_type_unsupported"),
    };
    let requested_point_value_kind = match &protocol_value {
        BacnetWriteValue::Null => None,
        BacnetWriteValue::Real(_) => Some("real"),
        BacnetWriteValue::Boolean(_) => Some("boolean"),
        BacnetWriteValue::Enumerated(_) => Some("enumerated"),
        BacnetWriteValue::Signed(_) => Some("signed"),
        BacnetWriteValue::Unsigned(_) => Some("unsigned"),
    };
    if requested_point_value_kind.is_some_and(|kind| kind != expected_point_value_kind) {
        return Err("bacnet_write_value_type_does_not_match_present_value");
    }
    let admission_value = match &protocol_value {
        BacnetWriteValue::Null => CommandValue::Null,
        BacnetWriteValue::Real(value) => CommandValue::Number(*value),
        BacnetWriteValue::Boolean(value) => CommandValue::Boolean(*value),
        BacnetWriteValue::Signed(value) => CommandValue::Signed(*value),
        BacnetWriteValue::Unsigned(value) => CommandValue::Unsigned(*value),
        BacnetWriteValue::Enumerated(value) => CommandValue::Unsigned(u64::from(*value)),
    };

    let now_ms = deps
        .runtime_client
        .monotonic_now_ms()
        .map_err(|_| "station_runtime_clock_unavailable")?;
    let now_ns = now_ms.saturating_mul(1_000_000);
    let command_budget_ns = u64::try_from(
        bacnet_worker_command_timeout(
            "write_point",
            &serde_json::json!({"timeout_ms": timeout_ms}),
        )
        .as_nanos(),
    )
    .unwrap_or(u64::MAX);
    let deadline_monotonic_ns = now_ns
        .saturating_add(command_budget_ns)
        .saturating_add(5_000_000_000);
    // The production authority resolves current Station LEASE, ARB and VALID
    // evidence and persists the decision before Host Control can reserve or
    // dispatch the physical command. Worker provisioning approval is separate.
    let operation = if matches!(admission_value, CommandValue::Null) {
        "relinquish"
    } else {
        "write"
    };
    let admission_request = PointCommandAdmissionRequest {
        command_id: request_id.to_owned(),
        installation_id: installation_id.to_owned(),
        project_id: project_id.to_owned(),
        station_id: station_id.to_owned(),
        driver_instance_id: driver_instance_id.to_owned(),
        principal_id: principal_id.to_owned(),
        worker_id: worker_id.clone(),
        artifact_id: active.artifact_id.clone(),
        worker_session_id: active.session_id.clone(),
        generation: record.prepared.artifact_generation,
        fencing_epoch: active.epoch,
        point_id: point_id.to_owned(),
        device_instance,
        object_type,
        object_instance,
        property_id,
        bacnet_priority: priority,
        value: admission_value,
        deadline_ns: deadline_monotonic_ns,
        now_ns,
    };
    let admission = match station_backed_bacnet_point_command_admission(deps, &admission_request) {
        Ok(admission) => admission,
        Err(reason) => {
            audit_bacnet_point_admission_denied(deps, &admission_request, reason)?;
            return Err(reason);
        }
    };
    // Re-read the principal/point grant after obtaining the Station Point
    // snapshot. The WAL owner and lease must still match the first admission
    // evidence; a concurrent grant, revoke or owner transition invalidates it.
    let authority_before = deps
        .runtime_client
        .command_authority_snapshot_for_principal(principal_id, point_id, operation, now_ns)
        .map_err(|_| "station_command_authority_unavailable")?;
    let priority_slot = u8::try_from(priority).map_err(|_| "bacnet_write_priority_invalid")?;
    let is_relinquish = matches!(&protocol_value, BacnetWriteValue::Null);
    let previous_owner = authority_before.owner.clone();
    // The arbitration owner is the previous operator command owner. This
    // Host route only admits authenticated operator commands; the BACnet
    // Priority_Array slot remains a separate field in the durable owner WAL.
    match (&previous_owner, &admission.arbitration.owner) {
        (None, None) => {
            if is_relinquish {
                return Err("station_command_authority_relinquish_owner_missing");
            }
        }
        (Some(durable), Some(arbitrated))
            if durable.point_id == point_id
                && durable.command_id == arbitrated.command_id
                && durable.principal_id == arbitrated.principal_id
                && durable.command_priority == arbitrated.priority
                && ((durable.generation == record.prepared.artifact_generation
                    && durable.fencing_epoch == active.epoch)
                    || (is_relinquish
                        && durable.generation <= record.prepared.artifact_generation
                        && durable.fencing_epoch < active.epoch)) => {}
        _ => return Err("station_command_authority_arbitration_mismatch"),
    }
    let durable_owner = if is_relinquish {
        let existing = previous_owner
            .clone()
            .ok_or("station_command_authority_relinquish_owner_missing")?;
        if existing.principal_id != principal_id || existing.priority != priority_slot {
            return Err("station_command_authority_relinquish_owner_mismatch");
        }
        existing
    } else {
        crate::command_authority::PointCommandOwner {
            point_id: point_id.to_owned(),
            command_id: request_id.to_owned(),
            lease_id: admission.lease.lease_id.clone(),
            principal_id: principal_id.to_owned(),
            priority: priority_slot,
            command_priority: crate::command_admission::CommandPriority::Operator,
            generation: record.prepared.artifact_generation,
            fencing_epoch: active.epoch,
            operation: operation.to_owned(),
        }
    };
    let authority = deps
        .runtime_client
        .command_authority_snapshot_for_principal(principal_id, point_id, operation, now_ns)
        .map_err(|_| "station_command_authority_unavailable")?;
    let durable_lease = authority
        .lease
        .as_ref()
        .ok_or("station_command_lease_missing_or_expired")?;
    if authority.generation != record.prepared.artifact_generation
        || authority.fencing_epoch != active.epoch
        || durable_lease.lease_id != admission.lease.lease_id
        || durable_lease.principal_id != principal_id
        || durable_lease.station_id != station_id
        || durable_lease.generation != record.prepared.artifact_generation
        || durable_lease.fencing_epoch != active.epoch
        || durable_lease.expires_at_ns <= now_ns
        || !durable_lease.point_scope.contains(point_id)
        || !durable_lease.operations.contains(operation)
        || (operation == "write"
            && !durable_lease
                .allowed_bacnet_priorities
                .contains(&priority_slot))
    {
        return Err("station_command_authority_lease_mismatch");
    }
    // The second Station snapshot must still name the same previous owner
    // observed before admission; a concurrent command invalidates this attempt.
    if authority.owner != previous_owner {
        return Err("station_command_authority_owner_changed");
    }
    if admission.station_point.station_id != station_id
        || admission.station_point.point_id != point_id
        || admission.station_point.driver_id != driver_instance_id
        || admission.station_point.generation != record.prepared.artifact_generation
        || !admission.station_point.matches_bacnet_target(
            device_instance,
            object_type,
            object_instance,
            property_id,
            priority,
        )
    {
        return Err("bacnet_point_command_station_binding_mismatch");
    }
    // A relinquish is permitted only for the exact current owner's BACnet
    // slot; its admission snapshot omits the already-validated current owner
    // so the normal "higher priority preemption" rule does not reject release.
    let arbitration_for_admission = if is_relinquish {
        crate::command_admission::ArbitrationSnapshot {
            active_generation: admission.arbitration.active_generation,
            active_fencing_epoch: admission.arbitration.active_fencing_epoch,
            owner: None,
        }
    } else {
        admission.arbitration.clone()
    };
    let command_request = CommandRequest {
        command_id: request_id.to_owned(),
        principal_id: principal_id.to_owned(),
        station_id: station_id.to_owned(),
        point_id: point_id.to_owned(),
        operation: if is_relinquish {
            CommandOperation::Relinquish
        } else {
            CommandOperation::Write
        },
        generation: record.prepared.artifact_generation,
        fencing_epoch: active.epoch,
        value: admission_value,
        deadline_ns: deadline_monotonic_ns,
    };
    let admission_result = if is_relinquish {
        // Existing slot ownership is sufficient to request relinquish; current
        // new-write priority delegation is intentionally not required.
        admit_command(
            &command_request,
            Some(&admission.lease),
            &arbitration_for_admission,
            &admission.station_point.contract,
            admission.trusted_priority,
            now_ns,
        )
    } else {
        admit_bacnet_command(
            &command_request,
            Some(&admission.lease),
            &arbitration_for_admission,
            &admission.station_point.contract,
            admission.trusted_priority,
            priority,
            now_ns,
        )
    };
    let admitted = admission_result.map_err(|_| "bacnet_point_command_admission_denied")?;
    // AccessLease.lease_id is the operator authorization lease. The separate
    // Worker lease ID below is issued by Supervisor and cryptographically bound
    // into the authenticated Worker session; worker_session_id remains the
    // ephemeral process-session correlation used by admission/audit.
    if admitted.lease_id.trim().is_empty()
        || admitted.station_id != station_id
        || admitted.point_id != point_id
        || admitted.generation != record.prepared.artifact_generation
        || admitted.fencing_epoch != active.epoch
    {
        return Err("bacnet_point_command_admission_scope_mismatch");
    }
    let trusted_binding = TrustedCommandBinding {
        worker_id: active.worker_id().to_owned(),
        driver_instance_id: active.driver_instance_id().to_owned(),
        station_id: active.station_id().to_owned(),
        artifact_id: active.artifact_id().to_owned(),
        lease_id: active.lease_id().to_owned(),
        generation: record.prepared.artifact_generation,
        fencing_epoch: active.epoch,
    };
    let frame = CommandDispatchFrame {
        protocol_major: COMMAND_CHANNEL_MAJOR,
        protocol_minor: COMMAND_CHANNEL_MINOR,
        command_id: request_id.to_owned(),
        correlation_id: request_id.to_owned(),
        worker_id: active.worker_id().to_owned(),
        driver_instance_id: active.driver_instance_id().to_owned(),
        station_id: active.station_id().to_owned(),
        artifact_id: active.artifact_id().to_owned(),
        lease_id: active.lease_id().to_owned(),
        point_id: point_id.to_owned(),
        generation: record.prepared.artifact_generation,
        fencing_epoch: active.epoch,
        deadline_monotonic_ns,
        operation: ProtocolWrite::BacnetWriteProperty {
            device_instance: u32::try_from(device_instance)
                .map_err(|_| "bacnet_write_device_invalid")?,
            object_type: u16::try_from(object_type)
                .map_err(|_| "bacnet_write_object_type_invalid")?,
            object_instance: u32::try_from(object_instance)
                .map_err(|_| "bacnet_write_object_instance_invalid")?,
            property_id: u32::try_from(property_id).map_err(|_| "bacnet_write_property_invalid")?,
            array_index: None,
            priority: u8::try_from(priority).map_err(|_| "bacnet_write_priority_invalid")?,
            value: protocol_value.clone(),
        },
    };
    if property_id != 85 || array_index != u64::from(u32::MAX) {
        return Err("bacnet_write_property_not_supported");
    }
    let reservation_sequence = deps
        .runtime_client
        .reserve_command_before_dispatch(frame.clone(), trusted_binding.clone())
        .map_err(|_| "station_runtime_command_reservation_failed")?;
    // The admission snapshot above can become stale while ownership and the
    // Priority_Array transition are persisted. Revalidate live Station authority
    // immediately before crossing the Host -> Worker boundary. Failures flow
    // through worker_result so an in-flight priority transition becomes uncertain.

    // Roll back ownership only while this invocation's owner is still current.
    // If this invocation transferred ownership, restore the exact previous owner
    // with one atomic WAL transfer; never emulate rollback as release + acquire.
    let previous_owner_for_rollback = previous_owner.clone();
    let rollback_owner_before_dispatch = || -> Result<(), &'static str> {
        if is_relinquish {
            return Ok(());
        }
        let audit = deps.audit_chain.clone();
        let audit_request_id = request_id.to_owned();
        let audit_actor_id = principal_id.to_owned();
        let audit_station_id = station_id.to_owned();
        let audit_point_id = point_id.to_owned();
        if let Some(previous) = previous_owner_for_rollback.clone() {
            let expected_new = durable_owner.clone();
            let expected_previous = previous.clone();
            deps.runtime_client
                .transfer_command_owner(
                    expected_new.clone(),
                    previous,
                    now_ns,
                    Box::new(move |old, restored| {
                        if old != &expected_new || restored != &expected_previous {
                            return Err(());
                        }
                        let now = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_err(|_| ())?
                            .as_secs();
                        let seed = format!(
                            "{audit_request_id}:bacnet_point_owner_rollback:{}:{}:{audit_actor_id}",
                            old.command_id, restored.command_id
                        );
                        let digest = Sha256::digest(seed.as_bytes());
                        let event_id = format!(
                            "bacnet-owner-{}",
                            digest
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<String>()
                        );
                        audit
                            .append(AuditEvent {
                                event_id,
                                occurred_at: format!("unix-seconds:{now}"),
                                actor_id: audit_actor_id,
                                action: "bacnet.point_owner.rollback_before_dispatch".to_owned(),
                                resource_type: "bacnet_point_command_owner".to_owned(),
                                resource_id: restored.command_id.clone(),
                                outcome: "restored_previous_owner".to_owned(),
                                details: serde_json::json!({
                                    "station_id": audit_station_id,
                                    "point_id": audit_point_id,
                                    "rejected_command_id": old.command_id,
                                    "restored_command_id": restored.command_id,
                                    "generation": restored.generation,
                                    "fencing_epoch": restored.fencing_epoch,
                                }),
                            })
                            .map(|_| ())
                            .map_err(|_| ())
                    }),
                )
                .map_err(|_| "station_command_authority_owner_rollback_failed")
        } else {
            let expected_owner = durable_owner.clone();
            let proof = crate::command_authority::PreDispatchOwnerReleaseProof::from_host_pre_dispatch_abort(
                point_id.to_owned(),
                durable_owner.command_id.clone(),
                active.worker_id().to_owned(),
                record.prepared.artifact_generation,
                active.epoch,
                reservation_sequence,
            ).map_err(|_| "station_command_authority_predispatch_proof_invalid")?;
            let expected_proof = proof.clone();
            let audit_worker_id = active.worker_id().to_owned();
            let audit_reservation_sequence = reservation_sequence;
            deps.runtime_client.release_command_owner_before_dispatch(
                proof,
                Box::new(move |owner, proof| {
                    if owner != &expected_owner || proof != &expected_proof { return Err(()); }
                    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| ())?.as_secs();
                    let seed = format!("{audit_request_id}:bacnet_point_owner_pre_dispatch_release:{}:{audit_actor_id}", owner.command_id);
                    let digest = Sha256::digest(seed.as_bytes());
                    let event_id = format!("bacnet-owner-{}", digest.iter().map(|b| format!("{b:02x}")).collect::<String>());
                    audit.append(AuditEvent {
                        event_id,
                        occurred_at: format!("unix-seconds:{now}"),
                        actor_id: audit_actor_id,
                        action: "bacnet.point_owner.release_pre_dispatch".to_owned(),
                        resource_type: "bacnet_point_command_owner".to_owned(),
                        resource_id: owner.command_id.clone(),
                        outcome: "aborted_before_dispatch".to_owned(),
                        details: serde_json::json!({
                            "station_id": audit_station_id,
                            "point_id": audit_point_id,
                            "lease_id": owner.lease_id,
                            "priority": owner.priority,
                            "command_priority": format!("{:?}", owner.command_priority).to_ascii_lowercase(),
                            "generation": owner.generation,
                            "fencing_epoch": owner.fencing_epoch,
                            "worker_id": audit_worker_id,
                            "reservation_sequence": audit_reservation_sequence,
                        }),
                    }).map(|_| ()).map_err(|_| ())
                }),
            ).map_err(|_| "station_command_authority_owner_pre_dispatch_release_failed")
        }
    };

    if !is_relinquish {
        let audit = deps.audit_chain.clone();
        let audit_request_id = request_id.to_owned();
        let audit_actor_id = principal_id.to_owned();
        let audit_station_id = station_id.to_owned();
        let audit_point_id = point_id.to_owned();
        if let Some(previous) = authority.owner.clone() {
            let expected_previous = previous.clone();
            let expected_owner = durable_owner.clone();
            deps.runtime_client
                .transfer_command_owner(
                    previous,
                    durable_owner.clone(),
                    now_ns,
                    Box::new(move |old, new| {
                        if old != &expected_previous || new != &expected_owner {
                            return Err(());
                        }
                        let now = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_err(|_| ())?
                            .as_secs();
                        let seed = format!(
                            "{audit_request_id}:bacnet_point_owner_transfer:{}:{}:{audit_actor_id}",
                            old.command_id, new.command_id
                        );
                        let digest = Sha256::digest(seed.as_bytes());
                        let event_id = format!(
                            "bacnet-owner-{}",
                            digest
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<String>()
                        );
                        audit
                            .append(AuditEvent {
                                event_id,
                                occurred_at: format!("unix-seconds:{now}"),
                                actor_id: audit_actor_id,
                                action: "bacnet.point_owner.transfer".to_owned(),
                                resource_type: "bacnet_point_command_owner".to_owned(),
                                resource_id: new.command_id.clone(),
                                outcome: "authorized".to_owned(),
                                details: serde_json::json!({
                                    "station_id": audit_station_id,
                                    "point_id": audit_point_id,
                                    "previous_command_id": old.command_id,
                                    "previous_principal_id": old.principal_id,
                                    "lease_id": new.lease_id,
                                    "priority": new.priority,
                                    "generation": new.generation,
                                    "fencing_epoch": new.fencing_epoch,
                                }),
                            })
                            .map(|_| ())
                            .map_err(|_| ())
                    }),
                )
                .map_err(|_| "station_command_authority_owner_transfer_failed")?;
        } else {
            let audit_owner = durable_owner.clone();
            deps.runtime_client.acquire_command_owner(
                durable_owner.clone(),
                now_ns,
                Box::new(move |owner| {
                    if owner != &audit_owner { return Err(()); }
                    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| ())?.as_secs();
                    let seed = format!("{audit_request_id}:bacnet_point_owner_acquire:{}:{audit_actor_id}", owner.command_id);
                    let digest = Sha256::digest(seed.as_bytes());
                    let event_id = format!("bacnet-owner-{}", digest.iter().map(|b| format!("{b:02x}")).collect::<String>());
                    audit.append(AuditEvent {
                        event_id,
                        occurred_at: format!("unix-seconds:{now}"),
                        actor_id: audit_actor_id,
                        action: "bacnet.point_owner.acquire".to_owned(),
                        resource_type: "bacnet_point_command_owner".to_owned(),
                        resource_id: owner.command_id.clone(),
                        outcome: "authorized".to_owned(),
                        details: serde_json::json!({
                            "station_id": audit_station_id,
                            "point_id": audit_point_id,
                            "lease_id": owner.lease_id,
                            "priority": owner.priority,
                            "command_priority": format!("{:?}", owner.command_priority).to_ascii_lowercase(),
                            "generation": owner.generation,
                            "fencing_epoch": owner.fencing_epoch,
                        }),
                    }).map(|_| ()).map_err(|_| ())
                }),
            ).map_err(|_| "station_command_authority_owner_acquire_failed")?;
        }
    }
    let authority_after_acquire = match deps
        .runtime_client
        .command_authority_snapshot_for_principal(principal_id, point_id, operation, now_ns)
    {
        Ok(snapshot) => snapshot,
        Err(_) => {
            rollback_owner_before_dispatch()?;
            return Err("station_command_authority_unavailable");
        }
    };
    if authority_after_acquire.owner.as_ref() != Some(&durable_owner) {
        rollback_owner_before_dispatch()?;
        return Err("station_command_authority_owner_not_durable");
    }

    let priority_transition = if manage_priority {
        let priority_level = match u8::try_from(priority) {
            Ok(level) => level,
            Err(_) => {
                rollback_owner_before_dispatch()?;
                return Err("bacnet_write_priority_invalid");
            }
        };
        let begin = if matches!(&protocol_value, &BacnetWriteValue::Null) {
            deps.runtime_client.begin_bacnet_priority_relinquish(
                point_id,
                request_id,
                priority_level,
            )
        } else {
            let requested_value = match bacnet_priority_write_value(&protocol_value) {
                Ok(value) => value,
                Err(error) => {
                    rollback_owner_before_dispatch()?;
                    return Err(error);
                }
            };
            deps.runtime_client.begin_bacnet_priority_write(
                point_id,
                request_id,
                priority_level,
                requested_value,
            )
        };
        match begin {
            Ok(transition) => Some(transition),
            Err(_) => {
                // A failed begin may have durably written a transition before
                // returning an error. Release only when Station confirms that
                // no transition exists for this point; inspection failure or
                // any pending transition keeps the owner fail-closed.
                match deps
                    .runtime_client
                    .pending_bacnet_priority_transition(point_id)
                {
                    Ok(Some(pending)) if pending.command_id == request_id => {
                        let _ = deps
                            .runtime_client
                            .mark_bacnet_priority_uncertain(pending.token);
                    }
                    Ok(None) => rollback_owner_before_dispatch()?,
                    Ok(Some(_)) | Err(_) => {}
                }
                return Err(if matches!(&protocol_value, &BacnetWriteValue::Null) {
                    "station_runtime_bacnet_priority_relinquish_begin_failed"
                } else {
                    "station_runtime_bacnet_priority_begin_failed"
                });
            }
        }
    } else {
        None
    };

    let worker_result = (|| {
        let dispatch_now_ms = deps
            .runtime_client
            .monotonic_now_ms()
            .map_err(|_| "station_runtime_clock_unavailable")?;
        let dispatch_now_ns = dispatch_now_ms.saturating_mul(1_000_000);
        if dispatch_now_ns >= deadline_monotonic_ns {
            return Err("bacnet_write_command_deadline_expired");
        }

        let final_authority = deps
            .runtime_client
            .command_authority_snapshot_for_principal(
                principal_id,
                point_id,
                operation,
                dispatch_now_ns,
            )
            .map_err(|_| "station_command_authority_unavailable")?;
        let final_lease = final_authority
            .lease
            .as_ref()
            .ok_or("station_command_lease_missing_or_expired")?;
        if final_authority.generation != record.prepared.artifact_generation
            || final_authority.fencing_epoch != active.epoch
            || final_authority.owner.as_ref() != Some(&durable_owner)
            || final_lease.lease_id != admission.lease.lease_id
            || final_lease.principal_id != principal_id
            || final_lease.station_id != station_id
            || final_lease.generation != record.prepared.artifact_generation
            || final_lease.fencing_epoch != active.epoch
            || final_lease.expires_at_ns <= dispatch_now_ns
            || !final_lease.point_scope.contains(point_id)
            || !final_lease.operations.contains(operation)
            || (operation == "write"
                && !final_lease
                    .allowed_bacnet_priorities
                    .contains(&priority_slot))
        {
            return Err("station_command_authority_changed_before_dispatch");
        }

        let final_arbitration = deps
            .runtime_client
            .station_command_arbitration_snapshot(point_id, operation, dispatch_now_ns)
            .map_err(|_| "station_command_arbitration_unavailable")?;
        let arbitration_owner_matches = final_arbitration.owner.as_ref().is_some_and(|owner| {
            owner.command_id == durable_owner.command_id
                && owner.principal_id == durable_owner.principal_id
                && owner.priority == durable_owner.command_priority
        });
        if final_arbitration.active_generation != record.prepared.artifact_generation
            || final_arbitration.active_fencing_epoch != active.epoch
            || !arbitration_owner_matches
        {
            return Err("station_command_arbitration_changed_before_dispatch");
        }

        let final_point = deps
            .runtime_client
            .bacnet_point_command_snapshot(
                point_id,
                dispatch_now_ns,
                crate::station_runtime::BACNET_POINT_COMMAND_MAX_AGE_NS,
            )
            .map_err(|_| "station_runtime_bacnet_command_snapshot_unavailable")?
            .ok_or("station_runtime_bacnet_command_snapshot_missing")?;
        if final_point.station_id != station_id
            || final_point.point_id != point_id
            || final_point.driver_id != driver_instance_id
            || final_point.generation != record.prepared.artifact_generation
            || !final_point.matches_bacnet_target(
                device_instance,
                object_type,
                object_instance,
                property_id,
                priority,
            )
        {
            return Err("bacnet_write_station_binding_changed_before_dispatch");
        }

        // The durable owner was matched above to this exact command. Re-run
        // LEASE → ARB → VALID using the latest Station Point snapshot; the
        // helper removes only that verified self-owner from arbitration.
        admit_final_bacnet_point_command(
            &command_request,
            &admission.lease,
            &final_arbitration,
            &final_point.contract,
            admission.trusted_priority,
            priority,
            dispatch_now_ns,
            is_relinquish,
        )
        .map_err(|_| "bacnet_point_command_final_admission_denied")?;

        run_bacnet_point_worker_write_command(
            supervisor,
            &worker_id,
            &frame,
            &trusted_binding,
            reservation_sequence,
            dispatch_now_ns,
            serde_json::json!({
                "command_id": request_id,
                "reservation_sequence": reservation_sequence,
                "device_instance": device_instance,
                "object_type": object_type,
                "object_instance": object_instance,
                "property_id": property_id,
                "array_index": array_index,
                "priority": priority,
                "value": value,
                "timeout_ms": timeout_ms
            }),
            (object_type, object_instance),
        )
    })();

    let command_result = match (priority_transition, worker_result) {
        (Some(transition), Ok(result)) => {
            let confirmation =
                if transition.operation == crate::bacnet_priority::PriorityOperation::Relinquish {
                    deps.runtime_client
                        .confirm_bacnet_priority_previous_relinquished(transition.token)
                } else {
                    deps.runtime_client
                        .confirm_bacnet_priority_new_slot(transition.token)
                };
            match confirmation {
                Ok(confirmed) => Ok((result, Some(confirmed))),
                Err(_) => {
                    let _ = deps
                        .runtime_client
                        .mark_bacnet_priority_uncertain(transition.token);
                    Err("station_runtime_bacnet_priority_confirmation_failed")
                }
            }
        }
        (Some(transition), Err(error)) => {
            let _ = deps
                .runtime_client
                .mark_bacnet_priority_uncertain(transition.token);
            Err(error)
        }
        (None, Ok(result)) => Ok((result, None)),
        (None, Err(error)) => Err(error),
    };
    // Inspect the Station-confirmed transition, not the pre-dispatch
    // WriteNewSlot snapshot: confirm_new_slot may advance it to
    // A successful non-NULL WriteProperty leaves the BACnet Priority_Array
    // slot active. Keep Station ownership until a later authenticated NULL
    // readback proof explicitly retires that owner. Ambiguous results also retain it.
    command_result
}

fn bacnet_priority_slot_matches(
    kind: &str,
    requested: Option<&Value>,
    slot: Option<&Value>,
    object_type: Option<u64>,
) -> bool {
    let Some(slot) = slot else {
        return false;
    };
    let actual_kind = slot.get("value_type").and_then(Value::as_str);
    let actual_value = slot.get("value");
    if kind == "null" {
        return actual_kind == Some("null") && actual_value.is_some_and(Value::is_null);
    }
    // BACnet MultiStateOutput/MultiStateValue Present_Value and Priority_Array
    // are encoded as BACnetUnsigned on the wire. Niagara exposes the same
    // engineering value as an enumerated state; accept that exact typed alias
    // only for object types 14 and 19.
    let wire_kind_matches = actual_kind == Some(kind)
        || (kind == "enumerated"
            && matches!(object_type, Some(14 | 19))
            && actual_kind == Some("unsigned"));
    wire_kind_matches
        && requested
            .zip(actual_value)
            .is_some_and(|(requested, actual)| {
                bacnet_write_readback_matches(kind, requested, actual)
            })
}

fn bacnet_write_readback_matches(kind: &str, requested: &Value, readback: &Value) -> bool {
    match kind {
        "real" => {
            let Some(requested) = requested.as_f64() else {
                return false;
            };
            let Some(readback) = readback.as_f64() else {
                return false;
            };
            let requested_wire = requested as f32;
            let readback_wire = readback as f32;
            requested.is_finite()
                && readback.is_finite()
                && requested_wire.is_finite()
                && readback_wire.is_finite()
                && requested_wire.to_bits() == readback_wire.to_bits()
        }
        "boolean" => requested.as_bool().is_some() && requested == readback,
        "signed" => requested.as_i64().is_some() && requested.as_i64() == readback.as_i64(),
        "unsigned" | "enumerated" => {
            requested.as_u64().is_some() && requested.as_u64() == readback.as_u64()
        }
        _ => false,
    }
}

fn bacnet_read_result_matches(
    payload: &Value,
    device_instance: u64,
    object_type: u64,
    object_instance: u64,
    property_id: u64,
    array_index: u64,
) -> bool {
    payload.get("device_instance").and_then(Value::as_u64) == Some(device_instance)
        && payload.get("object_type").and_then(Value::as_u64) == Some(object_type)
        && payload.get("object_instance").and_then(Value::as_u64) == Some(object_instance)
        && payload.get("property_id").and_then(Value::as_u64) == Some(property_id)
        && payload.get("array_index").and_then(Value::as_u64) == Some(array_index)
        && payload
            .get("application_data_length")
            .and_then(Value::as_u64)
            .is_some_and(|length| (1..=65_535).contains(&length))
        && payload
            .get("readback_sequence")
            .and_then(Value::as_u64)
            .is_some_and(|sequence| sequence > 0)
        && payload
            .get("readback_observed_at_ns")
            .and_then(Value::as_u64)
            .is_some_and(|observed_at| observed_at > 0)
        && payload.get("typed_value").is_some_and(Value::is_object)
        && matches!(
            payload.get("telemetry_delivery").and_then(Value::as_str),
            Some("ingress_admitted" | "disabled" | "unmapped")
        )
}

#[allow(clippy::too_many_arguments)]
fn run_bacnet_point_worker_write_command(
    supervisor: &mut crate::WorkerSupervisor,
    worker_id: &str,
    frame: &CommandDispatchFrame,
    trusted_binding: &TrustedCommandBinding,
    reservation_sequence: u64,
    now_monotonic_ns: u64,
    worker_payload: Value,
    expected_object: (u64, u64),
) -> Result<Value, &'static str> {
    let binding = supervisor
        .runtime_binding(worker_id)
        .map_err(|_| "driver_instance_runtime_binding_unavailable")?;
    if binding.generation != frame.generation
        || binding.lifecycle_state != crate::WorkerLifecycleState::Ready
    {
        return Err("bacnet_write_worker_generation_mismatch");
    }
    let command_timeout = bacnet_worker_command_timeout("write_point", &worker_payload);
    let response_frame = supervisor
        .request_authorized_bacnet_write(
            worker_id,
            frame,
            trusted_binding,
            reservation_sequence,
            now_monotonic_ns,
            worker_payload.clone(),
            command_timeout,
        )
        .map_err(|_| "bacnet_point_worker_command_failed")?;
    let response = crate::ipc::IpcEnvelope::parse(&response_frame)
        .map_err(|_| "bacnet_point_worker_response_invalid")?;
    if response.kind != "write_result" {
        return Err("bacnet_point_worker_rejected");
    }
    let payload = response.payload;
    let command_id = worker_payload
        .get("command_id")
        .and_then(Value::as_str)
        .ok_or("bacnet_write_command_id_missing")?;
    let device_instance = worker_payload
        .get("device_instance")
        .and_then(Value::as_u64)
        .ok_or("bacnet_write_device_missing")?;
    let property_id = worker_payload
        .get("property_id")
        .and_then(Value::as_u64)
        .ok_or("bacnet_write_property_missing")?;
    let priority = worker_payload
        .get("priority")
        .and_then(Value::as_u64)
        .ok_or("bacnet_write_priority_missing")?;
    let value_kind = worker_payload
        .get("value")
        .and_then(|value| value.get("kind"))
        .and_then(Value::as_str)
        .ok_or("bacnet_write_value_kind_missing")?;
    let readback = payload.get("readback");
    let priority_slot = payload.get("priority_slot");
    let readback_sequence = payload.get("readback_sequence").and_then(Value::as_u64);
    let readback_observed_at_ns = payload
        .get("readback_observed_at_ns")
        .and_then(Value::as_u64);
    let requested_value = worker_payload
        .get("value")
        .and_then(|value| value.get("value"));
    let readback_valid = readback.is_some_and(|value| {
        let actual_kind = value.get("value_type").and_then(Value::as_str);
        let has_value = value.get("value").is_some();
        let expected_kind = match expected_object.0 {
            1 | 2 => actual_kind == Some("real"),
            4 | 5 => actual_kind == Some("boolean"),
            14 | 19 => matches!(actual_kind, Some("enumerated" | "unsigned")),
            _ => false,
        };
        has_value && expected_kind
    });
    // The commanded slot, not Present_Value, proves that this command owns
    // the requested priority. A higher-priority writer may determine PV.
    let priority_slot_matches = bacnet_priority_slot_matches(
        value_kind,
        requested_value,
        priority_slot,
        Some(expected_object.0),
    );
    if payload.get("command_id").and_then(Value::as_str) != Some(command_id)
        || payload.get("reservation_sequence").and_then(Value::as_u64) != Some(reservation_sequence)
        || readback_sequence.is_none_or(|sequence| sequence == 0)
        || readback_observed_at_ns.is_none_or(|observed| observed == 0)
        || payload.get("device_instance").and_then(Value::as_u64) != Some(device_instance)
        || payload.get("object_type").and_then(Value::as_u64) != Some(expected_object.0)
        || payload.get("object_instance").and_then(Value::as_u64) != Some(expected_object.1)
        || payload.get("property_id").and_then(Value::as_u64) != Some(property_id)
        || payload.get("priority").and_then(Value::as_u64) != Some(priority)
        || payload.get("acknowledged").and_then(Value::as_bool) != Some(true)
        || !readback_valid
        || !priority_slot_matches
        || !matches!(
            payload.get("telemetry_delivery").and_then(Value::as_str),
            Some("ingress_admitted" | "disabled" | "unmapped")
        )
    {
        return Err("bacnet_write_result_invalid");
    }
    Ok(serde_json::json!({
        "worker_id": worker_id,
        "runtime_generation": binding.generation,
        "result": payload
    }))
}

#[allow(clippy::too_many_arguments)]
fn run_bacnet_poll_batch(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    network_number: u16,
    device_instance: u32,
    items: &Value,
    use_rpm: bool,
    max_apdu: u32,
) -> Result<Value, &'static str> {
    run_bacnet_point_worker_command(
        supervisor,
        table,
        installation_id,
        project_id,
        station_id,
        driver_instance_id,
        "poll_batch",
        "poll_batch_result",
        serde_json::json!({
            "network_number": network_number,
            "device_instance": device_instance,
            "use_rpm": use_rpm,
            "max_apdu": max_apdu,
            "items": items.clone(),
            "timeout_ms": 10_000
        }),
        None,
    )
}

fn settle_bacnet_poll_split_children<K>(
    device_instance: u32,
    children: Vec<(K, Vec<String>, Result<Value, &'static str>)>,
    mut requeue: impl FnMut(K) -> Result<(), ()>,
) -> Result<Value, &'static str> {
    let mut rows = Vec::new();
    let mut used_rpm = false;
    let mut partial_requeued_count = 0usize;
    let mut partial_rejected_count = 0usize;
    let mut partial_failures = Vec::new();
    let mut partial_failed_point_ids = Vec::new();

    for (child, failed_point_ids, child_result) in children {
        match child_result {
            Ok(batch) => {
                if let Some(items) = batch.get("items").and_then(Value::as_array) {
                    rows.extend(items.iter().cloned());
                }
                used_rpm |= batch
                    .get("used_rpm")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                partial_requeued_count = partial_requeued_count
                    .checked_add(
                        batch
                            .get("partial_requeued_count")
                            .and_then(Value::as_u64)
                            .and_then(|value| usize::try_from(value).ok())
                            .unwrap_or(0),
                    )
                    .ok_or("bacnet_poll_partial_count_overflow")?;
                partial_rejected_count = partial_rejected_count
                    .checked_add(
                        batch
                            .get("partial_rejected_count")
                            .and_then(Value::as_u64)
                            .and_then(|value| usize::try_from(value).ok())
                            .unwrap_or(0),
                    )
                    .ok_or("bacnet_poll_partial_count_overflow")?;
                if let Some(failures) = batch.get("partial_failures").and_then(Value::as_array) {
                    partial_failures.extend(failures.iter().cloned());
                }
                if let Some(failed_ids) = batch
                    .get("partial_failed_point_ids")
                    .and_then(Value::as_array)
                {
                    partial_failed_point_ids.extend(
                        failed_ids
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned),
                    );
                }
            }
            Err(reason) => {
                partial_failed_point_ids.extend(failed_point_ids.iter().cloned());
                let retryable =
                    crate::host_control_runtime::bacnet_poll_dispatch_error_is_retryable(reason);
                partial_failures.push(serde_json::json!({
                    "reason": reason,
                    "point_ids": failed_point_ids,
                    "outcome": if retryable { "requeued" } else { "rejected" }
                }));
                if reason == "bacnet_poll_requeue_failed" {
                    return Err(reason);
                }
                if retryable {
                    requeue(child).map_err(|_| "bacnet_poll_requeue_failed")?;
                    partial_requeued_count = partial_requeued_count
                        .checked_add(1)
                        .ok_or("bacnet_poll_partial_count_overflow")?;
                } else {
                    partial_rejected_count = partial_rejected_count
                        .checked_add(1)
                        .ok_or("bacnet_poll_partial_count_overflow")?;
                }
            }
        }
    }

    Ok(serde_json::json!({
        "partial_result": true,
        "device_instance": device_instance,
        "item_count": rows.len(),
        "used_rpm": used_rpm,
        "items": rows,
        "partial_requeued_count": partial_requeued_count,
        "partial_rejected_count": partial_rejected_count,
        "partial_failures": partial_failures,
        "partial_failed_point_ids": partial_failed_point_ids
    }))
}

#[allow(clippy::too_many_arguments)]
/// Dispatch one Station-owned Niagara PollList through the exact active
/// DriverInstance and signed Point bindings. The queue carries Point identity
/// only; BACnet object/property addressing is reconstructed from the Artifact.
pub(crate) fn dispatch_bacnet_poll_list(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    runtime: &dyn StationRuntimeControlClient,
    list: &NiagaraPollList,
) -> Result<Value, &'static str> {
    if list.device_instance > 4_194_302
        || list.entries.is_empty()
        || list.entries.len() > 128
        || list.entries.iter().any(|entry| {
            entry.device_instance != list.device_instance
                || entry.network_number != list.network_number
                || entry.point_id.trim().is_empty()
        })
    {
        return Err("bacnet_poll_list_invalid");
    }
    let point_ids = list
        .entries
        .iter()
        .map(|entry| entry.point_id.clone())
        .collect::<Vec<_>>();
    // A PollList is a set of distinct Station Points. Reject duplicates before
    // resolving Artifact bindings or issuing network I/O; otherwise one Point
    // could be read twice and make the response cease to be a bijection.
    let unique_point_ids = point_ids.iter().collect::<std::collections::BTreeSet<_>>();
    if unique_point_ids.len() != point_ids.len() {
        return Err("bacnet_poll_list_duplicate_point");
    }
    let Some((installation_id, project_id, station_id, driver_instance_id, driver_id, items)) =
        table.resolve_bacnet_poll_target(
            list.network_number,
            u64::from(list.device_instance),
            &point_ids,
        )?
    else {
        return Err("bacnet_poll_target_not_active");
    };
    if discovery_observation_protocol_for_driver(&driver_id) != Some("bacnet") {
        return Err("bacnet_poll_driver_protocol_mismatch");
    }
    let worker_id = table
        .get(
            &installation_id,
            &project_id,
            &station_id,
            &driver_instance_id,
        )
        .map(|record| record.prepared.spec.id.clone())
        .filter(|worker_id| !worker_id.trim().is_empty())
        .ok_or("bacnet_poll_target_not_active")?;
    let items = Value::Array(items);
    // The device capability is Station-owned and survives Worker replacement.
    // The C stack still owns the live I-Am source/APDU negotiation; 1476 here
    // is only the bounded initial ceiling used by the Station capability record.
    let capability =
        runtime.bacnet_rpm_capability(list.network_number, list.device_instance, 1_476)?;
    let first = run_bacnet_poll_batch(
        supervisor,
        table,
        &installation_id,
        &project_id,
        &station_id,
        &driver_instance_id,
        list.network_number,
        list.device_instance,
        &items,
        capability.enabled,
        capability.max_apdu,
    )?;
    let remote_max_apdu = first
        .get("remote_max_apdu")
        .or_else(|| {
            first
                .get("batch_error")
                .and_then(|error| error.get("remote_max_apdu"))
        })
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok());
    if let Some(remote_max_apdu) = remote_max_apdu {
        runtime.update_bacnet_rpm_remote_max_apdu(
            list.network_number,
            list.device_instance,
            remote_max_apdu,
        )?;
    }
    let result = if capability.enabled && bacnet_rpm_unrecognized_service(&first) {
        runtime.record_bacnet_rpm_reject(
            list.network_number,
            list.device_instance,
            NiagaraRpmReject::UnrecognizedService,
        )?;
        run_bacnet_poll_batch(
            supervisor,
            table,
            &installation_id,
            &project_id,
            &station_id,
            &driver_instance_id,
            list.network_number,
            list.device_instance,
            &items,
            false,
            capability.max_apdu,
        )?
    } else if capability.enabled
        && first
            .get("batch_error")
            .and_then(Value::as_object)
            .is_some_and(|error| {
                error.get("code").and_then(Value::as_str) == Some("BACNET_REJECT")
                    && error.get("reject_reason").and_then(Value::as_u64) == Some(1)
            })
    {
        // Niagara BBacnetPoll starts splitting after the first failed batch.
        // Keep the downgrade per Device in Station and retry smaller lists;
        // never discard the original scheduler obligation on a partial failure.
        let recovery = runtime.record_bacnet_rpm_reject(
            list.network_number,
            list.device_instance,
            NiagaraRpmReject::BufferOverflow,
        )?;
        if recovery == NiagaraRpmRecovery::UseReadPropertyFallback {
            run_bacnet_poll_batch(
                supervisor,
                table,
                &installation_id,
                &project_id,
                &station_id,
                &driver_instance_id,
                list.network_number,
                list.device_instance,
                &items,
                false,
                capability.max_apdu,
            )?
        } else if let Some((left, right)) = niagara_split_failed_poll_list(list, 1, 0) {
            // Settle both halves independently. If one half succeeds and the
            // other fails transiently, requeue only the failed half; returning
            // an error for the parent would poll the successful half twice.
            let left_result = dispatch_bacnet_poll_list(supervisor, table, runtime, &left);
            let right_result = dispatch_bacnet_poll_list(supervisor, table, runtime, &right);
            let left_point_ids = left
                .entries
                .iter()
                .map(|entry| entry.point_id.clone())
                .collect();
            let right_point_ids = right
                .entries
                .iter()
                .map(|entry| entry.point_id.clone())
                .collect();
            settle_bacnet_poll_split_children(
                list.device_instance,
                vec![
                    (left, left_point_ids, left_result),
                    (right, right_point_ids, right_result),
                ],
                |child| runtime.requeue_bacnet_poll_list(child).map_err(|_| ()),
            )?
        } else {
            // A one-item PollList cannot be split any further. Niagara's
            // adaptive path must finish that item with individual ReadProperty
            // instead of requeueing the same impossible RPM request forever.
            run_bacnet_poll_batch(
                supervisor,
                table,
                &installation_id,
                &project_id,
                &station_id,
                &driver_instance_id,
                list.network_number,
                list.device_instance,
                &items,
                false,
                capability.max_apdu,
            )?
        }
    } else {
        first
    };

    // Child PollLists have already applied quality transitions for their own
    // successful rows. Do not reinterpret a partial parent as a malformed full
    // Worker batch: its failed siblings are already independently requeued or
    // rejected, and requeuing this parent would duplicate successful reads.
    if bacnet_poll_partial_result_is_valid(&result, &point_ids) {
        return Ok(result);
    }

    // A BACnet property/read/decode failure is a point-level state transition,
    // not a reason to forceRead the whole PollList. Station checks Worker lane
    // ownership and journals CommLost while preserving the last good value.
    let (comm_lost_points, uncertain_points, bad_points) =
        bacnet_poll_failed_point_ids(&result, &point_ids)?;
    if !comm_lost_points.is_empty() {
        runtime
            .mark_bacnet_poll_points_quality(&worker_id, comm_lost_points, PointQuality::CommLost)
            .map_err(|_| "bacnet_poll_quality_transition_failed")?;
    }
    if !uncertain_points.is_empty() {
        runtime
            .mark_bacnet_poll_points_quality(&worker_id, uncertain_points, PointQuality::Uncertain)
            .map_err(|_| "bacnet_poll_quality_transition_failed")?;
    }
    if !bad_points.is_empty() {
        runtime
            .mark_bacnet_poll_points_quality(&worker_id, bad_points, PointQuality::Bad)
            .map_err(|_| "bacnet_poll_quality_transition_failed")?;
    }

    // Preserve transport/protocol batch failures for the retry path, but do
    // not turn a telemetry mapping/configuration failure into a DIBS loop.
    // The normal Niagara bucket revisits those points on its next scheduled cycle.
    if let Some(reason) = bacnet_poll_batch_failure(&result, list.entries.len()) {
        return Err(reason);
    }
    Ok(result)
}

/// Drain one bounded Station DIBS turn and dispatch its Niagara PollLists.
/// This is deliberately separate from IPC request dispatch: the Host owner loop
/// calls it on its normal scheduler turn, never from a browser/API request.
/// Failed transient work is returned to the Station queue; malformed or
/// cross-protocol work is rejected rather than being retried forever.
pub(crate) fn dispatch_due_bacnet_poll_lists(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    runtime: &dyn StationRuntimeControlClient,
    max_items: usize,
) -> Result<Value, &'static str> {
    if max_items == 0 || max_items > 64 {
        return Err("bacnet_poll_drain_limit_invalid");
    }
    let due = runtime
        .take_due_bacnet_poll_lists(max_items)
        .map_err(|_| "bacnet_poll_drain_failed")?;
    let mut dispatched = 0usize;
    let mut requeued = 0usize;
    let mut rejected = 0usize;
    let mut partial_requeued = 0usize;
    let mut partial_rejected = 0usize;
    let mut timing_failed = false;
    let mut requeue_failed = false;
    let mut failures = Vec::new();

    for (frequency, list) in due {
        let started = std::time::Instant::now();
        let result = dispatch_bacnet_poll_list(supervisor, table, runtime, &list);
        let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

        // Timing is advisory telemetry. A failed timing journal must never
        // discard a PollList already removed from the Station outbox.
        if let Some(frequency) = frequency {
            if runtime
                .record_bacnet_poll_duration(frequency, duration_ms)
                .is_err()
            {
                timing_failed = true;
            }
        }

        match result {
            Ok(batch) => {
                dispatched += 1;
                partial_requeued += batch
                    .get("partial_requeued_count")
                    .and_then(Value::as_u64)
                    .and_then(|value| usize::try_from(value).ok())
                    .unwrap_or(0);
                partial_rejected += batch
                    .get("partial_rejected_count")
                    .and_then(Value::as_u64)
                    .and_then(|value| usize::try_from(value).ok())
                    .unwrap_or(0);
                if let Some(partial_failures) =
                    batch.get("partial_failures").and_then(Value::as_array)
                {
                    failures.extend(partial_failures.iter().cloned());
                }
            }
            Err(reason) => {
                if reason == "bacnet_poll_requeue_failed" {
                    requeue_failed = true;
                }
                let permanent =
                    !crate::host_control_runtime::bacnet_poll_dispatch_error_is_retryable(reason);
                if permanent {
                    rejected += 1;
                } else if runtime.requeue_bacnet_poll_list(list).is_err() {
                    // Continue settling the remainder of this already-drained
                    // batch. The Host owner will fail closed after this turn.
                    requeue_failed = true;
                } else {
                    requeued += 1;
                }
                failures.push(serde_json::json!({ "reason": reason }));
            }
        }
    }

    // Poll execution and requeue outcomes are authoritative. Timing is
    // adaptive-scheduler telemetry only: report its failure without turning
    // already completed dispatches into a failed drain (which could cause a
    // caller to retry work that has already reached the Worker).
    if requeue_failed {
        return Err("bacnet_poll_requeue_failed");
    }
    Ok(serde_json::json!({
        "due_count": dispatched + requeued + rejected,
        "dispatched_count": dispatched,
        "requeued_count": requeued,
        "rejected_count": rejected,
        "partial_requeued_count": partial_requeued,
        "partial_rejected_count": partial_rejected,
        "timing_record_failed": timing_failed,
        "failures": failures
    }))
}

fn bacnet_poll_failed_point_ids(
    result: &Value,
    expected_point_ids: &[String],
) -> Result<(Vec<String>, Vec<String>, Vec<String>), &'static str> {
    if result.get("batch_error").is_some() {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }
    let rows = result
        .get("items")
        .and_then(Value::as_array)
        .ok_or("bacnet_poll_worker_batch_failed")?;
    if rows.len() != expected_point_ids.len() {
        return Err("bacnet_poll_worker_batch_failed");
    }

    // Treat the Worker response as a bijection over the Station-owned
    // PollList. A matching row count alone is insufficient: duplicate or
    // substituted Point IDs could otherwise leave a different Point stale.
    let expected = expected_point_ids
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    if expected.len() != expected_point_ids.len() {
        return Err("bacnet_poll_worker_batch_failed");
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut comm_lost = Vec::new();
    let mut uncertain = Vec::new();
    let mut bad = Vec::new();
    for row in rows {
        let point_id = row
            .get("point_id")
            .and_then(Value::as_str)
            .filter(|id| expected.contains(*id))
            .ok_or("bacnet_poll_worker_batch_failed")?;
        if !seen.insert(point_id) {
            return Err("bacnet_poll_worker_batch_failed");
        }
        let status = row
            .get("status")
            .and_then(Value::as_str)
            .ok_or("bacnet_poll_worker_batch_failed")?;
        match status {
            // No usable BACnet response: Niagara communication fault.
            "read_error" => comm_lost.push(point_id.to_owned()),
            // The value arrived, but either standard Status_Flags or the
            // authenticated Station telemetry delivery could not be established.
            // Keep the last value while removing GOOD quality until a later poll.
            "status_flags_error" | "telemetry_error" => uncertain.push(point_id.to_owned()),
            // A protocol property/decode failure or a missing signed Point binding
            // is an engineering/configuration fault, not a successful acquisition.
            "property_error" | "decode_error" => bad.push(point_id.to_owned()),
            "success"
                if row.get("telemetry_delivery").and_then(Value::as_str)
                    != Some("ingress_admitted") =>
            {
                bad.push(point_id.to_owned())
            }
            _ => {}
        }
    }
    if seen.len() != expected.len() {
        return Err("bacnet_poll_worker_batch_failed");
    }
    Ok((comm_lost, uncertain, bad))
}

fn bacnet_poll_partial_result_is_valid(result: &Value, expected_point_ids: &[String]) -> bool {
    if result.get("partial_result").and_then(Value::as_bool) != Some(true) {
        return false;
    }
    let Some(rows) = result.get("items").and_then(Value::as_array) else {
        return false;
    };
    let Some(failures) = result.get("partial_failures").and_then(Value::as_array) else {
        return false;
    };
    let requeued = result
        .get("partial_requeued_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let rejected = result
        .get("partial_rejected_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let Some(failure_count) = requeued.checked_add(rejected) else {
        return false;
    };
    if failure_count == 0
        || failures.len() as u64 != failure_count
        || result.get("item_count").and_then(Value::as_u64) != Some(rows.len() as u64)
        || rows.len() >= expected_point_ids.len()
    {
        return false;
    }

    let expected = expected_point_ids
        .iter()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    if expected.len() != expected_point_ids.len() {
        return false;
    }
    let mut seen = std::collections::BTreeSet::new();
    if !rows.iter().all(|row| {
        let Some(point_id) = row.get("point_id").and_then(Value::as_str) else {
            return false;
        };
        expected.contains(point_id)
            && seen.insert(point_id)
            && row.get("status").and_then(Value::as_str) == Some("success")
            && row.get("telemetry_delivery").and_then(Value::as_str) == Some("ingress_admitted")
    }) {
        return false;
    }

    let Some(failed_ids) = result
        .get("partial_failed_point_ids")
        .and_then(Value::as_array)
    else {
        return false;
    };
    let mut failed = std::collections::BTreeSet::new();
    if !failed_ids.iter().all(|value| {
        let Some(point_id) = value.as_str() else {
            return false;
        };
        expected.contains(point_id) && !seen.contains(point_id) && failed.insert(point_id)
    }) {
        return false;
    }

    // Every missing Point must be tied to one explicit child PollList outcome.
    // Counts alone are insufficient: they could hide an omitted or duplicated
    // Station Point while still looking like a valid partial completion.
    let mut failure_point_ids = std::collections::BTreeSet::new();
    let mut requeued_failures = 0u64;
    let mut rejected_failures = 0u64;
    for failure in failures {
        let Some(outcome) = failure.get("outcome").and_then(Value::as_str) else {
            return false;
        };
        let Some(point_ids) = failure.get("point_ids").and_then(Value::as_array) else {
            return false;
        };
        if point_ids.is_empty() {
            return false;
        }
        match outcome {
            "requeued" => requeued_failures += 1,
            "rejected" => rejected_failures += 1,
            _ => return false,
        }
        if !point_ids.iter().all(|value| {
            let Some(point_id) = value.as_str() else {
                return false;
            };
            expected.contains(point_id)
                && !seen.contains(point_id)
                && failure_point_ids.insert(point_id)
        }) {
            return false;
        }
    }
    if requeued_failures != requeued || rejected_failures != rejected || failure_point_ids != failed
    {
        return false;
    }
    seen.extend(failed);
    seen == expected
}

#[cfg(test)]
fn bacnet_poll_batch_all_points_delivered(result: &Value, expected_count: usize) -> bool {
    bacnet_poll_batch_failure(result, expected_count).is_none()
}

fn bacnet_poll_batch_failure(result: &Value, expected_count: usize) -> Option<&'static str> {
    if result.get("batch_error").is_some() {
        return Some("bacnet_poll_worker_batch_failed");
    }
    let Some(rows) = result.get("items").and_then(Value::as_array) else {
        return Some("bacnet_poll_worker_batch_failed");
    };
    if rows.len() != expected_count {
        return Some("bacnet_poll_worker_batch_failed");
    }
    // A transport/read timeout or an unavailable Status_Flags sample is
    // transient. Keep the Station-owned PollList obligation and retry it;
    // unsupported properties and malformed application values remain
    // engineering/configuration errors below.
    if rows.iter().any(|row| {
        matches!(
            row.get("status").and_then(Value::as_str),
            Some("read_error" | "status_flags_error")
        )
    }) {
        return Some("bacnet_poll_point_read_transient");
    }
    if rows.iter().any(|row| {
        matches!(
            row.get("status").and_then(Value::as_str),
            Some("property_error" | "decode_error")
        )
    }) {
        return Some("bacnet_poll_point_read_failed");
    }
    // The Worker distinguishes a failed telemetry publish from an
    // unmapped/disabled Station binding. A publish failure is transient:
    // preserve the DIBS obligation and retry the acquisition rather than
    // permanently consuming this PollList.
    if rows
        .iter()
        .any(|row| row.get("status").and_then(Value::as_str) == Some("telemetry_error"))
    {
        return Some("bacnet_poll_telemetry_publish_failed");
    }
    if rows.iter().any(|row| {
        row.get("status").and_then(Value::as_str) != Some("success")
            || row.get("telemetry_delivery").and_then(Value::as_str) != Some("ingress_admitted")
    }) {
        return Some("bacnet_poll_telemetry_ingress_not_admitted");
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn bacnet_priority_array_state_is_valid(
    state: Option<&str>,
    supported: Option<bool>,
    error_class: Option<u64>,
    error_code: Option<u64>,
) -> bool {
    match state {
        Some("present") => supported == Some(true),
        Some("absent") => {
            supported == Some(false) && error_class == Some(2) && error_code == Some(32)
        }
        Some("unknown") => {
            supported == Some(false) && !(error_class == Some(2) && error_code == Some(32))
        }
        _ => false,
    }
}

/// Replay durable Station-owned client COV intent only after the Host has
/// installed a new ACTIVE session and Supervisor binding. Every command is
/// revalidated against that exact session before entering the mutating Worker RPC.
#[cfg(test)]
fn bacnet_cov_status_request_matches(result: &Value, request_id: u8) -> bool {
    result.get("request_id").and_then(Value::as_u64) == Some(u64::from(request_id))
}

fn bacnet_cov_command_payload(
    command: &crate::bacnet_client_cov::CovCommand,
    timeout_ms: u64,
) -> Value {
    let operation = match command.operation {
        crate::bacnet_client_cov::CovOperation::Subscribe => "subscribe",
        crate::bacnet_client_cov::CovOperation::Renew => "renew",
        crate::bacnet_client_cov::CovOperation::Unsubscribe => "unsubscribe",
    };
    let mut payload = serde_json::json!({
        "request_id": command.request_id,
        "operation": operation,
        "device_instance": command.key.device_instance,
        "object_type": command.key.object_type,
        "object_instance": command.key.object_instance,
        "process_identifier": command.key.process_identifier,
        "confirmed": command.confirmed,
        "lifetime_seconds": command.lifetime_seconds,
        "timeout_ms": timeout_ms
    });
    if let Some(increment) = command.cov_increment {
        payload["cov_increment"] = Value::from(f64::from(increment.value()));
    }
    if let Some(property_id) = command.key.property_identifier {
        payload["property_id"] = Value::from(property_id);
    }
    if let Some(array_index) = command.key.array_index {
        payload["array_index"] = Value::from(array_index);
    }
    payload
}

fn bacnet_cov_command_matches_session(
    command: &crate::bacnet_client_cov::CovCommand,
    driver_instance_id: &str,
    station_generation: u64,
    worker_epoch: u64,
) -> bool {
    command.station_generation == station_generation
        && command.worker_epoch == worker_epoch
        && command.key.driver_instance_id == driver_instance_id
}

fn bacnet_cov_ack_identity_matches(
    result: Option<&Value>,
    expected_operation: &str,
    expected_key: &crate::bacnet_client_cov::CovKey,
) -> bool {
    result.is_some_and(|result| {
        let property_subscription = expected_key.property_identifier.is_some();
        result.get("state").and_then(Value::as_str) == Some("acknowledged")
            && result.get("operation").and_then(Value::as_str) == Some(expected_operation)
            && result.get("device_instance").and_then(Value::as_u64)
                == Some(u64::from(expected_key.device_instance))
            && result.get("object_type").and_then(Value::as_u64)
                == Some(u64::from(expected_key.object_type))
            && result.get("object_instance").and_then(Value::as_u64)
                == Some(u64::from(expected_key.object_instance))
            && result.get("process_identifier").and_then(Value::as_u64)
                == Some(u64::from(expected_key.process_identifier))
            && result.get("property_subscription").and_then(Value::as_bool)
                == Some(property_subscription)
            && match expected_key.property_identifier {
                Some(property_id) => {
                    result.get("property_identifier").and_then(Value::as_u64)
                        == Some(u64::from(property_id))
                }
                None => result.get("property_identifier").is_none(),
            }
            && match expected_key.array_index {
                Some(array_index) => {
                    result.get("array_index").and_then(Value::as_u64)
                        == Some(u64::from(array_index))
                }
                None => result.get("array_index").is_none(),
            }
    })
}

fn bacnet_cov_status_ack_payload_is_valid(payload: &Value) -> bool {
    matches!(
        payload.get("operation").and_then(Value::as_str),
        Some("subscribe" | "renew" | "unsubscribe")
    ) && payload
        .get("device_instance")
        .and_then(Value::as_u64)
        .is_some_and(|instance| instance <= 4_194_302)
}

const MAX_BACNET_COV_STATUS_POLLS_PER_CYCLE: usize = 16;

pub(crate) struct PendingBacnetClientCovStatus {
    request_id: u8,
    operation: String,
    key: crate::bacnet_client_cov::CovKey,
    deadline: std::time::Instant,
}

fn bacnet_cov_status_error_is_retryable(error: &str) -> bool {
    // A lost Host/Worker IPC response does not prove that the remote BACnet
    // transaction failed. Keep its request ID and poll again until its bounded
    // deadline; terminal protocol/identity errors still fail closed.
    error == "bacnet_point_worker_command_failed"
}

/// Dispatch one bounded slice of Station-owned client COV work. Pending TSM
/// transactions are polled once per Host cycle; no per-subscription sleep or
/// long wait can stall the Supervisor owner loop.
pub(crate) fn pump_bacnet_client_cov_for_session(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    runtime_client: &dyn StationRuntimeControlClient,
    session: &crate::host_instance_table::ActiveRuntimeSession,
    pending: &mut Vec<PendingBacnetClientCovStatus>,
    restore_session_intent: bool,
) -> Result<(usize, usize), &'static str> {
    let Some((installation_id, project_id, station_id, driver_instance_id)) =
        table.active_instance_scope(&session.worker_id)
    else {
        return Err("bacnet_cov_pump_active_scope_missing");
    };
    if station_id != session.station_id
        || driver_instance_id != session.driver_instance_id
        || table
            .get(
                &installation_id,
                &project_id,
                &station_id,
                &driver_instance_id,
            )
            .and_then(|record| record.active_session.as_ref())
            .is_none_or(|active| {
                active.session_id != session.session_id
                    || active.epoch != session.epoch
                    || active.runtime_generation != session.runtime_generation
            })
    {
        return Err("bacnet_cov_pump_session_mismatch");
    }
    let binding = supervisor
        .runtime_binding(&session.worker_id)
        .map_err(|_| "bacnet_cov_pump_binding_unavailable")?;
    if binding.generation != session.runtime_generation
        || binding.lifecycle_state != crate::WorkerLifecycleState::Ready
    {
        return Err("bacnet_cov_pump_binding_mismatch");
    }

    let now = runtime_client.monotonic_now_ms()?;
    let commands = if restore_session_intent {
        runtime_client.restart_bacnet_client_cov(&driver_instance_id, now, session.epoch)?
    } else {
        runtime_client.tick_bacnet_client_cov(&driver_instance_id, now, session.epoch)?
    };
    let configured_worker_timeout_ms = table
        .get(
            &installation_id,
            &project_id,
            &station_id,
            &driver_instance_id,
        )
        .and_then(|record| record.prepared.spec.initial_config.as_ref())
        .and_then(Value::as_object)
        .and_then(|config| config.get("timeout_ms"))
        .and_then(Value::as_u64)
        .filter(|timeout| (100..=30_000).contains(timeout))
        .ok_or("bacnet_cov_worker_timeout_missing")?;
    let cov_timeout_ms =
        configured_worker_timeout_ms.min(crate::bacnet_client_cov::REQUEST_TIMEOUT_MS);
    let deadline = std::time::Instant::now()
        + std::time::Duration::from_millis(crate::bacnet_client_cov::REQUEST_TIMEOUT_MS);
    let mut dispatched = 0usize;
    let mut failed = 0usize;
    for command in commands {
        if !bacnet_cov_command_matches_session(
            &command,
            &driver_instance_id,
            session.runtime_generation,
            session.epoch,
        ) {
            let _ = runtime_client.fail_bacnet_client_cov(
                &driver_instance_id,
                command.request_id,
                "bacnet_cov_pump_command_fence_mismatch",
                session.epoch,
            );
            failed += 1;
            continue;
        }
        let operation = match command.operation {
            crate::bacnet_client_cov::CovOperation::Subscribe => "subscribe",
            crate::bacnet_client_cov::CovOperation::Renew => "renew",
            crate::bacnet_client_cov::CovOperation::Unsubscribe => "unsubscribe",
        };
        let payload = bacnet_cov_command_payload(&command, cov_timeout_ms);
        match run_bacnet_point_worker_command(
            supervisor,
            table,
            &installation_id,
            &project_id,
            &station_id,
            &driver_instance_id,
            "cov_subscription",
            "cov_subscription_pending",
            payload,
            Some((
                u64::from(command.key.object_type),
                u64::from(command.key.object_instance),
            )),
        ) {
            Ok(_) => {
                dispatched += 1;
                pending.push(PendingBacnetClientCovStatus {
                    request_id: command.request_id,
                    operation: operation.to_owned(),
                    key: command.key.clone(),
                    deadline,
                });
            }
            Err(error) if bacnet_cov_status_error_is_retryable(error) => {
                // The Worker may have accepted the subscription command even
                // though its IPC response was lost. Preserve the Station
                // correlation token and query status; never turn an ambiguous
                // delivery into a terminal failure or resend the APDU.
                pending.push(PendingBacnetClientCovStatus {
                    request_id: command.request_id,
                    operation: operation.to_owned(),
                    key: command.key.clone(),
                    deadline,
                });
            }
            Err(error) => {
                failed += 1;
                let _ = runtime_client.fail_bacnet_client_cov(
                    &driver_instance_id,
                    command.request_id,
                    error,
                    session.epoch,
                );
            }
        }
    }

    let mut remaining = Vec::with_capacity(pending.len());
    let mut status_polls = 0usize;
    for transaction in pending.drain(..) {
        if transaction.deadline <= std::time::Instant::now() {
            failed += 1;
            let _ = runtime_client.fail_bacnet_client_cov(
                &driver_instance_id,
                transaction.request_id,
                "bacnet_cov_transaction_timeout",
                session.epoch,
            );
            continue;
        }
        // Bound per-cycle IPC so a Station with the full 255-subscription
        // allowance cannot monopolize the Supervisor owner loop.
        if status_polls >= MAX_BACNET_COV_STATUS_POLLS_PER_CYCLE {
            remaining.push(transaction);
            continue;
        }
        status_polls += 1;
        match run_bacnet_point_worker_command(
            supervisor,
            table,
            &installation_id,
            &project_id,
            &station_id,
            &driver_instance_id,
            "cov_subscription_status",
            "cov_subscription_status_result",
            serde_json::json!({"request_id": u64::from(transaction.request_id)}),
            None,
        ) {
            Ok(response) => {
                let result = response.get("result");
                let correlated = result
                    .and_then(|value| value.get("request_id"))
                    .and_then(Value::as_u64)
                    == Some(u64::from(transaction.request_id));
                if !correlated {
                    failed += 1;
                    let _ = runtime_client.fail_bacnet_client_cov(
                        &driver_instance_id,
                        transaction.request_id,
                        "bacnet_cov_status_correlation_mismatch",
                        session.epoch,
                    );
                    continue;
                }
                match result
                    .and_then(|value| value.get("state"))
                    .and_then(Value::as_str)
                {
                    Some("pending") => remaining.push(transaction),
                    Some("acknowledged") => {
                        if bacnet_cov_ack_identity_matches(
                            result,
                            &transaction.operation,
                            &transaction.key,
                        ) {
                            if runtime_client
                                .monotonic_now_ms()
                                .and_then(|now| {
                                    runtime_client.acknowledge_bacnet_client_cov(
                                        &driver_instance_id,
                                        transaction.request_id,
                                        now,
                                        session.epoch,
                                    )
                                })
                                .is_err()
                            {
                                failed += 1;
                                let _ = runtime_client.fail_bacnet_client_cov(
                                    &driver_instance_id,
                                    transaction.request_id,
                                    "bacnet_cov_ack_commit_failed",
                                    session.epoch,
                                );
                            }
                        } else {
                            failed += 1;
                            let _ = runtime_client.fail_bacnet_client_cov(
                                &driver_instance_id,
                                transaction.request_id,
                                "bacnet_cov_ack_identity_mismatch",
                                session.epoch,
                            );
                        }
                    }
                    _ => {
                        failed += 1;
                        let reason = result
                            .and_then(|value| value.get("code"))
                            .and_then(Value::as_str)
                            .unwrap_or("bacnet_cov_worker_failed");
                        let _ = runtime_client.fail_bacnet_client_cov(
                            &driver_instance_id,
                            transaction.request_id,
                            reason,
                            session.epoch,
                        );
                    }
                }
            }
            Err(error) if bacnet_cov_status_error_is_retryable(error) => {
                // The C Worker may have completed the APDU even if the status
                // frame was lost. Retain the same Station request correlation
                // and retry the read; never issue a duplicate subscription just
                // because one status RPC failed transiently.
                remaining.push(transaction);
            }
            Err(error) => {
                failed += 1;
                let _ = runtime_client.fail_bacnet_client_cov(
                    &driver_instance_id,
                    transaction.request_id,
                    error,
                    session.epoch,
                );
            }
        }
    }
    *pending = remaining;
    Ok((dispatched, failed))
}

fn run_bacnet_point_worker_command(
    supervisor: &mut crate::WorkerSupervisor,
    table: &HostInstanceTable,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    command_kind: &'static str,
    expected_kind: &'static str,
    worker_payload: Value,
    expected_object: Option<(u64, u64)>,
) -> Result<Value, &'static str> {
    let record = table
        .get(installation_id, project_id, station_id, driver_instance_id)
        .ok_or("driver_instance_not_registered")?;
    if record.state != HostInstanceState::Active {
        return Err("driver_instance_not_active");
    }
    if discovery_observation_protocol_for_driver(&record.prepared.spec.expected_identity.driver_id)
        != Some("bacnet")
    {
        return Err("driver_protocol_mismatch");
    }
    let worker_id = record.prepared.spec.id.clone();
    match supervisor.status(&worker_id) {
        Ok(status) if status.state == crate::WorkerState::Running => {}
        Ok(_) => return Err("driver_instance_worker_not_running"),
        Err(_) => return Err("driver_instance_worker_not_found"),
    }
    let binding = supervisor
        .runtime_binding(&worker_id)
        .map_err(|_| "driver_instance_runtime_binding_unavailable")?;
    let expected_read = if expected_kind == "read_result" {
        Some((
            worker_payload
                .get("property_id")
                .and_then(Value::as_u64)
                .ok_or("bacnet_read_property_missing")?,
            worker_payload
                .get("array_index")
                .and_then(Value::as_u64)
                .ok_or("bacnet_read_array_index_missing")?,
            worker_payload
                .get("device_instance")
                .and_then(Value::as_u64)
                .ok_or("bacnet_read_device_missing")?,
        ))
    } else {
        None
    };
    let expected_write = if expected_kind == "write_result" {
        Some((
            worker_payload
                .get("command_id")
                .and_then(Value::as_str)
                .ok_or("bacnet_write_command_id_missing")?
                .to_owned(),
            worker_payload
                .get("reservation_sequence")
                .and_then(Value::as_u64)
                .filter(|sequence| *sequence > 0)
                .ok_or("bacnet_write_reservation_sequence_missing")?,
            worker_payload
                .get("device_instance")
                .and_then(Value::as_u64)
                .ok_or("bacnet_write_device_missing")?,
            worker_payload
                .get("property_id")
                .and_then(Value::as_u64)
                .ok_or("bacnet_write_property_missing")?,
            worker_payload
                .get("priority")
                .and_then(Value::as_u64)
                .ok_or("bacnet_write_priority_missing")?,
            worker_payload
                .get("value")
                .and_then(|value| value.get("kind"))
                .and_then(Value::as_str)
                .ok_or("bacnet_write_value_kind_missing")?
                .to_owned(),
            worker_payload
                .get("value")
                .and_then(|value| value.get("value"))
                .cloned()
                .ok_or("bacnet_write_value_missing")?,
        ))
    } else {
        None
    };
    let expected_array_property = if expected_kind == "point_array_elements_result" {
        Some(
            worker_payload
                .get("property_id")
                .and_then(Value::as_u64)
                .ok_or("bacnet_array_property_missing")?,
        )
    } else {
        None
    };
    let expected_cov_request_id = if matches!(
        expected_kind,
        "cov_subscription_pending" | "cov_subscription_status_result"
    ) {
        Some(
            worker_payload
                .get("request_id")
                .and_then(Value::as_u64)
                .filter(|request_id| (1..=u64::from(u8::MAX)).contains(request_id))
                .ok_or("bacnet_cov_request_id_missing")?,
        )
    } else {
        None
    };
    let expected_cov_start = if expected_kind == "cov_subscription_pending" {
        Some((
            worker_payload
                .get("operation")
                .and_then(Value::as_str)
                .ok_or("bacnet_cov_operation_missing")?
                .to_owned(),
            worker_payload
                .get("device_instance")
                .and_then(Value::as_u64)
                .ok_or("bacnet_cov_device_missing")?,
        ))
    } else {
        None
    };
    let expected_poll = if expected_kind == "poll_batch_result" {
        Some((
            worker_payload
                .get("device_instance")
                .and_then(Value::as_u64)
                .ok_or("bacnet_poll_device_missing")?,
            worker_payload
                .get("use_rpm")
                .and_then(Value::as_bool)
                .ok_or("bacnet_poll_strategy_missing")?,
            worker_payload
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .ok_or("bacnet_poll_items_missing")?,
        ))
    } else {
        None
    };
    // The IPC deadline must outlive the C Worker's configured BACnet
    // transaction deadline. History ReadRange and paged Schedule operations
    // may perform many reads; derive their full budget from the bounded payload.
    let command_timeout = bacnet_worker_command_timeout(command_kind, &worker_payload);
    let frame = supervisor
        .request_worker_command(
            &worker_id,
            command_kind,
            worker_payload.clone(),
            command_timeout,
        )
        .map_err(|_| "bacnet_point_worker_command_failed")?;
    let response = crate::ipc::IpcEnvelope::parse(&frame)
        .map_err(|_| "bacnet_point_worker_response_invalid")?;
    if response.kind != expected_kind {
        if expected_kind.starts_with("cov_subscription")
            && response.kind == "cov_subscription_error"
        {
            return Err("bacnet_cov_subscription_failed");
        }
        if expected_kind == "poll_batch_result" && response.kind == "poll_batch_error" {
            let code = response.payload.get("code").and_then(Value::as_str);
            if matches!(
                code,
                Some("BACNET_REJECT" | "BACNET_ERROR" | "BACNET_ABORT" | "RPM_BATCH_FAILED")
            ) {
                if code == Some("BACNET_REJECT")
                    && response
                        .payload
                        .get("reject_reason")
                        .and_then(Value::as_u64)
                        .is_none()
                {
                    return Err("bacnet_poll_reject_metadata_invalid");
                }
                return Ok(serde_json::json!({
                    "worker_id": worker_id,
                    "runtime_generation": binding.generation,
                    "batch_error": response.payload
                }));
            }
        }
        return Err("bacnet_point_worker_rejected");
    }
    let mut payload = response.payload;
    match expected_kind {
        "write_result" => {
            let (
                command_id,
                reservation_sequence,
                device_instance,
                property_id,
                priority,
                value_kind,
                requested_value,
            ) = expected_write.ok_or("bacnet_write_expectation_missing")?;
            let readback = payload.get("readback");
            let priority_slot = payload.get("priority_slot");
            let readback_valid = readback.is_some_and(|value| {
                let actual_kind = value.get("value_type").and_then(Value::as_str);
                let expected_kinds = match expected_object.map(|target| target.0) {
                    Some(1 | 2) => &["real"][..],
                    Some(4 | 5) => &["boolean"][..],
                    Some(14 | 19) => &["enumerated", "unsigned"][..],
                    _ => &[],
                };
                actual_kind.is_some_and(|kind| expected_kinds.contains(&kind))
                    && value.get("value").is_some()
            });
            let priority_slot_valid = bacnet_priority_slot_matches(
                value_kind.as_str(),
                Some(&requested_value),
                priority_slot,
                expected_object.map(|target| target.0),
            );
            if payload.get("command_id").and_then(Value::as_str) != Some(command_id.as_str())
                || payload.get("reservation_sequence").and_then(Value::as_u64)
                    != Some(reservation_sequence)
                || payload.get("device_instance").and_then(Value::as_u64) != Some(device_instance)
                || payload.get("object_type").and_then(Value::as_u64)
                    != expected_object.map(|target| target.0)
                || payload.get("object_instance").and_then(Value::as_u64)
                    != expected_object.map(|target| target.1)
                || payload.get("property_id").and_then(Value::as_u64) != Some(property_id)
                || payload.get("priority").and_then(Value::as_u64) != Some(priority)
                || payload.get("acknowledged").and_then(Value::as_bool) != Some(true)
                || !readback_valid
                || !priority_slot_valid
                || !matches!(
                    payload.get("telemetry_delivery").and_then(Value::as_str),
                    Some("ingress_admitted" | "disabled" | "unmapped")
                )
            {
                return Err("bacnet_write_result_invalid");
            }
        }
        "read_result" => {
            let (property_id, array_index, device_instance) =
                expected_read.ok_or("bacnet_read_expectation_missing")?;
            let (object_type, object_instance) =
                expected_object.ok_or("bacnet_read_target_missing")?;
            if !bacnet_read_result_matches(
                &payload,
                device_instance,
                object_type,
                object_instance,
                property_id,
                array_index,
            ) {
                return Err("bacnet_read_result_invalid");
            }
        }
        "cov_subscription_pending" => {
            let request_id = expected_cov_request_id.ok_or("bacnet_cov_expectation_missing")?;
            let (operation, device_instance) = expected_cov_start
                .as_ref()
                .ok_or("bacnet_cov_expectation_missing")?;
            if payload.as_object().is_none_or(|fields| fields.len() != 5)
                || payload.get("request_id").and_then(Value::as_u64) != Some(request_id)
                || payload.get("operation").and_then(Value::as_str) != Some(operation.as_str())
                || payload.get("device_instance").and_then(Value::as_u64) != Some(*device_instance)
                || payload.get("state").and_then(Value::as_str) != Some("pending")
                || payload
                    .get("bacnet_invoke_id")
                    .and_then(Value::as_u64)
                    .is_none_or(|invoke_id| !(1..=u64::from(u8::MAX)).contains(&invoke_id))
            {
                return Err("bacnet_cov_subscription_pending_invalid");
            }
        }
        "cov_subscription_status_result" => {
            let request_id = expected_cov_request_id.ok_or("bacnet_cov_expectation_missing")?;
            let state = payload.get("state").and_then(Value::as_str);
            if payload.get("request_id").and_then(Value::as_u64) != Some(request_id)
                || payload
                    .get("bacnet_invoke_id")
                    .and_then(Value::as_u64)
                    .is_none_or(|invoke_id| !(1..=u64::from(u8::MAX)).contains(&invoke_id))
                || !matches!(state, Some("pending" | "acknowledged" | "failed"))
                || (state == Some("pending")
                    && payload.as_object().is_none_or(|fields| fields.len() != 3))
                || (state == Some("acknowledged")
                    && (payload.as_object().is_none_or(|fields| fields.len() != 5)
                        || !bacnet_cov_status_ack_payload_is_valid(&payload)))
                || (state == Some("failed")
                    && (payload
                        .as_object()
                        .is_none_or(|fields| !(4..=6).contains(&fields.len()))
                        || payload.get("code").and_then(Value::as_str).is_none()))
            {
                return Err("bacnet_cov_subscription_status_invalid");
            }
        }
        "poll_batch_result" => {
            let (device_instance, use_rpm, expected_items) =
                expected_poll.ok_or("bacnet_poll_expectation_missing")?;
            let items = payload.get("items").and_then(Value::as_array);
            if payload.get("device_instance").and_then(Value::as_u64) != Some(device_instance)
                || payload.get("item_count").and_then(Value::as_u64)
                    != Some(expected_items.len() as u64)
                || payload.get("used_rpm").and_then(Value::as_bool) != Some(use_rpm)
                || items.is_none_or(|rows| rows.len() != expected_items.len())
            {
                return Err("bacnet_poll_batch_result_invalid");
            }
            let items = items.ok_or("bacnet_poll_batch_items_missing")?;
            for (expected, actual) in expected_items.iter().zip(items.iter()) {
                let matches_identity = [
                    "point_id",
                    "object_type",
                    "object_instance",
                    "property_id",
                    "array_index",
                ]
                .iter()
                .all(|key| expected.get(*key) == actual.get(*key));
                let status = actual.get("status").and_then(Value::as_str);
                let valid_status = matches!(
                    status,
                    Some(
                        "success"
                            | "property_error"
                            | "read_error"
                            | "decode_error"
                            | "telemetry_error"
                    )
                );
                let successful_value = status != Some("success")
                    || (actual.get("typed_value").is_some_and(Value::is_object)
                        && actual
                            .get("application_data_length")
                            .and_then(Value::as_u64)
                            .is_some_and(|length| length > 0 && length <= 65_535)
                        && matches!(
                            actual.get("telemetry_delivery").and_then(Value::as_str),
                            Some("ingress_admitted" | "disabled" | "unmapped")
                        ));
                let property_error_has_cause = status != Some("property_error")
                    || (actual.get("error_class").and_then(Value::as_u64).is_some()
                        && actual.get("error_code").and_then(Value::as_u64).is_some());
                if !matches_identity
                    || !valid_status
                    || !successful_value
                    || !property_error_has_cause
                {
                    return Err("bacnet_poll_batch_item_invalid");
                }
            }
        }
        "point_object_enumeration_result" => {
            let objects = payload.get("objects").and_then(Value::as_array);
            let names = payload.get("object_names").and_then(Value::as_array);
            let properties = payload.get("object_properties").and_then(Value::as_array);
            let expected_offset = worker_payload.get("offset").and_then(Value::as_u64);
            let expected_limit = worker_payload.get("limit").and_then(Value::as_u64);
            let expected_count = payload.get("page_count").and_then(Value::as_u64);
            let total_count = payload.get("object_count").and_then(Value::as_u64);
            let has_more = payload.get("has_more").and_then(Value::as_bool);
            let next_offset = payload.get("next_offset").and_then(Value::as_u64);
            let rows = objects.ok_or("bacnet_point_learn_result_invalid")?;
            // A page must fill its requested window, except for the final remainder.
            let page_is_valid = expected_offset.is_some_and(|offset| {
                expected_limit.is_some_and(|limit| {
                    (1..=40).contains(&limit)
                        && offset < 4096
                        && total_count.is_some_and(|total| {
                            let page_len = limit.min(total.saturating_sub(offset));
                            total >= offset
                                && total <= 4096
                                && expected_count == Some(page_len)
                                && rows.len() as u64 == page_len
                                && next_offset == Some(offset + page_len)
                                && has_more == Some(offset + page_len < total)
                        })
                        && rows.iter().enumerate().all(|(index, row)| {
                            row.get("array_index").and_then(Value::as_u64)
                                == Some(offset + index as u64 + 1)
                                && row.get("object_type").and_then(Value::as_u64).is_some()
                                && row.get("object_instance").and_then(Value::as_u64).is_some()
                        })
                })
            });
            let names_are_bound_to_objects = names.is_some_and(|items| {
                items.len() == rows.len()
                    && rows.iter().zip(items).all(|(object, name)| {
                        bacnet_learn_property_record_matches(name, object, 77)
                    })
            });
            let properties_are_bound_to_objects = properties.is_some_and(|items| {
                items.len() == rows.len() * 2
                    && rows.iter().enumerate().all(|(index, object)| {
                        let Some(object_type) = object.get("object_type").and_then(Value::as_u64)
                        else {
                            return false;
                        };
                        let value_property = &items[index * 2];
                        let description_property = &items[index * 2 + 1];
                        bacnet_learn_property_record_matches(
                            value_property,
                            object,
                            bacnet_learn_primary_value_property_id(object_type),
                        ) && bacnet_learn_property_record_matches(description_property, object, 28)
                    })
            });
            if payload.get("complete").and_then(Value::as_bool) != Some(true)
                || !page_is_valid
                || !names_are_bound_to_objects
                || !properties_are_bound_to_objects
            {
                return Err("bacnet_point_learn_result_invalid");
            }
        }
        "point_facets_result" => {
            let facets = payload.get("facets").and_then(Value::as_array);
            let (object_type, object_instance) =
                expected_object.ok_or("bacnet_point_facets_target_missing")?;
            if payload.get("object_type").and_then(Value::as_u64) != Some(object_type)
                || payload.get("object_instance").and_then(Value::as_u64) != Some(object_instance)
                || facets.is_none_or(|items| {
                    items.len() > 16
                        || !items.iter().all(|item| {
                            item.get("name").and_then(Value::as_str).is_some()
                                && item.get("property_id").and_then(Value::as_u64).is_some()
                                && matches!(
                                    item.get("status").and_then(Value::as_str),
                                    Some("success" | "read_error")
                                )
                        })
                })
                || payload
                    .get("facet_property_count")
                    .and_then(Value::as_u64)
                    .is_none()
            {
                return Err("bacnet_point_facets_result_invalid");
            }
        }
        "point_priority_array_result" => {
            let (object_type, object_instance) =
                expected_object.ok_or("bacnet_priority_array_target_missing")?;
            let supported = payload.get("supported").and_then(Value::as_bool);
            let state = payload.get("state").and_then(Value::as_str);
            let error_class = payload.get("error_class").and_then(Value::as_u64);
            let error_code = payload.get("error_code").and_then(Value::as_u64);
            let state_consistent =
                bacnet_priority_array_state_is_valid(state, supported, error_class, error_code);
            if payload.get("object_type").and_then(Value::as_u64) != Some(object_type)
                || payload.get("object_instance").and_then(Value::as_u64) != Some(object_instance)
                || payload.get("property_id").and_then(Value::as_u64) != Some(87)
                || !state_consistent
                || error_class.is_none_or(|value| value > u8::MAX as u64)
                || error_code.is_none_or(|value| value > u8::MAX as u64)
            {
                return Err("bacnet_priority_array_result_invalid");
            }
        }
        "history_read_result" => {
            let records = payload.get("records").and_then(Value::as_array);
            let (object_type, object_instance) =
                expected_object.ok_or("bacnet_history_target_missing")?;
            let first_sequence = payload.get("first_sequence").and_then(Value::as_u64);
            let item_count = payload.get("item_count").and_then(Value::as_u64);
            let more_items = payload.get("more_items").and_then(Value::as_bool);
            let records_valid = records.is_some_and(|items| {
                if items.len() > 512 || Some(items.len() as u64) != item_count {
                    return false;
                }
                if items.is_empty() {
                    return item_count == Some(0) && more_items == Some(false);
                }
                let mut expected_sequence = first_sequence.unwrap_or(0);
                items.iter().all(|record| {
                    let sequence = record.get("sequence").and_then(Value::as_u64);
                    let valid = sequence == Some(expected_sequence)
                        && record
                            .get("datum_tag")
                            .and_then(Value::as_u64)
                            .is_some_and(|tag| tag <= 10)
                        && record.get("status_flags").and_then(Value::as_u64).is_some()
                        && record.get("timestamp").is_some_and(Value::is_object)
                        && record.get("value").is_some();
                    expected_sequence = if expected_sequence == u64::from(u32::MAX) {
                        1
                    } else {
                        expected_sequence.saturating_add(1)
                    };
                    valid
                })
            });
            if payload.get("object_type").and_then(Value::as_u64) != Some(object_type)
                || payload.get("object_instance").and_then(Value::as_u64) != Some(object_instance)
                || first_sequence
                    .is_none_or(|sequence| sequence == 0 || sequence > u64::from(u32::MAX))
                || item_count.is_none_or(|count| count > 512)
                || more_items.is_none()
                || payload
                    .get("includes_last_item")
                    .and_then(Value::as_bool)
                    .is_none()
                || payload
                    .get("first_sequence_fallback")
                    .and_then(Value::as_bool)
                    .is_none()
                || !records_valid
            {
                return Err("bacnet_history_read_result_invalid");
            }
        }
        "schedule_discovery_result" => {
            let device_instance = worker_payload
                .get("device_instance")
                .and_then(Value::as_u64)
                .ok_or("bacnet_schedule_device_missing")?;
            let revision = payload.get("protocol_revision").and_then(Value::as_u64);
            let object_count = payload.get("object_count").and_then(Value::as_u64);
            let page_offset = payload.get("page_offset").and_then(Value::as_u64);
            let page_limit = payload.get("page_limit").and_then(Value::as_u64);
            let scanned_count = payload.get("scanned_count").and_then(Value::as_u64);
            let next_offset = payload.get("next_offset").and_then(Value::as_u64);
            let complete = payload.get("complete").and_then(Value::as_bool);
            let requested_offset = worker_payload.get("offset").and_then(Value::as_u64);
            let requested_limit = worker_payload.get("limit").and_then(Value::as_u64);
            let schedules = payload.get("schedule_count").and_then(Value::as_u64);
            let calendars = payload.get("calendar_count").and_then(Value::as_u64);
            let objects = payload.get("objects").and_then(Value::as_array);
            let valid_objects = objects.is_some_and(|rows| {
                rows.len() <= 4096
                    && rows.iter().all(|row| {
                        let object_type = row.get("object_type").and_then(Value::as_u64);
                        let properties = row.get("properties").and_then(Value::as_array);
                        let expected: &[u64] = match (object_type, revision.unwrap_or(0)) {
                            (Some(17), 4..) => &[174, 85, 54, 28],
                            (Some(17), _) => &[85, 54, 28],
                            (Some(6), _) => &[28],
                            _ => return false,
                        };
                        let base_properties_valid = properties.is_some_and(|items| {
                            items.len() == expected.len()
                                && items.iter().zip(expected).all(|(item, property_id)| {
                                    item.get("property_id").and_then(Value::as_u64)
                                        == Some(*property_id)
                                        && matches!(
                                            item.get("status").and_then(Value::as_str),
                                            Some("success" | "read_error")
                                        )
                                        && (item.get("status").and_then(Value::as_str)
                                            != Some("success")
                                            || item.get("typed_value").is_some_and(|value| {
                                                if *property_id == 54 {
                                                    value.is_array() || value.is_object()
                                                } else {
                                                    value.is_object()
                                                }
                                            }))
                                })
                        });
                        base_properties_valid
                    })
            });
            if payload.get("device_instance").and_then(Value::as_u64) != Some(device_instance)
                || revision.is_none_or(|value| value > 255)
                || object_count.is_none_or(|value| value > 4096)
                || page_offset != requested_offset
                || page_limit != requested_limit
                || requested_offset.is_none_or(|value| value > object_count.unwrap_or(0))
                || requested_limit.is_none_or(|value| !(1..=32).contains(&value))
                || scanned_count.is_none_or(|value| value > requested_limit.unwrap_or(0))
                || next_offset
                    != requested_offset
                        .zip(scanned_count)
                        .map(|(offset, count)| offset + count)
                || complete
                    != next_offset
                        .zip(object_count)
                        .map(|(next, total)| next >= total)
                || schedules.is_none_or(|value| value > object_count.unwrap_or(0))
                || calendars.is_none_or(|value| value > object_count.unwrap_or(0))
                || schedules.unwrap_or(0) + calendars.unwrap_or(0)
                    != objects.map_or(u64::MAX, |rows| rows.len() as u64)
                || !valid_objects
            {
                return Err("bacnet_schedule_discovery_result_invalid");
            }
            let rows = payload
                .get_mut("objects")
                .and_then(Value::as_array_mut)
                .ok_or("bacnet_schedule_discovery_objects_missing")?;
            for row in rows
                .iter_mut()
                .filter(|row| row.get("object_type").and_then(Value::as_u64) == Some(17))
            {
                let properties = row
                    .get("properties")
                    .and_then(Value::as_array)
                    .ok_or("bacnet_schedule_properties_missing")?;
                let property_value = |property_id: u64| {
                    properties
                        .iter()
                        .find(|item| {
                            item.get("property_id").and_then(Value::as_u64) == Some(property_id)
                                && item.get("status").and_then(Value::as_str) == Some("success")
                        })
                        .and_then(|item| item.get("typed_value"))
                };
                let details = row.get("schedule_details");
                let weekly = details
                    .and_then(|value| value.get("weekly_schedule"))
                    .filter(|value| value.get("status").and_then(Value::as_str) == Some("success"))
                    .and_then(|value| value.get("typed_value"));
                let exception = details
                    .and_then(|value| value.get("exception_schedule"))
                    .filter(|value| value.get("status").and_then(Value::as_str) == Some("success"))
                    .and_then(|value| value.get("typed_value"));
                let reference_value = property_value(54);
                let reference_asn_types = reference_value
                    .map(bacnet_schedule_reference_property_asn_types)
                    .unwrap_or_default();
                // Niagara distinguishes an absent reference list from a present list
                // whose entries have no PropertyInfo metadata. Keep that evidence
                // even when every referenced (object, property) pair is unresolved.
                let references_present = reference_value.is_some();
                let inferred = infer_bacnet_schedule_value_kind_with_references(
                    property_value(174),
                    property_value(85),
                    &reference_asn_types,
                    weekly,
                    exception,
                    references_present,
                );
                let value_kind = match inferred.value_kind {
                    BacnetScheduleValueKind::Boolean => "boolean",
                    BacnetScheduleValueKind::Numeric => "numeric",
                    BacnetScheduleValueKind::Enumerated => "enumerated",
                    BacnetScheduleValueKind::String => "string",
                    BacnetScheduleValueKind::Date => "date",
                    BacnetScheduleValueKind::Time => "time",
                    BacnetScheduleValueKind::ObjectIdentifier => "object_identifier",
                    BacnetScheduleValueKind::Unknown => "unknown",
                };
                let evidence = match inferred.evidence {
                    BacnetScheduleTypeEvidence::ScheduleDefault => "schedule_default",
                    BacnetScheduleTypeEvidence::PresentValue => "present_value",
                    BacnetScheduleTypeEvidence::WeeklySchedule => "weekly_schedule",
                    BacnetScheduleTypeEvidence::ExceptionSchedule => "exception_schedule",
                    BacnetScheduleTypeEvidence::ReferencedObjectProperty => {
                        "referenced_object_property"
                    }
                    BacnetScheduleTypeEvidence::ReferenceList => "reference_list",
                    BacnetScheduleTypeEvidence::None => "none",
                };
                row.as_object_mut()
                    .ok_or("bacnet_schedule_candidate_invalid")?
                    .insert(
                        "inferred_value_kind".into(),
                        Value::String(value_kind.into()),
                    );
                row.as_object_mut()
                    .ok_or("bacnet_schedule_candidate_invalid")?
                    .insert("type_evidence".into(), Value::String(evidence.into()));
            }
        }
        "schedule_details_result" => {
            let device_instance = worker_payload
                .get("device_instance")
                .and_then(Value::as_u64);
            let object_instance = worker_payload
                .get("object_instance")
                .and_then(Value::as_u64);
            let property_record_valid = |name: &str, property_id: u64, statuses: &[&str]| {
                payload.get(name).is_some_and(|detail| {
                    detail.get("property_id").and_then(Value::as_u64) == Some(property_id)
                        && detail
                            .get("status")
                            .and_then(Value::as_str)
                            .is_some_and(|status| statuses.contains(&status))
                        && (detail.get("status").and_then(Value::as_str) != Some("success")
                            || detail.get("typed_value").is_some_and(Value::is_object))
                })
            };
            let default_valid = property_record_valid(
                "schedule_default",
                174,
                &["success", "read_error", "not_supported"],
            );
            let present_valid =
                property_record_valid("present_value", 85, &["success", "read_error"]);
            let weekly_valid = payload.get("weekly_schedule").is_some_and(|detail| {
                detail.get("property_id").and_then(Value::as_u64) == Some(123)
                    && matches!(
                        detail.get("status").and_then(Value::as_str),
                        Some("success" | "read_error")
                    )
                    && (detail.get("status").and_then(Value::as_str) != Some("success")
                        || detail.get("typed_value").is_some_and(|typed| {
                            BacnetWeeklySchedule::from_worker_typed_value(typed).is_ok()
                        }))
            });
            let references_valid =
                property_record_valid("reference_list", 54, &["success", "read_error"]);
            let exception_count = payload.get("exception_count").and_then(Value::as_u64);
            let exception_offset = payload.get("exception_offset").and_then(Value::as_u64);
            let exception_next = payload.get("exception_next_offset").and_then(Value::as_u64);
            let exception_complete = payload.get("exception_complete").and_then(Value::as_bool);
            let events = payload.get("exception_events").and_then(Value::as_array);
            let requested_offset = worker_payload
                .get("exception_offset")
                .and_then(Value::as_u64);
            let requested_limit = worker_payload
                .get("exception_limit")
                .and_then(Value::as_u64);
            let events_valid = events.is_some_and(|rows| {
                rows.len() <= requested_limit.unwrap_or(0) as usize
                    && rows.iter().enumerate().all(|(index, row)| {
                        row.get("array_index").and_then(Value::as_u64)
                            == requested_offset.map(|offset| offset + index as u64 + 1)
                            && matches!(
                                row.get("status").and_then(Value::as_str),
                                Some("success" | "read_error")
                            )
                            && (row.get("status").and_then(Value::as_str) != Some("success")
                                || row.get("typed_value").is_some_and(|typed| {
                                    BacnetSpecialEvent::from_worker_typed_value(typed).is_ok()
                                }))
                    })
            });
            if payload.get("device_instance").and_then(Value::as_u64) != device_instance
                || payload.get("object_instance").and_then(Value::as_u64) != object_instance
                || !default_valid
                || !present_valid
                || !weekly_valid
                || !references_valid
                || exception_count.is_none_or(|value| value > 512)
                || exception_offset != requested_offset
                || exception_offset.is_none_or(|value| value > exception_count.unwrap_or(0))
                || exception_next
                    != exception_offset
                        .zip(events.map(|rows| rows.len() as u64))
                        .map(|(offset, count)| offset + count)
                || exception_complete
                    != exception_next
                        .zip(exception_count)
                        .map(|(next, count)| next >= count)
                || !events_valid
            {
                return Err("bacnet_schedule_details_result_invalid");
            }
        }
        "calendar_details_result" => {
            let device_instance = worker_payload
                .get("device_instance")
                .and_then(Value::as_u64);
            let object_instance = worker_payload
                .get("object_instance")
                .and_then(Value::as_u64);
            let requested_offset = worker_payload.get("offset").and_then(Value::as_u64);
            let requested_limit = worker_payload.get("limit").and_then(Value::as_u64);
            let entry_count = payload.get("entry_count").and_then(Value::as_u64);
            let entry_offset = payload.get("entry_offset").and_then(Value::as_u64);
            let next_offset = payload.get("entry_next_offset").and_then(Value::as_u64);
            let complete = payload.get("entry_complete").and_then(Value::as_bool);
            let entries = payload.get("entries").and_then(Value::as_array);
            let entries_valid = entries.is_some_and(|rows| {
                rows.len() <= requested_limit.unwrap_or(0) as usize
                    && rows.iter().enumerate().all(|(index, row)| {
                        row.get("array_index").and_then(Value::as_u64)
                            == requested_offset.map(|offset| offset + index as u64 + 1)
                            && matches!(
                                row.get("status").and_then(Value::as_str),
                                Some("success" | "read_error")
                            )
                            && (row.get("status").and_then(Value::as_str) != Some("success")
                                || row.get("typed_value").is_some_and(|typed| {
                                    BacnetCalendarEntry::from_worker_typed_value(typed).is_ok()
                                }))
                    })
            });
            if payload.get("device_instance").and_then(Value::as_u64) != device_instance
                || payload.get("object_instance").and_then(Value::as_u64) != object_instance
                || entry_count.is_none_or(|value| value > 512)
                || entry_offset != requested_offset
                || requested_limit.is_none_or(|value| !(1..=16).contains(&value))
                || entry_offset.is_none_or(|value| value > entry_count.unwrap_or(0))
                || next_offset
                    != entry_offset
                        .zip(entries.map(|rows| rows.len() as u64))
                        .map(|(offset, count)| offset + count)
                || complete
                    != next_offset
                        .zip(entry_count)
                        .map(|(next, count)| next >= count)
                || !entries_valid
            {
                return Err("bacnet_calendar_details_result_invalid");
            }
        }
        "change_device_ids_result" => {
            let current = worker_payload
                .get("current_device_instances")
                .and_then(Value::as_array);
            let targets = worker_payload
                .get("new_device_instances")
                .and_then(Value::as_array);
            let changed = payload.get("changed").and_then(Value::as_array);
            let all_acknowledged = payload
                .get("all_writes_acknowledged")
                .and_then(Value::as_bool);
            let rows_match =
                current
                    .zip(targets)
                    .zip(changed)
                    .is_some_and(|((current, targets), changed)| {
                        current.len() == targets.len()
                            && changed.len() <= current.len()
                            && changed.iter().enumerate().all(|(index, row)| {
                                row.as_object().is_some_and(|fields| fields.len() == 2)
                                    && row.get("old_device_instance").and_then(Value::as_u64)
                                        == current[index].as_u64()
                                    && row.get("new_device_instance").and_then(Value::as_u64)
                                        == targets[index].as_u64()
                            })
                    });
            let all_readbacks_verified = payload
                .get("all_readbacks_verified")
                .and_then(Value::as_bool);
            let complete = all_acknowledged == Some(true)
                && all_readbacks_verified == Some(true)
                && payload.as_object().is_some_and(|fields| {
                    fields.len() == 3
                        && fields.contains_key("changed")
                        && fields.contains_key("all_writes_acknowledged")
                        && fields.contains_key("all_readbacks_verified")
                })
                && changed
                    .is_some_and(|rows| current.is_some_and(|sources| rows.len() == sources.len()));
            let partial = all_acknowledged == Some(false)
                && all_readbacks_verified != Some(true)
                && payload.as_object().is_some_and(|fields| {
                    fields.keys().all(|key| {
                        matches!(
                            key.as_str(),
                            "changed"
                                | "all_writes_acknowledged"
                                | "all_readbacks_verified"
                                | "failed_index"
                                | "reconciliation_required"
                                | "failure_code"
                                | "error_class"
                                | "error_code"
                                | "abort_or_reject_reason"
                        )
                    })
                })
                && payload
                    .get("all_readbacks_verified")
                    .is_none_or(Value::is_boolean)
                && payload
                    .get("reconciliation_required")
                    .and_then(Value::as_bool)
                    == Some(true)
                && payload
                    .get("failure_code")
                    .and_then(Value::as_str)
                    .is_some_and(|code| !code.is_empty())
                && payload.get("failed_index").and_then(Value::as_u64)
                    == changed.map(|rows| rows.len() as u64)
                && current.zip(changed).is_some_and(|(current, changed)| {
                    changed.len() < current.len()
                        && payload
                            .get("failed_index")
                            .and_then(Value::as_u64)
                            .is_some_and(|index| index < current.len() as u64)
                })
                && ["error_class", "error_code", "abort_or_reject_reason"]
                    .iter()
                    .all(|key| payload.get(*key).is_none_or(Value::is_u64));
            if !rows_match || !(complete || partial) {
                return Err("bacnet_change_device_ids_result_invalid");
            }
        }
        "time_synchronized" => {
            let requested_mode = worker_payload.get("mode").and_then(Value::as_str);
            let requested_scope = worker_payload.get("scope").and_then(Value::as_str);
            if payload.as_object().is_none_or(|fields| fields.len() != 2)
                || payload.get("mode").and_then(Value::as_str) != requested_mode
                || payload.get("scope").and_then(Value::as_str) != requested_scope
                || !matches!(requested_mode, Some("local" | "utc"))
                || !matches!(
                    requested_scope,
                    Some("local_network_ports" | "global_broadcast")
                )
            {
                return Err("bacnet_time_synchronization_result_invalid");
            }
        }
        "who_has_result" => {
            let results = payload.get("results").and_then(Value::as_array);
            let truncated = payload.get("truncated").and_then(Value::as_bool);
            let response_window_ms = payload.get("response_window_ms").and_then(Value::as_u64);
            let valid_rows = results.is_some_and(|rows| {
                rows.len() <= 128
                    && rows.iter().all(|row| {
                        row.get("device_instance")
                            .and_then(Value::as_u64)
                            .is_some_and(|v| v <= 4_194_302)
                            && row
                                .get("object_type")
                                .and_then(Value::as_u64)
                                .is_some_and(|v| v <= 1023)
                            && row
                                .get("object_instance")
                                .and_then(Value::as_u64)
                                .is_some_and(|v| v <= 4_194_302)
                            && row
                                .get("object_name")
                                .and_then(Value::as_str)
                                .is_some_and(|v| !v.is_empty() && v.len() <= 255)
                            && row
                                .get("source_network")
                                .and_then(Value::as_u64)
                                .is_some_and(|v| v <= u16::MAX as u64)
                            && row
                                .get("source_mac_length")
                                .and_then(Value::as_u64)
                                .is_some_and(|v| v <= 7)
                            && row
                                .get("source_mac_hex")
                                .and_then(Value::as_str)
                                .is_some_and(|v| {
                                    v.len() <= 14
                                        && v.len() % 2 == 0
                                        && v.bytes().all(|b| b.is_ascii_hexdigit())
                                })
                            && row
                                .get("source_address_hex")
                                .and_then(Value::as_str)
                                .is_some_and(|v| {
                                    v.len() <= 14
                                        && v.len() % 2 == 0
                                        && v.bytes().all(|b| b.is_ascii_hexdigit())
                                })
                            && row
                                .get("source_address")
                                .and_then(Value::as_str)
                                .is_some_and(|v| {
                                    !v.is_empty()
                                        && v.len() <= 95
                                        && v.bytes().all(|b| b.is_ascii_graphic())
                                })
                    })
            });
            let requested_response_window_ms = worker_payload
                .get("response_window_ms")
                .and_then(Value::as_u64);
            if results.is_none()
                || truncated.is_none()
                || response_window_ms.is_none_or(|v| !(100..=30_000).contains(&v))
                || response_window_ms != requested_response_window_ms
                || !valid_rows
            {
                return Err("bacnet_who_has_result_invalid");
            }
        }
        "point_array_elements_result" => {
            let (object_type, object_instance) =
                expected_object.ok_or("bacnet_array_target_missing")?;
            let property_id =
                expected_array_property.ok_or("bacnet_array_property_expectation_missing")?;
            let elements = payload.get("elements").and_then(Value::as_array);
            let element_count = payload.get("element_count").and_then(Value::as_u64);
            let elements_valid = elements.is_some_and(|rows| {
                element_count == Some(rows.len() as u64)
                    && rows.iter().enumerate().all(|(index, row)| {
                        let status = row.get("status").and_then(Value::as_str);
                        row.get("object_type").and_then(Value::as_u64) == Some(object_type)
                            && row.get("object_instance").and_then(Value::as_u64)
                                == Some(object_instance)
                            && row.get("array_index").and_then(Value::as_u64)
                                == Some(index as u64 + 1)
                            && matches!(
                                status,
                                Some("success" | "read_error" | "property_error" | "decode_error")
                            )
                            && (status != Some("success")
                                || row.get("typed_value").is_some_and(Value::is_object))
                    })
            });
            if payload.get("object_type").and_then(Value::as_u64) != Some(object_type)
                || payload.get("object_instance").and_then(Value::as_u64) != Some(object_instance)
                || payload.get("property_id").and_then(Value::as_u64) != Some(property_id)
                || element_count.is_none_or(|count| count > 1024)
                || !elements_valid
            {
                return Err("bacnet_point_array_elements_result_invalid");
            }
        }
        "point_property_discovery_result" => {
            let properties = payload.get("properties").and_then(Value::as_array);
            let (object_type, object_instance) =
                expected_object.ok_or("bacnet_point_discover_target_missing")?;
            if payload.get("object_type").and_then(Value::as_u64) != Some(object_type)
                || payload.get("object_instance").and_then(Value::as_u64) != Some(object_instance)
                || payload
                    .get("metadata_name")
                    .and_then(Value::as_str)
                    .is_none()
                || payload.get("strategy").and_then(Value::as_str).is_none()
                || properties.is_none_or(|items| {
                    items.is_empty()
                        || items.len() > 8192
                        || !items.iter().all(|item| {
                            item.get("property_id").and_then(Value::as_u64).is_some()
                                && item.get("status").and_then(Value::as_str).is_some()
                                && item.get("object").is_some_and(|object| {
                                    object.get("object_type").and_then(Value::as_u64)
                                        == Some(object_type)
                                        && object.get("object_instance").and_then(Value::as_u64)
                                            == Some(object_instance)
                                })
                        })
                })
            {
                return Err("bacnet_point_discover_result_invalid");
            }
        }
        _ => return Err("bacnet_point_worker_kind_invalid"),
    }
    Ok(serde_json::json!({
        "worker_id": worker_id,
        "runtime_generation": binding.generation,
        "result": payload
    }))
}

fn discovery_observation_protocol_for_driver(driver_id: &str) -> Option<&'static str> {
    match driver_id {
        "modbus-tcp" | "modbus-rtu" => Some("modbus"),
        "bacnet-ip" => Some("bacnet"),
        _ => None,
    }
}

fn stamp_discovery_observation_time(observations: &mut [Value], observed_at_unix_ms: u64) {
    for observation in observations {
        if let Some(fields) = observation.as_object_mut() {
            fields.insert(
                "observed_at_unix_ms".to_owned(),
                Value::from(observed_at_unix_ms),
            );
        }
    }
}

fn stamp_discovery_observation_origin(
    observations: &[Value],
    origin: DeviceOrigin,
) -> Result<Vec<Value>, &'static str> {
    let origin = match origin {
        DeviceOrigin::Unknown => "unknown",
        DeviceOrigin::Simulator => "simulator",
        DeviceOrigin::RealDevice => "real_device",
    };
    let mut stamped = Vec::with_capacity(observations.len());
    for observation in observations {
        let mut observation = observation.clone();
        let object = observation
            .as_object_mut()
            .ok_or("driver_discovery_observation_contract_invalid")?;
        // The native Worker contract has exactly seven fields. In particular,
        // it cannot assert or override trusted provenance.
        if object.len() != 7 || object.contains_key("origin") {
            return Err("driver_discovery_observation_contract_invalid");
        }
        object.insert("origin".to_owned(), Value::String(origin.to_owned()));
        stamped.push(observation);
    }
    Ok(stamped)
}

impl HostControlRequest {
    /// Parse one JSON body. Unknown envelope/payload fields are rejected so a
    /// newer client cannot silently smuggle unreviewed options into v1.
    pub fn parse(bytes: &[u8]) -> Result<Self, HostControlError> {
        if bytes.is_empty() || bytes.len() > MAX_HOST_CONTROL_FRAME_BYTES {
            return Err(HostControlError::FrameTooLarge);
        }
        let value: Value =
            serde_json::from_slice(bytes).map_err(|_| HostControlError::InvalidJson)?;
        let object = value.as_object().ok_or(HostControlError::InvalidEnvelope)?;
        if object.len() != 5
            || !["contract", "version", "request_id", "operation", "payload"]
                .iter()
                .all(|key| object.contains_key(*key))
        {
            return Err(HostControlError::InvalidEnvelope);
        }
        if object.get("contract").and_then(Value::as_str) != Some(HOST_CONTROL_CONTRACT) {
            return Err(HostControlError::UnsupportedContract);
        }
        let version = object
            .get("version")
            .and_then(Value::as_u64)
            .filter(|value| {
                *value == HOST_CONTROL_VERSION || *value == HOST_CONTROL_MUTATION_VERSION
            })
            .ok_or(HostControlError::UnsupportedVersion)?;
        let request_id = object
            .get("request_id")
            .and_then(Value::as_str)
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 128
                    && value.bytes().all(|byte| byte.is_ascii_graphic())
            })
            .ok_or(HostControlError::InvalidRequestId)?
            .to_owned();
        let operation = object
            .get("operation")
            .and_then(Value::as_str)
            .ok_or(HostControlError::UnknownOperation)?;
        let payload = object
            .get("payload")
            .and_then(Value::as_object)
            .ok_or(HostControlError::InvalidPayload)?;

        let operation = match operation {
            "station_point_snapshot_page"
                if (version == HOST_CONTROL_VERSION
                    || version == HOST_CONTROL_MUTATION_VERSION)
                    && payload.len() == 2
                    && payload.contains_key("station_id")
                    && payload.contains_key("point_ids") =>
            {
                let station_id = payload
                    .get("station_id")
                    .and_then(Value::as_str)
                    .filter(|value| {
                        !value.trim().is_empty()
                            && value.len() <= 128
                            && value.bytes().all(|byte| byte.is_ascii_graphic())
                    })
                    .ok_or(HostControlError::InvalidPayload)?
                    .to_owned();
                let values = payload
                    .get("point_ids")
                    .and_then(Value::as_array)
                    .filter(|values| !values.is_empty() && values.len() <= 4096)
                    .ok_or(HostControlError::InvalidPayload)?;
                let mut point_ids = Vec::with_capacity(values.len());
                let mut unique = std::collections::BTreeSet::new();
                for value in values {
                    let point_id = value
                        .as_str()
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 256
                                && !value.bytes().any(|byte| byte.is_ascii_control())
                        })
                        .ok_or(HostControlError::InvalidPayload)?;
                    if !unique.insert(point_id) {
                        return Err(HostControlError::InvalidPayload);
                    }
                    point_ids.push(point_id.to_owned());
                }
                HostControlOperation::StationPointSnapshotPage {
                    station_id,
                    point_ids,
                }
            }
            "ping" | "list_workers"
                if payload.is_empty()
                    && (version == HOST_CONTROL_VERSION
                        || version == HOST_CONTROL_MUTATION_VERSION) =>
            {
                if operation == "ping" {
                    HostControlOperation::Ping
                } else {
                    HostControlOperation::ListWorkers
                }
            }
            "station_worker_inventory"
                if (version == HOST_CONTROL_VERSION
                    || version == HOST_CONTROL_MUTATION_VERSION)
                    && payload.len() == 3
                    && ["installation_id", "project_id", "station_id"]
                        .iter()
                        .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                HostControlOperation::StationWorkerInventory {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                }
            }
            "worker_status"
                if (version == HOST_CONTROL_VERSION
                    || version == HOST_CONTROL_MUTATION_VERSION)
                    && payload.len() == 1
                    && payload.contains_key("worker_id") =>
            {
                let worker_id = payload
                    .get("worker_id")
                    .and_then(Value::as_str)
                    .filter(|value| {
                        !value.trim().is_empty()
                            && value.len() <= 128
                            && value.bytes().all(|byte| !byte.is_ascii_control())
                    })
                    .ok_or(HostControlError::InvalidPayload)?;
                HostControlOperation::WorkerStatus {
                    worker_id: worker_id.to_owned(),
                }
            }
            "register_driver_instance"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 1
                    && payload.contains_key("descriptor") =>
            {
                let descriptor = DriverInstanceDescriptor::parse(
                    payload
                        .get("descriptor")
                        .ok_or(HostControlError::InvalidPayload)?,
                )
                .map_err(|_| HostControlError::InvalidPayload)?;
                HostControlOperation::RegisterDriverInstance { descriptor }
            }
            "register_driver_instance" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "register_driver_instance" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }
            "provision_driver_instance"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 6
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "manifest_id",
                        "manifest_sha256",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let manifest_sha256 = payload
                    .get("manifest_sha256")
                    .and_then(Value::as_str)
                    .filter(|value| {
                        value.len() == 64
                            && value.bytes().all(|byte| byte.is_ascii_hexdigit())
                            && value.bytes().all(|byte| !byte.is_ascii_uppercase())
                    })
                    .ok_or(HostControlError::InvalidPayload)?
                    .to_owned();
                HostControlOperation::ProvisionDriverInstance {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    manifest_id: identifier("manifest_id")?,
                    manifest_sha256,
                }
            }
            "provision_driver_instance" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "provision_driver_instance" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }
            "discover_driver_instance"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 5
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "probe",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let probe = payload
                    .get("probe")
                    .filter(|value| value.is_object())
                    .cloned()
                    .ok_or(HostControlError::InvalidPayload)?;
                validate_discovery_probe(&probe)?;
                HostControlOperation::DiscoverDriverInstance {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    probe,
                }
            }
            "discover_driver_instance" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "discover_driver_instance" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }

            "who_has_bacnet_objects"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 5
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "probe",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let probe = payload
                    .get("probe")
                    .filter(|value| value.is_object())
                    .cloned()
                    .ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_who_has_probe(&probe)?;
                HostControlOperation::WhoHasBacnetObjects {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    probe,
                }
            }
            "who_has_bacnet_objects" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "who_has_bacnet_objects" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }

            "ows_get_event_information" | "ows_get_alarm_summary"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 5
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "probe",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload.get(key).and_then(Value::as_str)
                        .filter(|value| !value.trim().is_empty() && value.len() <= 128
                            && value.bytes().all(|byte| byte.is_ascii_graphic()))
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let probe = payload.get("probe").filter(|value| value.is_object())
                    .cloned().ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_ows_event_query_probe(&probe, operation)?;
                HostControlOperation::BacnetOwsEventQuery {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    operation: operation.to_owned(),
                    probe,
                }
            }
            "read_history"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 5
                    && [
                        "installation_id", "project_id", "station_id",
                        "driver_instance_id", "probe",
                    ].iter().all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload.get(key).and_then(Value::as_str)
                        .filter(|value| !value.trim().is_empty() && value.len() <= 128
                            && value.bytes().all(|byte| byte.is_ascii_graphic()))
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let probe = payload.get("probe").filter(|value| value.is_object())
                    .cloned().ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_event_log_read_range_probe(&probe)?;
                HostControlOperation::BacnetEventLogReadRange {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    probe,
                }
            }
            "read_history" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "read_history" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }

            "ows_get_event_information" | "ows_get_alarm_summary"
                if version == HOST_CONTROL_VERSION =>
            {
                return Err(HostControlError::UnknownOperation)
            }
            "ows_get_event_information" | "ows_get_alarm_summary"
                if version == HOST_CONTROL_MUTATION_VERSION =>
            {
                return Err(HostControlError::InvalidPayload)
            }

            "time_synchronize_bacnet_device"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 6
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "session_token",
                        "probe",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let session_token = identifier("session_token")?;
                if session_token.len() != 64
                    || !session_token.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(HostControlError::InvalidPayload);
                }
                let probe = payload
                    .get("probe")
                    .filter(|value| value.is_object())
                    .cloned()
                    .ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_time_sync_probe(&probe)?;
                HostControlOperation::TimeSynchronizeBacnetDevice {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    session_token,
                    probe,
                }
            }
            "time_synchronize_bacnet_device" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "time_synchronize_bacnet_device" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }

            "change_bacnet_device_ids"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 6
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "session_token",
                        "probe",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let session_token = identifier("session_token")?;
                if session_token.len() != 64
                    || !session_token.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(HostControlError::InvalidPayload);
                }
                let probe = payload
                    .get("probe")
                    .filter(|value| value.is_object())
                    .cloned()
                    .ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_change_device_ids_probe(&probe)?;
                HostControlOperation::ChangeBacnetDeviceIds {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    session_token,
                    probe,
                }
            }
            "change_bacnet_device_ids" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "change_bacnet_device_ids" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }

            "learn_bacnet_points"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 8
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "device_instance",
                        "timeout_ms",
                        "offset",
                        "limit",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let device_instance = payload
                    .get("device_instance")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let timeout_ms = payload
                    .get("timeout_ms")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let offset = payload
                    .get("offset")
                    .and_then(Value::as_u64)
                    .filter(|value| *value < 4096)
                    .ok_or(HostControlError::InvalidPayload)?;
                let limit = payload
                    .get("limit")
                    .and_then(Value::as_u64)
                    .filter(|value| (1..=40).contains(value))
                    .ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_point_probe(device_instance, timeout_ms, None, None)?;
                HostControlOperation::LearnBacnetPoints {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    device_instance,
                    timeout_ms,
                    offset,
                    limit,
                }
            }
            "discover_bacnet_point"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 8
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "device_instance",
                        "object_type",
                        "object_instance",
                        "timeout_ms",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let device_instance = payload
                    .get("device_instance")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let object_type = payload
                    .get("object_type")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let object_instance = payload
                    .get("object_instance")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let timeout_ms = payload
                    .get("timeout_ms")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_point_probe(
                    device_instance,
                    timeout_ms,
                    Some(object_type),
                    Some(object_instance),
                )?;
                HostControlOperation::DiscoverBacnetPoint {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    device_instance,
                    object_type,
                    object_instance,
                    timeout_ms,
                }
            }
            "discover_bacnet_schedules" if version == HOST_CONTROL_MUTATION_VERSION => {
                if payload.len() != 8
                    || ![
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "device_instance",
                        "timeout_ms",
                        "offset",
                        "limit",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key))
                {
                    return Err(HostControlError::InvalidPayload);
                }
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let device_instance = payload
                    .get("device_instance")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let timeout_ms = payload
                    .get("timeout_ms")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let offset = payload
                    .get("offset")
                    .and_then(Value::as_u64)
                    .filter(|value| *value <= 4096)
                    .ok_or(HostControlError::InvalidPayload)?;
                let limit = payload
                    .get("limit")
                    .and_then(Value::as_u64)
                    .filter(|value| (1..=32).contains(value))
                    .ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_point_probe(device_instance, timeout_ms, None, None)?;
                HostControlOperation::DiscoverBacnetSchedules {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    device_instance,
                    timeout_ms,
                    offset,
                    limit,
                }
            }
            "read_bacnet_schedule_details"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 9
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "device_instance",
                        "object_instance",
                        "timeout_ms",
                        "exception_offset",
                        "exception_limit",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let device_instance = payload
                    .get("device_instance")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let object_instance = payload
                    .get("object_instance")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let timeout_ms = payload
                    .get("timeout_ms")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let exception_offset = payload
                    .get("exception_offset")
                    .and_then(Value::as_u64)
                    .filter(|value| *value <= 512)
                    .ok_or(HostControlError::InvalidPayload)?;
                let exception_limit = payload
                    .get("exception_limit")
                    .and_then(Value::as_u64)
                    .filter(|value| (1..=16).contains(value))
                    .ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_point_probe(
                    device_instance,
                    timeout_ms,
                    Some(17),
                    Some(object_instance),
                )?;
                HostControlOperation::ReadBacnetScheduleDetails {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    device_instance,
                    object_instance,
                    timeout_ms,
                    exception_offset,
                    exception_limit,
                }
            }
            "read_bacnet_calendar_details"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 9
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "device_instance",
                        "object_instance",
                        "timeout_ms",
                        "offset",
                        "limit",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let number = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let device_instance = number("device_instance")?;
                let object_instance = number("object_instance")?;
                let timeout_ms = number("timeout_ms")?;
                let offset = number("offset")?;
                let limit = number("limit")?;
                if offset > 512 || !(1..=16).contains(&limit) {
                    return Err(HostControlError::InvalidPayload);
                }
                validate_bacnet_point_probe(
                    device_instance,
                    timeout_ms,
                    Some(6),
                    Some(object_instance),
                )?;
                HostControlOperation::ReadBacnetCalendarDetails {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    device_instance,
                    object_instance,
                    timeout_ms,
                    offset,
                    limit,
                }
            }
            "discover_bacnet_point_array_elements"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 9
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "device_instance",
                        "object_type",
                        "object_instance",
                        "property_id",
                        "timeout_ms",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let number = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let device_instance = number("device_instance")?;
                let object_type = number("object_type")?;
                let object_instance = number("object_instance")?;
                let property_id = number("property_id")?;
                let timeout_ms = number("timeout_ms")?;
                validate_bacnet_point_probe(
                    device_instance,
                    timeout_ms,
                    Some(object_type),
                    Some(object_instance),
                )?;
                if property_id > 4_194_303 {
                    return Err(HostControlError::InvalidPayload);
                }
                HostControlOperation::DiscoverBacnetPointArrayElements {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    device_instance,
                    object_type,
                    object_instance,
                    property_id,
                    timeout_ms,
                }
            }
            "bacnet_cov_subscription" if version == HOST_CONTROL_MUTATION_VERSION => {
                if !(14..=17).contains(&payload.len())
                    || ![
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "session_token",
                        "request_id",
                        "operation",
                        "device_instance",
                        "object_type",
                        "object_instance",
                        "process_identifier",
                        "confirmed",
                        "lifetime_seconds",
                        "timeout_ms",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key))
                    || payload.keys().any(|key| {
                        !matches!(
                            key.as_str(),
                            "installation_id"
                                | "project_id"
                                | "station_id"
                                | "driver_instance_id"
                                | "session_token"
                                | "request_id"
                                | "operation"
                                | "device_instance"
                                | "object_type"
                                | "object_instance"
                                | "process_identifier"
                                | "property_id"
                                | "array_index"
                                | "cov_increment"
                                | "confirmed"
                                | "lifetime_seconds"
                                | "timeout_ms"
                        )
                    })
                {
                    return Err(HostControlError::InvalidPayload);
                }
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let number = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let session_token = identifier("session_token")?;
                if session_token.len() != 64
                    || !session_token.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(HostControlError::InvalidPayload);
                }
                let request_id = number("request_id")?;
                let operation = payload
                    .get("operation")
                    .and_then(Value::as_str)
                    .filter(|value| matches!(*value, "subscribe" | "renew" | "unsubscribe"))
                    .map(str::to_owned)
                    .ok_or(HostControlError::InvalidPayload)?;
                let device_instance = number("device_instance")?;
                let object_type = number("object_type")?;
                let object_instance = number("object_instance")?;
                let process_identifier = number("process_identifier")?;
                let confirmed = payload
                    .get("confirmed")
                    .and_then(Value::as_bool)
                    .ok_or(HostControlError::InvalidPayload)?;
                let lifetime_seconds = number("lifetime_seconds")?;
                let timeout_ms = number("timeout_ms")?;
                let property_id = payload
                    .get("property_id")
                    .map(|_| number("property_id"))
                    .transpose()?;
                let array_index = payload
                    .get("array_index")
                    .map(|_| number("array_index"))
                    .transpose()?;
                let cov_increment = payload
                    .get("cov_increment")
                    .map(|_| {
                        let value = payload
                            .get("cov_increment")
                            .and_then(Value::as_f64)
                            .ok_or(HostControlError::InvalidPayload)?;
                        if !value.is_finite() || value < 0.0 || value > f64::from(f32::MAX) {
                            return Err(HostControlError::InvalidPayload);
                        }
                        let real = value as f32;
                        if value > 0.0 && real == 0.0 {
                            return Err(HostControlError::InvalidPayload);
                        }
                        crate::bacnet_client_cov::CovIncrement::new(real)
                            .map_err(|_| HostControlError::InvalidPayload)
                    })
                    .transpose()?;
                validate_bacnet_point_probe(
                    device_instance,
                    timeout_ms,
                    Some(object_type),
                    Some(object_instance),
                )?;
                if request_id == 0
                    || request_id > u64::from(u8::MAX)
                    || device_instance > 4_194_302
                    || object_instance > 4_194_303
                    || process_identifier > u64::from(u32::MAX)
                    || lifetime_seconds > 86_400
                    || timeout_ms > crate::bacnet_client_cov::REQUEST_TIMEOUT_MS
                    || (operation == "unsubscribe" && lifetime_seconds != 0)
                    || (operation == "renew" && lifetime_seconds == 0)
                    || property_id.is_some_and(|value| value > 4_194_303)
                    || array_index.is_some_and(|value| value > u64::from(u32::MAX))
                    || (array_index.is_some() && property_id.is_none())
                    || (cov_increment.is_some()
                        && (property_id.is_none() || operation == "unsubscribe"))
                {
                    return Err(HostControlError::InvalidPayload);
                }
                HostControlOperation::BacnetCovSubscription {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    session_token,
                    request_id,
                    operation,
                    device_instance,
                    object_type,
                    object_instance,
                    process_identifier,
                    property_id,
                    array_index,
                    cov_increment,
                    confirmed,
                    lifetime_seconds,
                    timeout_ms,
                }
            }
            "bacnet_cov_subscription_status"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 6
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "session_token",
                        "request_id",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key))
                    && payload.keys().all(|key| {
                        matches!(
                            key.as_str(),
                            "installation_id"
                                | "project_id"
                                | "station_id"
                                | "driver_instance_id"
                                | "session_token"
                                | "request_id"
                        )
                    }) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let session_token = identifier("session_token")?;
                if session_token.len() != 64
                    || !session_token.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(HostControlError::InvalidPayload);
                }
                let request_id = payload
                    .get("request_id")
                    .and_then(Value::as_u64)
                    .filter(|value| (1..=u64::from(u8::MAX)).contains(value))
                    .ok_or(HostControlError::InvalidPayload)?;
                HostControlOperation::BacnetCovSubscriptionStatus {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    session_token,
                    request_id,
                }
            }
            "read_bacnet_point"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 10
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "device_instance",
                        "object_type",
                        "object_instance",
                        "property_id",
                        "array_index",
                        "timeout_ms",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let number = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let device_instance = number("device_instance")?;
                let object_type = number("object_type")?;
                let object_instance = number("object_instance")?;
                let property_id = number("property_id")?;
                let array_index = number("array_index")?;
                let timeout_ms = number("timeout_ms")?;
                validate_bacnet_point_probe(
                    device_instance,
                    timeout_ms,
                    Some(object_type),
                    Some(object_instance),
                )?;
                if device_instance > 4_194_302
                    || object_instance > 4_194_302
                    || property_id > 4_194_303
                    || array_index > u64::from(u32::MAX)
                {
                    return Err(HostControlError::InvalidPayload);
                }
                HostControlOperation::ReadBacnetPoint {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    device_instance,
                    object_type,
                    object_instance,
                    property_id,
                    array_index,
                    timeout_ms,
                }
            }
            "grant_bacnet_command_lease"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 8
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "session_token",
                        "point_ids",
                        "allowed_priorities",
                        "duration_ms",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|b| b.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let session_token = identifier("session_token")?;
                if session_token.len() != 64
                    || !session_token.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(HostControlError::InvalidPayload);
                }
                let point_values = payload
                    .get("point_ids")
                    .and_then(Value::as_array)
                    .filter(|values| !values.is_empty() && values.len() <= 128)
                    .ok_or(HostControlError::InvalidPayload)?;
                let mut point_ids = Vec::with_capacity(point_values.len());
                let mut unique = std::collections::BTreeSet::new();
                for value in point_values {
                    let point = value
                        .as_str()
                        .filter(|v| {
                            !v.trim().is_empty()
                                && v.len() <= 128
                                && v.bytes().all(|b| b.is_ascii_graphic())
                        })
                        .ok_or(HostControlError::InvalidPayload)?
                        .to_owned();
                    if !unique.insert(point.clone()) {
                        return Err(HostControlError::InvalidPayload);
                    }
                    point_ids.push(point);
                }
                let priority_values = payload
                    .get("allowed_priorities")
                    .and_then(Value::as_array)
                    .filter(|values| !values.is_empty() && values.len() <= 16)
                    .ok_or(HostControlError::InvalidPayload)?;
                let mut allowed_priorities = Vec::with_capacity(priority_values.len());
                let mut priority_set = std::collections::BTreeSet::new();
                for value in priority_values {
                    let priority = value
                        .as_u64()
                        .and_then(|v| u8::try_from(v).ok())
                        .filter(|v| (1..=16).contains(v))
                        .ok_or(HostControlError::InvalidPayload)?;
                    if !priority_set.insert(priority) {
                        return Err(HostControlError::InvalidPayload);
                    }
                    allowed_priorities.push(priority);
                }
                let duration_ms = payload
                    .get("duration_ms")
                    .and_then(Value::as_u64)
                    .filter(|v| (1_000..=300_000).contains(v))
                    .ok_or(HostControlError::InvalidPayload)?;
                HostControlOperation::GrantBacnetCommandLease {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    session_token,
                    point_ids,
                    allowed_priorities,
                    duration_ms,
                }
            }
            "renew_bacnet_command_lease"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 8
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "session_token",
                        "lease_id",
                        "point_id",
                        "duration_ms",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|v| {
                            !v.trim().is_empty()
                                && v.len() <= 128
                                && v.bytes().all(|b| b.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let session_token = identifier("session_token")?;
                if session_token.len() != 64
                    || !session_token.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(HostControlError::InvalidPayload);
                }
                let duration_ms = payload
                    .get("duration_ms")
                    .and_then(Value::as_u64)
                    .filter(|v| (1_000..=300_000).contains(v))
                    .ok_or(HostControlError::InvalidPayload)?;
                HostControlOperation::RenewBacnetCommandLease {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    session_token,
                    lease_id: identifier("lease_id")?,
                    point_id: identifier("point_id")?,
                    duration_ms,
                }
            }
            "revoke_bacnet_command_lease"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 6
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "session_token",
                        "lease_id",
                        "point_id",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|v| {
                            !v.trim().is_empty()
                                && v.len() <= 128
                                && v.bytes().all(|b| b.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let session_token = identifier("session_token")?;
                if session_token.len() != 64
                    || !session_token.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(HostControlError::InvalidPayload);
                }
                HostControlOperation::RevokeBacnetCommandLease {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    session_token,
                    lease_id: identifier("lease_id")?,
                    point_id: identifier("point_id")?,
                }
            }
            "write_bacnet_point"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 14
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "session_token",
                        "point_id",
                        "device_instance",
                        "object_type",
                        "object_instance",
                        "property_id",
                        "array_index",
                        "priority",
                        "value",
                        "timeout_ms",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let number = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let device_instance = number("device_instance")?;
                let object_type = number("object_type")?;
                let object_instance = number("object_instance")?;
                let property_id = number("property_id")?;
                let array_index = number("array_index")?;
                let priority = number("priority")?;
                let timeout_ms = number("timeout_ms")?;
                let value = payload
                    .get("value")
                    .cloned()
                    .ok_or(HostControlError::InvalidPayload)?;
                let kind = value.get("kind").and_then(Value::as_str);
                let typed_value = value.get("value").ok_or(HostControlError::InvalidPayload)?;
                let valid_value = (kind == Some("null")
                    && typed_value.is_null()
                    && matches!(object_type, 1 | 2 | 4 | 5 | 14 | 19))
                    || match object_type {
                        1 | 2 => {
                            kind == Some("real") && typed_value.as_f64().is_some_and(f64::is_finite)
                        }
                        4 | 5 => kind == Some("boolean") && typed_value.is_boolean(),
                        14 | 19 => {
                            // Niagara's MultiStateOutput/MultiStateValue
                            // Present_Value is a 1-based state ordinal. The C
                            // Worker also validates it against Number_Of_States.
                            kind == Some("enumerated")
                                && typed_value.as_u64().is_some_and(|number| number >= 1)
                        }
                        _ => false,
                    };
                validate_bacnet_point_probe(
                    device_instance,
                    timeout_ms,
                    Some(object_type),
                    Some(object_instance),
                )?;
                if device_instance > 4_194_302
                    || object_instance > 4_194_302
                    || property_id != 85
                    || array_index != u64::from(u32::MAX)
                    || !(1..=16).contains(&priority)
                    || !valid_value
                    || value.as_object().is_none_or(|fields| fields.len() != 2)
                {
                    return Err(HostControlError::InvalidPayload);
                }
                let session_token = identifier("session_token")?;
                if session_token.len() != 64
                    || !session_token.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(HostControlError::InvalidPayload);
                }
                HostControlOperation::WriteBacnetPoint {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    session_token,
                    point_id: identifier("point_id")?,
                    device_instance,
                    object_type,
                    object_instance,
                    property_id,
                    array_index,
                    priority,
                    value,
                    timeout_ms,
                }
            }
            "poll_bacnet_batch"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 9
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "network_number",
                        "device_instance",
                        "use_rpm",
                        "items",
                        "timeout_ms",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let number = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let network_number = number("network_number")?;
                let device_instance = number("device_instance")?;
                let timeout_ms = number("timeout_ms")?;
                if network_number == 0 || network_number >= u64::from(u16::MAX) {
                    return Err(HostControlError::InvalidPayload);
                }
                let use_rpm = payload
                    .get("use_rpm")
                    .and_then(Value::as_bool)
                    .ok_or(HostControlError::InvalidPayload)?;
                let items = payload
                    .get("items")
                    .and_then(Value::as_array)
                    .filter(|items| !items.is_empty() && items.len() <= 128)
                    .ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_point_probe(device_instance, timeout_ms, None, None)?;
                if device_instance > 4_194_302 {
                    return Err(HostControlError::InvalidPayload);
                }
                let mut point_ids = std::collections::BTreeSet::new();
                for item in items {
                    let fields = item.as_object().ok_or(HostControlError::InvalidPayload)?;
                    if fields.len() != 5 {
                        return Err(HostControlError::InvalidPayload);
                    }
                    let point_id = item
                        .get("point_id")
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .ok_or(HostControlError::InvalidPayload)?;
                    let object_type = item
                        .get("object_type")
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)?;
                    let object_instance = item
                        .get("object_instance")
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)?;
                    let property_id = item
                        .get("property_id")
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)?;
                    let array_index = item
                        .get("array_index")
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)?;
                    if object_type >= 64
                        || object_instance > 4_194_302
                        || property_id > 4_194_303
                        || array_index > u64::from(u32::MAX)
                        || !point_ids.insert(point_id.to_owned())
                    {
                        return Err(HostControlError::InvalidPayload);
                    }
                }
                HostControlOperation::PollBacnetBatch {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    network_number: u16::try_from(network_number)
                        .map_err(|_| HostControlError::InvalidPayload)?,
                    device_instance,
                    use_rpm,
                    items: items.to_vec(),
                    timeout_ms,
                }
            }
            "read_bacnet_history"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && (10..=12).contains(&payload.len())
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "device_instance",
                        "object_type",
                        "object_instance",
                        "first_sequence",
                        "count",
                        "timeout_ms",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key))
                    && payload.keys().all(|key| {
                        matches!(
                            key.as_str(),
                            "installation_id"
                                | "project_id"
                                | "station_id"
                                | "driver_instance_id"
                                | "device_instance"
                                | "object_type"
                                | "object_instance"
                                | "first_sequence"
                                | "count"
                                | "range_mode"
                                | "reference_time"
                                | "timeout_ms"
                        )
                    }) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let number = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_u64)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let device_instance = number("device_instance")?;
                let object_type = number("object_type")?;
                let object_instance = number("object_instance")?;
                let first_sequence = number("first_sequence")?;
                let count = number("count")?;
                let range_mode = payload
                    .get("range_mode")
                    .map(|value| value.as_str().ok_or(HostControlError::InvalidPayload))
                    .transpose()?
                    .unwrap_or("sequence");
                let reference_time = payload.get("reference_time").cloned();
                let timeout_ms = number("timeout_ms")?;
                if !matches!(range_mode, "sequence" | "time")
                    || (range_mode == "time" && reference_time.is_none())
                {
                    return Err(HostControlError::InvalidPayload);
                }
                if let Some(reference_time) = reference_time.as_ref() {
                    validate_bacnet_history_reference_time(reference_time)?;
                }
                validate_bacnet_point_probe(
                    device_instance,
                    timeout_ms,
                    Some(object_type),
                    Some(object_instance),
                )?;
                if !matches!(object_type, 20 | 27)
                    || object_instance > 4_194_302
                    || first_sequence == 0
                    || first_sequence > u32::MAX as u64
                    || !(1..=512).contains(&count)
                {
                    return Err(HostControlError::InvalidPayload);
                }
                HostControlOperation::ReadBacnetHistory {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                    device_instance,
                    object_type,
                    object_instance,
                    first_sequence,
                    count,
                    range_mode: range_mode.to_owned(),
                    reference_time,
                    timeout_ms,
                }
            }
            "discover_bacnet_point_facets" | "check_bacnet_priority_array"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 8
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                        "device_instance",
                        "object_type",
                        "object_instance",
                        "timeout_ms",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                let device_instance = payload
                    .get("device_instance")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let object_type = payload
                    .get("object_type")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let object_instance = payload
                    .get("object_instance")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                let timeout_ms = payload
                    .get("timeout_ms")
                    .and_then(Value::as_u64)
                    .ok_or(HostControlError::InvalidPayload)?;
                validate_bacnet_point_probe(
                    device_instance,
                    timeout_ms,
                    Some(object_type),
                    Some(object_instance),
                )?;
                let scope = (
                    identifier("installation_id")?,
                    identifier("project_id")?,
                    identifier("station_id")?,
                    identifier("driver_instance_id")?,
                    device_instance,
                    object_type,
                    object_instance,
                    timeout_ms,
                );
                if operation == "discover_bacnet_point_facets" {
                    HostControlOperation::DiscoverBacnetPointFacets {
                        installation_id: scope.0,
                        project_id: scope.1,
                        station_id: scope.2,
                        driver_instance_id: scope.3,
                        device_instance: scope.4,
                        object_type: scope.5,
                        object_instance: scope.6,
                        timeout_ms: scope.7,
                    }
                } else {
                    HostControlOperation::CheckBacnetPriorityArray {
                        installation_id: scope.0,
                        project_id: scope.1,
                        station_id: scope.2,
                        driver_instance_id: scope.3,
                        device_instance: scope.4,
                        object_type: scope.5,
                        object_instance: scope.6,
                        timeout_ms: scope.7,
                    }
                }
            }
            "discover_bacnet_point_array_elements" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "discover_bacnet_point_array_elements" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }
            "discover_bacnet_point_facets" | "check_bacnet_priority_array"
                if version == HOST_CONTROL_VERSION =>
            {
                return Err(HostControlError::UnknownOperation)
            }
            "discover_bacnet_point_facets" | "check_bacnet_priority_array"
                if version == HOST_CONTROL_MUTATION_VERSION =>
            {
                return Err(HostControlError::InvalidPayload)
            }
            "learn_bacnet_points" | "discover_bacnet_point" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "learn_bacnet_points" | "discover_bacnet_point"
                if version == HOST_CONTROL_MUTATION_VERSION =>
            {
                return Err(HostControlError::InvalidPayload)
            }
            "start_driver_instance"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 4
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                HostControlOperation::StartDriverInstance {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                }
            }
            "start_driver_instance" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "start_driver_instance" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }
            "stop_driver_instance"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 4
                    && [
                        "installation_id",
                        "project_id",
                        "station_id",
                        "driver_instance_id",
                    ]
                    .iter()
                    .all(|key| payload.contains_key(*key)) =>
            {
                let identifier = |key: &str| {
                    payload
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| {
                            !value.trim().is_empty()
                                && value.len() <= 128
                                && value.bytes().all(|byte| byte.is_ascii_graphic())
                        })
                        .map(str::to_owned)
                        .ok_or(HostControlError::InvalidPayload)
                };
                HostControlOperation::StopDriverInstance {
                    installation_id: identifier("installation_id")?,
                    project_id: identifier("project_id")?,
                    station_id: identifier("station_id")?,
                    driver_instance_id: identifier("driver_instance_id")?,
                }
            }
            "stop_driver_instance" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "stop_driver_instance" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }
            "start_worker" | "stop_worker"
                if version == HOST_CONTROL_MUTATION_VERSION
                    && payload.len() == 1
                    && payload.contains_key("worker_id") =>
            {
                let worker_id = payload
                    .get("worker_id")
                    .and_then(Value::as_str)
                    .filter(|value| {
                        !value.trim().is_empty()
                            && value.len() <= 128
                            && value.bytes().all(|byte| !byte.is_ascii_control())
                    })
                    .ok_or(HostControlError::InvalidPayload)?
                    .to_owned();
                if operation == "start_worker" {
                    HostControlOperation::StartWorker { worker_id }
                } else {
                    HostControlOperation::StopWorker { worker_id }
                }
            }
            "start_worker" | "stop_worker" if version == HOST_CONTROL_VERSION => {
                return Err(HostControlError::UnknownOperation)
            }
            "start_worker" | "stop_worker" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }
            // Known BACnet mutations with malformed or forged payloads are
            // invalid requests, not unknown operations. Do not permit a caller
            // to substitute principal_id for the required session_token.
            "write_bacnet_point" if version == HOST_CONTROL_MUTATION_VERSION => {
                return Err(HostControlError::InvalidPayload)
            }
            "ping" | "list_workers" | "worker_status" => {
                return Err(HostControlError::InvalidPayload)
            }
            _ => return Err(HostControlError::UnknownOperation),
        };

        Ok(Self {
            version,
            request_id,
            operation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cov_status_requires_matching_station_request_id() {
        let result = serde_json::json!({"request_id": 17, "state": "pending"});
        assert!(bacnet_cov_status_request_matches(&result, 17));
        assert!(!bacnet_cov_status_request_matches(&result, 18));
        assert!(!bacnet_cov_status_request_matches(
            &serde_json::json!({"request_id": "17", "state": "pending"}),
            17,
        ));
    }

    #[test]
    fn cov_status_ipc_transport_failure_is_retried_without_failing_intent() {
        assert!(bacnet_cov_status_error_is_retryable(
            "bacnet_point_worker_command_failed"
        ));
        assert!(!bacnet_cov_status_error_is_retryable(
            "bacnet_cov_subscription_status_invalid"
        ));
        assert!(!bacnet_cov_status_error_is_retryable(
            "bacnet_cov_status_correlation_mismatch"
        ));
    }

    #[test]
    fn cov_ack_payload_rejects_unknown_operations_and_reserved_device_instances() {
        assert!(bacnet_cov_status_ack_payload_is_valid(&serde_json::json!({
            "operation": "subscribe",
            "device_instance": 4_194_302
        })));
        for operation in ["read", "write", "cancel"] {
            assert!(!bacnet_cov_status_ack_payload_is_valid(
                &serde_json::json!({
                    "operation": operation,
                    "device_instance": 123
                })
            ));
        }
        assert!(!bacnet_cov_status_ack_payload_is_valid(
            &serde_json::json!({
                "operation": "subscribe",
                "device_instance": 4_194_303
            })
        ));
        assert!(!bacnet_cov_status_ack_payload_is_valid(
            &serde_json::json!({
                "operation": "subscribe",
                "device_instance": "123"
            })
        ));
    }

    #[test]
    fn cov_ack_requires_matching_full_monitored_object_identity() {
        let key = crate::bacnet_client_cov::CovKey {
            driver_instance_id: "driver-1".into(),
            device_instance: 4001,
            object_type: 0,
            object_instance: 7,
            process_identifier: 3,
            property_identifier: Some(85),
            array_index: Some(2),
        };
        let result = serde_json::json!({
            "request_id": 17,
            "state": "acknowledged",
            "operation": "subscribe",
            "device_instance": 4001,
            "object_type": 0,
            "object_instance": 7,
            "process_identifier": 3,
            "property_subscription": true,
            "property_identifier": 85,
            "array_index": 2
        });
        assert!(bacnet_cov_ack_identity_matches(
            Some(&result),
            "subscribe",
            &key
        ));
        assert!(!bacnet_cov_ack_identity_matches(
            Some(&result),
            "renew",
            &key
        ));
        let mut wrong_object = result.clone();
        wrong_object["object_instance"] = serde_json::json!(8);
        assert!(!bacnet_cov_ack_identity_matches(
            Some(&wrong_object),
            "subscribe",
            &key
        ));
        let mut wrong_process = result.clone();
        wrong_process["process_identifier"] = serde_json::json!(4);
        assert!(!bacnet_cov_ack_identity_matches(
            Some(&wrong_process),
            "subscribe",
            &key
        ));
        let mut wrong_property = result.clone();
        wrong_property["property_identifier"] = serde_json::json!(111);
        assert!(!bacnet_cov_ack_identity_matches(
            Some(&wrong_property),
            "subscribe",
            &key
        ));
        let mut wrong_index = result.clone();
        wrong_index["array_index"] = serde_json::json!(3);
        assert!(!bacnet_cov_ack_identity_matches(
            Some(&wrong_index),
            "subscribe",
            &key
        ));
        assert!(!bacnet_cov_ack_identity_matches(None, "subscribe", &key));
    }

    #[test]
    fn bacnet_priority_array_absence_requires_exact_unknown_property_error() {
        assert!(bacnet_priority_array_state_is_valid(
            Some("present"),
            Some(true),
            Some(0),
            Some(0),
        ));
        assert!(bacnet_priority_array_state_is_valid(
            Some("absent"),
            Some(false),
            Some(2),
            Some(32),
        ));
        assert!(bacnet_priority_array_state_is_valid(
            Some("unknown"),
            Some(false),
            Some(2),
            Some(31),
        ));
        assert!(bacnet_priority_array_state_is_valid(
            Some("unknown"),
            Some(false),
            Some(0),
            Some(0),
        ));
        assert!(!bacnet_priority_array_state_is_valid(
            Some("absent"),
            Some(false),
            Some(2),
            Some(31),
        ));
        assert!(!bacnet_priority_array_state_is_valid(
            Some("absent"),
            Some(false),
            Some(1),
            Some(32),
        ));
        assert!(!bacnet_priority_array_state_is_valid(
            Some("absent"),
            Some(false),
            None,
            None,
        ));
        assert!(!bacnet_priority_array_state_is_valid(
            Some("unknown"),
            Some(false),
            Some(2),
            Some(32),
        ));
        assert!(!bacnet_priority_array_state_is_valid(
            Some("present"),
            Some(false),
            Some(0),
            Some(0),
        ));
    }

    #[test]
    fn quarantined_stop_retry_skips_only_already_removed_endpoint() {
        let quarantined = crate::host_instance_table::HostInstanceState::Quarantined;
        let active = crate::host_instance_table::HostInstanceState::Active;
        assert!(stop_can_skip_endpoint_fence(&quarantined, false, false));
        assert!(!stop_can_skip_endpoint_fence(&quarantined, true, false));
        assert!(!stop_can_skip_endpoint_fence(&quarantined, false, true));
        assert!(!stop_can_skip_endpoint_fence(&active, false, false));
    }

    #[test]
    fn final_bacnet_admission_rejects_latest_station_contract_changes_before_dispatch() {
        let request = CommandRequest {
            command_id: "cmd-final".into(),
            principal_id: "operator-1".into(),
            station_id: "station-1".into(),
            point_id: "ahu.fan.enable".into(),
            operation: CommandOperation::Write,
            generation: 7,
            fencing_epoch: 3,
            value: CommandValue::Boolean(true),
            deadline_ns: 900,
        };
        let lease = AccessLease {
            lease_id: "lease-final".into(),
            principal_id: "operator-1".into(),
            station_id: "station-1".into(),
            point_scope: ["ahu.fan.enable".into()].into_iter().collect(),
            operations: [CommandOperation::Write].into_iter().collect(),
            allowed_bacnet_priorities: (1..=16).collect(),
            expires_at_ns: 1_000,
            revoked: false,
        };
        let arbitration = ArbitrationSnapshot {
            active_generation: 7,
            active_fencing_epoch: 3,
            owner: Some(crate::command_admission::CommandOwner {
                command_id: "cmd-final".into(),
                principal_id: "operator-1".into(),
                priority: CommandPriority::Operator,
            }),
        };
        let good = PointContract {
            data_type: crate::command_admission::PointDataType::Boolean,
            writable: true,
            quality_good: true,
            fresh: true,
            interlocks_permissive: true,
            minimum: None,
            maximum: None,
        };
        assert!(admit_final_bacnet_point_command(
            &request,
            &lease,
            &arbitration,
            &good,
            CommandPriority::Operator,
            16,
            100,
            false
        )
        .is_ok());

        let mut changed = good;
        changed.quality_good = false;
        assert_eq!(
            admit_final_bacnet_point_command(
                &request,
                &lease,
                &arbitration,
                &changed,
                CommandPriority::Operator,
                16,
                100,
                false
            )
            .unwrap_err()
            .reason,
            crate::command_admission::AdmissionDenial::PointQualityNotGood
        );

        changed = good;
        changed.fresh = false;
        assert_eq!(
            admit_final_bacnet_point_command(
                &request,
                &lease,
                &arbitration,
                &changed,
                CommandPriority::Operator,
                16,
                100,
                false
            )
            .unwrap_err()
            .reason,
            crate::command_admission::AdmissionDenial::PointStale
        );

        changed = good;
        changed.interlocks_permissive = false;
        assert_eq!(
            admit_final_bacnet_point_command(
                &request,
                &lease,
                &arbitration,
                &changed,
                CommandPriority::Operator,
                16,
                100,
                false
            )
            .unwrap_err()
            .reason,
            crate::command_admission::AdmissionDenial::InterlockNotPermissive
        );
        assert_eq!(
            admit_final_bacnet_point_command(
                &request,
                &lease,
                &arbitration,
                &changed,
                CommandPriority::Operator,
                16,
                100,
                true
            )
            .unwrap_err()
            .reason,
            crate::command_admission::AdmissionDenial::InterlockNotPermissive
        );
    }

    #[test]
    fn priority_array_recovery_requires_one_exact_worker_and_runtime_generation() {
        let readback = BacnetPriorityReadback {
            generation: 44,
            typed_value: serde_json::json!({"value_type":"null","value":null}),
            worker_id: "bacnet-worker-a".into(),
            sequence: 12,
            observed_at_ns: 900,
        };
        assert!(
            validate_bacnet_priority_readback_identity(&readback, "bacnet-worker-a", 44).is_ok()
        );
        assert_eq!(
            validate_bacnet_priority_readback_identity(&readback, "bacnet-worker-b", 44),
            Err("bacnet_priority_recovery_readback_worker_mismatch")
        );
        assert_eq!(
            validate_bacnet_priority_readback_identity(&readback, "bacnet-worker-a", 45),
            Err("bacnet_priority_worker_generation_changed")
        );
    }

    #[test]
    fn driver_instance_stop_is_restricted_to_bacnet_protocols() {
        assert!(is_bacnet_driver_id("bacnet-ip"));
        assert!(!is_bacnet_driver_id("bacnet-mstp"));
        assert!(!is_bacnet_driver_id("modbus-tcp"));
        assert!(!is_bacnet_driver_id("modbus-rtu"));
        assert!(!is_bacnet_driver_id("knxnet-ip"));
        assert!(!is_bacnet_driver_id("unknown"));
    }

    #[test]
    fn bacnet_split_settles_successful_child_once_and_requeues_only_failed_child() {
        let successful = serde_json::json!({
            "used_rpm": true,
            "items": [{
                "point_id": "ahu.sat",
                "status": "success",
                "telemetry_delivery": "ingress_admitted"
            }]
        });
        let mut requeued = Vec::new();
        let result = settle_bacnet_poll_split_children(
            123,
            vec![
                (
                    "successful-child",
                    vec!["ahu.sat".to_owned()],
                    Ok(successful),
                ),
                (
                    "failed-child",
                    vec!["ahu.rat".to_owned()],
                    Err("bacnet_poll_point_read_transient"),
                ),
            ],
            |child| {
                requeued.push(child);
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(requeued, vec!["failed-child"]);
        assert_eq!(result["item_count"], 1);
        assert_eq!(result["items"][0]["point_id"], "ahu.sat");
        assert_eq!(result["partial_requeued_count"], 1);
        assert_eq!(result["partial_rejected_count"], 0);
        assert_eq!(
            result["partial_failed_point_ids"],
            serde_json::json!(["ahu.rat"])
        );
        assert!(bacnet_poll_partial_result_is_valid(
            &result,
            &["ahu.sat".to_owned(), "ahu.rat".to_owned()]
        ));
    }

    #[test]
    fn bacnet_split_preserves_nested_partial_failures_and_rejects_requeue_failure() {
        let nested = serde_json::json!({
            "partial_result": true,
            "item_count": 1,
            "used_rpm": false,
            "items": [{
                "point_id": "ahu.sat",
                "status": "success",
                "telemetry_delivery": "ingress_admitted"
            }],
            "partial_requeued_count": 1,
            "partial_rejected_count": 0,
            "partial_failures": [{
                "reason": "bacnet_poll_point_read_transient",
                "point_ids": ["ahu.dat"],
                "outcome": "requeued"
            }],
            "partial_failed_point_ids": ["ahu.dat"]
        });
        let result = settle_bacnet_poll_split_children(
            123,
            vec![
                (
                    "nested-child",
                    vec!["ahu.sat".to_owned(), "ahu.dat".to_owned()],
                    Ok(nested),
                ),
                (
                    "rejected-child",
                    vec!["ahu.rat".to_owned()],
                    Err("bacnet_poll_driver_protocol_mismatch"),
                ),
            ],
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(result["partial_requeued_count"], 1);
        assert_eq!(result["partial_rejected_count"], 1);
        assert_eq!(
            result["partial_failed_point_ids"],
            serde_json::json!(["ahu.dat", "ahu.rat"])
        );
        assert_eq!(result["partial_failures"].as_array().unwrap().len(), 2);
        assert_eq!(result["device_instance"], 123);
        assert!(bacnet_poll_partial_result_is_valid(
            &result,
            &[
                "ahu.sat".to_owned(),
                "ahu.rat".to_owned(),
                "ahu.dat".to_owned()
            ]
        ));

        let failed = settle_bacnet_poll_split_children(
            123,
            vec![(
                "failed-child",
                vec!["ahu.rat".to_owned()],
                Err("bacnet_poll_point_read_transient"),
            )],
            |_| Err(()),
        );
        assert_eq!(failed, Err("bacnet_poll_requeue_failed"));
    }

    #[test]
    fn niagara_poll_requires_every_point_to_reach_station_telemetry_ingress() {
        let admitted = serde_json::json!({
            "items": [
                {"status": "success", "telemetry_delivery": "ingress_admitted"},
                {"status": "success", "telemetry_delivery": "ingress_admitted"}
            ]
        });
        assert!(bacnet_poll_batch_all_points_delivered(&admitted, 2));

        let disabled = serde_json::json!({
            "items": [
                {"status": "success", "telemetry_delivery": "disabled"}
            ]
        });
        assert!(!bacnet_poll_batch_all_points_delivered(&disabled, 1));

        let unmapped = serde_json::json!({
            "items": [
                {"status": "success", "telemetry_delivery": "unmapped"}
            ]
        });
        assert!(!bacnet_poll_batch_all_points_delivered(&unmapped, 1));

        let partial = serde_json::json!({
            "items": [
                {"status": "success", "telemetry_delivery": "ingress_admitted"},
                {"status": "read_error", "telemetry_delivery": "unmapped"}
            ]
        });
        assert!(!bacnet_poll_batch_all_points_delivered(&partial, 2));
        assert!(!bacnet_poll_batch_all_points_delivered(&admitted, 1));

        assert_eq!(
            bacnet_poll_batch_failure(&partial, 2),
            Some("bacnet_poll_point_read_transient")
        );
        let status_flags_failed = serde_json::json!({
            "items": [
                {"status": "status_flags_error", "status_flags_status": "read_error"}
            ]
        });
        assert_eq!(
            bacnet_poll_batch_failure(&status_flags_failed, 1),
            Some("bacnet_poll_point_read_transient")
        );
        let unsupported_property = serde_json::json!({
            "items": [
                {"status": "property_error"}
            ]
        });
        assert_eq!(
            bacnet_poll_batch_failure(&unsupported_property, 1),
            Some("bacnet_poll_point_read_failed")
        );
        assert_eq!(
            bacnet_poll_batch_failure(&disabled, 1),
            Some("bacnet_poll_telemetry_ingress_not_admitted")
        );

        let publish_failed = serde_json::json!({
            "items": [
                {"status": "telemetry_error", "telemetry_delivery": "unmapped"}
            ]
        });
        assert_eq!(
            bacnet_poll_batch_failure(&publish_failed, 1),
            Some("bacnet_poll_telemetry_publish_failed")
        );
        assert_eq!(
            bacnet_poll_batch_failure(
                &serde_json::json!({"batch_error": {"code": "BACNET_TIMEOUT"}}),
                1
            ),
            Some("bacnet_poll_worker_batch_failed")
        );
        assert_eq!(bacnet_poll_batch_failure(&admitted, 2), None);

        let point_failures = serde_json::json!({
            "items": [
                {"point_id":"ahu.sat","status":"read_error","telemetry_delivery":"unmapped"},
                {"point_id":"ahu.rat","status":"success","telemetry_delivery":"ingress_admitted"},
                {"point_id":"ahu.dat","status":"decode_error","telemetry_delivery":"unmapped"}
            ]
        });
        assert_eq!(
            bacnet_poll_failed_point_ids(
                &point_failures,
                &["ahu.sat".into(), "ahu.rat".into(), "ahu.dat".into()]
            )
            .unwrap(),
            (
                vec!["ahu.sat".to_owned()],
                Vec::<String>::new(),
                vec!["ahu.dat".to_owned()]
            )
        );
        let flags_failure = serde_json::json!({
            "items": [
                {"point_id":"ahu.sat","status":"status_flags_error","telemetry_delivery":"not_attempted"}
            ]
        });
        assert_eq!(
            bacnet_poll_failed_point_ids(&flags_failure, &["ahu.sat".into()]).unwrap(),
            (Vec::new(), vec!["ahu.sat".to_owned()], Vec::new())
        );
        let telemetry_failure = serde_json::json!({
            "items": [
                {"point_id":"ahu.sat","status":"telemetry_error","telemetry_delivery":"unmapped"}
            ]
        });
        assert_eq!(
            bacnet_poll_failed_point_ids(&telemetry_failure, &["ahu.sat".into()]).unwrap(),
            (Vec::new(), vec!["ahu.sat".to_owned()], Vec::new())
        );
        let missing_binding = serde_json::json!({
            "items": [
                {"point_id":"ahu.sat","status":"success","telemetry_delivery":"unmapped"}
            ]
        });
        assert_eq!(
            bacnet_poll_failed_point_ids(&missing_binding, &["ahu.sat".into()]).unwrap(),
            (Vec::new(), Vec::new(), vec!["ahu.sat".to_owned()])
        );
        let disabled_publisher = serde_json::json!({
            "items": [
                {"point_id":"ahu.sat","status":"success","telemetry_delivery":"disabled"}
            ]
        });
        assert_eq!(
            bacnet_poll_failed_point_ids(&disabled_publisher, &["ahu.sat".into()]).unwrap(),
            (Vec::new(), Vec::new(), vec!["ahu.sat".to_owned()])
        );
        let one_point = &["ahu.sat".to_owned(), "ahu.rat".to_owned()];
        let success_row = |point_id| {
            serde_json::json!({
                "point_id": point_id,
                "status": "success",
                "telemetry_delivery": "ingress_admitted"
            })
        };
        for malformed in [
            serde_json::json!({"items":[success_row("ahu.sat"), success_row("ahu.sat")]}),
            serde_json::json!({"items":[success_row("ahu.sat"), success_row("foreign")]}),
            serde_json::json!({"items":[success_row("ahu.sat")]}),
        ] {
            assert_eq!(
                bacnet_poll_failed_point_ids(&malformed, one_point),
                Err("bacnet_poll_worker_batch_failed")
            );
        }
        assert_eq!(
            bacnet_poll_failed_point_ids(
                &serde_json::json!({"items":[success_row("ahu.sat"), success_row("ahu.rat")]}),
                one_point
            ),
            Ok((Vec::new(), Vec::new(), Vec::new()))
        );
        assert_eq!(
            bacnet_poll_failed_point_ids(
                &serde_json::json!({"items":[{"point_id":"foreign","status":"read_error"}]}),
                &["ahu.sat".into()]
            ),
            Err("bacnet_poll_worker_batch_failed")
        );

        let partial_parent = serde_json::json!({
            "partial_result": true,
            "item_count": 1,
            "items": [success_row("ahu.sat")],
            "partial_requeued_count": 1,
            "partial_rejected_count": 0,
            "partial_failures": [{
                "reason":"bacnet_poll_point_read_transient",
                "point_ids":["ahu.rat"],
                "outcome":"requeued"
            }],
            "partial_failed_point_ids": ["ahu.rat"]
        });
        assert!(bacnet_poll_partial_result_is_valid(
            &partial_parent,
            one_point
        ));
        let duplicate_partial = serde_json::json!({
            "partial_result": true,
            "item_count": 2,
            "items": [success_row("ahu.sat"), success_row("ahu.sat")],
            "partial_requeued_count": 1,
            "partial_rejected_count": 0,
            "partial_failures": [{
                "reason":"bacnet_poll_point_read_transient",
                "point_ids":["ahu.rat"],
                "outcome":"requeued"
            }],
            "partial_failed_point_ids": ["ahu.rat"]
        });
        assert!(!bacnet_poll_partial_result_is_valid(
            &duplicate_partial,
            one_point
        ));
        let unaccounted_partial = serde_json::json!({
            "partial_result": true,
            "item_count": 1,
            "items": [success_row("ahu.sat")],
            "partial_requeued_count": 2,
            "partial_rejected_count": 0,
            "partial_failures": [{
                "reason":"bacnet_poll_point_read_transient",
                "point_ids":["ahu.rat"],
                "outcome":"requeued"
            }],
            "partial_failed_point_ids": ["ahu.rat"]
        });
        assert!(!bacnet_poll_partial_result_is_valid(
            &unaccounted_partial,
            one_point
        ));
    }

    fn envelope(operation: &str, payload: Value) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_VERSION,
            "request_id": "req-001",
            "operation": operation,
            "payload": payload
        }))
        .unwrap()
    }

    #[test]
    fn accepts_only_the_initial_read_only_operations() {
        assert_eq!(
            HostControlRequest::parse(&envelope("ping", serde_json::json!({})))
                .unwrap()
                .operation,
            HostControlOperation::Ping
        );
        assert_eq!(
            HostControlRequest::parse(&envelope("list_workers", serde_json::json!({})))
                .unwrap()
                .operation,
            HostControlOperation::ListWorkers
        );
        assert_eq!(
            HostControlRequest::parse(&envelope(
                "worker_status",
                serde_json::json!({"worker_id":"modbus-main"})
            ))
            .unwrap()
            .operation,
            HostControlOperation::WorkerStatus {
                worker_id: "modbus-main".to_owned()
            }
        );
    }

    #[test]
    fn rejects_unknown_envelope_fields_and_wrong_contract_version() {
        let mut extra: Value =
            serde_json::from_slice(&envelope("ping", serde_json::json!({}))).unwrap();
        extra["shell"] = Value::String("not-allowed".to_owned());
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&extra).unwrap()),
            Err(HostControlError::InvalidEnvelope)
        );

        let mut wrong: Value =
            serde_json::from_slice(&envelope("ping", serde_json::json!({}))).unwrap();
        wrong["version"] = Value::from(3);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&wrong).unwrap()),
            Err(HostControlError::UnsupportedVersion)
        );
    }

    #[test]
    fn v2_driver_instance_registration_requires_a_strict_descriptor() {
        let descriptor = serde_json::json!({
            "profile_id":"bacnet-ip",
            "installation_id":"install-1",
            "project_id":"project-1",
            "station_id":"station-1",
            "driver_instance_id":"bacnet-main",
            "generation":7,
            "config_schema_version":1,
            "config":{"device_instance":1001}
        });
        let request = serde_json::json!({
            "contract":HOST_CONTROL_CONTRACT,
            "version":HOST_CONTROL_MUTATION_VERSION,
            "request_id":"register-01",
            "operation":"register_driver_instance",
            "payload":{"descriptor":descriptor}
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&request).unwrap()).unwrap();
        match parsed.operation {
            HostControlOperation::RegisterDriverInstance { descriptor } => {
                assert_eq!(descriptor.driver_instance_id, "bacnet-main");
                assert_eq!(descriptor.generation, 7);
            }
            _ => panic!("wrong Host Control operation"),
        }
        let mut legacy = request.clone();
        legacy["version"] = Value::from(HOST_CONTROL_VERSION);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&legacy).unwrap()),
            Err(HostControlError::UnknownOperation)
        );
        let mut injected = request;
        injected["payload"]["descriptor"]["executable"] = Value::String("untrusted.exe".into());
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&injected).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
    }

    #[test]
    fn provision_driver_instance_accepts_only_a_compiled_manifest_reference() {
        let request = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "provision-instance-01",
            "operation": "provision_driver_instance",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "modbus-tcp-main",
                "manifest_id": "station-artifact-42",
                "manifest_sha256": "a".repeat(64)
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&request).unwrap()).unwrap();
        assert!(matches!(
            &parsed.operation,
            HostControlOperation::ProvisionDriverInstance {
                manifest_id,
                manifest_sha256,
                ..
            } if manifest_id == "station-artifact-42" && manifest_sha256 == &"a".repeat(64)
        ));

        let mut raw_bindings = request.clone();
        raw_bindings["payload"]["point_bindings"] = serde_json::json!([{
            "unit_id": 1, "function": 3, "address": 10, "point_id": "unauthorized.point"
        }]);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&raw_bindings).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut invalid_digest = request.clone();
        invalid_digest["payload"]["manifest_sha256"] = Value::String("not-a-digest".into());
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&invalid_digest).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut legacy = request;
        legacy["version"] = Value::from(HOST_CONTROL_VERSION);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&legacy).unwrap()),
            Err(HostControlError::UnknownOperation)
        );
    }

    #[test]
    fn provisioning_without_owner_state_fails_closed() {
        let request = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "provision-instance-02",
            "operation": "provision_driver_instance",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "modbus-tcp-main",
                "manifest_id": "station-artifact-42",
                "manifest_sha256": "b".repeat(64)
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&request).unwrap()).unwrap();
        let mut supervisor = crate::WorkerSupervisor::new();
        let response: Value = serde_json::from_slice(&parsed.dispatch(&mut supervisor)).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(
            response["error"]["code"],
            "durable_instance_state_unavailable"
        );
        assert_eq!(supervisor.worker_count(), 0);
    }

    #[test]
    fn parses_driver_instance_start_scope_but_does_not_accept_caller_launch_data() {
        let request = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "start-instance-01",
            "operation": "start_driver_instance",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-ip-main"
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&request).unwrap()).unwrap();
        assert!(matches!(
            &parsed.operation,
            HostControlOperation::StartDriverInstance { .. }
        ));
        let mut supervisor = crate::WorkerSupervisor::new();
        let response: Value = serde_json::from_slice(&parsed.dispatch(&mut supervisor)).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["error"]["code"], "staged_start_dispatch_required");
        assert_eq!(
            supervisor.worker_count(),
            0,
            "unverified dynamic start must not spawn"
        );
        let mut injected = request;
        injected["payload"]["executable"] = Value::String("untrusted.exe".into());
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&injected).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let mut legacy = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_VERSION,
            "request_id": "start-instance-v1",
            "operation": "start_driver_instance",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-ip-main"
            }
        });
        legacy["version"] = Value::from(HOST_CONTROL_VERSION);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&legacy).unwrap()),
            Err(HostControlError::UnknownOperation)
        );
    }

    #[test]
    fn v2_discovery_accepts_only_bounded_protocol_probe_payloads() {
        let valid = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "discover-01",
            "operation": "discover_driver_instance",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "modbus-main",
                "probe": {
                    "protocol": "modbus-tcp",
                    "unit_ids": [7],
                    "function": 3,
                    "address": 0,
                    "count": 2
                }
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&valid).unwrap()).unwrap();
        assert!(matches!(
            parsed.operation,
            HostControlOperation::DiscoverDriverInstance { .. }
        ));

        let mut duplicate_units = valid.clone();
        duplicate_units["payload"]["probe"]["unit_ids"] = serde_json::json!([7, 7]);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&duplicate_units).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut oversized_read = valid;
        oversized_read["payload"]["probe"]["count"] = Value::from(126);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&oversized_read).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
    }

    #[test]
    fn niagara_rpm_retry_replays_same_batch_without_rpm_only_on_reject_nine() {
        let mut modes = Vec::new();
        let result = run_niagara_rpm_with_reject9_fallback(true, |use_rpm| {
            modes.push(use_rpm);
            if use_rpm {
                Ok(serde_json::json!({
                    "batch_error": { "code": "BACNET_REJECT", "reject_reason": 9 }
                }))
            } else {
                Ok(serde_json::json!({
                    "results": [{ "point_id": "p1", "status": "ok" }]
                }))
            }
        })
        .expect("ReadProperty fallback succeeds");
        assert_eq!(modes, vec![true, false]);
        assert_eq!(result["results"][0]["point_id"], "p1");

        let mut no_retry_modes = Vec::new();
        let result = run_niagara_rpm_with_reject9_fallback(true, |use_rpm| {
            no_retry_modes.push(use_rpm);
            Ok(serde_json::json!({
                "batch_error": { "code": "BACNET_REJECT", "reject_reason": 1 }
            }))
        })
        .expect("Reject 1 is returned for adaptive APDU handling");
        assert_eq!(no_retry_modes, vec![true]);
        assert_eq!(result["batch_error"]["reject_reason"], 1);

        let mut disabled_modes = Vec::new();
        run_niagara_rpm_with_reject9_fallback(false, |use_rpm| {
            disabled_modes.push(use_rpm);
            Ok(serde_json::json!({ "results": [] }))
        })
        .expect("ReadProperty batch succeeds");
        assert_eq!(disabled_modes, vec![false]);
    }

    #[test]
    fn niagara_rpm_fallback_only_triggers_for_reject_reason_nine() {
        assert!(bacnet_rpm_unrecognized_service(&serde_json::json!({
            "batch_error": { "code": "BACNET_REJECT", "reject_reason": 9 }
        })));
        assert!(!bacnet_rpm_unrecognized_service(&serde_json::json!({
            "batch_error": { "code": "BACNET_REJECT", "reject_reason": 1 }
        })));
        assert!(!bacnet_rpm_unrecognized_service(&serde_json::json!({
            "batch_error": { "code": "BACNET_ABORT", "reject_reason": 9 }
        })));
        assert!(!bacnet_rpm_unrecognized_service(&serde_json::json!({
            "batch_error": { "code": "BACNET_REJECT" }
        })));
    }

    #[test]
    fn v2_bacnet_point_manager_commands_accept_only_bounded_targets() {
        let learn = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "bacnet-point-learn-01",
            "operation": "learn_bacnet_points",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-ip-main",
                "device_instance": 123,
                "timeout_ms": 10000,
                "offset": 40,
                "limit": 40
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&learn).unwrap())
            .expect("bounded BACnet Point Manager Learn page request");
        assert!(matches!(
            parsed.operation,
            HostControlOperation::LearnBacnetPoints {
                device_instance: 123,
                timeout_ms: 10000,
                offset: 40,
                limit: 40,
                ..
            }
        ));
        let mut single_object_page = learn.clone();
        single_object_page["payload"]["limit"] = Value::from(1);
        assert!(
            HostControlRequest::parse(&serde_json::to_vec(&single_object_page).unwrap()).is_ok()
        );

        let mut zero_limit_page = learn.clone();
        zero_limit_page["payload"]["limit"] = Value::from(0);
        assert!(HostControlRequest::parse(&serde_json::to_vec(&zero_limit_page).unwrap()).is_err());

        let mut oversized_page = learn.clone();
        oversized_page["payload"]["limit"] = Value::from(41);
        assert!(HostControlRequest::parse(&serde_json::to_vec(&oversized_page).unwrap()).is_err());

        let mut out_of_range_page = learn.clone();
        out_of_range_page["payload"]["offset"] = Value::from(4096);
        assert!(
            HostControlRequest::parse(&serde_json::to_vec(&out_of_range_page).unwrap()).is_err()
        );

        let mut legacy_unpaged_learn = learn.clone();
        legacy_unpaged_learn["payload"]
            .as_object_mut()
            .expect("Learn payload object")
            .remove("offset");
        assert!(
            HostControlRequest::parse(&serde_json::to_vec(&legacy_unpaged_learn).unwrap()).is_err()
        );

        for (operation, expected) in [
            ("discover_bacnet_point_facets", "facets"),
            ("check_bacnet_priority_array", "priority"),
        ] {
            let request = serde_json::json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_MUTATION_VERSION,
                "request_id": format!("bacnet-point-{expected}-01"),
                "operation": operation,
                "payload": {
                    "installation_id": "install-1",
                    "project_id": "project-1",
                    "station_id": "station-1",
                    "driver_instance_id": "bacnet-ip-main",
                    "device_instance": 123,
                    "object_type": 2,
                    "object_instance": 7,
                    "timeout_ms": 10000
                }
            });
            let parsed = HostControlRequest::parse(&serde_json::to_vec(&request).unwrap())
                .expect("bounded Niagara Point Manager action");
            match expected {
                "facets" => assert!(matches!(
                    parsed.operation,
                    HostControlOperation::DiscoverBacnetPointFacets {
                        device_instance: 123,
                        object_type: 2,
                        object_instance: 7,
                        ..
                    }
                )),
                _ => assert!(matches!(
                    parsed.operation,
                    HostControlOperation::CheckBacnetPriorityArray {
                        device_instance: 123,
                        object_type: 2,
                        object_instance: 7,
                        ..
                    }
                )),
            }
            let mut invalid = request;
            invalid["payload"]["object_type"] = Value::from(64u64);
            assert_eq!(
                HostControlRequest::parse(&serde_json::to_vec(&invalid).unwrap()),
                Err(HostControlError::InvalidPayload)
            );
        }

        let discover = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "bacnet-point-discover-01",
            "operation": "discover_bacnet_point",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-ip-main",
                "device_instance": 123,
                "object_type": 0,
                "object_instance": 7,
                "timeout_ms": 10000
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&discover).unwrap())
            .expect("bounded BACnet selected-point Discover request");
        assert!(matches!(
            parsed.operation,
            HostControlOperation::DiscoverBacnetPoint {
                device_instance: 123,
                object_type: 0,
                object_instance: 7,
                timeout_ms: 10000,
                ..
            }
        ));

        let read_point = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "bacnet-point-read-01",
            "operation": "read_bacnet_point",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-ip-main",
                "device_instance": 123,
                "object_type": 0,
                "object_instance": 7,
                "property_id": 85,
                "array_index": u32::MAX,
                "timeout_ms": 10000
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&read_point).unwrap())
            .expect("bounded BACnet ProxyExt ReadProperty request");
        assert!(matches!(
            parsed.operation,
            HostControlOperation::ReadBacnetPoint {
                device_instance: 123,
                object_type: 0,
                object_instance: 7,
                property_id: 85,
                array_index,
                timeout_ms: 10000,
                ..
            } if array_index == u64::from(u32::MAX)
        ));
        let mut invalid_read = read_point;
        invalid_read["payload"]["array_index"] = Value::from(u64::from(u32::MAX) + 1);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&invalid_read).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let write_point = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "bacnet-point-write-01",
            "operation": "write_bacnet_point",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-ip-main",
                "session_token": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "point_id": "plant.ao-1000",
                "device_instance": 123,
                "object_type": 1,
                "object_instance": 1000,
                "property_id": 85,
                "array_index": u32::MAX,
                "priority": 16,
                "value": { "kind": "real", "value": 27.5 },
                "timeout_ms": 10000
            }
        });
        let mut forged_principal = write_point.clone();
        forged_principal["payload"]
            .as_object_mut()
            .unwrap()
            .remove("session_token");
        forged_principal["payload"]["principal_id"] = Value::from("operator-1");
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&forged_principal).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let mut malformed_session = write_point.clone();
        malformed_session["payload"]["session_token"] = Value::from("not-a-session-token");
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&malformed_session).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&write_point).unwrap())
            .expect("bounded BACnet WriteProperty request");
        assert!(matches!(
            parsed.operation,
            HostControlOperation::WriteBacnetPoint {
                device_instance: 123,
                object_type: 1,
                object_instance: 1000,
                property_id: 85,
                array_index,
                priority: 16,
                timeout_ms: 10000,
                ..
            } if array_index == u64::from(u32::MAX)
        ));
        for priority in [1, 8, 16] {
            let mut valid_priority = write_point.clone();
            valid_priority["payload"]["priority"] = Value::from(priority);
            assert!(
                HostControlRequest::parse(&serde_json::to_vec(&valid_priority).unwrap()).is_ok()
            );
        }
        let mut relinquish = write_point.clone();
        relinquish["payload"]["value"]["kind"] = Value::String("null".into());
        relinquish["payload"]["value"]["value"] = Value::Null;
        assert!(HostControlRequest::parse(&serde_json::to_vec(&relinquish).unwrap()).is_ok());
        let mut zero_multistate = write_point.clone();
        zero_multistate["payload"]["object_type"] = Value::from(14);
        zero_multistate["payload"]["value"] =
            serde_json::json!({ "kind": "enumerated", "value": 0 });
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&zero_multistate).unwrap()),
            Err(HostControlError::InvalidPayload),
            "Niagara MultiState Present_Value is a 1-based state ordinal"
        );
        let mut invalid_relinquish = relinquish.clone();
        invalid_relinquish["payload"]["object_type"] = Value::from(0);
        assert!(
            HostControlRequest::parse(&serde_json::to_vec(&invalid_relinquish).unwrap()).is_err()
        );
        let mut out_of_range_priority = write_point.clone();
        out_of_range_priority["payload"]["priority"] = Value::from(17);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&out_of_range_priority).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let mut invalid_write = write_point.clone();
        invalid_write["payload"]["priority"] = Value::from(0);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&invalid_write).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let mut input_write = write_point.clone();
        input_write["payload"]["object_type"] = Value::from(0);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&input_write).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let mut mismatched_value = write_point;
        mismatched_value["payload"]["value"] =
            serde_json::json!({ "kind": "boolean", "value": true });
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&mismatched_value).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let poll_batch = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "bacnet-poll-batch-01",
            "operation": "poll_bacnet_batch",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-ip-main",
                "network_number": 1,
                "device_instance": 123,
                "use_rpm": true,
                "timeout_ms": 10000,
                "items": [{
                    "point_id": "ai-7-pv",
                    "object_type": 0,
                    "object_instance": 7,
                    "property_id": 85,
                    "array_index": u32::MAX
                }]
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&poll_batch).unwrap())
            .expect("bounded device-scoped BACnet PollList");
        assert!(matches!(
            parsed.operation,
            HostControlOperation::PollBacnetBatch {
                network_number: 1,
                device_instance: 123,
                use_rpm: true,
                items,
                timeout_ms: 10000,
                ..
            } if items.len() == 1
        ));
        let mut zero_network = poll_batch.clone();
        zero_network["payload"]["network_number"] = Value::from(0);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&zero_network).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let mut reserved_network = poll_batch.clone();
        reserved_network["payload"]["network_number"] = Value::from(u16::MAX);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&reserved_network).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let mut invalid_poll = poll_batch;
        invalid_poll["payload"]["items"][0]["array_index"] = Value::from(u64::from(u32::MAX) + 1);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&invalid_poll).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let array_elements = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "bacnet-array-elements-01",
            "operation": "discover_bacnet_point_array_elements",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-ip-main",
                "device_instance": 123,
                "object_type": 2,
                "object_instance": 7,
                "property_id": 87,
                "timeout_ms": 10000
            }
        });
        let schedule_discovery = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "bacnet-schedules-01",
            "operation": "discover_bacnet_schedules",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-ip-main",
                "device_instance": 123,
                "timeout_ms": 10000,
                "offset": 0,
                "limit": 8
            }
        });
        let schedule_request =
            HostControlRequest::parse(&serde_json::to_vec(&schedule_discovery).unwrap())
                .expect("bounded Niagara Schedule Manager discovery");
        let mut invalid_schedule_discovery = schedule_discovery.clone();
        invalid_schedule_discovery["payload"]["unexpected"] = Value::from(true);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&invalid_schedule_discovery).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        assert!(matches!(
            schedule_request.operation,
            HostControlOperation::DiscoverBacnetSchedules {
                device_instance: 123,
                timeout_ms: 10000,
                ..
            }
        ));

        let parsed = HostControlRequest::parse(&serde_json::to_vec(&array_elements).unwrap())
            .expect("bounded Niagara ARRAY to ELEMENT expansion");
        assert!(matches!(
            parsed.operation,
            HostControlOperation::DiscoverBacnetPointArrayElements {
                device_instance: 123,
                object_type: 2,
                object_instance: 7,
                property_id: 87,
                timeout_ms: 10000,
                ..
            }
        ));
        let mut invalid_array = array_elements;
        invalid_array["payload"]["property_id"] = Value::from(4_194_304u64);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&invalid_array).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        for (field, value) in [
            ("device_instance", Value::from(4_194_304u64)),
            ("object_type", Value::from(64u64)),
            ("object_instance", Value::from(4_194_304u64)),
            ("timeout_ms", Value::from(99u64)),
        ] {
            let mut invalid = discover.clone();
            invalid["payload"][field] = value;
            assert_eq!(
                HostControlRequest::parse(&serde_json::to_vec(&invalid).unwrap()),
                Err(HostControlError::InvalidPayload),
                "BACnet selected-point Discover must reject invalid {field}"
            );
        }

        let mut extra = learn;
        extra["payload"]["write_value"] = Value::from(1);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&extra).unwrap()),
            Err(HostControlError::InvalidPayload),
            "Point Manager read commands must reject write payloads"
        );
    }

    #[test]
    fn v2_bacnet_history_import_accepts_only_bounded_trend_log_ranges() {
        let request = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "bacnet-history-read-01",
            "operation": "read_bacnet_history",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-ip-main",
                "device_instance": 123,
                "object_type": 20,
                "object_instance": 7,
                "first_sequence": 100,
                "count": 128,
                "range_mode": "sequence",
                "reference_time": {
                    "year": 2026,
                    "month": 12,
                    "day": 17,
                    "hour": 5,
                    "minute": 0,
                    "second": 0,
                    "hundredths": 0
                },
                "timeout_ms": 10000
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&request).unwrap())
            .expect("bounded Trend Log ReadRange command");
        assert!(matches!(
            parsed.operation,
            HostControlOperation::ReadBacnetHistory {
                device_instance: 123,
                object_type: 20,
                object_instance: 7,
                first_sequence: 100,
                count: 128,
                range_mode,
                reference_time: Some(_),
                timeout_ms: 10000,
                ..
            } if range_mode == "sequence"
        ));

        let time_mode = {
            let mut request = request.clone();
            request["payload"]["range_mode"] = Value::from("time");
            request
        };
        assert!(HostControlRequest::parse(&serde_json::to_vec(&time_mode).unwrap()).is_ok());
        for invalid_mode in ["date", ""] {
            let mut invalid = request.clone();
            invalid["payload"]["range_mode"] = Value::from(invalid_mode);
            assert_eq!(
                HostControlRequest::parse(&serde_json::to_vec(&invalid).unwrap()),
                Err(HostControlError::InvalidPayload),
                "History Import must reject invalid range mode"
            );
        }
        let mut invalid_time = request.clone();
        invalid_time["payload"]["reference_time"]["day"] = Value::from(32u64);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&invalid_time).unwrap()),
            Err(HostControlError::InvalidPayload),
            "History Import must reject invalid reference time"
        );

        for (field, value) in [
            ("object_type", Value::from(2u64)),
            ("object_instance", Value::from(4_194_303u64)),
            ("first_sequence", Value::from(0u64)),
            ("first_sequence", Value::from(u64::from(u32::MAX) + 1)),
            ("count", Value::from(513u64)),
            ("timeout_ms", Value::from(99u64)),
        ] {
            let mut invalid = request.clone();
            invalid["payload"][field] = value;
            assert_eq!(
                HostControlRequest::parse(&serde_json::to_vec(&invalid).unwrap()),
                Err(HostControlError::InvalidPayload),
                "History Import must reject invalid {field}"
            );
        }
    }

    #[test]
    fn v2_bacnet_who_has_accepts_only_one_selector_and_bounded_response_window() {
        let valid = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "who-has-01",
            "operation": "who_has_bacnet_objects",
            "payload": {
                "installation_id": "install-1", "project_id": "project-1",
                "station_id": "station-1", "driver_instance_id": "bacnet-main",
                "probe": {
                    "object_identifier": {"object_type": 0, "object_instance": 1},
                    "low_device_instance": 1, "high_device_instance": 1000,
                    "response_window_ms": 5000
                }
            }
        });
        assert!(matches!(
            HostControlRequest::parse(&serde_json::to_vec(&valid).unwrap())
                .unwrap()
                .operation,
            HostControlOperation::WhoHasBacnetObjects { .. }
        ));
        let mut both = valid.clone();
        both["payload"]["probe"]["object_name"] = Value::String("AHU".into());
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&both).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let mut too_long = valid.clone();
        too_long["payload"]["probe"]["response_window_ms"] = Value::from(30_001u64);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&too_long).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let mut extra = valid;
        extra["payload"]["probe"]["object_identifier"]["extra"] = Value::Bool(true);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&extra).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
    }

    #[test]
    fn v2_bacnet_time_synchronization_requires_explicit_mode_and_scope() {
        let valid = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "bacnet-time-sync-01",
            "operation": "time_synchronize_bacnet_device",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-main",
                "session_token": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "probe": { "mode": "utc", "scope": "global_broadcast" }
            }
        });
        assert!(matches!(
            HostControlRequest::parse(&serde_json::to_vec(&valid).unwrap())
                .unwrap()
                .operation,
            HostControlOperation::TimeSynchronizeBacnetDevice { .. }
        ));
        let change_ids = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "change-device-id-01",
            "operation": "change_bacnet_device_ids",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-main",
                "session_token": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "probe": {
                    "current_device_instances": [10, 11],
                    "new_device_instances": [20, 21],
                    "timeout_ms": 5000
                }
            }
        });
        assert!(matches!(
            HostControlRequest::parse(&serde_json::to_vec(&change_ids).unwrap())
                .unwrap()
                .operation,
            HostControlOperation::ChangeBacnetDeviceIds { .. }
        ));
        for invalid_probe in [
            serde_json::json!({"current_device_instances":[10],"new_device_instances":[10],"timeout_ms":5000}),
            serde_json::json!({"current_device_instances":[10,11],"new_device_instances":[20],"timeout_ms":5000}),
            serde_json::json!({"current_device_instances":[10,11],"new_device_instances":[20,20],"timeout_ms":5000}),
            serde_json::json!({"current_device_instances":[10],"new_device_instances":[20],"timeout_ms":4000}),
        ] {
            let mut invalid = change_ids.clone();
            invalid["payload"]["probe"] = invalid_probe;
            assert_eq!(
                HostControlRequest::parse(&serde_json::to_vec(&invalid).unwrap()),
                Err(HostControlError::InvalidPayload)
            );
        }

        let mut missing_session = valid.clone();
        missing_session["payload"]
            .as_object_mut()
            .unwrap()
            .remove("session_token");
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&missing_session).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
        let mut malformed_session = valid.clone();
        malformed_session["payload"]["session_token"] = Value::String("not-a-session".into());
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&malformed_session).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        for invalid_probe in [
            serde_json::json!({ "mode": "utc" }),
            serde_json::json!({ "mode": "local", "scope": "all_networks" }),
            serde_json::json!({ "mode": "local", "scope": "local_network_ports", "automatic": true }),
            serde_json::json!({ "mode": "ntp", "scope": "global_broadcast" }),
        ] {
            let mut invalid = valid.clone();
            invalid["payload"]["probe"] = invalid_probe;
            assert_eq!(
                HostControlRequest::parse(&serde_json::to_vec(&invalid).unwrap()),
                Err(HostControlError::InvalidPayload)
            );
        }
    }

    #[test]
    fn v2_bacnet_discovery_accepts_only_bounded_instance_range_probe() {
        let valid = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "bacnet-discover-01",
            "operation": "discover_driver_instance",
            "payload": {
                "installation_id": "install-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-main",
                "probe": {
                    "low_device_instance": 0,
                    "high_device_instance": 4194303,
                    "timeout_ms": 1000,
                    "max_devices": 128
                }
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&valid).unwrap())
            .expect("bounded BACnet discovery probe");
        assert!(matches!(
            parsed.operation,
            HostControlOperation::DiscoverDriverInstance { .. }
        ));

        for (field, value) in [
            ("high_device_instance", Value::from(4_194_304u64)),
            ("timeout_ms", Value::from(99u64)),
            ("max_devices", Value::from(129u64)),
        ] {
            let mut invalid = valid.clone();
            invalid["payload"]["probe"][field] = value;
            assert_eq!(
                HostControlRequest::parse(&serde_json::to_vec(&invalid).unwrap()),
                Err(HostControlError::InvalidPayload),
                "BACnet discovery must reject invalid {field}"
            );
        }
    }

    #[test]
    fn rejects_unknown_operations_and_extra_payload_fields() {
        assert_eq!(
            HostControlRequest::parse(&envelope("start_worker", serde_json::json!({}))),
            Err(HostControlError::UnknownOperation)
        );
        assert_eq!(
            HostControlRequest::parse(&envelope(
                "worker_status",
                serde_json::json!({"worker_id":"w1","pid":123})
            )),
            Err(HostControlError::InvalidPayload)
        );
    }

    #[test]
    fn station_point_snapshot_page_is_bounded_and_rejects_duplicate_ids() {
        let valid = envelope(
            "station_point_snapshot_page",
            serde_json::json!({
                "station_id": "station-a",
                "point_ids": ["ahu.sat", "ahu.rat"]
            }),
        );
        assert_eq!(
            HostControlRequest::parse(&valid).unwrap().operation,
            HostControlOperation::StationPointSnapshotPage {
                station_id: "station-a".to_owned(),
                point_ids: vec!["ahu.sat".to_owned(), "ahu.rat".to_owned()],
            }
        );

        let duplicate = envelope(
            "station_point_snapshot_page",
            serde_json::json!({
                "station_id": "station-a",
                "point_ids": ["ahu.sat", "ahu.sat"]
            }),
        );
        assert_eq!(
            HostControlRequest::parse(&duplicate),
            Err(HostControlError::InvalidPayload)
        );

        let oversized = envelope(
            "station_point_snapshot_page",
            serde_json::json!({
                "station_id": "station-a",
                "point_ids": (0..=4096).map(|index| format!("point.{index}")).collect::<Vec<_>>()
            }),
        );
        assert_eq!(
            HostControlRequest::parse(&oversized),
            Err(HostControlError::InvalidPayload)
        );
    }

    #[test]
    fn rejects_invalid_request_ids_and_oversized_frames() {
        let mut invalid: Value =
            serde_json::from_slice(&envelope("ping", serde_json::json!({}))).unwrap();
        invalid["request_id"] = Value::String("bad id".to_owned());
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&invalid).unwrap()),
            Err(HostControlError::InvalidRequestId)
        );
        assert_eq!(
            HostControlRequest::parse(&vec![b'x'; MAX_HOST_CONTROL_FRAME_BYTES + 1]),
            Err(HostControlError::FrameTooLarge)
        );
    }
}

impl HostControlRequest {
    /// Compatibility dispatch for read-only v1 callers and unit tests.
    pub fn dispatch(self, supervisor: &mut crate::WorkerSupervisor) -> Vec<u8> {
        self.dispatch_inner(supervisor, None, None, None)
    }

    /// Dispatch authenticated Host Control requests. Mutating v2 operations
    /// resolve only IDs in the startup-loaded trusted registry; no IPC request
    /// can provide paths, arguments, executable hashes or process parameters.
    pub fn dispatch_with_registry(
        self,
        supervisor: &mut crate::WorkerSupervisor,
        registry: &WorkerRegistry,
    ) -> Vec<u8> {
        self.dispatch_inner(supervisor, Some(registry), None, None)
    }

    /// Dispatch through the single Runtime Host owner, including durable
    /// DriverInstance registration. No caller receives mutable table/ledger
    /// access; both references exist only for this owner-thread call.
    pub fn dispatch_with_instance_state(
        self,
        supervisor: &mut crate::WorkerSupervisor,
        registry: &WorkerRegistry,
        instance_table: &mut HostInstanceTable,
        generation_ledger: Option<&mut HostGenerationLedger>,
    ) -> Vec<u8> {
        self.dispatch_inner(
            supervisor,
            Some(registry),
            Some((instance_table, generation_ledger)),
            None,
        )
    }

    /// Dispatch through the Host owner with trusted provisioning dependencies.
    /// The dependencies must be constructed and owned by the same thread that
    /// owns the table, ledger and Supervisor.
    pub fn dispatch_with_provisioning(
        self,
        supervisor: &mut crate::WorkerSupervisor,
        registry: &WorkerRegistry,
        instance_table: &mut HostInstanceTable,
        generation_ledger: &mut HostGenerationLedger,
        deps: &HostControlProvisioningDeps,
    ) -> Vec<u8> {
        self.dispatch_inner(
            supervisor,
            Some(registry),
            Some((instance_table, Some(generation_ledger))),
            Some(deps),
        )
    }

    fn dispatch_inner(
        self,
        supervisor: &mut crate::WorkerSupervisor,
        registry: Option<&WorkerRegistry>,
        instance_state: Option<(&mut HostInstanceTable, Option<&mut HostGenerationLedger>)>,
        provisioning_deps: Option<&HostControlProvisioningDeps>,
    ) -> Vec<u8> {
        let request_id = self.request_id;
        let version = self.version;
        let result: Result<Value, &'static str> = match self.operation {
            HostControlOperation::StationPointSnapshotPage { station_id, point_ids } => {
                match provisioning_deps {
                    Some(deps) => match deps.runtime_client.point_snapshot_page(point_ids) {
                        Ok(snapshot) if snapshot.station_id == station_id => {
                            let runtime_state = match snapshot.runtime_state {
                                crate::station_runtime::StationRuntimeState::Prepared => "prepared",
                                crate::station_runtime::StationRuntimeState::Running => "running",
                                crate::station_runtime::StationRuntimeState::Stopped => "stopped",
                                crate::station_runtime::StationRuntimeState::Faulted => "faulted",
                            };
                            let deployment_identity = snapshot.deployment_identity.as_ref().map(|identity| {
                                serde_json::json!({
                                    "installation_id": identity.installation_id(),
                                    "project_id": identity.project_id(),
                                    "station_id": identity.station_id(),
                                    "generation": identity.generation(),
                                })
                            });
                            let points = snapshot.points.into_iter().map(|point| {
                                serde_json::json!({
                                    "point_id": point.point_id,
                                    "value": point.value,
                                    "last_write_value": point.last_write_value,
                                })
                            }).collect::<Vec<_>>();
                            Ok(serde_json::json!({
                                "station_id": snapshot.station_id,
                                "generation": snapshot.generation,
                                "runtime_state": runtime_state,
                                "deployment_identity": deployment_identity,
                                "points": points,
                            }))
                        }
                        Ok(_) => Err("station_runtime_identity_mismatch"),
                        Err(_) => Err("station_runtime_point_snapshot_failed"),
                    },
                    None => Err("station_runtime_control_unavailable"),
                }
            }
            HostControlOperation::Ping => Ok(serde_json::json!({
                "service": HOST_CONTROL_CONTRACT,
                "api_version": version,
                "driver_instance_provisioning_configured": provisioning_deps.is_some(),
            })),
            HostControlOperation::ListWorkers => {
                if supervisor.worker_count() > MAX_HOST_CONTROL_WORKERS_PER_RESPONSE {
                    Err("inventory_limit_exceeded")
                } else {
                    match supervisor.list_statuses() {
                        Ok(statuses) => {
                            let mut inventory = Vec::with_capacity(statuses.len());
                            let mut failure = false;
                            for status in statuses {
                                match supervisor.runtime_binding(&status.id) {
                                    Ok(binding) => inventory
                                        .push(worker_inventory_value(&status, &binding, registry)),
                                    Err(_) => {
                                        failure = true;
                                        break;
                                    }
                                }
                            }
                            if failure {
                                Err("supervisor_error")
                            } else {
                                Ok(Value::Array(inventory))
                            }
                        }
                        Err(_) => Err("supervisor_error"),
                    }
                }
            }
            HostControlOperation::StationWorkerInventory {
                installation_id,
                project_id,
                station_id,
            } => match instance_state.as_ref() {
                Some((table, _)) => table
                    .station_instance_inventory(&installation_id, &project_id, &station_id)
                    .and_then(|instances| {
                        let mut inventory = Vec::with_capacity(instances.len());
                        for mut instance in instances {
                            let worker_id = instance
                                .get("worker_id")
                                .and_then(Value::as_str)
                                .filter(|value| !value.is_empty())
                                .ok_or("station_inventory_invalid_worker_id")?
                                .to_owned();

                            let supervisor = match supervisor.status(&worker_id) {
                                Ok(status) => {
                                    let binding = supervisor
                                        .runtime_binding(&worker_id)
                                        .map_err(|_| "supervisor_error")?;
                                    let worker = worker_inventory_value(&status, &binding, registry);
                                    let artifact_generation = instance
                                        .get("artifact_generation")
                                        .and_then(Value::as_u64)
                                        .ok_or("station_inventory_invalid_artifact_generation")?;
                                    let worker_generation = worker
                                        .get("generation")
                                        .and_then(Value::as_u64)
                                        .ok_or("supervisor_generation_unavailable")?;
                                    serde_json::json!({
                                        "availability": "available",
                                        "generation_matches_artifact": worker_generation == artifact_generation,
                                        "worker": worker
                                    })
                                }
                                Err(crate::SupervisorError::UnknownWorker(_)) => {
                                    serde_json::json!({
                                        "availability": "not_registered",
                                        "generation_matches_artifact": null,
                                        "worker": null
                                    })
                                }
                                Err(_) => return Err("supervisor_error"),
                            };

                            let object = instance
                                .as_object_mut()
                                .ok_or("station_inventory_invalid_record")?;
                            object.insert("supervisor".to_owned(), supervisor);
                            inventory.push(instance);
                        }
                        Ok(Value::Array(inventory))
                    }),
                None => Err("durable_instance_state_unavailable"),
            },
            HostControlOperation::WorkerStatus { worker_id } => {
                match supervisor.status(&worker_id) {
                    Ok(status) => supervisor
                        .runtime_binding(&worker_id)
                        .map(|binding| worker_inventory_value(&status, &binding, registry))
                        .map_err(|_| "supervisor_error"),
                    Err(crate::SupervisorError::UnknownWorker(_)) => Err("worker_not_found"),
                    Err(_) => Err("supervisor_error"),
                }
            }
            HostControlOperation::BacnetEventLogReadRange {
                installation_id, project_id, station_id, driver_instance_id, probe,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "read_history",
                        "history_read_result", probe, None,
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::BacnetOwsEventQuery {
                installation_id, project_id, station_id, driver_instance_id,
                operation, probe,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    let result_kind = if operation == "ows_get_event_information" {
                        "ows_event_information_result"
                    } else {
                        "ows_alarm_summary_result"
                    };
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, &operation, result_kind,
                        probe, None,
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::WhoHasBacnetObjects {
                installation_id, project_id, station_id, driver_instance_id, probe,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "who_has", "who_has_result",
                        probe, None,
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::TimeSynchronizeBacnetDevice {
                installation_id, project_id, station_id, driver_instance_id,
                session_token, probe,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let (Some((table, _)), Some(deps)) =
                    (instance_state.as_ref(), provisioning_deps)
                {
                    run_bacnet_time_synchronize(
                        supervisor, table, deps, &request_id, &installation_id,
                        &project_id, &station_id, &driver_instance_id,
                        &session_token, probe,
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::ChangeBacnetDeviceIds {
                installation_id, project_id, station_id, driver_instance_id,
                session_token, probe,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let (Some((table, _)), Some(deps)) =
                    (instance_state.as_ref(), provisioning_deps)
                {
                    run_bacnet_change_device_ids(
                        supervisor, table, deps, &request_id, &installation_id,
                        &project_id, &station_id, &driver_instance_id,
                        &session_token, probe,
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::DiscoverDriverInstance {
                installation_id,
                project_id,
                station_id,
                driver_instance_id,
                probe,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    match table.get(
                        &installation_id,
                        &project_id,
                        &station_id,
                        &driver_instance_id,
                    ) {
                        Some(record) if record.state == HostInstanceState::Active => {
                            // Origin comes only from the trusted Host Worker profile.
                            // The Worker discovery payload is validated against its
                            // exact seven-field contract before this metadata is injected.
                            let device_origin = registry
                                .and_then(|trusted| trusted.profile(&record.prepared.profile_id))
                                .map(|profile| profile.device_origin())
                                .unwrap_or(DeviceOrigin::Unknown);
                            let expected_protocol = discovery_observation_protocol_for_driver(
                                &record.prepared.spec.expected_identity.driver_id,
                            );
                            let worker_id = record.prepared.spec.id.clone();
                            match supervisor.status(&worker_id) {
                                Ok(status) if status.state == crate::WorkerState::Running => {
                                    match supervisor.runtime_binding(&worker_id) {
                                        Ok(binding) => match supervisor.request_worker_command(
                                            &worker_id,
                                            "discover",
                                            probe.clone(),
                                            Duration::from_secs(15),
                                        ) {
                                            Ok(frame) => {
                                                let response = crate::ipc::IpcEnvelope::parse(&frame)
                                                    .map_err(|_| "driver_discovery_response_invalid");
                                                match response {
                                                    Ok(response) if response.kind == "discover_result" => {
                                                        let observations = response.payload
                                                            .get("observations")
                                                            .and_then(Value::as_array)
                                                            .ok_or("driver_discovery_observations_missing");
                                                        match observations {
                                                            Ok(observations) if observations.len() <= 256 => {
                                                                let valid = expected_protocol.is_some_and(|expected_protocol| {
                                                                    observations.iter().all(|observation| {
                                                                        observation.as_object().is_some_and(|object| {
                                                                            object.len() == 7
                                                                                && object.get("id").and_then(Value::as_str).is_some_and(|value| !value.is_empty())
                                                                                && object.get("source_driver_id").and_then(Value::as_str) == Some(driver_instance_id.as_str())
                                                                                && object.get("protocol").and_then(Value::as_str) == Some(expected_protocol)
                                                                                && object.get("protocol_address").and_then(Value::as_str).is_some_and(|value| !value.is_empty())
                                                                                && object.get("observed_at_unix_ms").and_then(Value::as_u64).is_some_and(|value| value > 0)
                                                                                && object.get("confidence_basis_points").and_then(Value::as_u64).is_some_and(|value| value <= 10_000)
                                                                                && object.get("identity_evidence").and_then(Value::as_array).is_some()
                                                                        })
                                                                    })
                                                                });
                                                                if valid {
                                                                    match stamp_discovery_observation_origin(observations, device_origin) {
                                                                        Ok(mut trusted_observations) => {
                                                                            let observed_at_unix_ms = SystemTime::now()
                                                                                .duration_since(UNIX_EPOCH)
                                                                                .ok()
                                                                                .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
                                                                                .filter(|value| *value > 0)
                                                                                .ok_or("discovery_observation_clock_unavailable");
                                                                            match observed_at_unix_ms {
                                                                                Ok(observed_at_unix_ms) => {
                                                                                    stamp_discovery_observation_time(
                                                                                        &mut trusted_observations,
                                                                                        observed_at_unix_ms,
                                                                                    );
                                                                                    Ok(serde_json::json!({
                                                                                        "worker_id": worker_id,
                                                                                        "runtime_generation": binding.generation,
                                                                                        "observations": trusted_observations
                                                                                    }))
                                                                                }
                                                                                Err(error) => Err(error),
                                                                            }
                                                                        },
                                                                        Err(error) => Err(error),
                                                                    }
                                                                } else {
                                                                    Err("driver_discovery_observation_contract_invalid")
                                                                }
                                                            }
                                                            Ok(_) => Err("driver_discovery_result_limit_exceeded"),
                                                            Err(error) => Err(error),
                                                        }
                                                    }
                                                    Ok(_) => Err("driver_discovery_worker_rejected"),
                                                    Err(error) => Err(error),
                                                }
                                            }
                                            Err(_) => Err("driver_discovery_command_failed"),
                                        },
                                        Err(_) => Err("driver_discovery_runtime_binding_unavailable"),
                                    }
                                }
                                Ok(_) => Err("driver_instance_worker_not_running"),
                                Err(_) => Err("driver_instance_worker_not_found"),
                            }
                        }
                        Some(_) => Err("driver_instance_not_active"),
                        None => Err("driver_instance_not_registered"),
                    }
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }

            HostControlOperation::LearnBacnetPoints {
                installation_id, project_id, station_id, driver_instance_id,
                device_instance, timeout_ms, offset, limit,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "enumerate_point_objects",
                        "point_object_enumeration_result",
                        serde_json::json!({
                            "device_instance": device_instance,
                            "timeout_ms": timeout_ms,
                            "offset": offset,
                            "limit": limit
                        }),
                        None,
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::DiscoverBacnetPoint {
                installation_id, project_id, station_id, driver_instance_id,
                device_instance, object_type, object_instance, timeout_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "discover_point_properties",
                        "point_property_discovery_result",
                        serde_json::json!({
                            "device_instance": device_instance,
                            "object_type": object_type,
                            "object_instance": object_instance,
                            "timeout_ms": timeout_ms
                        }),
                        Some((object_type, object_instance)),
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::DiscoverBacnetSchedules {
                installation_id, project_id, station_id, driver_instance_id,
                device_instance, timeout_ms, offset, limit,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "discover_schedules",
                        "schedule_discovery_result",
                        serde_json::json!({
                            "device_instance": device_instance,
                            "timeout_ms": timeout_ms,
                            "offset": offset,
                            "limit": limit
                        }),
                        None,
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::ReadBacnetScheduleDetails {
                installation_id, project_id, station_id, driver_instance_id,
                device_instance, object_instance, timeout_ms, exception_offset, exception_limit,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "read_schedule_details",
                        "schedule_details_result",
                        serde_json::json!({
                            "device_instance": device_instance,
                            "object_instance": object_instance,
                            "timeout_ms": timeout_ms,
                            "exception_offset": exception_offset,
                            "exception_limit": exception_limit
                        }),
                        Some((17, object_instance)),
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::ReadBacnetCalendarDetails {
                installation_id, project_id, station_id, driver_instance_id,
                device_instance, object_instance, timeout_ms, offset, limit,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "read_calendar_details",
                        "calendar_details_result",
                        serde_json::json!({
                            "device_instance": device_instance,
                            "object_instance": object_instance,
                            "timeout_ms": timeout_ms,
                            "offset": offset,
                            "limit": limit
                        }),
                        Some((6, object_instance)),
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::DiscoverBacnetPointArrayElements {
                installation_id, project_id, station_id, driver_instance_id,
                device_instance, object_type, object_instance, property_id, timeout_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "discover_point_array_elements",
                        "point_array_elements_result",
                        serde_json::json!({
                            "device_instance": device_instance,
                            "object_type": object_type,
                            "object_instance": object_instance,
                            "property_id": property_id,
                            "timeout_ms": timeout_ms
                        }),
                        Some((object_type, object_instance)),
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::DiscoverBacnetPointFacets {
                installation_id, project_id, station_id, driver_instance_id,
                device_instance, object_type, object_instance, timeout_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "discover_point_facets",
                        "point_facets_result",
                        serde_json::json!({
                            "device_instance": device_instance,
                            "object_type": object_type,
                            "object_instance": object_instance,
                            "timeout_ms": timeout_ms
                        }),
                        Some((object_type, object_instance)),
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::CheckBacnetPriorityArray {
                installation_id, project_id, station_id, driver_instance_id,
                device_instance, object_type, object_instance, timeout_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "check_point_priority_array",
                        "point_priority_array_result",
                        serde_json::json!({
                            "device_instance": device_instance,
                            "object_type": object_type,
                            "object_instance": object_instance,
                            "timeout_ms": timeout_ms
                        }),
                        Some((object_type, object_instance)),
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::BacnetCovSubscription {
                installation_id,
                project_id,
                station_id,
                driver_instance_id,
                session_token,
                request_id,
                operation,
                device_instance,
                object_type,
                object_instance,
                process_identifier,
                property_id,
                array_index,
                cov_increment,
                confirmed,
                lifetime_seconds,
                timeout_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let (Some((table, _)), Some(deps)) =
                    (instance_state.as_ref(), provisioning_deps)
                {
                    let auth_result = (|| -> Result<String, &'static str> {
                        let now_unix = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_err(|_| "operator_session_clock_unavailable")?
                            .as_secs();
                        let principal_id = deps
                            .operator_identity_store
                            .validate_session_read_only(&session_token, now_unix)
                            .map_err(|_| "operator_session_validation_failed")?
                            .ok_or("operator_session_invalid_or_expired")?;
                        let principal = deps
                            .operator_identity_store
                            .principal_for_user(&principal_id)
                            .map_err(|_| "operator_identity_unavailable")?;
                        principal
                            .require(
                                "bacnet.cov.manage",
                                Scope::Station,
                                Some(&installation_id),
                                Some(&project_id),
                                Some(&station_id),
                            )
                            .map_err(|_| "operator_bacnet_cov_scope_denied")?;
                        Ok(principal_id)
                    })();
                    match auth_result {
                        Err(error) => Err(error),
                        Ok(principal_id) => (|| -> Result<Value, &'static str> {
                            let driver = table
                                .get(
                                    &installation_id,
                                    &project_id,
                                    &station_id,
                                    &driver_instance_id,
                                )
                                .ok_or("driver_instance_not_registered")?;
                            if driver.prepared.spec.expected_identity.driver_id != "bacnet-ip" {
                                return Err("bacnet_cov_requires_bacnet_ip");
                            }
                            let cov_operation = match operation.as_str() {
                                "subscribe" => crate::bacnet_client_cov::CovOperation::Subscribe,
                                "unsubscribe" => crate::bacnet_client_cov::CovOperation::Unsubscribe,
                                "renew" => crate::bacnet_client_cov::CovOperation::Renew,
                                _ => return Err("bacnet_cov_operation_unsupported"),
                            };
                            let audit = |phase: &str, outcome: &str| -> Result<(), &'static str> {
                                let now = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .map_err(|_| "audit_clock_unavailable")?;
                                let seed = format!(
                                    "{request_id}:bacnet-cov:{phase}:{principal_id}:{}",
                                    now.as_nanos()
                                );
                                let digest = Sha256::digest(seed.as_bytes());
                                let event_id = format!(
                                    "bacnet-cov-{}",
                                    digest
                                        .iter()
                                        .map(|byte| format!("{byte:02x}"))
                                        .collect::<String>()
                                );
                                deps.audit_chain
                                    .append(AuditEvent {
                                        event_id,
                                        occurred_at: format!("unix-seconds:{}", now.as_secs()),
                                        actor_id: principal_id.clone(),
                                        action: "bacnet.client_cov.subscription".to_owned(),
                                        resource_type: "bacnet_device_manager".to_owned(),
                                        resource_id: driver_instance_id.clone(),
                                        outcome: outcome.to_owned(),
                                        details: serde_json::json!({
                                            "installation_id": installation_id,
                                            "project_id": project_id,
                                            "station_id": station_id,
                                            "device_instance": device_instance,
                                            "object_type": object_type,
                                            "object_instance": object_instance,
                                            "process_identifier": process_identifier,
                                            "cov_increment": cov_increment.map(|value| f64::from(value.value())),
                                            "operation": operation,
                                            "request_id": request_id,
                                            "phase": phase
                                        }),
                                    })
                                    .map(|_| ())
                                    .map_err(|_| "audit_append_failed")
                            };
                            audit("requested", "requested")?;
                            let configured_worker_timeout_ms = driver
                                .prepared
                                .spec
                                .initial_config
                                .as_ref()
                                .and_then(Value::as_object)
                                .and_then(|config| config.get("timeout_ms"))
                                .and_then(Value::as_u64)
                                .filter(|timeout| (100..=30_000).contains(timeout))
                                .ok_or("bacnet_cov_worker_timeout_missing")?;
                            if timeout_ms > configured_worker_timeout_ms
                                || timeout_ms > crate::bacnet_client_cov::REQUEST_TIMEOUT_MS
                            {
                                return Err("bacnet_cov_timeout_exceeds_worker_or_station_deadline");
                            }
                            let worker_id = driver.prepared.spec.id.clone();
                            let active = driver
                                .active_session
                                .as_ref()
                                .ok_or("driver_instance_active_session_missing")?;
                            let binding = supervisor
                                .runtime_binding(&worker_id)
                                .map_err(|_| "driver_instance_runtime_binding_unavailable")?;
                            if binding.generation != active.runtime_generation
                                || binding.lifecycle_state != crate::WorkerLifecycleState::Ready
                                || active.worker_id() != worker_id
                                || active.station_id() != station_id
                                || active.driver_instance_id() != driver_instance_id
                            {
                                return Err("bacnet_cov_worker_binding_mismatch");
                            }
                            let worker_epoch = active.epoch;
                            let station_request = deps.runtime_client.begin_bacnet_client_cov_with_increment(
                                crate::bacnet_client_cov::CovKey {
                                    driver_instance_id: driver_instance_id.clone(),
                                    device_instance: u32::try_from(device_instance)
                                        .map_err(|_| "bacnet_cov_device_invalid")?,
                                    object_type: u16::try_from(object_type)
                                        .map_err(|_| "bacnet_cov_object_type_invalid")?,
                                    object_instance: u32::try_from(object_instance)
                                        .map_err(|_| "bacnet_cov_object_instance_invalid")?,
                                    process_identifier: u32::try_from(process_identifier)
                                        .map_err(|_| "bacnet_cov_process_invalid")?,
                                    property_identifier: property_id
                                        .map(u32::try_from)
                                        .transpose()
                                        .map_err(|_| "bacnet_cov_property_invalid")?,
                                    array_index: array_index
                                        .map(u32::try_from)
                                        .transpose()
                                        .map_err(|_| "bacnet_cov_array_index_invalid")?,
                                },
                                cov_operation,
                                confirmed,
                                u32::try_from(lifetime_seconds)
                                    .map_err(|_| "bacnet_cov_lifetime_invalid")?,
                                cov_increment,
                                deps.runtime_client.monotonic_now_ms()?,
                                worker_epoch,
                            )?;
                            let worker_payload = bacnet_cov_command_payload(&station_request, timeout_ms);
                            let result = run_bacnet_point_worker_command(
                                supervisor,
                                table,
                                &installation_id,
                                &project_id,
                                &station_id,
                                &driver_instance_id,
                                "cov_subscription",
                                "cov_subscription_pending",
                                worker_payload,
                                Some((object_type, object_instance)),
                            );
                            match result {
                                Ok(value) => {
                                    let state = value
                                        .get("result")
                                        .and_then(|payload| payload.get("state"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("pending");
                                    audit("submitted", state)?;
                                    Ok(value)
                                }
                                Err(error) => {
                                    let station_failure = deps.runtime_client.fail_bacnet_client_cov(
                                        &driver_instance_id,
                                        station_request.request_id,
                                        error,
                                        worker_epoch,
                                    );
                                    let audit_failure = audit("failed", "failed");
                                    match (station_failure, audit_failure) {
                                        (Err(station_error), _) => Err(station_error),
                                        (_, Err(audit_error)) => Err(audit_error),
                                        _ => Err(error),
                                    }
                                }
                            }
                        })(),
                    }
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::BacnetCovSubscriptionStatus {
                installation_id,
                project_id,
                station_id,
                driver_instance_id,
                session_token,
                request_id,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let (Some((table, _)), Some(deps)) =
                    (instance_state.as_ref(), provisioning_deps)
                {
                    let auth_result = (|| -> Result<String, &'static str> {
                        let now_unix = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_err(|_| "operator_session_clock_unavailable")?
                            .as_secs();
                        let principal_id = deps
                            .operator_identity_store
                            .validate_session_read_only(&session_token, now_unix)
                            .map_err(|_| "operator_session_validation_failed")?
                            .ok_or("operator_session_invalid_or_expired")?;
                        let principal = deps
                            .operator_identity_store
                            .principal_for_user(&principal_id)
                            .map_err(|_| "operator_identity_unavailable")?;
                        principal
                            .require(
                                "bacnet.cov.manage",
                                Scope::Station,
                                Some(&installation_id),
                                Some(&project_id),
                                Some(&station_id),
                            )
                            .map_err(|_| "operator_bacnet_cov_scope_denied")?;
                        Ok(principal_id)
                    })();
                    match auth_result {
                        Err(error) => Err(error),
                        Ok(principal_id) => (|| -> Result<Value, &'static str> {
                            let driver = table
                                .get(
                                    &installation_id,
                                    &project_id,
                                    &station_id,
                                    &driver_instance_id,
                                )
                                .ok_or("driver_instance_not_registered")?;
                            if driver.prepared.spec.expected_identity.driver_id != "bacnet-ip" {
                                return Err("bacnet_cov_requires_bacnet_ip");
                            }
                            let result = run_bacnet_point_worker_command(
                                supervisor,
                                table,
                                &installation_id,
                                &project_id,
                                &station_id,
                                &driver_instance_id,
                                "cov_subscription_status",
                                "cov_subscription_status_result",
                                serde_json::json!({ "request_id": request_id }),
                                None,
                            )?;
                            let state = result
                                .get("result")
                                .and_then(|payload| payload.get("state"))
                                .and_then(Value::as_str)
                                .unwrap_or("failed");
                            if state == "pending" {
                                return Ok(result);
                            }
                            let worker_id = driver.prepared.spec.id.clone();
                            let active = driver
                                .active_session
                                .as_ref()
                                .ok_or("driver_instance_active_session_missing")?;
                            let binding = supervisor
                                .runtime_binding(&worker_id)
                                .map_err(|_| "driver_instance_runtime_binding_unavailable")?;
                            if binding.generation != active.runtime_generation
                                || binding.lifecycle_state != crate::WorkerLifecycleState::Ready
                                || active.worker_id() != worker_id
                                || active.station_id() != station_id
                                || active.driver_instance_id() != driver_instance_id
                            {
                                return Err("bacnet_cov_worker_binding_mismatch");
                            }
                            let worker_epoch = active.epoch;
                            let station_request_id = u8::try_from(request_id)
                                .map_err(|_| "bacnet_cov_request_id_invalid")?;
                            let station_transition = if state == "acknowledged" {
                                deps.runtime_client.acknowledge_bacnet_client_cov(
                                    &driver_instance_id,
                                    station_request_id,
                                    deps.runtime_client.monotonic_now_ms()?,
                                    worker_epoch,
                                )
                            } else {
                                let reason = result
                                    .get("result")
                                    .and_then(|payload| payload.get("code"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("worker_cov_failed");
                                deps.runtime_client.fail_bacnet_client_cov(
                                    &driver_instance_id,
                                    station_request_id,
                                    reason,
                                    worker_epoch,
                                )
                            };
                            station_transition?;
                            let now = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map_err(|_| "audit_clock_unavailable")?;
                            let seed = format!(
                                "{request_id}:bacnet-cov:status:{principal_id}:{state}:{}",
                                now.as_nanos()
                            );
                            let digest = Sha256::digest(seed.as_bytes());
                            let event_id = format!(
                                "bacnet-cov-{}",
                                digest
                                    .iter()
                                    .map(|byte| format!("{byte:02x}"))
                                    .collect::<String>()
                            );
                            deps.audit_chain
                                .append(AuditEvent {
                                    event_id,
                                    occurred_at: format!("unix-seconds:{}", now.as_secs()),
                                    actor_id: principal_id,
                                    action: "bacnet.client_cov.subscription.status".to_owned(),
                                    resource_type: "bacnet_device_manager".to_owned(),
                                    resource_id: driver_instance_id.clone(),
                                    outcome: state.to_owned(),
                                    details: serde_json::json!({
                                        "installation_id": installation_id,
                                        "project_id": project_id,
                                        "station_id": station_id,
                                        "request_id": request_id
                                    }),
                                })
                                .map_err(|_| "audit_append_failed")?;
                            Ok(result)
                        })(),
                    }
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::ReadBacnetPoint {
                installation_id, project_id, station_id, driver_instance_id,
                device_instance, object_type, object_instance, property_id,
                array_index, timeout_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "read", "read_result",
                        serde_json::json!({
                            "device_instance": device_instance,
                            "object_type": object_type,
                            "object_instance": object_instance,
                            "property_id": property_id,
                            "array_index": array_index,
                            "timeout_ms": timeout_ms
                        }),
                        Some((object_type, object_instance)),
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::GrantBacnetCommandLease {
                installation_id, project_id, station_id, driver_instance_id, session_token,
                point_ids, allowed_priorities, duration_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION { Err("unsupported_version") }
                else if let (Some((table, _)), Some(deps)) = (instance_state.as_ref(), provisioning_deps) {
                    run_grant_bacnet_command_lease(table, deps, &request_id, &installation_id, &project_id,
                        &station_id, &driver_instance_id, &session_token, point_ids, allowed_priorities, duration_ms)
                } else { Err("durable_instance_state_unavailable") }
            }
            HostControlOperation::RenewBacnetCommandLease {
                installation_id, project_id, station_id, driver_instance_id, session_token,
                lease_id, point_id, duration_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION { Err("unsupported_version") }
                else if let (Some((table, _)), Some(deps)) = (instance_state.as_ref(), provisioning_deps) {
                    run_renew_bacnet_command_lease(table, deps, &request_id, &installation_id, &project_id,
                        &station_id, &driver_instance_id, &session_token, &lease_id, &point_id, duration_ms)
                } else { Err("durable_instance_state_unavailable") }
            }
            HostControlOperation::RevokeBacnetCommandLease {
                installation_id, project_id, station_id, session_token, lease_id, point_id,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION { Err("unsupported_version") }
                else if let Some(deps) = provisioning_deps {
                    run_revoke_bacnet_command_lease(deps, &request_id, &installation_id, &project_id,
                        &station_id, &session_token, &lease_id, &point_id)
                } else { Err("durable_instance_state_unavailable") }
            }
            HostControlOperation::WriteBacnetPoint {
                installation_id, project_id, station_id, driver_instance_id, session_token,
                point_id, device_instance, object_type, object_instance, property_id,
                array_index, priority, value, timeout_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let (Some((table, _)), Some(deps)) =
                    (instance_state.as_ref(), provisioning_deps)
                {
                    run_bacnet_point_write_command(
                        supervisor,
                        table,
                        deps,
                        &request_id,
                        &installation_id,
                        &project_id,
                        &station_id,
                        &driver_instance_id,
                        &session_token,
                        &point_id,
                        device_instance,
                        object_type,
                        object_instance,
                        property_id,
                        array_index,
                        priority,
                        value,
                        timeout_ms,
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::PollBacnetBatch {
                installation_id, project_id, station_id, driver_instance_id,
                network_number, device_instance, use_rpm, items, timeout_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    // PollList wire fields are untrusted. Rebuild every object /
                    // property tuple from the active, signed Station Artifact and
                    // require the exact installation/project/station/driver scope.
                    let signed_items = (|| {
                        let point_ids = items
                            .iter()
                            .map(|item| {
                                item.get("point_id")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                                    .ok_or("bacnet_poll_point_identity_invalid")
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        let signed_target = table
                            .resolve_bacnet_poll_target(
                                network_number,
                                device_instance,
                                &point_ids,
                            )
                            .map_err(|_| "bacnet_poll_signed_manifest_invalid")?
                            .filter(|target| {
                                target.0 == installation_id
                                    && target.1 == project_id
                                    && target.2 == station_id
                                    && target.3 == driver_instance_id
                            })
                            .ok_or("bacnet_poll_target_not_in_signed_station_manifest")?;
                        Ok::<_, &'static str>(signed_target.5)
                    })();

                    match signed_items {
                        Err(error) => Err(error),
                        Ok(signed_items) => {
                            // Niagara BBacnetDevice.poll(): retry the same signed,
                            // device-scoped PollList with ReadProperty only for Reject 9.
                            match run_niagara_rpm_with_reject9_fallback(use_rpm, |rpm| {
                                run_bacnet_point_worker_command(
                                    supervisor, table, &installation_id, &project_id,
                                    &station_id, &driver_instance_id, "poll_batch",
                                    "poll_batch_result",
                                    serde_json::json!({
                                        "network_number": network_number,
                                        "device_instance": device_instance,
                                        "use_rpm": rpm,
                                        "items": signed_items.clone(),
                                        "timeout_ms": timeout_ms
                                    }),
                                    None,
                                )
                            }) {
                                Ok(result) if result.get("batch_error").is_some() => {
                                    Err("bacnet_poll_worker_batch_failed")
                                }
                                result => result,
                            }
                        }
                    }
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::ReadBacnetHistory {
                installation_id, project_id, station_id, driver_instance_id,
                device_instance, object_type, object_instance, first_sequence, count,
                range_mode, reference_time, timeout_ms,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, _)) = instance_state.as_ref() {
                    let mut worker_payload = serde_json::json!({
                        "device_instance": device_instance,
                        "object_type": object_type,
                        "object_instance": object_instance,
                        "first_sequence": first_sequence,
                        "count": count,
                        "range_mode": range_mode,
                        "timeout_ms": timeout_ms
                    });
                    if let Some(reference_time) = reference_time {
                        worker_payload["reference_time"] = reference_time;
                    }
                    run_bacnet_point_worker_command(
                        supervisor, table, &installation_id, &project_id,
                        &station_id, &driver_instance_id, "read_history",
                        "history_read_result",
                        worker_payload,
                        Some((object_type, object_instance)),
                    )
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::StartWorker { .. } => {
                // Legacy registry-ID start bypasses signed Station artifacts,
                // Runtime admission and the staged READY/handshake barrier.
                Err("staged_driver_instance_start_required")
            }
            HostControlOperation::RegisterDriverInstance { descriptor } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, Some(ledger))) = instance_state {
                    match registry {
                        None => Err("worker_registry_unavailable"),
                        Some(catalog) => table
                            .register_durable(catalog, &descriptor, ledger)
                            .map(|registration| serde_json::json!({
                                "disposition": match registration.disposition {
                                    crate::host_instance_table::RegistrationDisposition::Registered => "registered",
                                    crate::host_instance_table::RegistrationDisposition::IdempotentReplay => "idempotent_replay",
                                },
                                "worker_id": registration.worker_id,
                                "artifact_generation": registration.artifact_generation,
                                "runtime_generation": null,
                                "runtime_generation_authority": "rust_supervisor_on_start"
                            }))
                            .map_err(|_| "driver_instance_registration_rejected"),
                    }
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::ProvisionDriverInstance {
                installation_id,
                project_id,
                station_id,
                driver_instance_id,
                manifest_id,
                manifest_sha256,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else {
                    match instance_state {
                        None => Err("durable_instance_state_unavailable"),
                        Some((table, Some(ledger))) => {
                            if let Some(record) = table.get(
                                &installation_id,
                                &project_id,
                                &station_id,
                                &driver_instance_id,
                            ) {
                                if record.state != HostInstanceState::Prepared {
                                    Err("driver_instance_not_prepared")
                                } else {
                                    match table.provisioning_manifest_matches(
                                        &installation_id,
                                        &project_id,
                                        &station_id,
                                        &driver_instance_id,
                                        &manifest_sha256,
                                    ) {
                                        Some(true) => Ok(serde_json::json!({
                                            "disposition": "idempotent_replay",
                                            "worker_id": record.prepared.spec.id.clone(),
                                            "manifest_id": manifest_id,
                                            "manifest_sha256": manifest_sha256
                                        })),
                                        Some(false) => Err("driver_instance_manifest_conflict"),
                                        None => match provisioning_deps {
                                            Some(deps) => provision_driver_instance_transaction(
                                                table,
                                                ledger,
                                                deps,
                                                &installation_id,
                                                &project_id,
                                                &station_id,
                                                &driver_instance_id,
                                                &manifest_id,
                                                &manifest_sha256,
                                            ),
                                            None => Err(
                                                "driver_instance_provisioning_dependencies_unavailable",
                                            ),
                                        },
                                    }
                                }
                            } else {
                                Err("driver_instance_not_registered")
                            }
                        }
                        Some((_table, None)) => Err("durable_instance_state_unavailable"),
                    }
                }
            }
            HostControlOperation::StartDriverInstance { .. } => {
                // Production Start is owned by HostControlRuntime's pending
                // state machine. Direct dispatch must never block or bypass it.
                Err("staged_start_dispatch_required")
            }
            HostControlOperation::StopDriverInstance {
                installation_id,
                project_id,
                station_id,
                driver_instance_id,
            } => {
                if version != HOST_CONTROL_MUTATION_VERSION {
                    Err("unsupported_version")
                } else if let Some((table, Some(ledger))) = instance_state {
                    let record = match table.get(
                        &installation_id,
                        &project_id,
                        &station_id,
                        &driver_instance_id,
                    ) {
                        Some(record) => record,
                        None => {
                            return host_control_error_response(
                                &request_id,
                                version,
                                "driver_instance_not_registered",
                            )
                            .to_string()
                            .into_bytes()
                        }
                    };
                    if !is_bacnet_driver_id(
                        &record.prepared.spec.expected_identity.driver_id,
                    ) {
                        return host_control_error_response(
                            &request_id,
                            version,
                            "driver_instance_protocol_not_bacnet",
                        )
                        .to_string()
                        .into_bytes();
                    }
                    let worker_id = record.prepared.spec.id.clone();
                    let instance_state = record.state.clone();
                    if instance_state == crate::host_instance_table::HostInstanceState::Stopped {
                        // Stop is idempotent after the durable transition: that
                        // transition is written only after Supervisor reaps the
                        // process and Runtime confirms the exact ProcessIdentity.
                        // Verify Supervisor still reports Stopped before ACKing.
                        return match supervisor.status(&worker_id) {
                            Ok(status) if status.state == crate::WorkerState::Stopped => {
                                host_control_success_response_bytes(
                                    &request_id,
                                    version,
                                    worker_status_value(&status),
                                )
                            }
                            _ => host_control_error_response_bytes(
                                &request_id,
                                version,
                                "driver_instance_stopped_state_unconfirmed",
                            ),
                        };
                    }
                    if !matches!(
                        &instance_state,
                        crate::host_instance_table::HostInstanceState::Active
                            | crate::host_instance_table::HostInstanceState::Quarantined
                    ) {
                        return host_control_error_response(
                            &request_id,
                            version,
                            "driver_instance_not_active",
                        )
                        .to_string()
                        .into_bytes();
                    }
                    // Keep the exact Runtime session identity until Supervisor has
                    // synchronously stopped/reaped this Worker. Endpoint fencing alone
                    // does not release the Runtime's process reservation.
                    let runtime_session = table
                        .active_runtime_sessions()
                        .into_iter()
                        .find(|session| session.worker_id == worker_id);
                    if instance_state == crate::host_instance_table::HostInstanceState::Active
                        && runtime_session.is_none()
                    {
                        return host_control_error_response(
                            &request_id,
                            version,
                            "driver_instance_runtime_session_unavailable",
                        )
                        .to_string()
                        .into_bytes();
                    }
                    // A Quarantined record may be retried after an earlier Stop
                    // confirmed the exact process reap and cleared its session,
                    // but failed before clearing the remaining descriptor state.
                    let endpoint_attached = table.endpoint_descriptor_attached(
                        &installation_id,
                        &project_id,
                        &station_id,
                        &driver_instance_id,
                    );
                    let skip_redundant_fence = stop_can_skip_endpoint_fence(
                        &instance_state,
                        runtime_session.is_some(),
                        endpoint_attached,
                    );
                    let fence_result = if skip_redundant_fence {
                        // A prior confirmed Stop may already have removed the
                        // endpoint and Runtime session before persistence failed.
                        // Retry only skips that completed endpoint cleanup.
                        Ok(())
                    } else if endpoint_attached {
                        provisioning_deps
                            .ok_or("driver_instance_endpoint_fence_unavailable")
                            .and_then(|deps| fence_worker_data_plane(deps, &worker_id))
                    } else {
                        Err("driver_instance_endpoint_fence_unavailable")
                    };
                    if fence_result.is_err() {
                        let _ = table.transition_durable(
                            &installation_id,
                            &project_id,
                            &station_id,
                            &driver_instance_id,
                            crate::host_instance_table::HostInstanceState::Quarantined,
                            ledger,
                        );
                        return host_control_error_response(
                            &request_id,
                            version,
                            "driver_instance_endpoint_fence_failed",
                        )
                        .to_string()
                        .into_bytes();
                    }
                    match supervisor.stop(&worker_id) {
                        Ok(status) if status.state == crate::WorkerState::Stopped => {
                            let finalize_result = (|| -> Result<(), &'static str> {
                                if let Some(session) = runtime_session.as_ref() {
                                    let deps = provisioning_deps
                                        .ok_or("driver_instance_endpoint_fence_unavailable")?;
                                    deps.runtime_client
                                        .confirm_process_reaped(
                                            &session.session_id,
                                            session.process_identity.clone(),
                                        )
                                        .map_err(|_| "driver_instance_runtime_reap_unconfirmed")?;
                                } else if instance_state
                                    != crate::host_instance_table::HostInstanceState::Quarantined
                                {
                                    return Err("driver_instance_runtime_session_unavailable");
                                }
                                table
                                    .clear_active_runtime_session(
                                        &installation_id,
                                        &project_id,
                                        &station_id,
                                        &driver_instance_id,
                                        true,
                                        true,
                                    )
                                    .map_err(|_| "driver_instance_runtime_session_clear_failed")?;
                                table
                                    .clear_data_plane_provisioning(
                                        &installation_id,
                                        &project_id,
                                        &station_id,
                                        &driver_instance_id,
                                        true,
                                        true,
                                    )
                                    .map_err(|_| "driver_instance_endpoint_state_clear_failed")?;
                                table
                                    .transition_durable(
                                        &installation_id,
                                        &project_id,
                                        &station_id,
                                        &driver_instance_id,
                                        crate::host_instance_table::HostInstanceState::Stopped,
                                        ledger,
                                    )
                                    .map_err(|_| "driver_instance_stop_persistence_failed")?;
                                Ok(())
                            })();
                            match finalize_result {
                                Ok(()) => Ok(worker_status_value(&status)),
                                Err(error) => {
                                    let _ = table.transition_durable(
                                        &installation_id,
                                        &project_id,
                                        &station_id,
                                        &driver_instance_id,
                                        crate::host_instance_table::HostInstanceState::Quarantined,
                                        ledger,
                                    );
                                    Err(error)
                                }
                            }
                        }
                        _ => {
                            let _ = table.transition_durable(
                                &installation_id,
                                &project_id,
                                &station_id,
                                &driver_instance_id,
                                crate::host_instance_table::HostInstanceState::Quarantined,
                                ledger,
                            );
                            Err("driver_instance_stop_unconfirmed")
                        }
                    }
                } else {
                    Err("durable_instance_state_unavailable")
                }
            }
            HostControlOperation::StopWorker { .. } => {
                // Legacy Worker-ID stop cannot update DriverInstance durable
                // state or prove Runtime revoke/reap. Use StopDriverInstance.
                Err("staged_driver_instance_stop_required")
            }
        };

        let response = match result {
            Ok(value) => serde_json::json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": version,
                "request_id": request_id,
                "ok": true,
                "result": value
            }),
            Err(code) => host_control_error_response(&request_id, version, code),
        };
        let encoded = serde_json::to_vec(&response).unwrap_or_else(|_| b"{}".to_vec());
        if encoded.len() <= MAX_HOST_CONTROL_RESPONSE_BYTES {
            return encoded;
        }
        serde_json::to_vec(&host_control_error_response(
            &request_id,
            version,
            "response_too_large",
        ))
        .unwrap_or_else(|_| b"{}".to_vec())
    }
}

fn host_control_error_response(request_id: &str, version: u64, code: &str) -> Value {
    serde_json::json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": version,
        "request_id": request_id,
        "ok": false,
        "error": {"code": code}
    })
}

/// Supervisor-owned inventory view. Lifecycle state comes from the live
/// WorkerSupervisor; package identity/capabilities come only from the immutable
/// Host-loaded WorkerRegistry. Missing registry metadata is explicit and never
/// reconstructed from a caller-provided request.
fn worker_inventory_value(
    status: &crate::WorkerStatus,
    binding: &crate::WorkerRuntimeBinding,
    registry: Option<&WorkerRegistry>,
) -> Value {
    let mut value = worker_status_value(status);
    let object = value
        .as_object_mut()
        .expect("worker status is always an object");
    object.insert("generation".to_owned(), Value::from(binding.generation));
    object.insert(
        "lifecycle_state".to_owned(),
        Value::String(worker_lifecycle_state_name(binding.lifecycle_state).to_owned()),
    );
    object.insert(
        "binding_worker_id".to_owned(),
        Value::String(binding.worker_id.clone()),
    );
    if let Some(registered) = registry.and_then(|catalog| catalog.get(&status.id)) {
        let identity = &registered.spec.expected_identity;
        let object = value
            .as_object_mut()
            .expect("worker status is always an object");
        object.insert("registered".to_owned(), Value::Bool(true));
        object.insert(
            "driver_id".to_owned(),
            Value::String(identity.driver_id.clone()),
        );
        object.insert(
            "package_version".to_owned(),
            Value::String(identity.package_version.clone()),
        );
        object.insert(
            "package_sha256".to_owned(),
            Value::String(identity.package_sha256.clone()),
        );
        object.insert(
            "ipc_contract_version".to_owned(),
            Value::String(identity.ipc_contract_version.clone()),
        );
        object.insert(
            "capabilities".to_owned(),
            Value::Array(
                identity
                    .capabilities
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
        object.insert(
            "runtime_profile".to_owned(),
            Value::String(match registered.runtime_profile {
                crate::worker_registry::WorkerRuntimeProfile::NativeC => "native-c".to_owned(),
            }),
        );
        object.insert("critical".to_owned(), Value::Bool(registered.critical));
    } else {
        value
            .as_object_mut()
            .expect("worker status is always an object")
            .insert("registered".to_owned(), Value::Bool(false));
    }
    value
}

fn worker_lifecycle_state_name(state: crate::WorkerLifecycleState) -> &'static str {
    match state {
        crate::WorkerLifecycleState::Registered => "registered",
        crate::WorkerLifecycleState::Starting => "starting",
        crate::WorkerLifecycleState::Ready => "ready",
        crate::WorkerLifecycleState::Degraded => "degraded",
        crate::WorkerLifecycleState::Unresponsive => "unresponsive",
        crate::WorkerLifecycleState::Stopping => "stopping",
        crate::WorkerLifecycleState::Stopped => "stopped",
        crate::WorkerLifecycleState::Exited => "exited",
        crate::WorkerLifecycleState::Backoff => "backoff",
        crate::WorkerLifecycleState::Recovering => "recovering",
        crate::WorkerLifecycleState::FailedLockout => "failed_lockout",
        crate::WorkerLifecycleState::Disabled => "disabled",
        crate::WorkerLifecycleState::Quarantined => "quarantined",
    }
}

fn worker_status_value(status: &crate::WorkerStatus) -> Value {
    let state = match status.state {
        crate::WorkerState::Starting => "starting",
        crate::WorkerState::Ready => "ready",
        crate::WorkerState::Running => "running",
        crate::WorkerState::Backoff => "backoff",
        crate::WorkerState::Quarantined => "quarantined",
        crate::WorkerState::Exited => "exited",
        crate::WorkerState::Stopped => "stopped",
        crate::WorkerState::RestartLimitReached => "restart_limit_reached",
    };
    serde_json::json!({
        "worker_id": &status.id,
        "state": state,
        "pid": status.pid,
        "restart_count": status.restart_count,
        "last_exit_code": status.last_exit_code,
        "last_signal_termination": status.last_signal_termination
    })
}

#[cfg(test)]
mod bacnet_worker_timeout_tests {
    use super::*;

    #[test]
    fn worker_command_deadline_exceeds_configured_bacnet_transaction_timeout() {
        assert_eq!(
            bacnet_worker_command_timeout("read", &serde_json::json!({"timeout_ms": 10_000})),
            Duration::from_secs(17)
        );
        assert_eq!(
            bacnet_worker_command_timeout("read", &serde_json::json!({"timeout_ms": 30_000})),
            Duration::from_secs(35)
        );
        assert_eq!(
            bacnet_worker_command_timeout(
                "read_schedule_details",
                &serde_json::json!({
                    "timeout_ms": 10_000,
                    "exception_limit": 16
                })
            ),
            Duration::from_secs(225)
        );
        assert_eq!(
            bacnet_worker_command_timeout(
                "discover_schedules",
                &serde_json::json!({"timeout_ms": 10_000, "limit": 8})
            ),
            Duration::from_secs(505)
        );
        assert_eq!(
            bacnet_worker_command_timeout(
                "read_calendar_details",
                &serde_json::json!({"timeout_ms": 10_000, "limit": 8})
            ),
            Duration::from_secs(105)
        );
        assert_eq!(
            bacnet_worker_command_timeout(
                "who_has",
                &serde_json::json!({ "response_window_ms": 30_000 })
            ),
            Duration::from_secs(35)
        );
        assert_eq!(
            bacnet_worker_command_timeout(
                "who_has",
                &serde_json::json!({ "response_window_ms": 1_500 })
            ),
            Duration::from_secs(17)
        );
        assert_eq!(
            bacnet_worker_command_timeout("read", &serde_json::json!({})),
            Duration::from_secs(17)
        );
    }
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;

    fn request(operation: &str, payload: Value) -> HostControlRequest {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_VERSION,
            "request_id": "dispatch-01",
            "operation": operation,
            "payload": payload
        }))
        .unwrap();
        HostControlRequest::parse(&bytes).unwrap()
    }

    #[test]
    fn worker_inventory_includes_supervisor_pid_generation_and_lifecycle_fence() {
        let status = crate::WorkerStatus {
            id: "worker-a".to_owned(),
            state: crate::WorkerState::Starting,
            pid: Some(4321),
            restart_count: 2,
            last_exit_code: Some(17),
            last_signal_termination: false,
        };
        let binding = crate::WorkerRuntimeBinding {
            worker_id: "worker-a".to_owned(),
            pid: Some(4321),
            generation: 0x0000_0002_0000_0007,
            lifecycle_state: crate::WorkerLifecycleState::Starting,
        };
        let value = worker_inventory_value(&status, &binding, None);
        assert_eq!(value["worker_id"], "worker-a");
        assert_eq!(value["pid"], 4321);
        assert_eq!(value["generation"], 0x0000_0002_0000_0007u64);
        assert_eq!(value["lifecycle_state"], "starting");
        assert_eq!(value["registered"], false);
        assert_eq!(value["restart_count"], 2);
    }

    #[test]
    fn dispatches_ping_and_empty_inventory_with_correlated_responses() {
        let mut supervisor = crate::WorkerSupervisor::new();
        let ping_bytes = request("ping", serde_json::json!({})).dispatch(&mut supervisor);
        assert!(ping_bytes.len() <= MAX_HOST_CONTROL_RESPONSE_BYTES);
        let ping: Value = serde_json::from_slice(&ping_bytes).unwrap();
        assert_eq!(ping["request_id"], "dispatch-01");
        assert_eq!(ping["ok"], true);
        assert_eq!(ping["result"]["service"], HOST_CONTROL_CONTRACT);
        assert_eq!(
            ping["result"]["driver_instance_provisioning_configured"],
            false
        );

        let inventory_bytes =
            request("list_workers", serde_json::json!({})).dispatch(&mut supervisor);
        assert!(inventory_bytes.len() <= MAX_HOST_CONTROL_RESPONSE_BYTES);
        let inventory: Value = serde_json::from_slice(&inventory_bytes).unwrap();
        assert_eq!(inventory["ok"], true);
        assert_eq!(inventory["result"], serde_json::json!([]));
    }

    #[test]
    fn station_worker_inventory_requires_exact_scope_and_host_owned_instance_state() {
        let inventory_request = request(
            "station_worker_inventory",
            serde_json::json!({
                "installation_id": "install-a",
                "project_id": "project-a",
                "station_id": "station-a"
            }),
        );
        let mut supervisor = crate::WorkerSupervisor::new();
        let registry = WorkerRegistry::empty();
        let mut table = HostInstanceTable::new();
        let response: Value =
            serde_json::from_slice(&inventory_request.dispatch_with_instance_state(
                &mut supervisor,
                &registry,
                &mut table,
                None,
            ))
            .unwrap();
        assert_eq!(response["ok"], true);
        assert_eq!(response["result"], serde_json::json!([]));

        let missing_table_response: Value = serde_json::from_slice(
            &request(
                "station_worker_inventory",
                serde_json::json!({
                    "installation_id": "install-a",
                    "project_id": "project-a",
                    "station_id": "station-a"
                }),
            )
            .dispatch(&mut supervisor),
        )
        .unwrap();
        assert_eq!(
            missing_table_response["error"]["code"],
            "durable_instance_state_unavailable"
        );
    }

    #[test]
    fn owner_dispatch_rejects_untrusted_profile_without_starting_a_worker() {
        let path = crate::host_generation_ledger::test_ledger_path("host-control-register");
        let mut ledger = HostGenerationLedger::open(&path).unwrap();
        let mut table = HostInstanceTable::new();
        let registry = WorkerRegistry::empty();
        let mut supervisor = crate::WorkerSupervisor::new();
        let descriptor = serde_json::json!({
            "profile_id":"not-installed",
            "installation_id":"install-1",
            "project_id":"project-1",
            "station_id":"station-1",
            "driver_instance_id":"driver-1",
            "generation":1,
            "config_schema_version":1,
            "config":{"endpoint":"127.0.0.1:502"}
        });
        let bytes = serde_json::to_vec(&serde_json::json!({
            "contract":HOST_CONTROL_CONTRACT,
            "version":HOST_CONTROL_MUTATION_VERSION,
            "request_id":"register-owner-01",
            "operation":"register_driver_instance",
            "payload":{"descriptor":descriptor}
        }))
        .unwrap();
        let request = HostControlRequest::parse(&bytes).unwrap();
        let response: Value = serde_json::from_slice(&request.dispatch_with_instance_state(
            &mut supervisor,
            &registry,
            &mut table,
            Some(&mut ledger),
        ))
        .unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(
            response["error"]["code"],
            "driver_instance_registration_rejected"
        );
        assert_eq!(supervisor.worker_count(), 0);
        assert!(table.is_empty());
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn worker_status_failure_is_structured_and_does_not_leak_host_details() {
        let mut supervisor = crate::WorkerSupervisor::new();
        let response_bytes = request(
            "worker_status",
            serde_json::json!({"worker_id": "missing-worker"}),
        )
        .dispatch(&mut supervisor);
        let response: Value = serde_json::from_slice(&response_bytes).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["error"]["code"], "worker_not_found");
        assert!(response.get("pid").is_none());
        assert!(response.get("executable").is_none());
    }
}

#[cfg(test)]
mod lifecycle_v2_tests {
    use super::*;
    use serde_json::json;

    fn raw(version: u64, operation: &str, payload: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": version,
            "request_id": "lifecycle-v2-test",
            "operation": operation,
            "payload": payload
        }))
        .unwrap()
    }

    #[test]
    fn v2_mutations_accept_only_registered_worker_ids_and_v1_stays_read_only() {
        let start = HostControlRequest::parse(&raw(
            HOST_CONTROL_MUTATION_VERSION,
            "start_worker",
            json!({"worker_id":"modbus-instance-1"}),
        ))
        .unwrap();
        assert_eq!(
            start.operation,
            HostControlOperation::StartWorker {
                worker_id: "modbus-instance-1".to_owned()
            }
        );

        let ping_v2 =
            HostControlRequest::parse(&raw(HOST_CONTROL_MUTATION_VERSION, "ping", json!({})))
                .unwrap();
        assert_eq!(ping_v2.version, HOST_CONTROL_MUTATION_VERSION);
        assert_eq!(ping_v2.operation, HostControlOperation::Ping);

        let status_v2 = HostControlRequest::parse(&raw(
            HOST_CONTROL_MUTATION_VERSION,
            "worker_status",
            json!({"worker_id":"modbus-instance-1"}),
        ))
        .unwrap();
        assert_eq!(status_v2.version, HOST_CONTROL_MUTATION_VERSION);
        assert_eq!(
            status_v2.operation,
            HostControlOperation::WorkerStatus {
                worker_id: "modbus-instance-1".to_owned()
            }
        );

        let stop = HostControlRequest::parse(&raw(
            HOST_CONTROL_MUTATION_VERSION,
            "stop_worker",
            json!({"worker_id":"modbus-instance-1"}),
        ))
        .unwrap();
        assert_eq!(
            stop.operation,
            HostControlOperation::StopWorker {
                worker_id: "modbus-instance-1".to_owned()
            }
        );

        let stop_instance = HostControlRequest::parse(&raw(
            HOST_CONTROL_MUTATION_VERSION,
            "stop_driver_instance",
            json!({
                "installation_id":"install-a",
                "project_id":"project-a",
                "station_id":"station-a",
                "driver_instance_id":"bacnet-ip-main"
            }),
        ))
        .unwrap();
        assert_eq!(
            stop_instance.operation,
            HostControlOperation::StopDriverInstance {
                installation_id: "install-a".to_owned(),
                project_id: "project-a".to_owned(),
                station_id: "station-a".to_owned(),
                driver_instance_id: "bacnet-ip-main".to_owned()
            }
        );
        assert_eq!(
            HostControlRequest::parse(&raw(
                HOST_CONTROL_MUTATION_VERSION,
                "stop_driver_instance",
                json!({"installation_id":"install-a"})
            )),
            Err(HostControlError::InvalidPayload)
        );

        assert_eq!(
            HostControlRequest::parse(&raw(
                HOST_CONTROL_VERSION,
                "start_worker",
                json!({"worker_id":"w1"})
            )),
            Err(HostControlError::UnknownOperation)
        );
        assert_eq!(
            HostControlRequest::parse(&raw(
                HOST_CONTROL_MUTATION_VERSION,
                "start_worker",
                json!({"worker_id":"w1","executable":"/tmp/evil"})
            )),
            Err(HostControlError::InvalidPayload)
        );
    }

    #[test]
    fn legacy_worker_id_start_and_stop_are_rejected_in_favor_of_staged_lifecycle() {
        for operation in ["start_worker", "stop_worker"] {
            let request = HostControlRequest::parse(&raw(
                HOST_CONTROL_MUTATION_VERSION,
                operation,
                json!({"worker_id":"registered-worker"}),
            ))
            .unwrap();
            let mut supervisor = crate::WorkerSupervisor::new();
            let response =
                request.dispatch_with_registry(&mut supervisor, &WorkerRegistry::empty());
            let response: Value = serde_json::from_slice(&response).unwrap();
            assert_eq!(response["version"], HOST_CONTROL_MUTATION_VERSION);
            assert_eq!(response["ok"], false);
            let expected = if operation == "start_worker" {
                "staged_driver_instance_start_required"
            } else {
                "staged_driver_instance_stop_required"
            };
            assert_eq!(response["error"]["code"], expected);
            assert_eq!(supervisor.worker_count(), 0);
        }
    }
}

#[cfg(test)]
pub(crate) mod provisioning_fault_injection_tests {
    use super::*;
    use crate::driver_admission::{test_complete_evidence, DriverAdmissionGate};
    use crate::host_generation_ledger::{LedgerInstanceKey, LedgerInstanceState};
    use crate::ipc::WorkerScope;
    use crate::lifecycle::WorkerIdentity;
    use crate::worker_registry::PreparedWorkerInstance;
    use crate::{RestartPolicy, WorkerSpec};
    use sha2::{Digest, Sha256};
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    pub(crate) const INSTALL: &str = "install-fi";
    pub(crate) const PROJECT: &str = "project-fi";
    pub(crate) const STATION: &str = "station-fi";
    pub(crate) const INSTANCE: &str = "modbus-fi";
    const MANIFEST: &str = "manifest-fi";
    fn manifest_sha() -> String {
        "a4".repeat(32)
    }

    #[derive(Default)]
    pub(crate) struct Calls {
        pub(crate) register: usize,
        pub(crate) unregister: usize,
        pub(crate) prepare: usize,
        pub(crate) create: usize,
        pub(crate) cleanup: usize,
        pub(crate) commit: usize,
        pub(crate) disarm: usize,
        pub(crate) last_now_ms: Option<u64>,
        pub(crate) endpoint_armed: bool,
        pub(crate) fail_register: bool,
        pub(crate) fail_unregister: bool,
        pub(crate) fail_cleanup: bool,
        pub(crate) invalid_bindings: bool,
        pub(crate) wrong_protocol: bool,
        pub(crate) stale_artifact_generation: bool,
        pub(crate) wrong_station_identity: bool,
        pub(crate) wrong_artifact_identity: bool,
    }
    pub(crate) struct Resolver(pub(crate) Arc<Mutex<Calls>>);
    impl TrustedManifestResolver for Resolver {
        fn resolve(
            &self,
            _scope: &WorkerScope,
            _profile_id: &str,
            manifest_id: &str,
            manifest_sha256: &str,
        ) -> Result<ResolvedPointManifest, &'static str> {
            if manifest_id != MANIFEST || manifest_sha256 != manifest_sha().as_str() {
                return Err("wrong manifest");
            }
            let calls = self.0.lock().unwrap();
            let invalid = calls.invalid_bindings;
            let stale_generation = calls.stale_artifact_generation;
            let wrong_station_identity = calls.wrong_station_identity;
            let wrong_artifact_identity = calls.wrong_artifact_identity;
            let protocol = if calls.wrong_protocol {
                DriverProtocol::BacnetIp
            } else {
                DriverProtocol::ModbusTcp
            };
            drop(calls);
            Ok(ResolvedPointManifest {
                identity: Some(VerifiedStationArtifactIdentity {
                    installation_id: "install-fi".into(),
                    project_id: "project-fi".into(),
                    station_id: if wrong_station_identity {
                        "station-other".into()
                    } else {
                        STATION.into()
                    },
                    driver_instance_id: INSTANCE.into(),
                    artifact_id: if wrong_artifact_identity {
                        "manifest-other".into()
                    } else {
                        MANIFEST.into()
                    },
                    generation: if stale_generation { 11 } else { 12 },
                }),
                verified_manifest_sha256: Some("a".repeat(64)),
                artifact_generation: if stale_generation { 11 } else { 12 },
                protocol,
                source_id: "source-fi".into(),
                point_ids: vec!["holding.10".into()],
                point_bindings: if invalid {
                    serde_json::json!([{"unit_id": 1, "function": 3, "address": 10, "point_id": "holding.11"}])
                } else {
                    serde_json::json!([{"unit_id": 1, "function": 3, "address": 10, "point_id": "holding.10"}])
                },
                fbd_input_bindings: Vec::new(),
                bacnet_port_dispatches: Vec::new(),
                bacnet_point_ports: Vec::new(),
                serial_config: None,
            })
        }
    }

    pub(crate) struct RejectingHandshakeAuthority;
    impl SessionHandshakeAuthority for RejectingHandshakeAuthority {
        fn attest_ready_session(
            &self,
            _scope: &WorkerScope,
            _prepared: &PreparedWorkerInstance,
            _artifact_id: &str,
            _runtime_epoch: u64,
            _process_identity: &ProcessIdentity,
        ) -> Result<RuntimeHandshakeAttestation, &'static str> {
            Err("test_handshake_authority_not_configured")
        }
    }

    pub(crate) struct Admission;
    impl DriverAdmissionAuthority for Admission {
        fn approve(
            &self,
            prepared: &PreparedWorkerInstance,
            protocol: &DriverProtocol,
        ) -> Result<DriverAdmissionApproval, &'static str> {
            DriverAdmissionGate::evaluate(
                prepared.spec.id.clone(),
                protocol.clone(),
                test_complete_evidence(),
            )
            .map_err(|_| "test admission failed")
        }

        fn point_command_admission(
            &self,
            request: &PointCommandAdmissionRequest,
        ) -> Result<PointCommandAdmissionContext, &'static str> {
            let data_type = match request.value {
                CommandValue::Null => match request.object_type {
                    1 | 2 => crate::command_admission::PointDataType::Number,
                    4 | 5 => crate::command_admission::PointDataType::Boolean,
                    14 | 19 => crate::command_admission::PointDataType::Unsigned,
                    _ => return Err("unsupported BACnet relinquish object type"),
                },
                CommandValue::Boolean(_) => crate::command_admission::PointDataType::Boolean,
                CommandValue::Signed(_) => crate::command_admission::PointDataType::Signed,
                CommandValue::Unsigned(_) => crate::command_admission::PointDataType::Unsigned,
                CommandValue::Number(_) => crate::command_admission::PointDataType::Number,
            };
            Ok(PointCommandAdmissionContext {
                lease: AccessLease {
                    lease_id: format!("test-access-lease:{}", request.command_id),
                    principal_id: request.principal_id.clone(),
                    station_id: request.station_id.clone(),
                    point_scope: [request.point_id.clone()].into_iter().collect(),
                    operations: [CommandOperation::Write, CommandOperation::Relinquish]
                        .into_iter()
                        .collect(),
                    allowed_bacnet_priorities: (1..=16).collect(),
                    expires_at_ns: request.deadline_ns,
                    revoked: false,
                },
                arbitration: ArbitrationSnapshot {
                    active_generation: request.generation,
                    active_fencing_epoch: request.fencing_epoch,
                    owner: None,
                },
                station_point: StationPointCommandSnapshot {
                    station_id: request.station_id.clone(),
                    point_id: request.point_id.clone(),
                    point_revision: 1,
                    generation: request.generation,
                    network_id: "test-network".into(),
                    driver_id: request.driver_instance_id.clone(),
                    device_id: "test-device".into(),
                    proxy: crate::test_support::bacnet_proxy_ext(
                        u32::try_from(request.device_instance)
                            .map_err(|_| "test device instance out of range")?,
                        u32::try_from(request.object_type)
                            .map_err(|_| "test object type out of range")?,
                        u32::try_from(request.object_instance)
                            .map_err(|_| "test object instance out of range")?,
                        u32::try_from(request.property_id)
                            .map_err(|_| "test property id out of range")?,
                        None,
                        u8::try_from(request.bacnet_priority)
                            .map_err(|_| "test priority out of range")?,
                    ),
                    contract: PointContract {
                        data_type,
                        writable: true,
                        quality_good: true,
                        fresh: true,
                        interlocks_permissive: true,
                        minimum: None,
                        maximum: None,
                    },
                },
                trusted_priority: CommandPriority::Operator,
            })
        }
    }

    struct ProvisioningOnlyAdmission;

    impl DriverAdmissionAuthority for ProvisioningOnlyAdmission {
        fn approve(
            &self,
            prepared: &PreparedWorkerInstance,
            protocol: &DriverProtocol,
        ) -> Result<DriverAdmissionApproval, &'static str> {
            DriverAdmissionGate::evaluate(
                prepared.spec.id.clone(),
                protocol.clone(),
                test_complete_evidence(),
            )
            .map_err(|_| "test admission failed")
        }

        fn point_command_admission(
            &self,
            _request: &PointCommandAdmissionRequest,
        ) -> Result<PointCommandAdmissionContext, &'static str> {
            Err("point_command_admission_not_configured")
        }
    }

    #[test]
    fn driver_provisioning_approval_alone_never_authorizes_a_point_write() {
        let authority = ProvisioningOnlyAdmission;
        let request = PointCommandAdmissionRequest {
            command_id: "command-authorization-fail-closed".into(),
            installation_id: INSTALL.into(),
            project_id: PROJECT.into(),
            station_id: STATION.into(),
            driver_instance_id: INSTANCE.into(),
            principal_id: "operator-1".into(),
            worker_id: "worker-1".into(),
            artifact_id: MANIFEST.into(),
            worker_session_id: "worker-session-1".into(),
            generation: 12,
            fencing_epoch: 7,
            point_id: "setpoint-1".into(),
            device_instance: 1001,
            object_type: 2,
            object_instance: 1,
            property_id: 85,
            bacnet_priority: 8,
            value: CommandValue::Number(21.5),
            deadline_ns: 20_000_000,
            now_ns: 10_000_000,
        };

        assert_eq!(
            authority.point_command_admission(&request),
            Err("point_command_admission_not_configured")
        );
    }

    struct Lease(Arc<Mutex<Calls>>);
    impl DataPlaneEndpointLease for Lease {
        fn descriptor(&self) -> Value {
            #[cfg(unix)]
            {
                serde_json::json!({
                    "endpoint": "/tmp/avic-fi.sock",
                    "expected_server_pid": std::process::id(),
                    "expected_server_uid": unsafe { libc::geteuid() },
                    "expected_server_gid": unsafe { libc::getegid() },
                    "connect_timeout_ms": 1000,
                    "io_timeout_ms": 2000,
                    "worker_id": worker_id(),
                    "generation": 12
                })
            }
            #[cfg(windows)]
            {
                serde_json::json!({
                    "endpoint": "\\\\.\\pipe\\avic-fi",
                    "expected_server_pid": std::process::id(),
                    "expected_server_sid": "S-1-5-18",
                    "connect_timeout_ms": 1000,
                    "io_timeout_ms": 2000,
                    "worker_id": worker_id(),
                    "generation": 12
                })
            }
        }
        fn cleanup(self: Box<Self>) -> Result<(), &'static str> {
            let mut calls = self.0.lock().unwrap();
            calls.cleanup += 1;
            if calls.fail_cleanup {
                Err("cleanup failed")
            } else {
                Ok(())
            }
        }
    }

    pub(crate) struct EndpointManager {
        pub(crate) calls: Arc<Mutex<Calls>>,
        pub(crate) committed: Mutex<Vec<Box<dyn DataPlaneEndpointLease>>>,
    }
    impl DataPlaneEndpointManager for EndpointManager {
        fn prepare_endpoint_config(
            &self,
            _worker_id: &str,
            _source_id: &str,
            _process_identity: &ProcessIdentity,
        ) -> Result<(), &'static str> {
            Ok(())
        }
        fn release_endpoint_config(&self, _worker_id: &str) -> Result<(), &'static str> {
            Ok(())
        }

        fn create_and_arm_endpoint(
            &self,
            _prepared: &PreparedWorkerInstance,
            _runtime_generation: u64,
            _binding: &TrustedWorkerIngressBinding,
            now_monotonic_ms: u64,
        ) -> Result<Box<dyn DataPlaneEndpointLease>, &'static str> {
            let mut calls = self.calls.lock().unwrap();
            calls.create += 1;
            calls.last_now_ms = Some(now_monotonic_ms);
            calls.endpoint_armed = true;
            drop(calls);
            Ok(Box::new(Lease(self.calls.clone())))
        }
        fn disarm(&self, _worker_id: &str) -> Result<(), &'static str> {
            let mut calls = self.calls.lock().unwrap();
            calls.disarm += 1;
            calls.endpoint_armed = false;
            Ok(())
        }
        fn commit(&self, _worker_id: &str, lease: Box<dyn DataPlaneEndpointLease>) {
            self.calls.lock().unwrap().commit += 1;
            self.committed.lock().unwrap().push(lease);
        }
    }

    pub(crate) struct RuntimeClient(pub(crate) Arc<Mutex<Calls>>);
    impl StationRuntimeControlClient for RuntimeClient {
        fn register_worker_lane(
            &self,
            _approval: DriverAdmissionApproval,
            _source_id: &str,
            _allowed_point_ids: Vec<String>,
        ) -> Result<(), &'static str> {
            let mut calls = self.0.lock().unwrap();
            calls.register += 1;
            if calls.fail_register {
                Err("register failed")
            } else {
                Ok(())
            }
        }
        fn unregister_worker_lane(&self, _worker_id: &str) -> Result<(), &'static str> {
            let mut calls = self.0.lock().unwrap();
            calls.unregister += 1;
            if calls.fail_unregister {
                Err("unregister failed")
            } else {
                Ok(())
            }
        }
        fn prepare_binding(
            &self,
            _descriptor: BindingDescriptor,
            _verified_session: VerifiedSession,
        ) -> Result<(), &'static str> {
            self.0.lock().unwrap().prepare += 1;
            Err("runtime binding mock not configured")
        }
        fn worker_ready(
            &self,
            _session_id: &str,
            _identity: ProcessIdentity,
        ) -> Result<(), &'static str> {
            Err("runtime binding mock not configured")
        }
        fn activate_binding(
            &self,
            _session_id: &str,
        ) -> Result<TrustedWorkerIngressBinding, &'static str> {
            Err("runtime binding mock not configured")
        }
        fn revoke_binding(&self, _session_id: &str) -> Result<(), &'static str> {
            Err("runtime binding mock not configured")
        }
        fn monotonic_now_ms(&self) -> Result<u64, &'static str> {
            Ok(1_000)
        }
        fn confirm_process_reaped(
            &self,
            _session_id: &str,
            _identity: ProcessIdentity,
        ) -> Result<(), &'static str> {
            Err("runtime binding mock not configured")
        }
        fn revoke_worker_binding(&self, _worker_id: &str) -> Result<(), &'static str> {
            Ok(())
        }
    }

    pub(crate) fn worker_id() -> String {
        "a1111111-b222-4333-8444-555555555555".into()
    }

    pub(crate) fn prepared() -> PreparedWorkerInstance {
        let configured_worker = std::env::var_os("AVIC_HOST_TEST_WORKER_PATH")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute() && path.is_file());
        let executable = configured_worker
            .clone()
            .unwrap_or_else(|| PathBuf::from("/trusted/modbus-worker"));
        let executable_sha256 = configured_worker
            .as_ref()
            .map(|path| {
                format!(
                    "{:x}",
                    Sha256::digest(std::fs::read(path).expect("read test Worker executable"))
                )
            })
            .unwrap_or_else(|| "b".repeat(64));
        PreparedWorkerInstance {
            profile_id: "modbus-tcp-v1".into(),
            driver_instance_id: INSTANCE.into(),
            artifact_generation: 12,
            spec: WorkerSpec {
                id: worker_id(),
                executable,
                expected_executable_sha256: executable_sha256.clone(),
                expected_scope: WorkerScope {
                    installation_id: INSTALL.into(),
                    project_id: PROJECT.into(),
                    station_id: STATION.into(),
                    driver_instance_id: INSTANCE.into(),
                    worker_id: worker_id(),
                },
                expected_identity: WorkerIdentity {
                    worker_id: worker_id(),
                    driver_id: "modbus-tcp".into(),
                    package_version: if configured_worker.is_some() {
                        "test-fixture-1.0".into()
                    } else {
                        "1.0.0".into()
                    },
                    package_sha256: "c".repeat(64),
                    executable_sha256,
                    ipc_contract_version: "1.0".into(),
                    capabilities: if configured_worker.is_some() {
                        ["test.lifecycle".to_owned()]
                            .into_iter()
                            .collect::<BTreeSet<_>>()
                    } else {
                        ["telemetry".to_owned()]
                            .into_iter()
                            .collect::<BTreeSet<_>>()
                    },
                },
                args: if configured_worker.is_some() {
                    vec!["--silent-before-ready".into()]
                } else {
                    Vec::new()
                },
                initial_config: Some(serde_json::json!({
                    "protocol":"modbus-tcp", "host":"127.0.0.1",
                    "port":502, "unit_id":1, "timeout":2.0
                })),
                restart: RestartPolicy {
                    max_restarts: 1,
                    initial_backoff: Duration::from_millis(10),
                    maximum_backoff: Duration::from_millis(100),
                },
            },
        }
    }

    fn fixture_with_prepared(
        label: &str,
        prepared: PreparedWorkerInstance,
    ) -> (HostInstanceTable, HostGenerationLedger, std::path::PathBuf) {
        let path = crate::host_generation_ledger::test_ledger_path(&format!("provision-{label}"));
        let digest: [u8; 32] = Sha256::digest(b"descriptor-fi").into();
        let mut table = HostInstanceTable::new();
        table.insert_prepared_for_test(prepared, digest).unwrap();
        let mut ledger = HostGenerationLedger::open(&path).unwrap();
        ledger
            .register(
                LedgerInstanceKey {
                    installation_id: INSTALL.into(),
                    project_id: PROJECT.into(),
                    station_id: STATION.into(),
                    driver_instance_id: INSTANCE.into(),
                },
                12,
                digest,
            )
            .unwrap();
        (table, ledger, path)
    }

    fn fixture(label: &str) -> (HostInstanceTable, HostGenerationLedger, std::path::PathBuf) {
        fixture_with_prepared(label, prepared())
    }

    pub(crate) fn deps(calls: Arc<Mutex<Calls>>) -> HostControlProvisioningDeps {
        HostControlProvisioningDeps {
            audit_chain: test_audit_chain(),
            operator_identity_store: test_identity_store(),
            manifest_resolver: Box::new(Resolver(calls.clone())),
            admission_authority: Box::new(Admission),
            handshake_authority: Arc::new(RejectingHandshakeAuthority),
            endpoint_manager: Box::new(EndpointManager {
                calls: calls.clone(),
                committed: Mutex::new(Vec::new()),
            }),
            runtime_client: Box::new(RuntimeClient(calls)),
            bacnet_point_write_slot: None,
        }
    }

    pub(crate) fn provision(
        table: &mut HostInstanceTable,
        ledger: &mut HostGenerationLedger,
        deps: &HostControlProvisioningDeps,
    ) -> Result<Value, &'static str> {
        provision_driver_instance_transaction(
            table,
            ledger,
            deps,
            INSTALL,
            PROJECT,
            STATION,
            INSTANCE,
            MANIFEST,
            &manifest_sha(),
        )
    }

    #[test]
    fn rollback_table_clear_gate_requires_every_external_compensator() {
        assert!(rollback_compensators_confirmed(true, true, true, true));
        assert!(!rollback_compensators_confirmed(false, true, true, true));
        assert!(!rollback_compensators_confirmed(true, false, true, true));
        assert!(!rollback_compensators_confirmed(true, true, false, true));
        assert!(!rollback_compensators_confirmed(true, true, true, false));
        // A C1 disarm failure cannot be hidden by successful Runtime/OS cleanup.
        assert!(!rollback_compensators_confirmed(false, true, true, true));
    }

    #[test]
    fn staged_start_requires_provisioned_manifest_before_spawning() {
        let (mut table, mut ledger, path) = fixture("staged-start-no-manifest");
        let mut supervisor = crate::WorkerSupervisor::new();
        let dependencies = deps(Arc::new(Mutex::new(Calls::default())));
        let result = StagedStartDriverInstance::begin(
            &mut supervisor,
            &mut table,
            INSTALL.into(),
            PROJECT.into(),
            STATION.into(),
            INSTANCE.into(),
            "staged-start-no-manifest".into(),
            HOST_CONTROL_MUTATION_VERSION,
            &dependencies,
            &mut ledger,
        );
        assert!(matches!(
            result,
            Err("driver_instance_manifest_not_provisioned")
        ));
        assert_eq!(supervisor.worker_count(), 0);
        assert_eq!(
            table
                .get(INSTALL, PROJECT, STATION, INSTANCE)
                .unwrap()
                .state,
            HostInstanceState::Prepared,
        );
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn host_platform_endpoint_adapter_uses_station_clock_and_explicit_cleanup() {
        let calls = Arc::new(Mutex::new(Calls::default()));
        let clock = StationMonotonicClock::new();
        let adapter = HostPlatformEndpointAdapter::new(
            Box::new(EndpointManager {
                calls: calls.clone(),
                committed: Mutex::new(Vec::new()),
            }),
            clock.clone(),
        );
        let descriptor = BindingDescriptor {
            station_id: STATION.into(),
            worker_id: worker_id(),
            driver_instance_id: INSTANCE.into(),
            artifact_id: "artifact-fi".into(),
            capability_digest: [0x11; 32],
            generation: 12,
            epoch: 9,
            session_id: "session-fi".into(),
            lease_id: "lease-fi".into(),
            control_revision: 1,
            protocol_version: 1,
            lease_duration_ms: 30_000,
        };
        let snapshot = crate::control_sync::BindingSnapshot {
            descriptor,
            state: crate::control_sync::BindingState::Active,
            process_identity: Some(ProcessIdentity {
                pid: 42,
                start_token: 99,
                executable_sha256: "ab".repeat(32),
            }),
            lease_deadline_ms: Some(clock.now_ms().saturating_add(10_000)),
            lease_revision: 1,
            authenticated_key_id: Some("service-key-v1".into()),
            authenticated_transcript_sha256: Some([0x22; 32]),
        };
        let binding =
            TrustedWorkerIngressBinding::from_active_snapshot(&snapshot, clock.now_ms()).unwrap();
        let prepared = prepared();
        let _lease = adapter
            .create_and_arm_endpoint(&prepared, 9, &binding, u64::MAX)
            .unwrap();
        let calls_snapshot = calls.lock().unwrap();
        assert_eq!(calls_snapshot.create, 1);
        assert!(calls_snapshot.last_now_ms.is_some_and(|now| {
            now >= clock.now_ms().saturating_sub(1_000)
                && now <= clock.now_ms().saturating_add(1_000)
        }));
        drop(calls_snapshot);

        adapter.cleanup(&prepared.spec.id).unwrap();
        assert_eq!(calls.lock().unwrap().disarm, 1);
    }

    #[test]
    fn register_lane_failure_leaves_manifest_unattached_and_creates_no_endpoint() {
        let (mut table, mut ledger, path) = fixture("register");
        let calls = Arc::new(Mutex::new(Calls {
            fail_register: true,
            ..Calls::default()
        }));
        let dependencies = deps(calls.clone());
        assert_eq!(
            provision(&mut table, &mut ledger, &dependencies),
            Err("driver_instance_runtime_lane_registration_failed")
        );
        let calls = calls.lock().unwrap();
        assert_eq!(calls.register, 1);
        assert_eq!(calls.unregister, 0);
        assert_eq!(calls.create, 0);
        assert_eq!(calls.cleanup, 0);
        assert_eq!(calls.commit, 0);
        assert_eq!(
            table
                .get(INSTALL, PROJECT, STATION, INSTANCE)
                .unwrap()
                .state,
            HostInstanceState::Prepared
        );
        assert!(!table.data_plane_provisioned(INSTALL, PROJECT, STATION, INSTANCE));
        drop(calls);
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn signed_rtu_serial_settings_override_only_absent_worker_fields() {
        let serial = serde_json::json!({
            "endpoint": "/dev/ttyUSB0", "baud_rate": 9600, "parity": "N",
            "data_bits": 8, "stop_bits": 1, "rts_mode": "none", "timeout": 2.0
        });
        let mut worker = serde_json::json!({"protocol":"modbus-rtu"})
            .as_object()
            .unwrap()
            .clone();
        let endpoint = merge_signed_serial_config(&mut worker, &serial).unwrap();
        assert_eq!(endpoint, "/dev/ttyUSB0");
        assert_eq!(worker["serial_port"], "/dev/ttyUSB0");
        assert_eq!(worker["baud_rate"], 9600);
        assert_eq!(worker["parity"], "N");
    }

    #[test]
    fn unsigned_rtu_serial_override_is_rejected() {
        let serial = serde_json::json!({
            "endpoint": "/dev/ttyUSB0", "baud_rate": 9600, "parity": "E",
            "data_bits": 8, "stop_bits": 1, "rts_mode": "none", "timeout": 2.0
        });
        let mut worker = serde_json::json!({
            "protocol":"modbus-rtu", "serial_port":"/dev/ttyUSB1"
        })
        .as_object()
        .unwrap()
        .clone();
        assert_eq!(
            merge_signed_serial_config(&mut worker, &serial).unwrap_err(),
            "driver_instance_serial_config_mismatch"
        );
    }

    #[test]
    fn malformed_manifest_point_bindings_are_rejected_before_runtime_registration() {
        let (mut table, mut ledger, path) = fixture("malformed-manifest");
        let calls = Arc::new(Mutex::new(Calls {
            invalid_bindings: true,
            ..Calls::default()
        }));
        let dependencies = deps(calls.clone());
        assert_eq!(
            provision(&mut table, &mut ledger, &dependencies),
            Err("driver_instance_manifest_rejected")
        );
        let calls = calls.lock().unwrap();
        assert_eq!(calls.register, 0);
        assert_eq!(calls.unregister, 0);
        assert_eq!(calls.create, 0);
        assert_eq!(calls.cleanup, 0);
        assert_eq!(calls.commit, 0);
        assert_eq!(
            table
                .get(INSTALL, PROJECT, STATION, INSTANCE)
                .unwrap()
                .state,
            HostInstanceState::Prepared
        );
        assert!(!table.data_plane_provisioned(INSTALL, PROJECT, STATION, INSTANCE));
        drop(calls);
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn provision_does_not_quarantine_before_any_runtime_side_effect() {
        let (mut table, mut ledger, path) = fixture("provision-no-side-effects");
        let calls = Arc::new(Mutex::new(Calls {
            invalid_bindings: true,
            fail_unregister: true,
            ..Calls::default()
        }));
        let dependencies = deps(calls.clone());
        assert_eq!(
            provision(&mut table, &mut ledger, &dependencies),
            Err("driver_instance_manifest_rejected")
        );
        assert_eq!(
            table
                .get(INSTALL, PROJECT, STATION, INSTANCE)
                .unwrap()
                .state,
            HostInstanceState::Prepared
        );
        assert_eq!(
            ledger.state(&LedgerInstanceKey {
                installation_id: INSTALL.into(),
                project_id: PROJECT.into(),
                station_id: STATION.into(),
                driver_instance_id: INSTANCE.into()
            }),
            Some(LedgerInstanceState::Prepared)
        );
        let calls = calls.lock().unwrap();
        assert_eq!(calls.register, 0);
        assert_eq!(calls.unregister, 0);
        assert_eq!(calls.create, 0);
        assert_eq!(calls.cleanup, 0);
        assert_eq!(calls.commit, 0);
        drop(calls);
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn provision_never_arms_or_commits_an_endpoint() {
        let (mut table, mut ledger, path) = fixture("no-endpoint");
        let calls = Arc::new(Mutex::new(Calls::default()));
        let dependencies = deps(calls.clone());
        provision(&mut table, &mut ledger, &dependencies).unwrap();
        let calls = calls.lock().unwrap();
        assert_eq!(calls.register, 1);
        assert_eq!(calls.create, 0);
        assert_eq!(calls.commit, 0);
        assert_eq!(calls.cleanup, 0);
        let record = table.get(INSTALL, PROJECT, STATION, INSTANCE).unwrap();
        assert!(record.provisioned_manifest.is_some());
        assert!(record.active_session.is_none());
        assert_eq!(record.state, HostInstanceState::Prepared);
        drop(calls);
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn manifest_artifact_generation_must_match_prepared_instance_before_side_effects() {
        let (mut table, mut ledger, path) = fixture("generation-mismatch");
        let calls = Arc::new(Mutex::new(Calls {
            stale_artifact_generation: true,
            ..Calls::default()
        }));
        let dependencies = deps(calls.clone());
        assert_eq!(
            provision(&mut table, &mut ledger, &dependencies),
            Err("driver_instance_artifact_generation_mismatch")
        );
        let calls = calls.lock().unwrap();
        assert_eq!(calls.register, 0);
        assert_eq!(calls.create, 0);
        assert_eq!(calls.commit, 0);
        assert_eq!(
            table
                .get(INSTALL, PROJECT, STATION, INSTANCE)
                .unwrap()
                .state,
            HostInstanceState::Prepared
        );
        assert!(!table.data_plane_provisioned(INSTALL, PROJECT, STATION, INSTANCE));
        drop(calls);
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn manifest_station_and_artifact_identity_must_match_before_side_effects() {
        for (label, flags) in [
            (
                "station-identity-mismatch",
                Calls {
                    wrong_station_identity: true,
                    ..Calls::default()
                },
            ),
            (
                "artifact-identity-mismatch",
                Calls {
                    wrong_artifact_identity: true,
                    ..Calls::default()
                },
            ),
        ] {
            let (mut table, mut ledger, path) = fixture(label);
            let calls = Arc::new(Mutex::new(flags));
            let dependencies = deps(calls.clone());
            assert_eq!(
                provision(&mut table, &mut ledger, &dependencies),
                Err("driver_instance_manifest_identity_mismatch")
            );
            let calls = calls.lock().unwrap();
            assert_eq!(calls.register, 0);
            assert_eq!(calls.create, 0);
            assert_eq!(calls.commit, 0);
            assert!(!table.data_plane_provisioned(INSTALL, PROJECT, STATION, INSTANCE));
            drop(calls);
            drop(ledger);
            crate::host_generation_ledger::remove_test_ledger(&path);
        }
    }

    #[test]
    fn manifest_protocol_must_match_the_trusted_worker_profile_before_side_effects() {
        let (mut table, mut ledger, path) = fixture("protocol-mismatch");
        let calls = Arc::new(Mutex::new(Calls {
            wrong_protocol: true,
            ..Calls::default()
        }));
        let dependencies = deps(calls.clone());
        assert_eq!(
            provision(&mut table, &mut ledger, &dependencies),
            Err("driver_instance_protocol_profile_mismatch")
        );
        let calls = calls.lock().unwrap();
        assert_eq!(calls.register, 0);
        assert_eq!(calls.create, 0);
        assert_eq!(calls.commit, 0);
        assert!(!table.data_plane_provisioned(INSTALL, PROJECT, STATION, INSTANCE));
        drop(calls);
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    fn attestation_fixture() -> (
        RuntimeHandshakeAttestation,
        WorkerScope,
        PreparedWorkerInstance,
    ) {
        let prepared = prepared();
        let scope = prepared.spec.expected_scope.clone();
        let descriptor = BindingDescriptor {
            station_id: scope.station_id.clone(),
            worker_id: prepared.spec.id.clone(),
            driver_instance_id: prepared.driver_instance_id.clone(),
            artifact_id: "artifact-fi".into(),
            capability_digest: [0x11; 32],
            generation: prepared.artifact_generation,
            epoch: 9,
            session_id: "session-fi".into(),
            lease_id: "lease-fi".into(),
            control_revision: 7,
            protocol_version: 1,
            lease_duration_ms: 30_000,
        };
        let context = crate::session_auth::SessionContext {
            station_id: descriptor.station_id.clone(),
            worker_id: descriptor.worker_id.clone(),
            driver_instance_id: descriptor.driver_instance_id.clone(),
            artifact_id: descriptor.artifact_id.clone(),
            generation: descriptor.generation,
            epoch: descriptor.epoch,
            session_id: descriptor.session_id.clone(),
            lease_id: descriptor.lease_id.clone(),
            control_revision: descriptor.control_revision,
            protocol_version: descriptor.protocol_version,
        };
        (
            RuntimeHandshakeAttestation {
                descriptor,
                verified_session: crate::session_auth::VerifiedSession::for_test(context),
            },
            scope,
            prepared,
        )
    }

    #[test]
    fn attestation_rejects_zero_or_mismatched_supervisor_runtime_epoch() {
        let (mut attestation, scope, prepared) = attestation_fixture();
        attestation.descriptor.epoch = 0;
        assert_eq!(
            attestation.validate_against(&scope, &prepared, 0, "artifact-fi"),
            Err("handshake_attestation_descriptor_mismatch")
        );

        let (attestation, scope, prepared) = attestation_fixture();
        assert_eq!(
            attestation.validate_against(&scope, &prepared, 10, "artifact-fi"),
            Err("handshake_attestation_descriptor_mismatch")
        );

        let (attestation, scope, prepared) = attestation_fixture();
        assert_eq!(
            attestation.validate_against(&scope, &prepared, 9, "different-artifact"),
            Err("handshake_attestation_descriptor_mismatch")
        );
    }

    #[test]
    fn attestation_rejects_station_worker_and_artifact_generation_context_mismatch() {
        let (attestation, scope, prepared) = attestation_fixture();
        let mut wrong_station = crate::session_auth::SessionContext {
            station_id: "wrong-station".into(),
            worker_id: attestation.descriptor.worker_id.clone(),
            driver_instance_id: attestation.descriptor.driver_instance_id.clone(),
            artifact_id: attestation.descriptor.artifact_id.clone(),
            generation: attestation.descriptor.generation,
            epoch: attestation.descriptor.epoch,
            session_id: attestation.descriptor.session_id.clone(),
            lease_id: attestation.descriptor.lease_id.clone(),
            control_revision: attestation.descriptor.control_revision,
            protocol_version: attestation.descriptor.protocol_version,
        };
        let station_attestation = RuntimeHandshakeAttestation {
            descriptor: attestation.descriptor.clone(),
            verified_session: crate::session_auth::VerifiedSession::for_test(wrong_station.clone()),
        };
        assert_eq!(
            station_attestation.validate_against(&scope, &prepared, 9, "artifact-fi"),
            Err("handshake_attestation_context_mismatch")
        );

        wrong_station.station_id = attestation.descriptor.station_id.clone();
        wrong_station.worker_id = "wrong-worker".into();
        let worker_attestation = RuntimeHandshakeAttestation {
            descriptor: attestation.descriptor.clone(),
            verified_session: crate::session_auth::VerifiedSession::for_test(wrong_station.clone()),
        };
        assert_eq!(
            worker_attestation.validate_against(&scope, &prepared, 9, "artifact-fi"),
            Err("handshake_attestation_context_mismatch")
        );

        wrong_station.worker_id = attestation.descriptor.worker_id.clone();
        wrong_station.generation += 1;
        let generation_attestation = RuntimeHandshakeAttestation {
            descriptor: attestation.descriptor.clone(),
            verified_session: crate::session_auth::VerifiedSession::for_test(wrong_station),
        };
        assert_eq!(
            generation_attestation.validate_against(&scope, &prepared, 9, "artifact-fi"),
            Err("handshake_attestation_context_mismatch")
        );
    }

    #[test]
    fn attestation_rejects_descriptor_scope_and_artifact_mismatches() {
        let (attestation, scope, prepared) = attestation_fixture();
        let context = attestation.verified_session.context().clone();

        let mut wrong_station = attestation.descriptor.clone();
        wrong_station.station_id = "wrong-station".into();
        let station_attestation = RuntimeHandshakeAttestation {
            descriptor: wrong_station,
            verified_session: crate::session_auth::VerifiedSession::for_test(context.clone()),
        };
        assert_eq!(
            station_attestation.validate_against(&scope, &prepared, 9, "artifact-fi"),
            Err("handshake_attestation_descriptor_mismatch")
        );

        let mut wrong_worker = attestation.descriptor.clone();
        wrong_worker.worker_id = "wrong-worker".into();
        let worker_attestation = RuntimeHandshakeAttestation {
            descriptor: wrong_worker,
            verified_session: crate::session_auth::VerifiedSession::for_test(context.clone()),
        };
        assert_eq!(
            worker_attestation.validate_against(&scope, &prepared, 9, "artifact-fi"),
            Err("handshake_attestation_descriptor_mismatch")
        );

        let mut wrong_generation = attestation.descriptor.clone();
        wrong_generation.generation += 1;
        let generation_attestation = RuntimeHandshakeAttestation {
            descriptor: wrong_generation,
            verified_session: crate::session_auth::VerifiedSession::for_test(context),
        };
        assert_eq!(
            generation_attestation.validate_against(&scope, &prepared, 9, "artifact-fi"),
            Err("handshake_attestation_descriptor_mismatch")
        );
    }

    #[test]
    fn checked_handshake_rejects_invalid_epoch_and_process_identity_before_authority() {
        let authority = RejectingHandshakeAuthority;
        let (attestation, scope, prepared) = attestation_fixture();
        let _ = attestation;
        let valid_identity = ProcessIdentity {
            pid: 42,
            start_token: 99,
            executable_sha256: "ab".repeat(32),
        };
        assert_eq!(
            attest_ready_session_checked(
                &authority,
                &scope,
                &prepared,
                "artifact-fi",
                0,
                &valid_identity
            )
            .err(),
            Some("handshake_runtime_epoch_invalid")
        );

        let invalid_identity = ProcessIdentity {
            pid: 0,
            start_token: 99,
            executable_sha256: "ab".repeat(32),
        };
        assert_eq!(
            attest_ready_session_checked(
                &authority,
                &scope,
                &prepared,
                "artifact-fi",
                9,
                &invalid_identity
            )
            .err(),
            Some("handshake_process_identity_invalid")
        );

        let invalid_start_token = ProcessIdentity {
            pid: 42,
            start_token: 0,
            executable_sha256: "ab".repeat(32),
        };
        assert_eq!(
            attest_ready_session_checked(
                &authority,
                &scope,
                &prepared,
                "artifact-fi",
                9,
                &invalid_start_token
            )
            .err(),
            Some("handshake_process_identity_invalid")
        );

        let invalid_digest = ProcessIdentity {
            pid: 42,
            start_token: 99,
            executable_sha256: "xyz".into(),
        };
        assert_eq!(
            attest_ready_session_checked(
                &authority,
                &scope,
                &prepared,
                "artifact-fi",
                9,
                &invalid_digest
            )
            .err(),
            Some("handshake_process_identity_invalid")
        );
    }

    #[test]
    fn process_identity_validation_rejects_zero_pid_start_token_and_bad_digest() {
        let valid = ProcessIdentity {
            pid: 42,
            start_token: 99,
            executable_sha256: "ab".repeat(32),
        };
        assert!(valid.validate().is_ok());

        let mut invalid = valid.clone();
        invalid.pid = 0;
        assert!(invalid.validate().is_err());

        let mut invalid = valid.clone();
        invalid.start_token = 0;
        assert!(invalid.validate().is_err());

        let mut invalid = valid;
        invalid.executable_sha256 = "abc".into();
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn staged_start_requires_manifest_before_any_supervisor_spawn() {
        let (mut table, mut ledger, path) = fixture("staged-start-no-manifest");
        let calls = Arc::new(Mutex::new(Calls::default()));
        let dependencies = deps(calls.clone());
        let mut supervisor = crate::WorkerSupervisor::new();

        assert!(matches!(
            StagedStartDriverInstance::begin(
                &mut supervisor,
                &mut table,
                INSTALL.into(),
                PROJECT.into(),
                STATION.into(),
                INSTANCE.into(),
                "staged-start-no-manifest".into(),
                HOST_CONTROL_MUTATION_VERSION,
                &dependencies,
                &mut ledger,
            ),
            Err("driver_instance_manifest_not_provisioned"),
        ));
        assert_eq!(supervisor.worker_count(), 0);
        assert_eq!(
            table
                .get(INSTALL, PROJECT, STATION, INSTANCE)
                .unwrap()
                .state,
            HostInstanceState::Prepared,
        );
        assert_eq!(calls.lock().unwrap().create, 0);
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn staged_start_deferred_spawn_failure_keeps_provisioned_manifest_prepared() {
        // A missing executable is rejected synchronously by the OS spawn call.
        // No Worker lifecycle is admitted, and the provisioned manifest remains
        // attached to the Prepared instance for an explicit retry after repair.
        let mut failing = prepared();
        let missing_executable =
            std::env::temp_dir().join(format!("avic-missing-worker-{}", std::process::id()));
        let _ = std::fs::remove_file(&missing_executable);
        failing.spec.executable = missing_executable;
        let (mut table, mut ledger, path) =
            fixture_with_prepared("staged-start-deferred-failure", failing);
        let calls = Arc::new(Mutex::new(Calls::default()));
        let dependencies = deps(calls.clone());
        provision(&mut table, &mut ledger, &dependencies).unwrap();
        let mut supervisor = crate::WorkerSupervisor::new();

        let result = StagedStartDriverInstance::begin(
            &mut supervisor,
            &mut table,
            INSTALL.into(),
            PROJECT.into(),
            STATION.into(),
            INSTANCE.into(),
            "staged-start-deferred-failure".into(),
            HOST_CONTROL_MUTATION_VERSION,
            &dependencies,
            &mut ledger,
        );
        assert!(matches!(
            result,
            Err("driver_instance_deferred_spawn_failed")
        ));
        assert_eq!(supervisor.worker_count(), 0);
        let record = table.get(INSTALL, PROJECT, STATION, INSTANCE).unwrap();
        assert_eq!(record.state, HostInstanceState::Prepared);
        assert!(record.provisioned_manifest.is_some());
        assert!(!table.endpoint_descriptor_attached(INSTALL, PROJECT, STATION, INSTANCE));
        let calls = calls.lock().unwrap();
        assert_eq!(calls.create, 0);
        assert_eq!(calls.commit, 0);
        drop(calls);
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn staged_start_direct_dispatch_is_rejected_to_prevent_bypass() {
        let (mut table, mut ledger, path) = fixture("staged-start-direct-dispatch");
        let calls = Arc::new(Mutex::new(Calls::default()));
        let dependencies = deps(calls.clone());
        provision(&mut table, &mut ledger, &dependencies).unwrap();
        let mut supervisor = crate::WorkerSupervisor::new();

        let start_request = HostControlRequest {
            version: HOST_CONTROL_MUTATION_VERSION,
            request_id: "staged-start-direct-dispatch".into(),
            operation: HostControlOperation::StartDriverInstance {
                installation_id: INSTALL.into(),
                project_id: PROJECT.into(),
                station_id: STATION.into(),
                driver_instance_id: INSTANCE.into(),
            },
        };
        let response: Value = serde_json::from_slice(&start_request.dispatch_with_provisioning(
            &mut supervisor,
            &WorkerRegistry::empty(),
            &mut table,
            &mut ledger,
            &dependencies,
        ))
        .unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["error"]["code"], "staged_start_dispatch_required");
        assert_eq!(supervisor.worker_count(), 0);
        assert_eq!(
            table
                .get(INSTALL, PROJECT, STATION, INSTANCE)
                .unwrap()
                .state,
            HostInstanceState::Prepared,
        );
        let calls = calls.lock().unwrap();
        assert_eq!(calls.create, 0);
        assert_eq!(calls.commit, 0);
        assert_eq!(calls.cleanup, 0);
        drop(calls);
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn successful_provision_stores_manifest_without_creating_endpoint() {
        let (mut table, mut ledger, path) = fixture("commit");
        let calls = Arc::new(Mutex::new(Calls::default()));
        let dependencies = deps(calls.clone());
        let result = provision(&mut table, &mut ledger, &dependencies).unwrap();
        assert_eq!(result["disposition"], "provisioned");
        let calls = calls.lock().unwrap();
        assert_eq!(calls.register, 1);
        assert_eq!(calls.create, 0);
        assert_eq!(calls.commit, 0);
        assert_eq!(calls.cleanup, 0);
        assert!(!table.data_plane_provisioned(INSTALL, PROJECT, STATION, INSTANCE));
        let record = table.get(INSTALL, PROJECT, STATION, INSTANCE).unwrap();
        assert_eq!(
            record.provisioned_manifest.as_ref().unwrap().manifest_id,
            MANIFEST
        );
        assert!(record.active_session.is_none());
        drop(calls);

        let replay_request = HostControlRequest {
            version: HOST_CONTROL_MUTATION_VERSION,
            request_id: "provision-replay".into(),
            operation: HostControlOperation::ProvisionDriverInstance {
                installation_id: INSTALL.into(),
                project_id: PROJECT.into(),
                station_id: STATION.into(),
                driver_instance_id: INSTANCE.into(),
                manifest_id: MANIFEST.into(),
                manifest_sha256: manifest_sha(),
            },
        };
        let mut supervisor = crate::WorkerSupervisor::new();
        let replay: Value = serde_json::from_slice(&replay_request.dispatch_with_provisioning(
            &mut supervisor,
            &WorkerRegistry::empty(),
            &mut table,
            &mut ledger,
            &dependencies,
        ))
        .unwrap();
        assert_eq!(replay["ok"], true);
        assert_eq!(replay["result"]["disposition"], "idempotent_replay");

        let conflict_request = HostControlRequest {
            version: HOST_CONTROL_MUTATION_VERSION,
            request_id: "provision-conflict".into(),
            operation: HostControlOperation::ProvisionDriverInstance {
                installation_id: INSTALL.into(),
                project_id: PROJECT.into(),
                station_id: STATION.into(),
                driver_instance_id: INSTANCE.into(),
                manifest_id: MANIFEST.into(),
                manifest_sha256: "b5".repeat(32),
            },
        };
        let conflict: Value = serde_json::from_slice(&conflict_request.dispatch_with_provisioning(
            &mut supervisor,
            &WorkerRegistry::empty(),
            &mut table,
            &mut ledger,
            &dependencies,
        ))
        .unwrap();
        assert_eq!(conflict["ok"], false);
        assert_eq!(
            conflict["error"]["code"],
            "driver_instance_manifest_conflict"
        );
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[derive(Clone, Default)]
    struct RuntimeRollbackTrace(Arc<Mutex<Vec<&'static str>>>);

    impl RuntimeRollbackTrace {
        fn push(&self, event: &'static str) {
            self.0.lock().unwrap().push(event);
        }
        fn snapshot(&self) -> Vec<&'static str> {
            self.0.lock().unwrap().clone()
        }
    }

    struct TracingRuntimeClient {
        inner: Arc<dyn StationRuntimeControlClient>,
        trace: RuntimeRollbackTrace,
        fail_activate: bool,
    }

    impl StationRuntimeControlClient for TracingRuntimeClient {
        fn register_worker_lane(
            &self,
            approval: DriverAdmissionApproval,
            source_id: &str,
            allowed_point_ids: Vec<String>,
        ) -> Result<(), &'static str> {
            self.inner
                .register_worker_lane(approval, source_id, allowed_point_ids)
        }
        fn unregister_worker_lane(&self, worker_id: &str) -> Result<(), &'static str> {
            self.inner.unregister_worker_lane(worker_id)
        }
        fn prepare_binding(
            &self,
            descriptor: BindingDescriptor,
            verified_session: VerifiedSession,
        ) -> Result<(), &'static str> {
            self.inner.prepare_binding(descriptor, verified_session)
        }
        fn worker_ready(
            &self,
            session_id: &str,
            process_identity: ProcessIdentity,
        ) -> Result<(), &'static str> {
            self.trace.push("B0:worker_ready");
            self.inner.worker_ready(session_id, process_identity)
        }
        fn activate_binding(
            &self,
            session_id: &str,
        ) -> Result<TrustedWorkerIngressBinding, &'static str> {
            if self.fail_activate {
                return Err("injected_activate_binding_failure");
            }
            self.inner.activate_binding(session_id)
        }
        fn revoke_binding(&self, session_id: &str) -> Result<(), &'static str> {
            self.trace.push("B:revoke_binding");
            self.inner.revoke_binding(session_id)
        }
        fn monotonic_now_ms(&self) -> Result<u64, &'static str> {
            self.inner.monotonic_now_ms()
        }
        fn confirm_process_reaped(
            &self,
            session_id: &str,
            process_identity: ProcessIdentity,
        ) -> Result<(), &'static str> {
            self.trace.push("B2:confirm_process_reaped");
            self.inner
                .confirm_process_reaped(session_id, process_identity)
        }
        fn revoke_worker_binding(&self, worker_id: &str) -> Result<(), &'static str> {
            self.inner.revoke_worker_binding(worker_id)
        }
    }

    #[cfg(windows)]
    struct TracingNamedPipeEndpointLease {
        inner: Box<dyn DataPlaneEndpointLease>,
        cleanup_calls: Arc<std::sync::atomic::AtomicUsize>,
        trace: RuntimeRollbackTrace,
    }

    #[cfg(windows)]
    impl DataPlaneEndpointLease for TracingNamedPipeEndpointLease {
        fn descriptor(&self) -> Value {
            self.inner.descriptor()
        }
        fn cleanup(self: Box<Self>) -> Result<(), &'static str> {
            self.cleanup_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.trace.push("C1:lease_cleanup");
            self.inner.cleanup()
        }
    }

    #[cfg(windows)]
    struct TracingNamedPipeEndpointManager {
        inner: Arc<dyn DataPlaneEndpointManager>,
        manager: Arc<Mutex<crate::worker_named_pipe::WorkerNamedPipeEndpointManager>>,
        trace: RuntimeRollbackTrace,
        armed_observed: Arc<std::sync::atomic::AtomicBool>,
        fail_after_partial_bind: Arc<std::sync::atomic::AtomicBool>,
        fail_disarm: Arc<std::sync::atomic::AtomicBool>,
        create_calls: Arc<std::sync::atomic::AtomicUsize>,
        disarm_calls: Arc<std::sync::atomic::AtomicUsize>,
        cleanup_calls: Arc<std::sync::atomic::AtomicUsize>,
        held_partial_lease: Arc<Mutex<Option<Box<dyn DataPlaneEndpointLease>>>>,
    }

    #[cfg(windows)]
    impl TracingNamedPipeEndpointManager {
        fn new(
            inner: Arc<dyn DataPlaneEndpointManager>,
            manager: Arc<Mutex<crate::worker_named_pipe::WorkerNamedPipeEndpointManager>>,
            trace: RuntimeRollbackTrace,
        ) -> Self {
            Self {
                inner,
                manager,
                trace,
                armed_observed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                fail_after_partial_bind: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                fail_disarm: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                create_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                disarm_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                cleanup_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                held_partial_lease: Arc::new(Mutex::new(None)),
            }
        }
    }

    #[cfg(windows)]
    impl DataPlaneEndpointManager for TracingNamedPipeEndpointManager {
        fn prepare_endpoint_config(
            &self,
            worker_id: &str,
            source_id: &str,
            process_identity: &ProcessIdentity,
        ) -> Result<(), &'static str> {
            self.inner
                .prepare_endpoint_config(worker_id, source_id, process_identity)
        }
        fn release_endpoint_config(&self, worker_id: &str) -> Result<(), &'static str> {
            self.inner.release_endpoint_config(worker_id)
        }

        fn create_and_arm_endpoint(
            &self,
            prepared: &PreparedWorkerInstance,
            runtime_generation: u64,
            binding: &TrustedWorkerIngressBinding,
            now_monotonic_ms: u64,
        ) -> Result<Box<dyn DataPlaneEndpointLease>, &'static str> {
            self.create_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let lease = self.inner.create_and_arm_endpoint(
                prepared,
                runtime_generation,
                binding,
                now_monotonic_ms,
            )?;
            if self
                .fail_after_partial_bind
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                let armed = matches!(
                    self.manager
                        .lock()
                        .unwrap()
                        .endpoint_arm_state(&prepared.spec.id),
                    Some(crate::worker_ingress::EndpointArmState::Armed(_))
                );
                self.armed_observed
                    .store(armed, std::sync::atomic::Ordering::SeqCst);
                *self.held_partial_lease.lock().unwrap() = Some(lease);
                return Err("injected_partial_named_pipe_arm_failure");
            }
            Ok(Box::new(TracingNamedPipeEndpointLease {
                inner: lease,
                cleanup_calls: self.cleanup_calls.clone(),
                trace: self.trace.clone(),
            }))
        }

        fn disarm(&self, worker_id: &str) -> Result<(), &'static str> {
            self.disarm_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.trace.push("C1:disarm");
            if self.fail_disarm.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("injected_named_pipe_disarm_failure");
            }
            self.inner.disarm(worker_id)
        }

        fn revoke(
            &self,
            worker_id: &str,
            identity: &EndpointBindingIdentity,
        ) -> Result<(), &'static str> {
            self.inner.revoke(worker_id, identity)
        }

        fn commit(&self, worker_id: &str, lease: Box<dyn DataPlaneEndpointLease>) {
            self.inner.commit(worker_id, lease);
        }
    }
    struct RealRuntimeHandshakeAuthority {
        client: crate::station_control_service::StationRuntimeControlClient,
    }

    #[cfg(target_os = "linux")]
    struct TracingEndpointLease {
        inner: Box<dyn DataPlaneEndpointLease>,
        cleanup_calls: Arc<std::sync::atomic::AtomicUsize>,
        trace: RuntimeRollbackTrace,
    }

    #[cfg(target_os = "linux")]
    impl DataPlaneEndpointLease for TracingEndpointLease {
        fn descriptor(&self) -> Value {
            self.inner.descriptor()
        }
        fn cleanup(self: Box<Self>) -> Result<(), &'static str> {
            self.cleanup_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.trace.push("C1:lease_cleanup");
            self.inner.cleanup()
        }
    }

    #[cfg(target_os = "linux")]
    struct TracingEndpointManager {
        inner: Arc<dyn DataPlaneEndpointManager>,
        uds_manager: Arc<Mutex<crate::worker_uds::WorkerUdsEndpointManager>>,
        trace: RuntimeRollbackTrace,
        armed_observed: Arc<std::sync::atomic::AtomicBool>,
        fail_after_partial_bind: Arc<std::sync::atomic::AtomicBool>,
        fail_disarm: Arc<std::sync::atomic::AtomicBool>,
        create_calls: Arc<std::sync::atomic::AtomicUsize>,
        disarm_calls: Arc<std::sync::atomic::AtomicUsize>,
        cleanup_calls: Arc<std::sync::atomic::AtomicUsize>,
        held_partial_lease: Arc<Mutex<Option<Box<dyn DataPlaneEndpointLease>>>>,
    }

    #[cfg(target_os = "linux")]
    impl TracingEndpointManager {
        fn new(
            inner: Arc<dyn DataPlaneEndpointManager>,
            uds_manager: Arc<Mutex<crate::worker_uds::WorkerUdsEndpointManager>>,
            trace: RuntimeRollbackTrace,
        ) -> Self {
            Self {
                inner,
                uds_manager,
                trace,
                armed_observed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                fail_after_partial_bind: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                fail_disarm: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                create_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                disarm_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                cleanup_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                held_partial_lease: Arc::new(Mutex::new(None)),
            }
        }
    }

    #[cfg(target_os = "linux")]
    impl DataPlaneEndpointManager for TracingEndpointManager {
        fn prepare_endpoint_config(
            &self,
            worker_id: &str,
            source_id: &str,
            process_identity: &ProcessIdentity,
        ) -> Result<(), &'static str> {
            self.inner
                .prepare_endpoint_config(worker_id, source_id, process_identity)
        }
        fn release_endpoint_config(&self, worker_id: &str) -> Result<(), &'static str> {
            self.inner.release_endpoint_config(worker_id)
        }

        fn create_and_arm_endpoint(
            &self,
            prepared: &PreparedWorkerInstance,
            runtime_generation: u64,
            binding: &TrustedWorkerIngressBinding,
            now_monotonic_ms: u64,
        ) -> Result<Box<dyn DataPlaneEndpointLease>, &'static str> {
            self.create_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let lease = self.inner.create_and_arm_endpoint(
                prepared,
                runtime_generation,
                binding,
                now_monotonic_ms,
            )?;
            if self
                .fail_after_partial_bind
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                let armed = matches!(
                    self.uds_manager
                        .lock()
                        .unwrap()
                        .endpoint_arm_state(&prepared.spec.id),
                    Some(crate::worker_ingress::EndpointArmState::Armed(_))
                );
                self.armed_observed
                    .store(armed, std::sync::atomic::Ordering::SeqCst);
                *self.held_partial_lease.lock().unwrap() = Some(lease);
                return Err("injected_partial_endpoint_arm_failure");
            }
            Ok(Box::new(TracingEndpointLease {
                inner: lease,
                cleanup_calls: self.cleanup_calls.clone(),
                trace: self.trace.clone(),
            }))
        }

        fn disarm(&self, worker_id: &str) -> Result<(), &'static str> {
            self.disarm_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.trace.push("C1:disarm");
            if self.fail_disarm.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("injected_endpoint_disarm_failure");
            }
            self.inner.disarm(worker_id)
        }

        fn revoke(
            &self,
            worker_id: &str,
            identity: &EndpointBindingIdentity,
        ) -> Result<(), &'static str> {
            self.inner.revoke(worker_id, identity)
        }

        fn commit(&self, worker_id: &str, lease: Box<dyn DataPlaneEndpointLease>) {
            self.inner.commit(worker_id, lease);
        }
    }

    impl SessionHandshakeAuthority for RealRuntimeHandshakeAuthority {
        fn attest_ready_session(
            &self,
            scope: &WorkerScope,
            prepared: &PreparedWorkerInstance,
            artifact_id: &str,
            runtime_epoch: u64,
            process_identity: &ProcessIdentity,
        ) -> Result<RuntimeHandshakeAttestation, &'static str> {
            if !crate::process_host::verify_process_identity(process_identity).unwrap_or(false) {
                return Err("test_handshake_process_identity_not_live");
            }
            use crate::session_auth::{
                create_runtime_proof, derive_session_key, verify_runtime_proof, SessionContext,
            };

            let context = SessionContext {
                station_id: scope.station_id.clone(),
                worker_id: prepared.spec.id.clone(),
                driver_instance_id: prepared.driver_instance_id.clone(),
                artifact_id: artifact_id.to_owned(),
                generation: prepared.artifact_generation,
                epoch: runtime_epoch,
                session_id: format!("session-{}-{runtime_epoch}", prepared.spec.id),
                lease_id: format!("lease-{}-{runtime_epoch}", prepared.spec.id),
                control_revision: 1,
                protocol_version: 1,
            };
            let secret = [0x5a; 32];
            let host_nonce = [0x11; 32];
            let runtime_nonce = [0x22; 32];
            let capability_digest = [0x33; 32];
            let key = derive_session_key(
                "host-control-staged-test-v1",
                &secret,
                &context,
                &host_nonce,
                &runtime_nonce,
            )
            .map_err(|_| "test_session_key_derivation_failed")?;
            self.client
                .register_session_key(
                    key,
                    context.clone(),
                    capability_digest,
                    Duration::from_secs(2),
                )
                .map_err(|_| "test_session_key_registration_failed")?;
            let proof = create_runtime_proof(
                "host-control-staged-test-v1",
                &secret,
                &context,
                &host_nonce,
                &runtime_nonce,
            )
            .map_err(|_| "test_runtime_proof_creation_failed")?;
            let verified_session = verify_runtime_proof(
                "host-control-staged-test-v1",
                &secret,
                &context,
                &host_nonce,
                &runtime_nonce,
                &proof,
            )
            .map_err(|_| "test_runtime_proof_verification_failed")?;
            Ok(RuntimeHandshakeAttestation {
                descriptor: BindingDescriptor {
                    station_id: context.station_id.clone(),
                    worker_id: context.worker_id.clone(),
                    driver_instance_id: context.driver_instance_id.clone(),
                    artifact_id: context.artifact_id.clone(),
                    capability_digest,
                    generation: context.generation,
                    epoch: context.epoch,
                    session_id: context.session_id.clone(),
                    lease_id: context.lease_id.clone(),
                    control_revision: context.control_revision,
                    protocol_version: context.protocol_version,
                    lease_duration_ms: 30_000,
                },
                verified_session,
            })
        }
    }

    #[test]
    fn staged_start_real_silent_worker_ready_timeout_reaps_and_preserves_manifest() {
        use crate::host_generation_ledger::{LedgerInstanceKey, LedgerInstanceState};
        use std::ffi::OsString;
        use std::time::Instant;

        let worker_path = crate::host_generation_ledger::test_worker_path();
        assert!(
            worker_path.is_file(),
            "real avic-host-test-worker must be built beside target/debug test artifacts: {}",
            worker_path.display()
        );
        let worker_sha256 = format!(
            "{:x}",
            Sha256::digest(std::fs::read(&worker_path).expect("read test Worker"))
        );

        let mut actual_prepared = prepared();
        actual_prepared.spec.executable = worker_path;
        actual_prepared.spec.expected_executable_sha256 = worker_sha256.clone();
        actual_prepared.spec.expected_identity.executable_sha256 = worker_sha256;
        actual_prepared.spec.args = vec![OsString::from("--silent-before-ready")];

        let ledger_path = crate::host_generation_ledger::test_ledger_path("staged-ready-timeout");
        let descriptor_digest: [u8; 32] = Sha256::digest(b"descriptor-fi").into();
        let mut table = HostInstanceTable::new();
        table
            .insert_prepared_for_test(actual_prepared, descriptor_digest)
            .unwrap();
        let ledger_key = LedgerInstanceKey {
            installation_id: INSTALL.into(),
            project_id: PROJECT.into(),
            station_id: STATION.into(),
            driver_instance_id: INSTANCE.into(),
        };
        let mut ledger = HostGenerationLedger::open(&ledger_path).unwrap();
        ledger
            .register(ledger_key.clone(), 12, descriptor_digest)
            .unwrap();

        let calls = Arc::new(Mutex::new(Calls::default()));
        let dependencies = deps(calls.clone());
        provision(&mut table, &mut ledger, &dependencies).unwrap();

        let mut supervisor = crate::WorkerSupervisor::new();
        let mut transaction = StagedStartDriverInstance::begin(
            &mut supervisor,
            &mut table,
            INSTALL.into(),
            PROJECT.into(),
            STATION.into(),
            INSTANCE.into(),
            "staged-real-ready-timeout".into(),
            HOST_CONTROL_MUTATION_VERSION,
            &dependencies,
            &mut ledger,
        )
        .expect("staged transaction must spawn the real silent Worker");

        assert_eq!(
            supervisor.lifecycle_state(&worker_id()).unwrap(),
            crate::WorkerLifecycleState::Starting
        );
        let observation_deadline = Instant::now() + Duration::from_millis(300);
        while Instant::now() < observation_deadline {
            supervisor.watchdog_tick();
            assert_eq!(
                supervisor.lifecycle_state(&worker_id()).unwrap(),
                crate::WorkerLifecycleState::Starting,
                "silent Worker must not publish READY"
            );
            assert!(
                supervisor.ready_process_identity(&worker_id()).is_err(),
                "READY process identity must remain unavailable"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        // Expire the transaction's READY deadline deterministically rather
        // than sleeping for the production ten-second timeout.
        transaction.ready_deadline = Instant::now();
        let response = transaction
            .advance(&mut supervisor, &mut table, &mut ledger, &dependencies)
            .expect("expired READY deadline must complete rollback");
        let response: Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["error"]["code"], "driver_instance_ready_timeout");
        assert_eq!(
            supervisor.status(&worker_id()).unwrap().state,
            crate::WorkerState::Stopped,
            "Supervisor STOP v1 must complete and reap the actual child"
        );
        assert_eq!(
            supervisor.lifecycle_state(&worker_id()).unwrap(),
            crate::WorkerLifecycleState::Stopped
        );

        let calls = calls.lock().unwrap();
        assert_eq!(calls.prepare, 0);
        assert_eq!(calls.create, 0);
        assert_eq!(calls.disarm, 0);
        drop(calls);

        let record = table.get(INSTALL, PROJECT, STATION, INSTANCE).unwrap();
        assert_eq!(record.state, HostInstanceState::Prepared);
        assert!(record.provisioned_manifest.is_some());
        assert!(record.active_session.is_none());
        assert!(!table.endpoint_descriptor_attached(INSTALL, PROJECT, STATION, INSTANCE));

        // Release all staged-start and Supervisor resources before reopening
        // the generation ledger to verify crash recovery.
        drop(transaction);
        drop(supervisor);
        // An interrupted Host generation is recovered fail-closed as
        // Quarantined; the live table above remains Prepared for same-process retry.
        drop(ledger);
        let reopened = HostGenerationLedger::open(&ledger_path).unwrap();
        assert_eq!(
            reopened.state(&ledger_key),
            Some(LedgerInstanceState::Quarantined)
        );
        drop(reopened);
        crate::host_generation_ledger::remove_test_ledger(&ledger_path);
    }

    #[test]
    fn staged_start_activate_binding_failure_uses_real_runtime_owner_and_worker() {
        use crate::host_generation_ledger::{LedgerInstanceKey, LedgerInstanceState};
        use crate::station_control_service::{
            HostStationRuntimeControlAdapter, StationMonotonicClock, StationRuntimeControlService,
        };
        use crate::station_runtime::StationRuntime;
        use std::ffi::OsString;
        use std::time::Instant;

        let worker_path = crate::host_generation_ledger::test_worker_path();
        assert!(
            worker_path.is_file(),
            "missing real test Worker: {}",
            worker_path.display()
        );
        let worker_sha256 = format!(
            "{:x}",
            Sha256::digest(std::fs::read(&worker_path).expect("read test Worker"))
        );
        let mut actual_prepared = prepared();
        actual_prepared.spec.executable = worker_path;
        actual_prepared.spec.expected_executable_sha256 = worker_sha256.clone();
        actual_prepared.spec.expected_identity.executable_sha256 = worker_sha256;
        actual_prepared.spec.expected_identity.package_version = "test-fixture-1.0".into();
        actual_prepared.spec.expected_identity.ipc_contract_version = "1.0".into();
        actual_prepared.spec.expected_identity.capabilities =
            ["test.lifecycle".to_owned()].into_iter().collect();
        actual_prepared.spec.args = Vec::<OsString>::new();

        let ledger_path =
            crate::host_generation_ledger::test_ledger_path("staged-activate-failure");
        let descriptor_digest: [u8; 32] = Sha256::digest(b"descriptor-fi").into();
        let mut table = HostInstanceTable::new();
        table
            .insert_prepared_for_test(actual_prepared, descriptor_digest)
            .unwrap();
        let ledger_key = LedgerInstanceKey {
            installation_id: INSTALL.into(),
            project_id: PROJECT.into(),
            station_id: STATION.into(),
            driver_instance_id: INSTANCE.into(),
        };
        let mut ledger = HostGenerationLedger::open(&ledger_path).unwrap();
        ledger
            .register(ledger_key.clone(), 12, descriptor_digest)
            .unwrap();

        let mut runtime = StationRuntime::new(STATION, 12).unwrap();
        runtime.start().unwrap();
        let service =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let adapter =
            HostStationRuntimeControlAdapter::new(service.client(), Duration::from_secs(2))
                .unwrap();
        let trace = RuntimeRollbackTrace::default();
        let runtime_adapter: Arc<dyn StationRuntimeControlClient> = Arc::new(adapter);

        let calls = Arc::new(Mutex::new(Calls::default()));
        let dependencies = HostControlProvisioningDeps {
            audit_chain: test_audit_chain(),
            operator_identity_store: test_identity_store(),
            manifest_resolver: Box::new(Resolver(calls.clone())),
            admission_authority: Box::new(Admission),
            handshake_authority: Arc::new(RealRuntimeHandshakeAuthority {
                client: service.client(),
            }),
            endpoint_manager: Box::new(EndpointManager {
                calls: calls.clone(),
                committed: Mutex::new(Vec::new()),
            }),
            runtime_client: Box::new(TracingRuntimeClient {
                inner: runtime_adapter,
                trace: trace.clone(),
                fail_activate: true,
            }),
            bacnet_point_write_slot: None,
        };
        provision(&mut table, &mut ledger, &dependencies).unwrap();

        let mut supervisor = crate::WorkerSupervisor::new();
        let mut transaction = StagedStartDriverInstance::begin(
            &mut supervisor,
            &mut table,
            INSTALL.into(),
            PROJECT.into(),
            STATION.into(),
            INSTANCE.into(),
            "staged-real-activate-failure".into(),
            HOST_CONTROL_MUTATION_VERSION,
            &dependencies,
            &mut ledger,
        )
        .expect("real Worker must enter deferred startup");

        let deadline = Instant::now() + Duration::from_secs(5);
        let response = loop {
            supervisor.watchdog_tick();
            if let Some(response) =
                transaction.advance(&mut supervisor, &mut table, &mut ledger, &dependencies)
            {
                break response;
            }
            assert!(Instant::now() < deadline, "real Worker did not reach READY");
            std::thread::sleep(Duration::from_millis(10));
        };
        let response: Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(
            response["error"]["code"],
            "driver_instance_runtime_binding_activation_failed"
        );
        assert_eq!(
            trace.snapshot(),
            vec![
                "B0:worker_ready",
                "B:revoke_binding",
                "B2:confirm_process_reaped"
            ]
        );
        assert_eq!(
            supervisor.status(&worker_id()).unwrap().state,
            crate::WorkerState::Stopped
        );
        assert_eq!(
            service
                .client()
                .active_ingress_binding(worker_id(), Duration::from_secs(2))
                .unwrap(),
            None
        );
        assert_eq!(
            table
                .get(INSTALL, PROJECT, STATION, INSTANCE)
                .unwrap()
                .state,
            HostInstanceState::Prepared
        );
        assert!(table
            .get(INSTALL, PROJECT, STATION, INSTANCE)
            .unwrap()
            .provisioned_manifest
            .is_some());
        assert_eq!(calls.lock().unwrap().create, 0);

        drop(ledger);
        let reopened = HostGenerationLedger::open(&ledger_path).unwrap();
        assert_eq!(
            reopened.state(&ledger_key),
            Some(LedgerInstanceState::Quarantined)
        );
        drop(reopened);
        service.shutdown().unwrap();
        crate::host_generation_ledger::remove_test_ledger(&ledger_path);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn staged_start_partial_real_uds_bind_disarm_and_quarantine_matrix() {
        use crate::host_generation_ledger::{LedgerInstanceKey, LedgerInstanceState};
        use crate::station_control_service::{
            HostStationRuntimeControlAdapter, StationMonotonicClock, StationRuntimeControlService,
        };
        use crate::station_runtime::StationRuntime;
        use crate::worker_ingress::EndpointArmState;
        use std::time::Instant;

        for fail_disarm in [false, true] {
            let worker_path = crate::host_generation_ledger::test_worker_path();
            assert!(
                worker_path.is_file(),
                "missing real test Worker: {}",
                worker_path.display()
            );
            let worker_sha256 = format!(
                "{:x}",
                Sha256::digest(std::fs::read(&worker_path).expect("read test Worker"))
            );
            let mut actual_prepared = prepared();
            actual_prepared.spec.executable = worker_path;
            actual_prepared.spec.expected_executable_sha256 = worker_sha256.clone();
            actual_prepared.spec.expected_identity.executable_sha256 = worker_sha256;
            actual_prepared.spec.expected_identity.package_version = "test-fixture-1.0".into();
            actual_prepared.spec.expected_identity.ipc_contract_version = "1.0".into();
            actual_prepared.spec.expected_identity.capabilities =
                ["test.lifecycle".to_owned()].into_iter().collect();
            // These tests must pass authenticated READY and reach endpoint
            // activation; the silent mode is reserved for READY-timeout tests.
            actual_prepared.spec.args.clear();

            let ledger_path = crate::host_generation_ledger::test_ledger_path("staged-partial-uds");
            // Keep the private runtime directory very short: the endpoint manager
            // appends the full, stable Worker ID and enforces the AF_UNIX limit.
            let endpoint_dir = std::env::temp_dir().join(format!(
                "a{:x}{}",
                std::process::id(),
                if fail_disarm { "b" } else { "a" }
            ));
            std::fs::create_dir(&endpoint_dir).unwrap();
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&endpoint_dir, std::fs::Permissions::from_mode(0o700))
                    .unwrap();
            }
            let descriptor_digest: [u8; 32] = Sha256::digest(b"descriptor-fi").into();
            let mut table = HostInstanceTable::new();
            table
                .insert_prepared_for_test(actual_prepared, descriptor_digest)
                .unwrap();
            let ledger_key = LedgerInstanceKey {
                installation_id: INSTALL.into(),
                project_id: PROJECT.into(),
                station_id: STATION.into(),
                driver_instance_id: INSTANCE.into(),
            };
            let mut ledger = HostGenerationLedger::open(&ledger_path).unwrap();
            ledger
                .register(ledger_key.clone(), 12, descriptor_digest)
                .unwrap();

            let mut runtime = StationRuntime::new(STATION, 12).unwrap();
            runtime.start().unwrap();
            let service =
                StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
            let adapter =
                HostStationRuntimeControlAdapter::new(service.client(), Duration::from_secs(2))
                    .unwrap();
            let runtime_directory =
                crate::worker_uds::WorkerUdsRuntimeDirectory::open(&endpoint_dir, unsafe {
                    libc::geteuid()
                })
                .unwrap();
            let manager = Arc::new(Mutex::new(
                crate::worker_uds::WorkerUdsEndpointManager::new_with_runtime_directory(
                    runtime_directory,
                ),
            ));
            let socket_path = manager
                .lock()
                .unwrap()
                .endpoint_path_for_worker(&worker_id())
                .unwrap();
            let endpoint_base = Arc::new(HostPlatformEndpointAdapter::unix_uds(
                manager.clone(),
                &adapter,
            ));
            let endpoint_inner: Arc<dyn DataPlaneEndpointManager> = endpoint_base.clone();
            let trace = RuntimeRollbackTrace::default();
            let tracing_endpoint =
                TracingEndpointManager::new(endpoint_inner, manager.clone(), trace.clone());
            tracing_endpoint
                .fail_after_partial_bind
                .store(true, std::sync::atomic::Ordering::SeqCst);
            tracing_endpoint
                .fail_disarm
                .store(fail_disarm, std::sync::atomic::Ordering::SeqCst);
            let create_calls = tracing_endpoint.create_calls.clone();
            let armed_observed = tracing_endpoint.armed_observed.clone();
            let disarm_calls = tracing_endpoint.disarm_calls.clone();
            let cleanup_calls = tracing_endpoint.cleanup_calls.clone();
            let held_partial_lease = tracing_endpoint.held_partial_lease.clone();

            let runtime_adapter: Arc<dyn StationRuntimeControlClient> = Arc::new(adapter);
            let calls = Arc::new(Mutex::new(Calls::default()));
            let dependencies = HostControlProvisioningDeps {
                audit_chain: test_audit_chain(),
                operator_identity_store: test_identity_store(),
                manifest_resolver: Box::new(Resolver(calls.clone())),
                admission_authority: Box::new(Admission),
                handshake_authority: Arc::new(RealRuntimeHandshakeAuthority {
                    client: service.client(),
                }),
                endpoint_manager: Box::new(tracing_endpoint),
                runtime_client: Box::new(TracingRuntimeClient {
                    inner: runtime_adapter,
                    trace: trace.clone(),
                    fail_activate: false,
                }),
                bacnet_point_write_slot: None,
            };
            provision(&mut table, &mut ledger, &dependencies).unwrap();
            let mut supervisor = crate::WorkerSupervisor::new();
            let mut transaction = StagedStartDriverInstance::begin(
                &mut supervisor,
                &mut table,
                INSTALL.into(),
                PROJECT.into(),
                STATION.into(),
                INSTANCE.into(),
                if fail_disarm {
                    "staged-partial-uds-disarm-failure".into()
                } else {
                    "staged-partial-uds-disarm-success".into()
                },
                HOST_CONTROL_MUTATION_VERSION,
                &dependencies,
                &mut ledger,
            )
            .expect("real Worker must enter deferred startup");

            let deadline = Instant::now() + Duration::from_secs(5);
            let response = loop {
                supervisor.watchdog_tick();
                if let Some(response) =
                    transaction.advance(&mut supervisor, &mut table, &mut ledger, &dependencies)
                {
                    break response;
                }
                if Instant::now() >= deadline {
                    let worker_status = supervisor.status(&worker_id());
                    let lifecycle_state = supervisor.lifecycle_state(&worker_id());
                    panic!(
                        "real Worker did not reach endpoint activation; \
                         worker_status={worker_status:?}; \
                         lifecycle_state={lifecycle_state:?}; \
                         staged_start_phase={:?}",
                        transaction.phase
                    );
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let response: Value = serde_json::from_slice(&response).unwrap();
            assert_eq!(response["ok"], false);
            assert_eq!(
                response["error"]["code"],
                if fail_disarm {
                    "driver_instance_start_rollback_quarantined"
                } else {
                    "driver_instance_endpoint_activation_failed"
                }
            );
            assert_eq!(
                trace.snapshot(),
                vec![
                    "B0:worker_ready",
                    "C1:disarm",
                    "B:revoke_binding",
                    "B2:confirm_process_reaped"
                ]
            );
            assert_eq!(
                supervisor.status(&worker_id()).unwrap().state,
                crate::WorkerState::Stopped
            );
            assert_eq!(create_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert!(
                armed_observed.load(std::sync::atomic::Ordering::SeqCst),
                "real UDS listener must be Armed before rollback disarm"
            );
            assert_eq!(disarm_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert_eq!(cleanup_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
            assert!(held_partial_lease.lock().unwrap().is_some());
            assert_eq!(socket_path.exists(), fail_disarm);
            assert_eq!(
                manager
                    .lock()
                    .unwrap()
                    .active_binding(&worker_id())
                    .is_some(),
                fail_disarm
            );
            match manager.lock().unwrap().endpoint_arm_state(&worker_id()) {
                Some(EndpointArmState::Armed(_)) => assert!(fail_disarm),
                Some(EndpointArmState::Disarmed { .. }) => assert!(!fail_disarm),
                state => panic!("unexpected endpoint arm state: {state:?}"),
            }
            assert!(service
                .client()
                .active_ingress_binding(worker_id(), Duration::from_secs(2))
                .unwrap()
                .is_none());

            let record = table.get(INSTALL, PROJECT, STATION, INSTANCE).unwrap();
            assert_eq!(
                record.state,
                if fail_disarm {
                    HostInstanceState::Quarantined
                } else {
                    HostInstanceState::Prepared
                }
            );
            assert!(record.provisioned_manifest.is_some());
            assert!(record.active_session.is_none());
            assert!(!table.endpoint_descriptor_attached(INSTALL, PROJECT, STATION, INSTANCE));

            drop(ledger);
            let reopened = HostGenerationLedger::open(&ledger_path).unwrap();
            assert_eq!(
                reopened.state(&ledger_key),
                Some(LedgerInstanceState::Quarantined)
            );
            drop(reopened);

            // The failure case deliberately leaves the real socket Armed until
            // this explicit test cleanup; dropping the diagnostic lease never
            // substitutes for closing the OS listener.
            if fail_disarm {
                endpoint_base.cleanup(&worker_id()).unwrap();
            }
            held_partial_lease.lock().unwrap().take();
            assert!(!socket_path.exists());
            service.shutdown().unwrap();
            crate::host_generation_ledger::remove_test_ledger(&ledger_path);
            let _ = std::fs::remove_dir_all(endpoint_dir);
        }
    }

    #[cfg(windows)]
    #[test]
    fn staged_start_partial_real_named_pipe_bind_disarm_and_quarantine_matrix() {
        use crate::host_generation_ledger::{LedgerInstanceKey, LedgerInstanceState};
        use crate::station_control_service::{
            HostStationRuntimeControlAdapter, StationMonotonicClock, StationRuntimeControlService,
        };
        use crate::station_runtime::StationRuntime;
        use crate::worker_ingress::EndpointArmState;
        use std::time::Instant;

        for fail_disarm in [false, true] {
            let worker_path = crate::host_generation_ledger::test_worker_path();
            assert!(
                worker_path.is_file(),
                "missing real test Worker: {}",
                worker_path.display()
            );
            let worker_sha256 = format!(
                "{:x}",
                Sha256::digest(std::fs::read(&worker_path).expect("read test Worker"))
            );
            let mut actual_prepared = prepared();
            actual_prepared.spec.executable = worker_path;
            actual_prepared.spec.expected_executable_sha256 = worker_sha256.clone();
            actual_prepared.spec.expected_identity.executable_sha256 = worker_sha256;
            actual_prepared.spec.expected_identity.package_version = "test-fixture-1.0".into();
            actual_prepared.spec.expected_identity.ipc_contract_version = "1.0".into();
            actual_prepared.spec.expected_identity.capabilities =
                ["test.lifecycle".to_owned()].into_iter().collect();
            // These tests must pass authenticated READY and reach endpoint
            // activation; the silent mode is reserved for READY-timeout tests.
            actual_prepared.spec.args.clear();

            let ledger_path =
                crate::host_generation_ledger::test_ledger_path("staged-partial-pipe");
            let descriptor_digest: [u8; 32] = Sha256::digest(b"descriptor-fi").into();
            let mut table = HostInstanceTable::new();
            table
                .insert_prepared_for_test(actual_prepared, descriptor_digest)
                .unwrap();
            let ledger_key = LedgerInstanceKey {
                installation_id: INSTALL.into(),
                project_id: PROJECT.into(),
                station_id: STATION.into(),
                driver_instance_id: INSTANCE.into(),
            };
            let mut ledger = HostGenerationLedger::open(&ledger_path).unwrap();
            ledger
                .register(ledger_key.clone(), 12, descriptor_digest)
                .unwrap();

            let mut runtime = StationRuntime::new(STATION, 12).unwrap();
            runtime.start().unwrap();
            let service =
                StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
            let adapter =
                HostStationRuntimeControlAdapter::new(service.client(), Duration::from_secs(2))
                    .unwrap();
            let clock = adapter.monotonic_clock();

            let manager = Arc::new(Mutex::new(
                crate::worker_named_pipe::WorkerNamedPipeEndpointManager::new(),
            ));

            let endpoint_base = Arc::new(HostPlatformEndpointAdapter::windows_named_pipe(
                manager.clone(),
                clock,
            ));
            let endpoint_inner: Arc<dyn DataPlaneEndpointManager> = endpoint_base.clone();
            let trace = RuntimeRollbackTrace::default();
            let tracing_endpoint = TracingNamedPipeEndpointManager::new(
                endpoint_inner,
                manager.clone(),
                trace.clone(),
            );
            tracing_endpoint
                .fail_after_partial_bind
                .store(true, std::sync::atomic::Ordering::SeqCst);
            tracing_endpoint
                .fail_disarm
                .store(fail_disarm, std::sync::atomic::Ordering::SeqCst);
            let create_calls = tracing_endpoint.create_calls.clone();
            let armed_observed = tracing_endpoint.armed_observed.clone();
            let disarm_calls = tracing_endpoint.disarm_calls.clone();
            let cleanup_calls = tracing_endpoint.cleanup_calls.clone();
            let held_partial_lease = tracing_endpoint.held_partial_lease.clone();

            let runtime_adapter: Arc<dyn StationRuntimeControlClient> = Arc::new(adapter);
            let calls = Arc::new(Mutex::new(Calls::default()));
            let dependencies = HostControlProvisioningDeps {
                audit_chain: test_audit_chain(),
                operator_identity_store: test_identity_store(),
                manifest_resolver: Box::new(Resolver(calls.clone())),
                admission_authority: Box::new(Admission),
                handshake_authority: Arc::new(RealRuntimeHandshakeAuthority {
                    client: service.client(),
                }),
                endpoint_manager: Box::new(tracing_endpoint),
                runtime_client: Box::new(TracingRuntimeClient {
                    inner: runtime_adapter,
                    trace: trace.clone(),
                    fail_activate: false,
                }),
                bacnet_point_write_slot: None,
            };
            provision(&mut table, &mut ledger, &dependencies).unwrap();
            let mut supervisor = crate::WorkerSupervisor::new();
            let mut transaction = StagedStartDriverInstance::begin(
                &mut supervisor,
                &mut table,
                INSTALL.into(),
                PROJECT.into(),
                STATION.into(),
                INSTANCE.into(),
                if fail_disarm {
                    "staged-partial-pipe-disarm-failure".into()
                } else {
                    "staged-partial-pipe-disarm-success".into()
                },
                HOST_CONTROL_MUTATION_VERSION,
                &dependencies,
                &mut ledger,
            )
            .expect("real Worker must enter deferred startup");

            let deadline = Instant::now() + Duration::from_secs(5);
            let response = loop {
                supervisor.watchdog_tick();
                if let Some(response) =
                    transaction.advance(&mut supervisor, &mut table, &mut ledger, &dependencies)
                {
                    break response;
                }
                if Instant::now() >= deadline {
                    let worker_status = supervisor.status(&worker_id());
                    let lifecycle_state = supervisor.lifecycle_state(&worker_id());
                    panic!(
                        "real Worker did not reach Named Pipe activation; \
                         worker_status={worker_status:?}; \
                         lifecycle_state={lifecycle_state:?}; \
                         staged_start_phase={:?}",
                        transaction.phase
                    );
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let response: Value = serde_json::from_slice(&response).unwrap();
            assert_eq!(response["ok"], false);
            assert_eq!(
                response["error"]["code"],
                if fail_disarm {
                    "driver_instance_start_rollback_quarantined"
                } else {
                    "driver_instance_endpoint_activation_failed"
                }
            );
            assert_eq!(
                trace.snapshot(),
                vec![
                    "B0:worker_ready",
                    "C1:disarm",
                    "B:revoke_binding",
                    "B2:confirm_process_reaped"
                ]
            );
            assert_eq!(
                supervisor.status(&worker_id()).unwrap().state,
                crate::WorkerState::Stopped
            );
            assert_eq!(create_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert!(armed_observed.load(std::sync::atomic::Ordering::SeqCst));
            assert_eq!(disarm_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert_eq!(cleanup_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
            assert!(held_partial_lease.lock().unwrap().is_some());
            assert_eq!(
                manager
                    .lock()
                    .unwrap()
                    .active_binding(&worker_id())
                    .is_some(),
                fail_disarm
            );
            match manager.lock().unwrap().endpoint_arm_state(&worker_id()) {
                Some(EndpointArmState::Armed(_)) => assert!(fail_disarm),
                Some(EndpointArmState::Disarmed { .. }) => assert!(!fail_disarm),
                state => panic!("unexpected Named Pipe arm state: {state:?}"),
            }
            assert!(service
                .client()
                .active_ingress_binding(worker_id(), Duration::from_secs(2))
                .unwrap()
                .is_none());

            let record = table.get(INSTALL, PROJECT, STATION, INSTANCE).unwrap();
            assert_eq!(
                record.state,
                if fail_disarm {
                    HostInstanceState::Quarantined
                } else {
                    HostInstanceState::Prepared
                }
            );
            assert!(record.provisioned_manifest.is_some());
            assert!(record.active_session.is_none());
            assert!(!table.endpoint_descriptor_attached(INSTALL, PROJECT, STATION, INSTANCE));

            drop(ledger);
            let reopened = HostGenerationLedger::open(&ledger_path).unwrap();
            assert_eq!(
                reopened.state(&ledger_key),
                Some(LedgerInstanceState::Quarantined)
            );
            drop(reopened);
            if fail_disarm {
                endpoint_base.cleanup(&worker_id()).unwrap();
            }
            held_partial_lease.lock().unwrap().take();
            assert!(manager
                .lock()
                .unwrap()
                .active_binding(&worker_id())
                .is_none());
            service.shutdown().unwrap();
            crate::host_generation_ledger::remove_test_ledger(&ledger_path);
        }
    }
}

#[cfg(test)]
mod measured_worker_binary_identity_tests {
    use super::*;

    fn identity(digest: &str) -> ProcessIdentity {
        ProcessIdentity {
            pid: 4242,
            start_token: 987654,
            executable_sha256: digest.to_owned(),
        }
    }

    #[test]
    fn measured_process_image_must_match_registry_and_signed_admission_digest() {
        let expected = "ab".repeat(32);
        assert_eq!(
            verify_measured_worker_executable(&expected, &identity(&"AB".repeat(32))),
            Ok(())
        );
        assert_eq!(
            verify_measured_worker_executable(&expected, &identity(&"cd".repeat(32))),
            Err("handshake_worker_executable_digest_mismatch")
        );
    }

    #[test]
    fn malformed_expected_executable_digest_fails_closed() {
        assert_eq!(
            verify_measured_worker_executable("not-a-digest", &identity(&"ab".repeat(32))),
            Err("handshake_worker_executable_digest_mismatch")
        );
    }
}

#[cfg(test)]
mod discovery_provenance_tests {
    use super::*;

    fn worker_observation() -> Value {
        serde_json::json!({
            "id": "observation-1",
            "source_driver_id": "driver-1",
            "protocol": "modbus",
            "protocol_address": "127.0.0.1:502/unit/1",
            "observed_at_unix_ms": 1_800_000_000_000u64,
            "confidence_basis_points": 10_000,
            "identity_evidence": []
        })
    }

    #[test]
    fn discovery_observation_protocol_is_selected_from_trusted_worker_identity() {
        assert_eq!(
            discovery_observation_protocol_for_driver("modbus-tcp"),
            Some("modbus")
        );
        assert_eq!(
            discovery_observation_protocol_for_driver("modbus-rtu"),
            Some("modbus")
        );
        assert_eq!(
            discovery_observation_protocol_for_driver("bacnet-ip"),
            Some("bacnet")
        );
        assert_eq!(
            discovery_observation_protocol_for_driver("bacnet-mstp"),
            None
        );
        assert_eq!(
            discovery_observation_protocol_for_driver("unknown-driver"),
            None
        );
    }

    #[test]
    fn host_stamps_origin_from_trusted_profile_after_worker_contract_validation() {
        let stamped =
            stamp_discovery_observation_origin(&[worker_observation()], DeviceOrigin::Simulator)
                .unwrap();
        assert_eq!(stamped[0]["origin"], "simulator");
    }

    #[test]
    fn host_stamps_discovery_observation_time_at_trusted_ingress() {
        let mut observations = vec![worker_observation()];
        stamp_discovery_observation_time(&mut observations, 123_456);
        assert_eq!(observations[0]["observed_at_unix_ms"], 123_456);
    }

    #[test]
    fn worker_cannot_claim_or_override_device_origin() {
        let mut forged = worker_observation();
        forged["origin"] = Value::String("real_device".into());
        assert_eq!(
            stamp_discovery_observation_origin(&[forged], DeviceOrigin::Simulator),
            Err("driver_discovery_observation_contract_invalid")
        );
    }
}

#[cfg(test)]
mod bacnet_network_port_dispatch_tests {
    use super::*;

    #[test]
    fn canonical_bacnet_port_dispatches_build_one_ip_plus_mstp_worker_config() {
        use avic_engineering_core::bacnet_port_contract::{
            BacnetPortDispatch, BacnetPortTransport, BacnetPortWorkerBackend, MstpNodeRole,
            MstpPortConfig, Rs485DirectionControl,
        };
        let dispatches = vec![
            BacnetPortDispatch {
                network_id: "network-A".to_owned(),
                port_id: "ip-main".to_owned(),
                network_number: 100,
                transport: BacnetPortTransport::Ip,
                mstp: None,
                backend: BacnetPortWorkerBackend::BacnetCWorker,
            },
            BacnetPortDispatch {
                network_id: "network-A".to_owned(),
                port_id: "mstp-east".to_owned(),
                network_number: 200,
                transport: BacnetPortTransport::Mstp,
                mstp: Some(MstpPortConfig {
                    serial_port: "/dev/ttyS4".to_owned(),
                    baud_rate: 38400,
                    node_role: MstpNodeRole::Master,
                    station_mac: 5,
                    max_master: 127,
                    max_info_frames: 1,
                    direction_control: Rs485DirectionControl::KernelManaged,
                }),
                backend: BacnetPortWorkerBackend::BacnetCWorker,
            },
            BacnetPortDispatch {
                network_id: "network-A".to_owned(),
                port_id: "mstp-west".to_owned(),
                network_number: 201,
                transport: BacnetPortTransport::Mstp,
                mstp: Some(MstpPortConfig {
                    serial_port: "/dev/ttyS5".to_owned(),
                    baud_rate: 76800,
                    node_role: MstpNodeRole::Slave,
                    station_mac: 128,
                    max_master: 127,
                    max_info_frames: 1,
                    direction_control: Rs485DirectionControl::None,
                }),
                backend: BacnetPortWorkerBackend::BacnetCWorker,
            },
        ];
        let mut config = serde_json::Map::new();
        config.insert("network_number".to_owned(), Value::from(100));
        config.insert("router_entry_lifetime_ms".to_owned(), Value::from(1));
        let endpoints = merge_bacnet_port_dispatches_config(&mut config, &dispatches).unwrap();
        assert_eq!(config["router_entry_lifetime_ms"], 300_000);
        assert_eq!(
            endpoints,
            vec!["/dev/ttyS4".to_owned(), "/dev/ttyS5".to_owned()]
        );
        assert_eq!(config["ip_port_id"], "ip-main");
        assert_eq!(config["ports"][0]["port_id"], "mstp-east");
        assert_eq!(config["ports"][0]["network_number"], 200);
        assert_eq!(config["ports"][1]["network_number"], 201);
        assert_eq!(config["ports"][0]["data_bits"], 8);
        assert_eq!(config["ports"][0]["parity"], "N");
    }

    #[test]
    fn canonical_mstp_only_dispatch_removes_template_ip_uplink_and_keeps_serial_lease() {
        use avic_engineering_core::bacnet_port_contract::{
            BacnetPortDispatch, BacnetPortTransport, BacnetPortWorkerBackend, MstpNodeRole,
            MstpPortConfig, Rs485DirectionControl,
        };
        let dispatches = vec![BacnetPortDispatch {
            network_id: "network-A".to_owned(),
            port_id: "mstp-only".to_owned(),
            network_number: 200,
            transport: BacnetPortTransport::Mstp,
            mstp: Some(MstpPortConfig {
                serial_port: "/dev/ttyS4".to_owned(),
                baud_rate: 38400,
                node_role: MstpNodeRole::Slave,
                station_mac: 200,
                max_master: 127,
                max_info_frames: 1,
                direction_control: Rs485DirectionControl::None,
            }),
            backend: BacnetPortWorkerBackend::BacnetCWorker,
        }];
        let mut config = serde_json::Map::new();
        config.insert("host".to_owned(), Value::String("0.0.0.0".to_owned()));
        config.insert("port".to_owned(), Value::from(47808));
        config.insert("local_port".to_owned(), Value::from(47808));
        config.insert("network_number".to_owned(), Value::from(100));
        config.insert(
            "ip_port_id".to_owned(),
            Value::String("ip/default".to_owned()),
        );

        let endpoints = merge_bacnet_port_dispatches_config(&mut config, &dispatches).unwrap();

        assert_eq!(endpoints, vec!["/dev/ttyS4".to_owned()]);
        assert!(!config.contains_key("host"));
        assert!(!config.contains_key("port"));
        assert!(!config.contains_key("local_port"));
        assert!(!config.contains_key("network_number"));
        assert!(!config.contains_key("ip_port_id"));
        assert_eq!(config["ports"].as_array().unwrap().len(), 1);
        assert_eq!(config["ports"][0]["network_number"], 200);
        assert_eq!(config["ports"][0]["station_mac"], 200);
        assert_eq!(config["station_mac"], 200);
    }

    #[test]
    fn niagara_router_entry_lifetime_defaults_in_worker_and_clamps_to_five_minutes() {
        let mut default_config = serde_json::Map::new();
        normalize_bacnet_router_entry_lifetime(&mut default_config).unwrap();
        assert!(!default_config.contains_key("router_entry_lifetime_ms"));

        let mut short_config = serde_json::Map::new();
        short_config.insert("router_entry_lifetime_ms".to_owned(), Value::from(1));
        normalize_bacnet_router_entry_lifetime(&mut short_config).unwrap();
        assert_eq!(short_config["router_entry_lifetime_ms"], 300_000);

        let mut normal_config = serde_json::Map::new();
        normal_config.insert(
            "router_entry_lifetime_ms".to_owned(),
            Value::from(24 * 60 * 60 * 1000u64),
        );
        normalize_bacnet_router_entry_lifetime(&mut normal_config).unwrap();
        assert_eq!(
            normal_config["router_entry_lifetime_ms"],
            24 * 60 * 60 * 1000u64
        );
    }

    #[test]
    fn niagara_router_entry_lifetime_rejects_negative_fractional_and_non_numeric_values() {
        for invalid in [
            Value::from(-1),
            serde_json::json!(1.5),
            Value::String("300000".into()),
        ] {
            let mut config = serde_json::Map::new();
            config.insert("router_entry_lifetime_ms".to_owned(), invalid);
            assert_eq!(
                normalize_bacnet_router_entry_lifetime(&mut config),
                Err("driver_instance_bacnet_router_lifetime_invalid")
            );
        }
    }

    #[test]
    fn bacnet_network_rejects_more_serial_ports_than_supervisor_can_inherit() {
        use avic_engineering_core::bacnet_port_contract::{
            BacnetPortDispatch, BacnetPortTransport, BacnetPortWorkerBackend, MstpNodeRole,
            MstpPortConfig, Rs485DirectionControl,
        };
        let mut dispatches = vec![BacnetPortDispatch {
            network_id: "network-A".to_owned(),
            port_id: "ip-main".to_owned(),
            network_number: 100,
            transport: BacnetPortTransport::Ip,
            mstp: None,
            backend: BacnetPortWorkerBackend::BacnetCWorker,
        }];
        for index in 0..33u16 {
            dispatches.push(BacnetPortDispatch {
                network_id: "network-A".to_owned(),
                port_id: format!("mstp-{index}"),
                network_number: 200 + index,
                transport: BacnetPortTransport::Mstp,
                mstp: Some(MstpPortConfig {
                    serial_port: format!("/dev/ttyS{index}"),
                    baud_rate: 38400,
                    node_role: MstpNodeRole::Master,
                    station_mac: 1 + index as u8,
                    max_master: 127,
                    max_info_frames: 1,
                    direction_control: Rs485DirectionControl::None,
                }),
                backend: BacnetPortWorkerBackend::BacnetCWorker,
            });
        }
        let mut config = serde_json::Map::new();
        config.insert("network_number".to_owned(), Value::from(100));
        assert_eq!(
            merge_bacnet_port_dispatches_config(&mut config, &dispatches),
            Err("driver_instance_bacnet_network_topology_invalid")
        );
    }

    #[test]
    fn bacnet_learn_property_records_are_bound_to_their_object_and_niagara_property() {
        let object = serde_json::json!({
            "array_index": 1,
            "object_type": 0,
            "object_instance": 1000
        });
        let name = serde_json::json!({
            "object": object,
            "property_id": 77,
            "array_index": 0,
            "status": "success",
            "typed_value": {"type": "string", "value": "AVIC Learn 000"}
        });
        assert!(bacnet_learn_property_record_matches(&name, &object, 77));
        let missing_typed_value = serde_json::json!({
            "object": object,
            "property_id": 77,
            "array_index": 0,
            "status": "success"
        });
        assert!(!bacnet_learn_property_record_matches(
            &missing_typed_value,
            &object,
            77
        ));
        let read_error_without_value = serde_json::json!({
            "object": object,
            "property_id": 77,
            "array_index": 0,
            "status": "read_error"
        });
        assert!(bacnet_learn_property_record_matches(
            &read_error_without_value,
            &object,
            77
        ));

        let wrong_object = serde_json::json!({
            "array_index": 1,
            "object_type": 0,
            "object_instance": 1001
        });
        let cross_bound_name = serde_json::json!({
            "object": wrong_object,
            "property_id": 77,
            "array_index": 0,
            "status": "success"
        });
        assert!(!bacnet_learn_property_record_matches(
            &cross_bound_name,
            &object,
            77
        ));

        let wrong_property = serde_json::json!({
            "object": object,
            "property_id": 85,
            "array_index": 0,
            "status": "success"
        });
        assert!(!bacnet_learn_property_record_matches(
            &wrong_property,
            &object,
            77
        ));
        assert_eq!(bacnet_learn_primary_value_property_id(0), 85);
        assert_eq!(bacnet_learn_primary_value_property_id(8), 112);
        assert_eq!(bacnet_learn_primary_value_property_id(9), 36);
        assert_eq!(bacnet_learn_primary_value_property_id(10), 42);
        assert_eq!(bacnet_learn_primary_value_property_id(15), 17);
        assert_eq!(bacnet_learn_primary_value_property_id(16), 92);
        assert_eq!(bacnet_learn_primary_value_property_id(18), 125);
        assert_eq!(bacnet_learn_primary_value_property_id(20), 141);
        assert_eq!(bacnet_learn_primary_value_property_id(25), 141);
        assert_eq!(bacnet_learn_primary_value_property_id(27), 141);
        assert_eq!(bacnet_learn_primary_value_property_id(29), 208);
    }
}

#[cfg(test)]
mod bacnet_write_readback_tests {
    use super::{bacnet_read_result_matches, bacnet_write_readback_matches};
    use serde_json::json;

    #[test]
    fn priority_slot_readback_is_authoritative_even_when_present_value_is_overridden() {
        use super::bacnet_priority_slot_matches;

        let requested = json!(27.5);
        let slot = json!({"value_type": "real", "value": 27.5});
        let overridden_present_value = json!({"value_type": "real", "value": 18.0});
        assert!(bacnet_priority_slot_matches(
            "real",
            Some(&requested),
            Some(&slot),
            None
        ));
        assert!(!bacnet_write_readback_matches(
            "real",
            &requested,
            overridden_present_value.get("value").unwrap()
        ));
        assert!(!bacnet_priority_slot_matches(
            "real",
            Some(&requested),
            Some(&json!({"value_type": "real", "value": 18.0})),
            None
        ));
        assert!(!bacnet_priority_slot_matches(
            "real",
            Some(&requested),
            None,
            None
        ));

        let null_slot = json!({"value_type": "null", "value": null});
        assert!(bacnet_priority_slot_matches(
            "null",
            Some(&serde_json::Value::Null),
            Some(&null_slot),
            None
        ));
        assert!(!bacnet_priority_slot_matches(
            "null",
            Some(&serde_json::Value::Null),
            Some(&json!({"value_type": "real", "value": 0.0})),
            None
        ));
        let multistate_slot = json!({"value_type": "unsigned", "value": 3});
        assert!(bacnet_priority_slot_matches(
            "enumerated",
            Some(&json!(3)),
            Some(&multistate_slot),
            Some(14)
        ));
        assert!(bacnet_priority_slot_matches(
            "enumerated",
            Some(&json!(3)),
            Some(&multistate_slot),
            Some(19)
        ));
        assert!(!bacnet_priority_slot_matches(
            "enumerated",
            Some(&json!(3)),
            Some(&multistate_slot),
            Some(1)
        ));
        assert!(!bacnet_priority_slot_matches(
            "enumerated",
            Some(&json!(2)),
            Some(&multistate_slot),
            Some(14)
        ));
    }

    #[test]
    fn single_point_read_requires_matching_target_and_fresh_worker_evidence() {
        let result = json!({
            "device_instance": 123,
            "object_type": 0,
            "object_instance": 7,
            "property_id": 85,
            "array_index": u32::MAX,
            "application_data_length": 5,
            "readback_sequence": 1,
            "readback_observed_at_ns": 10_000,
            "typed_value": {"kind": "real", "value": 21.5},
            "telemetry_delivery": "ingress_admitted"
        });
        assert!(bacnet_read_result_matches(
            &result,
            123,
            0,
            7,
            85,
            u64::from(u32::MAX)
        ));

        let mut missing_sequence = result.clone();
        missing_sequence
            .as_object_mut()
            .unwrap()
            .remove("readback_sequence");
        assert!(!bacnet_read_result_matches(
            &missing_sequence,
            123,
            0,
            7,
            85,
            u64::from(u32::MAX)
        ));

        let mut stale_identity = result.clone();
        stale_identity["object_instance"] = json!(8);
        assert!(!bacnet_read_result_matches(
            &stale_identity,
            123,
            0,
            7,
            85,
            u64::from(u32::MAX)
        ));
    }

    #[test]
    fn write_result_requires_the_requested_value_in_independent_readback() {
        assert!(bacnet_write_readback_matches(
            "real",
            &json!(27.5000001),
            &json!(27.5)
        ));
        assert!(!bacnet_write_readback_matches(
            "real",
            &json!(27.5),
            &json!(23.0)
        ));
        assert!(bacnet_write_readback_matches(
            "boolean",
            &json!(true),
            &json!(true)
        ));
        assert!(!bacnet_write_readback_matches(
            "boolean",
            &json!(true),
            &json!(false)
        ));
        assert!(bacnet_write_readback_matches(
            "unsigned",
            &json!(4),
            &json!(4)
        ));
        assert!(!bacnet_write_readback_matches(
            "enumerated",
            &json!(4),
            &json!(5)
        ));
        assert!(!bacnet_write_readback_matches(
            "real",
            &json!(27.5),
            &json!("27.5")
        ));
    }
}

#[cfg(test)]
mod bacnet_command_lease_request_tests {
    use super::{
        HostControlOperation, HostControlRequest, HOST_CONTROL_CONTRACT,
        HOST_CONTROL_MUTATION_VERSION,
    };
    use serde_json::json;

    #[test]
    fn lease_grant_requires_station_scope_and_valid_priorities() {
        let request = json!({
            "contract": HOST_CONTROL_CONTRACT, "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "lease-grant-01", "operation": "grant_bacnet_command_lease",
            "payload": {
                "installation_id":"install-1","project_id":"project-1","station_id":"station-1",
                "driver_instance_id":"bacnet-driver-1","session_token":"a".repeat(64),
                "point_ids":["point-1","point-2"],"allowed_priorities":[8,16],"duration_ms":60000
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&request).unwrap()).unwrap();
        assert!(matches!(
            parsed.operation,
            HostControlOperation::GrantBacnetCommandLease {
                duration_ms: 60000,
                ..
            }
        ));
        let mut invalid = request;
        invalid["payload"]["allowed_priorities"] = json!([0, 17]);
        assert!(HostControlRequest::parse(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }

    #[test]
    fn lease_revoke_request_has_no_worker_dependency_fields() {
        let request = json!({
            "contract": HOST_CONTROL_CONTRACT, "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "lease-revoke-01", "operation": "revoke_bacnet_command_lease",
            "payload": {
                "installation_id":"install-1","project_id":"project-1","station_id":"station-1",
                "session_token":"b".repeat(64),"lease_id":"lease-1","point_id":"point-1"
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&request).unwrap()).unwrap();
        assert!(matches!(
            parsed.operation,
            HostControlOperation::RevokeBacnetCommandLease { .. }
        ));
    }
}

#[cfg(test)]
mod bacnet_owner_release_validation_tests {
    use super::validate_bacnet_owner_release_snapshot;
    use crate::command_authority::{
        CommandAuthoritySnapshot, CommandLease, CommandPriority, PointCommandOwner,
    };
    use std::collections::BTreeSet;

    fn snapshot() -> CommandAuthoritySnapshot {
        let lease = CommandLease {
            lease_id: "lease-1".into(),
            principal_id: "principal-1".into(),
            station_id: "station-1".into(),
            point_scope: ["point-1".to_owned()].into_iter().collect::<BTreeSet<_>>(),
            operations: ["write".to_owned()].into_iter().collect(),
            allowed_bacnet_priorities: [8].into_iter().collect(),
            expires_at_ns: 10_000,
            generation: 7,
            fencing_epoch: 11,
        };
        let owner = PointCommandOwner {
            point_id: "point-1".into(),
            command_id: "command-1".into(),
            lease_id: lease.lease_id.clone(),
            principal_id: lease.principal_id.clone(),
            priority: 8,
            command_priority: CommandPriority::Operator,
            generation: 7,
            fencing_epoch: 11,
            operation: "write".into(),
        };
        CommandAuthoritySnapshot {
            generation: 7,
            fencing_epoch: 11,
            lease: Some(lease),
            owner: Some(owner),
        }
    }

    fn validate(authority: &CommandAuthoritySnapshot, now_ns: u64) -> Result<(), &'static str> {
        validate_bacnet_owner_release_snapshot(
            authority,
            "principal-1",
            "station-1",
            "point-1",
            8,
            7,
            11,
            now_ns,
        )
    }

    #[test]
    fn release_requires_live_matching_station_lease_and_owner() {
        assert_eq!(validate(&snapshot(), 9_999), Ok(()));
    }

    #[test]
    fn release_rejects_expired_lease_without_mutating_owner_snapshot() {
        let authority = snapshot();
        assert_eq!(
            validate(&authority, 10_000),
            Err("station_command_authority_release_lease_mismatch")
        );
        assert!(authority.owner.is_some());
    }

    #[test]
    fn release_rejects_scope_principal_station_and_owner_mismatches() {
        let mut authority = snapshot();
        authority.lease.as_mut().unwrap().point_scope.clear();
        assert!(validate(&authority, 1).is_err());
        let mut authority = snapshot();
        authority.lease.as_mut().unwrap().principal_id = "other".into();
        assert!(validate(&authority, 1).is_err());
        let mut authority = snapshot();
        authority.lease.as_mut().unwrap().station_id = "other".into();
        assert!(validate(&authority, 1).is_err());
        let mut authority = snapshot();
        authority.owner.as_mut().unwrap().lease_id = "other".into();
        assert!(validate(&authority, 1).is_err());
        let mut authority = snapshot();
        authority.owner.as_mut().unwrap().fencing_epoch += 1;
        assert!(validate(&authority, 1).is_err());
    }
}

#[cfg(test)]
mod bacnet_owner_readback_priority_tests {
    use super::bacnet_owner_readback_slot_is_null;

    #[test]
    fn owner_release_requires_null_readback_for_exact_owned_priority() {
        let old_slot = serde_json::json!({
            "priority": 8,
            "priority_slot": { "value_type": "null", "value": null }
        });
        assert!(bacnet_owner_readback_slot_is_null(&old_slot, 8));
        assert!(!bacnet_owner_readback_slot_is_null(&old_slot, 10));

        let active_new_slot = serde_json::json!({
            "priority": 10,
            "priority_slot": { "value_type": "real", "value": 27.5 }
        });
        assert!(!bacnet_owner_readback_slot_is_null(&active_new_slot, 10));
    }
}

#[cfg(test)]
mod stop_retry_tests {
    use super::*;

    #[test]
    fn quarantined_stop_retry_skips_only_already_removed_endpoint() {
        let quarantined = crate::host_instance_table::HostInstanceState::Quarantined;
        let active = crate::host_instance_table::HostInstanceState::Active;
        assert!(stop_can_skip_endpoint_fence(&quarantined, false, false));
        assert!(!stop_can_skip_endpoint_fence(&quarantined, true, false));
        assert!(!stop_can_skip_endpoint_fence(&quarantined, false, true));
        assert!(!stop_can_skip_endpoint_fence(&active, false, false));
    }
}

#[cfg(test)]
mod bacnet_cov_host_control_tests {
    use super::*;

    fn request(payload: Value) -> Value {
        serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "cov-host-control-test",
            "operation": "bacnet_cov_subscription",
            "payload": payload
        })
    }

    fn valid_payload() -> Value {
        serde_json::json!({
            "installation_id": "installation-1",
            "project_id": "project-1",
            "station_id": "station-1",
            "driver_instance_id": "bacnet-main",
            "session_token": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "request_id": 17,
            "operation": "subscribe",
            "device_instance": 123,
            "object_type": 0,
            "object_instance": 1,
            "process_identifier": 0,
            "confirmed": true,
            "lifetime_seconds": 300,
            "timeout_ms": 5000
        })
    }

    #[test]
    fn cov_command_is_fenced_by_driver_generation_and_worker_epoch() {
        let command = crate::bacnet_client_cov::CovCommand {
            request_id: 17,
            operation: crate::bacnet_client_cov::CovOperation::Subscribe,
            key: crate::bacnet_client_cov::CovKey {
                driver_instance_id: "bacnet-main".to_owned(),
                device_instance: 123,
                object_type: 0,
                object_instance: 1,
                process_identifier: 0,
                property_identifier: None,
                array_index: None,
            },
            confirmed: true,
            lifetime_seconds: 300,
            cov_increment: None,
            station_generation: 9,
            worker_epoch: 4,
        };
        assert!(bacnet_cov_command_matches_session(
            &command,
            "bacnet-main",
            9,
            4
        ));
        assert!(!bacnet_cov_command_matches_session(
            &command,
            "other-driver",
            9,
            4
        ));
        assert!(!bacnet_cov_command_matches_session(
            &command,
            "bacnet-main",
            10,
            4
        ));
        assert!(!bacnet_cov_command_matches_session(
            &command,
            "bacnet-main",
            9,
            5
        ));
    }

    #[test]
    fn cov_status_correlation_rejects_wrong_or_missing_request_ids() {
        let status = serde_json::json!({"request_id": 17, "state": "acknowledged"});
        assert!(bacnet_cov_status_request_matches(&status, 17));
        assert!(!bacnet_cov_status_request_matches(&status, 18));
        assert!(!bacnet_cov_status_request_matches(
            &serde_json::json!({"state":"acknowledged"}),
            17
        ));
    }

    #[test]
    fn cov_ack_identity_rejects_object_level_vs_property_level_mismatch() {
        let key = crate::bacnet_client_cov::CovKey {
            driver_instance_id: "driver-1".into(),
            device_instance: 123,
            object_type: 0,
            object_instance: 9,
            process_identifier: 1,
            property_identifier: None,
            array_index: None,
        };
        let status_value = serde_json::json!({
            "state": "acknowledged",
            "operation": "subscribe",
            "device_instance": 123,
            "object_type": 0,
            "object_instance": 9,
            "process_identifier": 1,
            "property_subscription": false
        });
        let status = Some(&status_value);
        assert!(bacnet_cov_ack_identity_matches(status, "subscribe", &key));
        assert!(!bacnet_cov_ack_identity_matches(status, "renew", &key));
        let mut property_subscription = status_value.clone();
        property_subscription["property_subscription"] = serde_json::json!(true);
        property_subscription["property_identifier"] = serde_json::json!(85);
        assert!(!bacnet_cov_ack_identity_matches(
            Some(&property_subscription),
            "subscribe",
            &key
        ));
        assert!(!bacnet_cov_ack_identity_matches(None, "subscribe", &key));
    }

    #[test]
    fn parses_object_level_and_property_level_cov_subscriptions() {
        let parsed =
            HostControlRequest::parse(&serde_json::to_vec(&request(valid_payload())).unwrap())
                .unwrap();
        assert!(matches!(
            parsed.operation,
            HostControlOperation::BacnetCovSubscription {
                request_id: 17,
                operation,
                property_id: None,
                array_index: None,
                ..
            } if operation == "subscribe"
        ));

        let mut property = valid_payload();
        property["property_id"] = Value::from(85);
        property["array_index"] = Value::from(u32::MAX);
        let parsed =
            HostControlRequest::parse(&serde_json::to_vec(&request(property)).unwrap()).unwrap();
        assert!(matches!(
            parsed.operation,
            HostControlOperation::BacnetCovSubscription {
                property_id: Some(85),
                array_index: Some(value),
                ..
            } if value == u64::from(u32::MAX)
        ));
    }

    #[test]
    fn parses_and_validates_optional_cov_increment() {
        let mut property = valid_payload();
        property["property_id"] = Value::from(85);
        property["cov_increment"] = Value::from(0.25);
        let parsed =
            HostControlRequest::parse(&serde_json::to_vec(&request(property)).unwrap()).unwrap();
        assert!(matches!(
            parsed.operation,
            HostControlOperation::BacnetCovSubscription {
                cov_increment: Some(value),
                property_id: Some(85),
                ..
            } if (value.value() - 0.25).abs() < f32::EPSILON
        ));

        let mut too_long = valid_payload();
        too_long["timeout_ms"] = Value::from(crate::bacnet_client_cov::REQUEST_TIMEOUT_MS + 1);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(too_long)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut invalid = valid_payload();
        invalid["property_id"] = Value::from(85);
        invalid["cov_increment"] = Value::from(-0.25);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(invalid)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut object_level = valid_payload();
        object_level["cov_increment"] = Value::from(0.25);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(object_level)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut cancellation = valid_payload();
        cancellation["operation"] = Value::from("unsubscribe");
        cancellation["lifetime_seconds"] = Value::from(0);
        cancellation["property_id"] = Value::from(85);
        cancellation["cov_increment"] = Value::from(0.25);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(cancellation)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
    }
    #[test]
    fn accepts_maximum_bacnet_object_instance_but_rejects_reserved_device_instance() {
        let mut maximum_object = valid_payload();
        maximum_object["object_instance"] = Value::from(4_194_303u64);
        assert!(
            HostControlRequest::parse(&serde_json::to_vec(&request(maximum_object)).unwrap())
                .is_ok()
        );

        let mut invalid_device = valid_payload();
        invalid_device["device_instance"] = Value::from(4_194_303u64);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(invalid_device)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut invalid_object = valid_payload();
        invalid_object["object_instance"] = Value::from(4_194_304u64);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(invalid_object)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
    }

    #[test]
    fn parses_cov_subscription_status_request() {
        let value = serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "cov-status-test",
            "operation": "bacnet_cov_subscription_status",
            "payload": {
                "installation_id": "installation-1",
                "project_id": "project-1",
                "station_id": "station-1",
                "driver_instance_id": "bacnet-main",
                "session_token": "a".repeat(64),
                "request_id": 17
            }
        });
        let parsed = HostControlRequest::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(matches!(
            parsed.operation,
            HostControlOperation::BacnetCovSubscriptionStatus { request_id: 17, .. }
        ));
    }

    #[test]
    fn rejects_invalid_cov_request_ids_operations_and_property_shapes() {
        let mut missing_session = valid_payload();
        missing_session
            .as_object_mut()
            .unwrap()
            .remove("session_token");
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(missing_session)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut malformed_session = valid_payload();
        malformed_session["session_token"] = Value::String("not-a-session".into());
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(malformed_session)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut invalid = valid_payload();
        invalid["request_id"] = Value::from(0);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(invalid)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut invalid = valid_payload();
        invalid["operation"] = Value::from("cancel");
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(invalid)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut invalid = valid_payload();
        invalid["array_index"] = Value::from(0);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(invalid)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut invalid = valid_payload();
        invalid["object_type"] = Value::from(64);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(invalid)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );

        let mut invalid = valid_payload();
        invalid["operation"] = Value::from("unsubscribe");
        invalid["lifetime_seconds"] = Value::from(300);
        assert_eq!(
            HostControlRequest::parse(&serde_json::to_vec(&request(invalid)).unwrap()),
            Err(HostControlError::InvalidPayload)
        );
    }
}

#[cfg(test)]
mod bacnet_cov_command_payload_tests {
    use super::*;

    #[test]
    fn configured_increment_is_forwarded_as_bacnet_real_and_default_is_omitted() {
        let key = crate::bacnet_client_cov::CovKey {
            driver_instance_id: "driver-1".to_owned(),
            device_instance: 123,
            object_type: 0,
            object_instance: 9,
            process_identifier: 1,
            property_identifier: Some(85),
            array_index: None,
        };
        let mut registry = crate::bacnet_client_cov::CovRegistry::default();
        let increment = crate::bacnet_client_cov::CovIncrement::new(0.25).unwrap();
        let configured = registry
            .subscribe_with_increment(key.clone(), true, 300, Some(increment), 0, 7, 3)
            .unwrap();
        let payload = bacnet_cov_command_payload(&configured, 5_000);
        assert_eq!(payload["cov_increment"].as_f64(), Some(0.25));
        assert_eq!(payload["property_id"].as_u64(), Some(85));
        assert_eq!(payload["timeout_ms"].as_u64(), Some(5_000));

        let mut default_registry = crate::bacnet_client_cov::CovRegistry::default();
        let default_command = default_registry.subscribe(key, true, 300, 0, 7, 3).unwrap();
        let default_payload = bacnet_cov_command_payload(&default_command, 5_000);
        assert!(default_payload.get("cov_increment").is_none());
    }
}

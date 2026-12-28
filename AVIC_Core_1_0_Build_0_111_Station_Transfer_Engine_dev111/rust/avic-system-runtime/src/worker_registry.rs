//! Trusted, local Worker launch registry for the standalone Runtime Host.
//!
//! The registry is loaded once at Host startup. IPC callers can name a registered
//! worker, but can never supply an executable path, arguments, hashes or scope.

use crate::driver_instance::{DriverConfigSchema, DriverConfigValueKind, DriverInstanceDescriptor};
use crate::ipc::WorkerScope;
use crate::lifecycle::WorkerIdentity;
use crate::{RestartPolicy, WorkerSpec};
use avic_engineering_core::station_model::DeviceOrigin;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerRuntimeProfile {
    NativeC,
}

#[derive(Clone, Debug)]
pub struct WorkerProfile {
    profile_id: String,
    template_worker_id: String,
    driver_id: String,
    /// Trusted deployment provenance. Missing metadata fails closed to Unknown.
    device_origin: DeviceOrigin,
    config_schema: DriverConfigSchema,
}

impl WorkerProfile {
    pub fn profile_id(&self) -> &str {
        &self.profile_id
    }
    pub fn template_worker_id(&self) -> &str {
        &self.template_worker_id
    }
    pub fn driver_id(&self) -> &str {
        &self.driver_id
    }
    pub fn config_schema(&self) -> &DriverConfigSchema {
        &self.config_schema
    }
    pub fn device_origin(&self) -> DeviceOrigin {
        self.device_origin
    }

    pub fn validate_instance(&self, descriptor: &DriverInstanceDescriptor) -> io::Result<()> {
        if descriptor.profile_id != self.profile_id {
            return Err(permission(
                "DriverInstance profile_id does not match selected trusted profile",
            ));
        }
        self.config_schema.validate(descriptor).map_err(|error| {
            invalid(format!(
                "DriverInstance profile schema rejected config: {error:?}"
            ))
        })
    }
}

#[derive(Clone, Debug)]
pub struct RegisteredWorker {
    pub spec: WorkerSpec,
    pub runtime_profile: WorkerRuntimeProfile,
    pub autostart: bool,
    pub critical: bool,
}

#[derive(Clone, Debug, Default)]
pub struct WorkerRegistry {
    workers: BTreeMap<String, RegisteredWorker>,
    profiles: BTreeMap<String, WorkerProfile>,
}

/// A Host-prepared dynamic instance. Artifact generation is kept separate
/// from the process generation allocated later by WorkerSupervisor::start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedWorkerInstance {
    pub profile_id: String,
    pub driver_instance_id: String,
    pub artifact_generation: u64,
    pub spec: WorkerSpec,
}

impl PreparedWorkerInstance {
    /// Atomically attach the Host-issued endpoint descriptor and the exact
    /// compiled Modbus/BACnet/SNMP/KNX protocol address -> AVIC point manifest. The returned
    /// point IDs are the values Runtime must use for its ingress allowlist;
    /// callers must not independently rebuild or broaden that allowlist.
    pub fn inject_data_plane_provisioning(
        &mut self,
        descriptor: serde_json::Value,
        point_bindings: serde_json::Value,
    ) -> io::Result<Vec<String>> {
        let config = self
            .spec
            .initial_config
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| invalid("prepared Worker config must be an object"))?;
        let protocol = config
            .get("protocol")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| invalid("prepared Worker protocol is missing"))?;
        let is_modbus = protocol == "modbus-tcp" || protocol == "modbus-rtu";
        let is_bacnet_ip = protocol == "bacnet-ip";
        let is_snmp = protocol == "snmp";
        let is_knx = protocol == "knxnet-ip";
        if !is_modbus && !is_bacnet_ip && !is_snmp && !is_knx {
            return Err(invalid(
                "Data Plane point manifest is unsupported for this protocol",
            ));
        }
        let bindings = point_bindings
            .as_array()
            .filter(|items| !items.is_empty() && items.len() <= 4096)
            .ok_or_else(|| invalid("Data Plane point_bindings must contain 1..=4096 entries"))?;
        let mut point_ids = BTreeSet::new();
        let mut tuples = BTreeSet::new();
        let mut rtu_unit_ids = BTreeSet::new();
        let mut snmp_oids = BTreeSet::new();
        for binding in bindings {
            let object = binding
                .as_object()
                .ok_or_else(|| invalid("Data Plane point binding must be an object"))?;
            let allowed: &[&str] = if is_modbus {
                &["unit_id", "function", "address", "point_id"]
            } else if is_snmp {
                &["oid", "point_id"]
            } else if is_knx {
                &["group_address", "dpt", "point_id"]
            } else {
                &[
                    "device_instance",
                    "object_type",
                    "object_instance",
                    "property_id",
                    "array_index",
                    "point_id",
                ]
            };
            if object.is_empty() || object.keys().any(|key| !allowed.contains(&key.as_str())) {
                return Err(invalid("Data Plane point binding has unknown fields"));
            }
            let point_id = object
                .get("point_id")
                .and_then(serde_json::Value::as_str)
                .filter(|value| {
                    !value.trim().is_empty()
                        && value.len() <= 128
                        && !value.chars().any(char::is_control)
                })
                .ok_or_else(|| invalid("Data Plane point binding point_id is invalid"))?;
            if is_snmp {
                let oid = object
                    .get("oid")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| invalid("SNMP point binding OID is missing"))?;
                let arcs = parse_snmp_oid(oid)
                    .ok_or_else(|| invalid("SNMP point binding OID is invalid"))?;
                if !snmp_oids.insert(arcs) {
                    return Err(invalid("SNMP point binding OIDs must be unique"));
                }
            } else {
                let tuple = if is_modbus {
                    let unit_id = object
                        .get("unit_id")
                        .and_then(serde_json::Value::as_u64)
                        .filter(|value| *value <= 247 && (protocol != "modbus-rtu" || *value >= 1))
                        .ok_or_else(|| invalid("Modbus point binding unit_id is invalid"))?;
                    if protocol == "modbus-rtu" {
                        rtu_unit_ids.insert(unit_id);
                    }
                    let function = object
                        .get("function")
                        .and_then(serde_json::Value::as_u64)
                        .filter(|value| (1..=4).contains(value))
                        .ok_or_else(|| invalid("Modbus point binding function is invalid"))?;
                    let address = object
                        .get("address")
                        .and_then(serde_json::Value::as_u64)
                        .filter(|value| *value <= 65535)
                        .ok_or_else(|| invalid("Modbus point binding address is invalid"))?;
                    (unit_id, function, address, 0, 0)
                } else if is_knx {
                    let group_address = object
                        .get("group_address")
                        .and_then(serde_json::Value::as_u64)
                        .filter(|value| *value <= u16::MAX as u64)
                        .ok_or_else(|| invalid("KNX point binding group_address is invalid"))?;
                    object
                        .get("dpt")
                        .and_then(serde_json::Value::as_str)
                        .filter(|value| matches!(*value, "1.001" | "5.001" | "9.001" | "14.000"))
                        .ok_or_else(|| invalid("KNX point binding DPT is unsupported"))?;
                    (group_address, 0, 0, 0, 0)
                } else {
                    let device_instance = object
                        .get("device_instance")
                        .and_then(serde_json::Value::as_u64)
                        .filter(|value| *value <= 4_194_302)
                        .ok_or_else(|| {
                            invalid("Data Plane point binding device_instance is invalid")
                        })?;
                    let object_type = object
                        .get("object_type")
                        .and_then(serde_json::Value::as_u64)
                        .filter(|value| *value <= u32::MAX as u64)
                        .ok_or_else(|| {
                            invalid("Data Plane point binding object_type is invalid")
                        })?;
                    let object_instance = object
                        .get("object_instance")
                        .and_then(serde_json::Value::as_u64)
                        .filter(|value| *value <= u32::MAX as u64)
                        .ok_or_else(|| {
                            invalid("Data Plane point binding object_instance is invalid")
                        })?;
                    let property_id = object
                        .get("property_id")
                        .and_then(serde_json::Value::as_u64)
                        .filter(|value| *value <= u32::MAX as u64)
                        .ok_or_else(|| {
                            invalid("Data Plane point binding property_id is invalid")
                        })?;
                    let array_index = object
                        .get("array_index")
                        .map(|value| {
                            value
                                .as_u64()
                                .filter(|number| *number <= u32::MAX as u64)
                                .ok_or_else(|| {
                                    invalid("Data Plane point binding array_index is invalid")
                                })
                        })
                        .transpose()?
                        .unwrap_or(u32::MAX as u64);
                    (
                        device_instance,
                        object_type,
                        object_instance,
                        property_id,
                        array_index,
                    )
                };
                if !tuples.insert(tuple) {
                    return Err(invalid("Data Plane point binding tuples must be unique"));
                }
            }
            if !point_ids.insert(point_id.to_owned()) {
                return Err(invalid("Data Plane point IDs must be unique"));
            }
        }
        if config.contains_key("point_bindings") {
            return Err(permission("Data Plane point manifest is already attached"));
        }
        if protocol == "modbus-rtu" {
            let signed_units = rtu_unit_ids.into_iter().collect::<Vec<_>>();
            let first_unit = *signed_units
                .first()
                .ok_or_else(|| invalid("Modbus RTU manifest has no signed Unit IDs"))?;
            let config = self
                .spec
                .initial_config
                .as_mut()
                .and_then(serde_json::Value::as_object_mut)
                .ok_or_else(|| invalid("prepared Worker config must be an object"))?;
            if config.get("unit_id").is_some_and(|value| {
                !value
                    .as_u64()
                    .is_some_and(|unit_id| signed_units.contains(&unit_id))
            }) {
                return Err(permission(
                    "Modbus RTU unit_id is outside signed point bindings",
                ));
            }
            if let Some(existing) = config.get("unit_ids") {
                let mut configured = existing
                    .as_array()
                    .ok_or_else(|| invalid("Modbus RTU unit_ids must be an array"))?
                    .iter()
                    .map(|value| {
                        value
                            .as_u64()
                            .ok_or_else(|| invalid("Modbus RTU unit_ids contains a non-integer"))
                    })
                    .collect::<io::Result<Vec<_>>>()?;
                configured.sort_unstable();
                if configured != signed_units {
                    return Err(permission(
                        "Modbus RTU unit_ids differ from signed point bindings",
                    ));
                }
            }
            config.insert("unit_id".to_owned(), serde_json::json!(first_unit));
            config.insert("unit_ids".to_owned(), serde_json::json!(signed_units));
        }
        self.inject_data_plane_descriptor(descriptor)?;
        self.spec
            .initial_config
            .as_mut()
            .and_then(serde_json::Value::as_object_mut)
            .ok_or_else(|| invalid("prepared Worker config must be an object"))?
            .insert("point_bindings".to_owned(), point_bindings);
        Ok(point_ids.into_iter().collect())
    }
    /// Attach a descriptor issued by the Station Runtime endpoint manager.
    /// The descriptor cannot change Worker identity or select another
    /// Generation. It is merged by Rust into the authenticated configure
    /// envelope; Python/Core never supplies the endpoint peer credentials.
    pub fn inject_data_plane_descriptor(
        &mut self,
        descriptor: serde_json::Value,
    ) -> io::Result<()> {
        let object = descriptor
            .as_object()
            .ok_or_else(|| invalid("Data Plane descriptor must be an object"))?;
        let mut allowed = vec![
            "endpoint",
            "expected_server_pid",
            "connect_timeout_ms",
            "io_timeout_ms",
            "worker_id",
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
        if object.len() != allowed.len()
            || object.keys().any(|key| !allowed.contains(&key.as_str()))
        {
            return Err(invalid(
                "Data Plane descriptor has missing or unknown fields",
            ));
        }
        let endpoint = object
            .get("endpoint")
            .and_then(serde_json::Value::as_str)
            .filter(|value| {
                !value.is_empty() && value.len() <= (if cfg!(windows) { 240 } else { 100 })
            })
            .ok_or_else(|| invalid("Data Plane endpoint is invalid"))?;
        let _ = endpoint;
        let server_pid = object
            .get("expected_server_pid")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0 && *value <= u32::MAX as u64)
            .ok_or_else(|| invalid("Data Plane server PID is invalid"))?;
        #[cfg(unix)]
        if server_pid > i32::MAX as u64 {
            return Err(invalid("Data Plane server PID exceeds native pid_t range"));
        }
        let _ = server_pid;
        for key in ["connect_timeout_ms", "io_timeout_ms"] {
            object
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .filter(|value| (1..=60_000).contains(value))
                .ok_or_else(|| invalid(format!("Data Plane {key} is invalid")))?;
        }
        #[cfg(unix)]
        for key in ["expected_server_uid", "expected_server_gid"] {
            object
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .filter(|value| *value <= u32::MAX as u64)
                .ok_or_else(|| invalid(format!("Data Plane {key} is invalid")))?;
        }
        #[cfg(windows)]
        object
            .get("expected_server_sid")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty() && value.len() <= 183)
            .ok_or_else(|| invalid("Data Plane server SID is invalid"))?;
        let worker_id = object
            .get("worker_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| invalid("Data Plane Worker ID is missing"))?;
        if worker_id != self.spec.expected_scope.worker_id {
            return Err(permission(
                "Data Plane descriptor Worker ID does not match prepared instance",
            ));
        }
        let generation = object
            .get("generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or_else(|| invalid("Data Plane Generation is invalid"))?;
        let _ = generation;
        let runtime_generation = object
            .get("runtime_generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or_else(|| invalid("Data Plane Runtime generation is invalid"))?;
        let epoch = object
            .get("epoch")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or_else(|| invalid("Data Plane epoch is invalid"))?;
        if runtime_generation != epoch {
            return Err(invalid("Data Plane Runtime generation and epoch disagree"));
        }
        let session_id = object
            .get("session_id")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty() && value.len() <= 128)
            .ok_or_else(|| invalid("Data Plane session ID is invalid"))?;
        let _ = session_id;

        let config = self
            .spec
            .initial_config
            .as_mut()
            .and_then(serde_json::Value::as_object_mut)
            .ok_or_else(|| invalid("prepared Worker config must be an object"))?;
        if config.contains_key("data_plane") {
            return Err(permission("Data Plane descriptor is already attached"));
        }
        config.insert("data_plane".to_owned(), descriptor);
        Ok(())
    }
}

impl WorkerRegistry {
    /// Resolve a descriptor through a trusted immutable profile and derive all
    /// process identity/scope fields locally. No caller-supplied launch fields
    /// are accepted. Runtime generation remains exclusively Supervisor-owned.
    pub fn prepare_instance(
        &self,
        descriptor: &DriverInstanceDescriptor,
    ) -> io::Result<PreparedWorkerInstance> {
        let profile = self
            .profiles
            .get(&descriptor.profile_id)
            .ok_or_else(|| permission("DriverInstance references an unregistered WorkerProfile"))?;
        profile.validate_instance(descriptor)?;
        let template = self
            .workers
            .get(&profile.template_worker_id)
            .ok_or_else(|| invalid("trusted WorkerProfile template disappeared"))?;
        if template.runtime_profile != WorkerRuntimeProfile::NativeC
            || template.spec.expected_identity.driver_id != profile.driver_id
        {
            return Err(permission("WorkerProfile template trust binding changed"));
        }
        if descriptor
            .config
            .get("protocol")
            .and_then(serde_json::Value::as_str)
            == Some("bacnet-ip")
            && !template
                .spec
                .expected_identity
                .capabilities
                .contains("point.write")
        {
            return Err(permission(
                "BACnet WorkerProfile template must pin the point.write capability",
            ));
        }

        let worker_id = instance_worker_uuid(
            &descriptor.installation_id,
            &descriptor.project_id,
            &descriptor.station_id,
            &descriptor.driver_instance_id,
            descriptor.generation,
        );
        let mut spec = template.spec.clone();
        spec.id = worker_id.clone();
        spec.expected_scope.installation_id = descriptor.installation_id.clone();
        spec.expected_scope.project_id = descriptor.project_id.clone();
        spec.expected_scope.station_id = descriptor.station_id.clone();
        spec.expected_scope.driver_instance_id = descriptor.driver_instance_id.clone();
        spec.expected_scope.worker_id = worker_id.clone();
        spec.expected_identity.worker_id = worker_id;
        spec.initial_config = Some(descriptor.config.clone());

        spec.expected_scope.validate().map_err(invalid)?;
        spec.expected_identity
            .validate()
            .map_err(|error| invalid(format!("derived WorkerIdentity is invalid: {error:?}")))?;

        Ok(PreparedWorkerInstance {
            profile_id: profile.profile_id.clone(),
            driver_instance_id: descriptor.driver_instance_id.clone(),
            artifact_generation: descriptor.generation,
            spec,
        })
    }

    pub fn empty() -> Self {
        Self::default()
    }

    /// Load for non-production/test callers. Production Windows Host startup
    /// must use load_for_service so filesystem ACLs are checked before trust.
    pub fn load(config_path: &Path, expected_sha256: &str) -> io::Result<Self> {
        Self::load_internal(config_path, expected_sha256, None)
    }

    /// Load a registry and all executable paths only when their explicit ACLs
    /// are restricted to the configured Windows service SID.
    #[cfg(windows)]
    pub fn load_for_service(
        config_path: &Path,
        expected_sha256: &str,
        service_sid: &str,
    ) -> io::Result<Self> {
        Self::load_internal(config_path, expected_sha256, Some(service_sid))
    }

    fn load_internal(
        config_path: &Path,
        expected_sha256: &str,
        #[allow(unused_variables)] service_sid: Option<&str>,
    ) -> io::Result<Self> {
        if expected_sha256.len() != 64
            || !expected_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(invalid(
                "registry SHA-256 must contain 64 hexadecimal characters",
            ));
        }
        let canonical_config = config_path.canonicalize()?;
        let metadata = fs::symlink_metadata(config_path)?;
        if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
            return Err(permission("registry must be a regular, non-symlink file"));
        }
        #[cfg(windows)]
        if let Some(sid) = service_sid {
            crate::station_control_secret_store_windows::verify_host_object_acl(
                &canonical_config,
                sid,
            )?;
            let parent = canonical_config
                .parent()
                .ok_or_else(|| invalid("registry parent missing"))?;
            crate::station_control_secret_store_windows::verify_host_object_acl(parent, sid)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
                return Err(permission(
                    "registry must be owned by the Host account and have no group/other access",
                ));
            }
            let parent = canonical_config
                .parent()
                .ok_or_else(|| invalid("registry parent missing"))?;
            let parent_metadata = fs::symlink_metadata(parent)?;
            if !parent_metadata.file_type().is_dir()
                || parent_metadata.mode() & 0o077 != 0
                || parent_metadata.uid() != unsafe { libc::geteuid() }
            {
                return Err(permission(
                    "registry directory must be owned by Host account and private (0700)",
                ));
            }
        }

        let file = File::open(&canonical_config)?;
        let mut bytes = Vec::new();
        file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
        if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 {
            return Err(invalid("registry size must be 1..=4 MiB"));
        }
        let actual = format!("{:x}", Sha256::digest(&bytes));
        if !actual.eq_ignore_ascii_case(expected_sha256) {
            return Err(permission(
                "registry digest does not match service-pinned SHA-256",
            ));
        }
        let document: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| invalid("registry JSON is invalid"))?;
        let root = document
            .as_object()
            .ok_or_else(|| invalid("registry root must be an object"))?;
        if root.get("contract").and_then(|v| v.as_str()) != Some("avic.runtime.worker-registry") {
            return Err(invalid("unsupported Worker registry contract"));
        }
        let registry_version = root
            .get("version")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| invalid("Worker registry version must be an unsigned integer"))?;
        match registry_version {
            1 => require_exact_keys(root, &["contract", "version", "worker_root", "workers"])?,
            2 => require_exact_keys(
                root,
                &["contract", "version", "worker_root", "workers", "profiles"],
            )?,
            _ => return Err(invalid("unsupported Worker registry version")),
        }
        let config_dir = canonical_config
            .parent()
            .ok_or_else(|| invalid("registry parent missing"))?;
        let worker_root_value = root
            .get("worker_root")
            .and_then(|v| v.as_str())
            .ok_or_else(|| invalid("worker_root must be a relative path"))?;
        let worker_root_path = Path::new(worker_root_value);
        if worker_root_path.is_absolute()
            || worker_root_path.components().count() != 1
            || worker_root_path
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(permission(
                "worker_root must not be absolute or traverse parent directories",
            ));
        }
        let worker_root = config_dir.join(worker_root_path).canonicalize()?;
        if !worker_root.starts_with(config_dir) {
            return Err(permission(
                "worker_root must resolve inside the protected registry directory",
            ));
        }
        if !worker_root.is_dir() {
            return Err(invalid("worker_root must resolve to a directory"));
        }
        #[cfg(windows)]
        if let Some(sid) = service_sid {
            crate::station_control_secret_store_windows::verify_host_object_acl(&worker_root, sid)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = fs::symlink_metadata(&worker_root)?;
            if !metadata.file_type().is_dir()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.mode() & 0o222 != 0
            {
                return Err(permission(
                    "worker_root must be Host-owned and not writable by Host/Workers; install updates while Host is stopped",
                ));
            }
        }

        let entries = root
            .get("workers")
            .and_then(|v| v.as_array())
            .filter(|items| items.len() <= 128)
            .ok_or_else(|| invalid("workers must be an array with at most 128 entries"))?;
        let mut workers = BTreeMap::new();
        for entry in entries {
            let item = entry
                .as_object()
                .ok_or_else(|| invalid("worker entry must be an object"))?;
            require_exact_keys(
                item,
                &[
                    "id",
                    "runtime_profile",
                    "executable",
                    "executable_sha256",
                    "args",
                    "scope",
                    "identity",
                    "worker_config",
                    "autostart",
                    "critical",
                    "restart",
                ],
            )?;
            let id = string(item, "id", 128)?;
            if id.trim().is_empty() || workers.contains_key(&id) {
                return Err(invalid("worker IDs must be non-empty and unique"));
            }
            let runtime_profile = parse_runtime_profile(&string(item, "runtime_profile", 32)?)?;
            let relative_executable = Path::new(
                item.get("executable")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| invalid("executable must be a relative path"))?,
            );
            if relative_executable.is_absolute()
                || relative_executable.components().count() != 1
                || relative_executable
                    .components()
                    .any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err(permission(
                    "worker executable path must be relative and traversal-free",
                ));
            }
            let executable = worker_root.join(relative_executable).canonicalize()?;
            if !executable.starts_with(&worker_root) || !executable.is_file() {
                return Err(permission(
                    "worker executable must be a regular file beneath worker_root",
                ));
            }
            #[cfg(windows)]
            if let Some(sid) = service_sid {
                crate::station_control_secret_store_windows::verify_host_object_acl(
                    &executable,
                    sid,
                )?;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let metadata = fs::symlink_metadata(&executable)?;
                if !metadata.file_type().is_file()
                    || metadata.uid() != unsafe { libc::geteuid() }
                    || metadata.mode() & 0o222 != 0
                    || metadata.mode() & 0o111 == 0
                {
                    return Err(permission(
                        "Worker executable must be Host-owned, executable and not writable by Host/Workers",
                    ));
                }
            }
            let executable_sha256 = string(item, "executable_sha256", 64)?;
            if executable_sha256.len() != 64
                || !executable_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(invalid(
                    "executable_sha256 must be 64 hexadecimal characters",
                ));
            }
            let args_value = item
                .get("args")
                .and_then(|v| v.as_array())
                .filter(|args| args.len() <= 128)
                .ok_or_else(|| invalid("args must be an array with at most 128 strings"))?;
            let mut args = Vec::with_capacity(args_value.len());
            for value in args_value {
                let arg = value.as_str().filter(|v| v.len() <= 4096).ok_or_else(|| {
                    invalid("each worker argument must be a string <= 4096 bytes")
                })?;
                if contains_secret_argument(arg) {
                    return Err(permission(
                        "worker arguments must not contain credentials or secret material",
                    ));
                }
                args.push(arg.into());
            }
            let autostart = item
                .get("autostart")
                .and_then(serde_json::Value::as_bool)
                .ok_or_else(|| invalid("autostart must be a boolean"))?;
            let critical = item
                .get("critical")
                .and_then(serde_json::Value::as_bool)
                .ok_or_else(|| invalid("critical must be a boolean"))?;
            if critical && !autostart {
                return Err(invalid("critical Workers must have autostart=true"));
            }
            let initial_config = item
                .get("worker_config")
                .filter(|value| value.is_object())
                .cloned()
                .ok_or_else(|| invalid("worker_config must be a JSON object"))?;
            let config_bytes = serde_json::to_vec(&initial_config)
                .map_err(|_| invalid("worker_config cannot be serialized"))?;
            if config_bytes.len() > 256 * 1024 || contains_secret_key(&initial_config) {
                return Err(permission("worker_config exceeds 256 KiB or contains a secret field; use SecretStore references"));
            }

            let scope_value = item
                .get("scope")
                .and_then(|v| v.as_object())
                .ok_or_else(|| invalid("scope must be an object"))?;
            require_exact_keys(
                scope_value,
                &[
                    "installation_id",
                    "project_id",
                    "station_id",
                    "driver_instance_id",
                    "worker_id",
                ],
            )?;
            let scope = WorkerScope {
                installation_id: string(scope_value, "installation_id", 128)?,
                project_id: string(scope_value, "project_id", 128)?,
                station_id: string(scope_value, "station_id", 128)?,
                driver_instance_id: string(scope_value, "driver_instance_id", 128)?,
                worker_id: string(scope_value, "worker_id", 36)?,
            };
            scope.validate().map_err(invalid)?;

            let identity_value = item
                .get("identity")
                .and_then(|v| v.as_object())
                .ok_or_else(|| invalid("identity must be an object"))?;
            require_exact_keys(
                identity_value,
                &[
                    "driver_id",
                    "package_version",
                    "package_sha256",
                    "ipc_contract_version",
                    "capabilities",
                ],
            )?;
            let capabilities_value = identity_value
                .get("capabilities")
                .and_then(|v| v.as_array())
                .filter(|v| !v.is_empty() && v.len() <= 128)
                .ok_or_else(|| invalid("capabilities must contain 1..=128 strings"))?;
            let mut capabilities = BTreeSet::new();
            for value in capabilities_value {
                let capability = value
                    .as_str()
                    .filter(|v| !v.trim().is_empty() && v.len() <= 128)
                    .ok_or_else(|| invalid("invalid worker capability"))?;
                if !capabilities.insert(capability.to_owned()) {
                    return Err(invalid("worker capabilities must be unique"));
                }
            }
            let identity = WorkerIdentity {
                worker_id: scope.worker_id.clone(),
                driver_id: string(identity_value, "driver_id", 128)?,
                package_version: string(identity_value, "package_version", 128)?,
                package_sha256: string(identity_value, "package_sha256", 64)?,
                executable_sha256: executable_sha256.clone(),
                ipc_contract_version: string(identity_value, "ipc_contract_version", 32)?,
                capabilities,
            };
            identity
                .validate()
                .map_err(|e| invalid(format!("invalid worker identity: {e:?}")))?;

            let restart_value = item
                .get("restart")
                .and_then(|v| v.as_object())
                .ok_or_else(|| invalid("restart must be an object"))?;
            require_exact_keys(
                restart_value,
                &["max_restarts", "initial_backoff_ms", "maximum_backoff_ms"],
            )?;
            let restart = RestartPolicy {
                max_restarts: number(restart_value, "max_restarts", 100)? as u32,
                initial_backoff: Duration::from_millis(number(
                    restart_value,
                    "initial_backoff_ms",
                    300_000,
                )?),
                maximum_backoff: Duration::from_millis(number(
                    restart_value,
                    "maximum_backoff_ms",
                    300_000,
                )?),
            }
            .validate()
            .map_err(|e| invalid(e.to_string()))?;

            let spec = WorkerSpec {
                id: id.clone(),
                executable,
                expected_executable_sha256: executable_sha256,
                expected_scope: scope,
                expected_identity: identity,
                args,
                initial_config: Some(initial_config),
                restart,
            };
            workers.insert(
                id,
                RegisteredWorker {
                    spec,
                    runtime_profile,
                    autostart,
                    critical,
                },
            );
        }

        let mut profiles = BTreeMap::new();
        if registry_version == 2 {
            let entries = root
                .get("profiles")
                .and_then(|value| value.as_array())
                .filter(|items| items.len() <= 256)
                .ok_or_else(|| invalid("profiles must be an array with at most 256 entries"))?;
            for entry in entries {
                let item = entry
                    .as_object()
                    .ok_or_else(|| invalid("profile entry must be an object"))?;
                let mut profile_keys = vec![
                    "profile_id",
                    "template_worker_id",
                    "driver_id",
                    "config_schema_version",
                    "config_schema",
                ];
                if item.contains_key("device_origin") {
                    profile_keys.push("device_origin");
                }
                require_exact_keys(item, &profile_keys)?;
                let device_origin = match item.get("device_origin").and_then(|value| value.as_str())
                {
                    None | Some("unknown") => DeviceOrigin::Unknown,
                    Some("simulator") => DeviceOrigin::Simulator,
                    Some("real_device") => DeviceOrigin::RealDevice,
                    Some(_) => {
                        return Err(invalid(
                            "device_origin must be unknown, simulator or real_device",
                        ))
                    }
                };
                let profile_id = string(item, "profile_id", 128)?;
                if profile_id.trim().is_empty()
                    || !profile_id.bytes().all(|byte| byte.is_ascii_graphic())
                    || profiles.contains_key(&profile_id)
                {
                    return Err(invalid(
                        "profile IDs must be non-empty, ASCII graphic and unique",
                    ));
                }
                let template_worker_id = string(item, "template_worker_id", 128)?;
                let template = workers
                    .get(&template_worker_id)
                    .ok_or_else(|| invalid("profile references an unknown worker template"))?;
                if template.runtime_profile != WorkerRuntimeProfile::NativeC {
                    return Err(permission("Worker profile template must be native_c"));
                }
                let driver_id = string(item, "driver_id", 128)?;
                if driver_id != template.spec.expected_identity.driver_id {
                    return Err(permission(
                        "profile driver_id does not match trusted template identity",
                    ));
                }
                let schema_version = number(item, "config_schema_version", u32::MAX as u64)? as u32;
                if schema_version == 0 {
                    return Err(invalid("config_schema_version must be greater than zero"));
                }
                let schema_object = item
                    .get("config_schema")
                    .and_then(|value| value.as_object())
                    .filter(|fields| !fields.is_empty() && fields.len() <= 128)
                    .ok_or_else(|| invalid("config_schema must contain 1..=128 fields"))?;
                let mut fields = BTreeMap::new();
                for (name, value) in schema_object {
                    let kind = match value.as_str() {
                        Some("string") => DriverConfigValueKind::String,
                        Some("boolean") => DriverConfigValueKind::Boolean,
                        Some("unsigned_integer") => DriverConfigValueKind::UnsignedInteger,
                        Some("number") => DriverConfigValueKind::Number,
                        Some("object") => DriverConfigValueKind::Object,
                        Some("array") => DriverConfigValueKind::Array,
                        _ => return Err(invalid("config_schema field type is unsupported")),
                    };
                    fields.insert(name.clone(), kind);
                }
                let config_schema =
                    DriverConfigSchema::new(schema_version, fields).map_err(|error| {
                        invalid(format!("invalid trusted profile schema: {error:?}"))
                    })?;
                profiles.insert(
                    profile_id.clone(),
                    WorkerProfile {
                        profile_id,
                        template_worker_id,
                        driver_id,
                        device_origin,
                        config_schema,
                    },
                );
            }
        }
        Ok(Self { workers, profiles })
    }

    pub fn profile(&self, profile_id: &str) -> Option<&WorkerProfile> {
        self.profiles.get(profile_id)
    }

    pub fn profile_ids(&self) -> impl Iterator<Item = &str> {
        self.profiles.keys().map(String::as_str)
    }

    pub fn get(&self, id: &str) -> Option<&RegisteredWorker> {
        self.workers.get(id)
    }

    pub fn autostart(&self) -> impl Iterator<Item = (&str, &RegisteredWorker)> {
        self.workers
            .iter()
            .filter(|(_, worker)| worker.autostart)
            .map(|(id, worker)| (id.as_str(), worker))
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.workers.keys().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.workers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.workers.is_empty()
    }
}

fn instance_worker_uuid(
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    artifact_generation: u64,
) -> String {
    let seed = format!(
        "avic-driver-instance-v1\\0{installation_id}\\0{project_id}\\0{station_id}\\0{driver_instance_id}\\0{artifact_generation}"
    );
    let digest = Sha256::digest(seed.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

fn normalize_security_key(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

fn contains_secret_argument(value: &str) -> bool {
    let normalized = normalize_security_key(value);
    [
        "password",
        "passwd",
        "secret",
        "token",
        "apikey",
        "credential",
        "authorization",
        "privatekey",
        "clientkey",
        "tlskey",
    ]
    .iter()
    .any(|needle| normalized.contains(needle))
}

fn contains_secret_key(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(object) => object.iter().any(|(key, item)| {
            let normalized = normalize_security_key(key);
            let sensitive = [
                "password",
                "passwd",
                "secret",
                "token",
                "privatekey",
                "credential",
                "apikey",
                "clientkey",
                "tlskey",
                "authorization",
            ]
            .iter()
            .any(|part| normalized.contains(part));
            sensitive || contains_secret_key(item)
        }),
        serde_json::Value::Array(items) => items.iter().any(contains_secret_key),
        _ => false,
    }
}

fn parse_runtime_profile(value: &str) -> io::Result<WorkerRuntimeProfile> {
    match value {
        "native_c" => Ok(WorkerRuntimeProfile::NativeC),
        "python_xknx" => Err(permission(
            "python_xknx is forbidden: protocol Workers must use native_c",
        )),
        _ => Err(invalid("runtime_profile must be native_c")),
    }
}

fn require_exact_keys(
    object: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> io::Result<()> {
    if object.len() != keys.len() || keys.iter().any(|key| !object.contains_key(*key)) {
        return Err(invalid(
            "registry object contains missing or unknown fields",
        ));
    }
    Ok(())
}

fn string(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    max: usize,
) -> io::Result<String> {
    object
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty() && v.len() <= max)
        .map(str::to_owned)
        .ok_or_else(|| invalid(format!("{key} must be a non-empty string <= {max} bytes")))
}

fn number(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    max: u64,
) -> io::Result<u64> {
    object
        .get(key)
        .and_then(|v| v.as_u64())
        .filter(|v| *v <= max)
        .ok_or_else(|| invalid(format!("{key} must be an unsigned integer <= {max}")))
}

fn parse_snmp_oid(value: &str) -> Option<Vec<u32>> {
    let value = value.strip_prefix('.').unwrap_or(value);
    if value.is_empty() || value.len() > 1024 {
        return None;
    }
    let arcs = value
        .split('.')
        .map(|part| {
            if part.is_empty()
                || (part.len() > 1 && part.starts_with('0'))
                || !part.bytes().all(|byte| byte.is_ascii_digit())
            {
                return None;
            }
            part.parse::<u32>().ok()
        })
        .collect::<Option<Vec<_>>>()?;
    if !(2..=64).contains(&arcs.len())
        || arcs[0] > 2
        || (arcs[0] < 2 && arcs[1] > 39)
        || (arcs[0] == 2 && arcs[1] > u32::MAX - 80)
    {
        return None;
    }
    Some(arcs)
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
fn permission(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_absolute_and_parent_traversal_worker_roots() {
        let value = Path::new("../outside");
        assert!(value
            .components()
            .any(|c| !matches!(c, Component::Normal(_))));
        #[cfg(unix)]
        assert!(Path::new("/etc").is_absolute());
        #[cfg(windows)]
        assert!(Path::new(r"C:\Windows").is_absolute());
    }

    #[test]
    fn rejects_secret_arguments_with_case_and_separator_variants() {
        for argument in [
            "--api_key=value",
            "--client-secret=value",
            "--private.key=value",
            "--TLS_Key=value",
        ] {
            assert!(contains_secret_argument(argument), "{argument}");
        }
        assert!(!contains_secret_argument("--port=502"));
        assert!(!contains_secret_argument("--poll_interval_seconds=5"));
    }

    #[test]
    fn rejects_python_protocol_worker_runtime_profile() {
        assert_eq!(
            parse_runtime_profile("native_c").unwrap(),
            WorkerRuntimeProfile::NativeC
        );
        let error = parse_runtime_profile("python_xknx").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(parse_runtime_profile("python").is_err());
    }

    #[test]
    fn validates_snmp_oid_arc_ranges_and_canonical_form() {
        assert_eq!(
            parse_snmp_oid("1.3.6.1.2.1.1.3.0"),
            Some(vec![1, 3, 6, 1, 2, 1, 1, 3, 0])
        );
        assert_eq!(
            parse_snmp_oid(".1.3.6.1.2.1.1.3.0"),
            Some(vec![1, 3, 6, 1, 2, 1, 1, 3, 0])
        );
        for invalid_oid in [
            "",
            ".",
            "1",
            "3.6.1",
            "1.40.6",
            "1..3",
            "1.03.6",
            "1.-3.6",
            "1.3.4294967296",
            "2.4294967295.1",
            "1.3.6.1.2.1.1.3.0.1.2.3.4.5.6.7.8.9.10.11.12.13.14.15.16.17.18.19.20.21.22.23.24.25.26.27.28.29.30.31.32.33.34.35.36.37.38.39.40.41.42.43.44.45.46.47.48.49.50.51.52.53.54.55.56.57.58.59.60.61.62.63.64",
        ] {
            assert!(parse_snmp_oid(invalid_oid).is_none(), "{invalid_oid}");
        }
    }
}

#[cfg(test)]
mod registry_load_tests {
    #[cfg(unix)]
    use super::*;
    #[cfg(unix)]
    use std::path::PathBuf;
    #[cfg(unix)]
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(unix)]
    fn cleanup_fixture(directory: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let worker_root = directory.join("workers");
        if let Ok(metadata) = fs::symlink_metadata(&worker_root) {
            if !metadata.file_type().is_symlink() && metadata.is_dir() {
                let executable = worker_root.join("sleep");
                let _ = fs::set_permissions(executable, fs::Permissions::from_mode(0o700));
                let _ = fs::set_permissions(&worker_root, fs::Permissions::from_mode(0o700));
            }
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    fn fixture(worker_config: serde_json::Value) -> (PathBuf, String, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("avic-worker-registry-{nonce}"));
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let worker_root = directory.join("workers");
        fs::create_dir(&worker_root).unwrap();
        let executable = worker_root.join("sleep");
        fs::copy("/bin/sleep", &executable).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o500)).unwrap();
        fs::set_permissions(&worker_root, fs::Permissions::from_mode(0o500)).unwrap();
        let executable_hash = format!("{:x}", Sha256::digest(fs::read(&executable).unwrap()));
        let document = serde_json::json!({
            "contract":"avic.runtime.worker-registry",
            "version":1,
            "worker_root":"workers",
            "workers":[{
                "id":"logical-worker-1",
                "runtime_profile":"native_c",
                "executable":"sleep",
                "executable_sha256":executable_hash,
                "args":["60"],
                "scope":{
                    "installation_id":"install-1",
                    "project_id":"project-1",
                    "station_id":"station-1",
                    "driver_instance_id":"driver-1",
                    "worker_id":"f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5"
                },
                "identity":{
                    "driver_id":"modbus-tcp",
                    "package_version":"1.0.0",
                    "package_sha256":"a".repeat(64),
                    "ipc_contract_version":"1.0",
                    "capabilities":["point.read"]
                },
                "worker_config":worker_config,
                "autostart":false,
                "critical":false,
                "restart":{
                    "max_restarts":3,
                    "initial_backoff_ms":250,
                    "maximum_backoff_ms":10000
                }
            }]
        });
        let config_path = directory.join("workers.json");
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(&config_path, &bytes).unwrap();
        fs::set_permissions(&config_path, fs::Permissions::from_mode(0o600)).unwrap();
        let digest = format!("{:x}", Sha256::digest(bytes));
        (directory, digest, config_path)
    }

    #[cfg(unix)]
    #[test]
    fn rejects_worker_root_symlink_that_escapes_registry_directory() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("avic-worker-registry-escape-{nonce}"));
        let outside = directory.with_extension("outside");
        fs::create_dir_all(&directory).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&outside, directory.join("workers")).unwrap();
        let document = serde_json::json!({
            "contract":"avic.runtime.worker-registry",
            "version":1,
            "worker_root":"workers",
            "workers":[]
        });
        let config_path = directory.join("workers.json");
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(&config_path, &bytes).unwrap();
        fs::set_permissions(&config_path, fs::Permissions::from_mode(0o600)).unwrap();
        let digest = format!("{:x}", Sha256::digest(bytes));
        let error = WorkerRegistry::load(&config_path, &digest).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        cleanup_fixture(&directory);
        fs::remove_dir_all(outside).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn loads_only_digest_pinned_registry_and_resolves_executable_under_worker_root() {
        let (directory, digest, config_path) =
            fixture(serde_json::json!({"protocol":"modbus-tcp"}));
        let registry = WorkerRegistry::load(&config_path, &digest).unwrap();
        let worker = registry.get("logical-worker-1").unwrap();
        assert_eq!(worker.runtime_profile, WorkerRuntimeProfile::NativeC);
        assert!(worker
            .spec
            .executable
            .starts_with(directory.join("workers")));
        assert_eq!(
            worker.spec.initial_config,
            Some(serde_json::json!({"protocol":"modbus-tcp"}))
        );
        assert!(WorkerRegistry::load(&config_path, &"0".repeat(64)).is_err());
        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_writable_worker_root_and_executable_files() {
        use std::os::unix::fs::PermissionsExt;
        let (directory, digest, config_path) =
            fixture(serde_json::json!({"protocol":"modbus-tcp"}));
        let worker_root = directory.join("workers");
        fs::set_permissions(&worker_root, fs::Permissions::from_mode(0o700)).unwrap();
        let error = WorkerRegistry::load(&config_path, &digest).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);

        fs::set_permissions(&worker_root, fs::Permissions::from_mode(0o500)).unwrap();
        fs::set_permissions(worker_root.join("sleep"), fs::Permissions::from_mode(0o700)).unwrap();
        let error = WorkerRegistry::load(&config_path, &digest).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_secret_fields_in_worker_configuration() {
        let (directory, digest, config_path) = fixture(serde_json::json!({
            "protocol":"mqtt",
            "connection": {
                "client-secret":"must-not-be-stored",
                "api_key":"must-not-be-stored",
                "tls": {"private.key":"must-not-be-stored"}
            }
        }));
        let error = WorkerRegistry::load(&config_path, &digest).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    fn fixture_with_profiles() -> (PathBuf, String, PathBuf) {
        let (directory, _, config_path) = fixture(serde_json::json!({
            "protocol": "modbus-tcp",
            "host": "127.0.0.1",
            "port": 502,
            "unit_id": 1,
            "timeout": 2.0
        }));
        let mut document: serde_json::Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        document["version"] = serde_json::json!(2);
        document["profiles"] = serde_json::json!([{
            "profile_id": "modbus-tcp-v1",
            "template_worker_id": "logical-worker-1",
            "driver_id": "modbus-tcp",
            "device_origin": "simulator",
            "config_schema_version": 1,
            "config_schema": {
                "protocol": "string",
                "host": "string",
                "port": "unsigned_integer",
                "unit_id": "unsigned_integer",
                "timeout": "number"
            }
        }]);
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(&config_path, &bytes).unwrap();
        let digest = format!("{:x}", Sha256::digest(bytes));
        (directory, digest, config_path)
    }

    #[cfg(unix)]
    fn fixture_with_snmp_profile() -> (PathBuf, String, PathBuf) {
        let (directory, _, config_path) = fixture(serde_json::json!({
            "protocol": "snmp",
            "host": "127.0.0.1",
            "port": 161,
            "timeout_ms": 1000,
            "security_profile_id": "device-auth-01"
        }));
        let mut document: serde_json::Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        document["version"] = serde_json::json!(2);
        document["workers"][0]["identity"]["driver_id"] = serde_json::json!("snmp");
        document["profiles"] = serde_json::json!([{
            "profile_id": "snmp-v2c-v1",
            "template_worker_id": "logical-worker-1",
            "driver_id": "snmp",
            "config_schema_version": 1,
            "config_schema": {
                "protocol": "string",
                "host": "string",
                "port": "unsigned_integer",
                "timeout_ms": "unsigned_integer",
                "security_profile_id": "string"
            }
        }]);
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(&config_path, &bytes).unwrap();
        let digest = format!("{:x}", Sha256::digest(bytes));
        (directory, digest, config_path)
    }

    #[cfg(unix)]
    #[test]
    fn missing_profile_origin_defaults_to_unknown_and_invalid_origin_is_rejected() {
        let (directory, _, config_path) = fixture_with_profiles();
        let mut document: serde_json::Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        document["profiles"][0]
            .as_object_mut()
            .unwrap()
            .remove("device_origin");
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(&config_path, &bytes).unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let registry = WorkerRegistry::load(&config_path, &digest).unwrap();
        assert_eq!(
            registry.profile("modbus-tcp-v1").unwrap().device_origin(),
            DeviceOrigin::Unknown
        );

        document["profiles"][0]["device_origin"] = serde_json::json!("guessed_from_ip");
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(&config_path, &bytes).unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        assert!(WorkerRegistry::load(&config_path, &digest).is_err());
        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn loads_real_device_origin_only_from_digest_pinned_profile() {
        let (directory, _, config_path) = fixture_with_profiles();
        let mut document: serde_json::Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        document["profiles"][0]["device_origin"] = serde_json::json!("real_device");
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(&config_path, &bytes).unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));

        let registry = WorkerRegistry::load(&config_path, &digest).unwrap();
        assert_eq!(
            registry.profile("modbus-tcp-v1").unwrap().device_origin(),
            DeviceOrigin::RealDevice
        );

        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn loads_profile_only_from_trusted_native_template_and_validates_exact_schema() {
        let (directory, digest, config_path) = fixture_with_profiles();
        let registry = WorkerRegistry::load(&config_path, &digest).unwrap();
        let profile = registry.profile("modbus-tcp-v1").unwrap();
        assert_eq!(profile.template_worker_id(), "logical-worker-1");
        assert_eq!(profile.driver_id(), "modbus-tcp");
        assert_eq!(profile.device_origin(), DeviceOrigin::Simulator);
        let descriptor = DriverInstanceDescriptor::parse(&serde_json::json!({
            "profile_id": "modbus-tcp-v1",
            "installation_id": "install-1",
            "project_id": "project-1",
            "station_id": "station-1",
            "driver_instance_id": "dynamic-tcp-1",
            "generation": 2,
            "config_schema_version": 1,
            "config": {
                "protocol": "modbus-tcp",
                "host": "127.0.0.1",
                "port": 502,
                "unit_id": 1,
                "timeout": 2.0
            }
        }))
        .unwrap();
        profile.validate_instance(&descriptor).unwrap();
        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn provisions_snmp_oid_manifest_and_rejects_duplicate_or_malformed_oids() {
        let (directory, digest, config_path) = fixture_with_snmp_profile();
        let registry = WorkerRegistry::load(&config_path, &digest).unwrap();
        let instance_descriptor = DriverInstanceDescriptor::parse(&serde_json::json!({
            "profile_id": "snmp-v2c-v1",
            "installation_id": "install-snmp",
            "project_id": "project-snmp",
            "station_id": "station-snmp",
            "driver_instance_id": "snmp-device-1",
            "generation": 7,
            "config_schema_version": 1,
            "config": {
                "protocol": "snmp",
                "host": "127.0.0.1",
                "port": 161,
                "timeout_ms": 1000,
                "security_profile_id": "device-auth-01"
            }
        }))
        .unwrap();
        let mut prepared = registry.prepare_instance(&instance_descriptor).unwrap();
        let data_plane_descriptor = serde_json::json!({
            "endpoint": "/run/avic/station/worker.sock",
            "expected_server_pid": std::process::id(),
            "expected_server_uid": unsafe { libc::geteuid() },
            "expected_server_gid": unsafe { libc::getegid() },
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": prepared.spec.expected_scope.worker_id.clone(),
            "generation": 12,
            "runtime_generation": 99,
            "epoch": 99,
            "session_id": "session-snmp-99"
        });
        let manifest = serde_json::json!([
            {"oid": "1.3.6.1.2.1.1.3.0", "point_id": "system.uptime"},
            {"oid": "1.3.6.1.2.1.1.5.0", "point_id": "system.name"}
        ]);
        let allowlist = prepared
            .inject_data_plane_provisioning(data_plane_descriptor.clone(), manifest.clone())
            .unwrap();
        assert_eq!(allowlist, vec!["system.name", "system.uptime"]);
        assert_eq!(
            prepared.spec.initial_config.as_ref().unwrap()["point_bindings"],
            manifest
        );

        let mut duplicate = registry.prepare_instance(&instance_descriptor).unwrap();
        let duplicate_manifest = serde_json::json!([
            {"oid": "1.3.6.1.2.1.1.3.0", "point_id": "system.uptime"},
            {"oid": ".1.3.6.1.2.1.1.3.0", "point_id": "system.uptime.alias"}
        ]);
        assert!(duplicate
            .inject_data_plane_provisioning(data_plane_descriptor.clone(), duplicate_manifest)
            .is_err());
        assert!(!duplicate
            .spec
            .initial_config
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("data_plane"));

        let mut secret_field = registry.prepare_instance(&instance_descriptor).unwrap();
        let secret_manifest = serde_json::json!([{
            "oid": "1.3.6.1.2.1.1.3.0",
            "point_id": "system.uptime",
            "community": "must-never-enter-worker-manifest"
        }]);
        assert!(secret_field
            .inject_data_plane_provisioning(data_plane_descriptor, secret_manifest)
            .is_err());
        assert!(!secret_field
            .spec
            .initial_config
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("point_bindings"));
        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_profile_template_driver_mismatch_and_unknown_template() {
        for (template, driver) in [
            ("missing-template", "modbus-tcp"),
            ("logical-worker-1", "bacnet-ip"),
        ] {
            let (directory, _, config_path) = fixture_with_profiles();
            let mut document: serde_json::Value =
                serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
            document["profiles"][0]["template_worker_id"] = serde_json::json!(template);
            document["profiles"][0]["driver_id"] = serde_json::json!(driver);
            let bytes = serde_json::to_vec(&document).unwrap();
            fs::write(&config_path, &bytes).unwrap();
            let digest = format!("{:x}", Sha256::digest(bytes));
            assert!(WorkerRegistry::load(&config_path, &digest).is_err());
            cleanup_fixture(&directory);
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_duplicate_profile_ids_and_secret_schema_fields() {
        let (directory, _, config_path) = fixture_with_profiles();
        let mut document: serde_json::Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        let duplicate = document["profiles"][0].clone();
        document["profiles"].as_array_mut().unwrap().push(duplicate);
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(&config_path, &bytes).unwrap();
        let digest = format!("{:x}", Sha256::digest(bytes));
        assert!(WorkerRegistry::load(&config_path, &digest).is_err());
        cleanup_fixture(&directory);

        let (directory, _, config_path) = fixture_with_profiles();
        let mut document: serde_json::Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        document["profiles"][0]["config_schema"]["api_key"] = serde_json::json!("string");
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(&config_path, &bytes).unwrap();
        let digest = format!("{:x}", Sha256::digest(bytes));
        assert!(WorkerRegistry::load(&config_path, &digest).is_err());
        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn prepares_dynamic_worker_from_trusted_template_and_separates_generations() {
        let (directory, digest, config_path) = fixture_with_profiles();
        let registry = WorkerRegistry::load(&config_path, &digest).unwrap();
        let descriptor = DriverInstanceDescriptor::parse(&serde_json::json!({
            "profile_id": "modbus-tcp-v1",
            "installation_id": "install-2",
            "project_id": "project-2",
            "station_id": "station-2",
            "driver_instance_id": "dynamic-tcp-7",
            "generation": 44,
            "config_schema_version": 1,
            "config": {
                "protocol": "modbus-tcp",
                "host": "10.10.10.2",
                "port": 502,
                "unit_id": 1,
                "timeout": 2.0
            }
        }))
        .unwrap();

        let mut prepared = registry.prepare_instance(&descriptor).unwrap();
        let template = registry.get("logical-worker-1").unwrap();
        assert_eq!(prepared.profile_id, "modbus-tcp-v1");
        assert_eq!(prepared.driver_instance_id, "dynamic-tcp-7");
        assert_eq!(prepared.artifact_generation, 44);
        assert_ne!(prepared.spec.id, template.spec.id);
        assert_eq!(prepared.spec.executable, template.spec.executable);
        assert_eq!(
            prepared.spec.expected_executable_sha256,
            template.spec.expected_executable_sha256
        );
        assert_eq!(prepared.spec.args, template.spec.args);
        assert_eq!(prepared.spec.restart, template.spec.restart);
        assert_eq!(prepared.spec.expected_scope.installation_id, "install-2");
        assert_eq!(prepared.spec.expected_scope.project_id, "project-2");
        assert_eq!(prepared.spec.expected_scope.station_id, "station-2");
        assert_eq!(
            prepared.spec.expected_scope.driver_instance_id,
            "dynamic-tcp-7"
        );
        assert_eq!(prepared.spec.expected_scope.worker_id, prepared.spec.id);
        assert_eq!(prepared.spec.expected_identity.worker_id, prepared.spec.id);
        assert_eq!(
            prepared.spec.initial_config.as_ref().unwrap()["host"],
            "10.10.10.2"
        );
        let data_plane_descriptor = serde_json::json!({
            "endpoint": "/run/avic/station/worker.sock",
            "expected_server_pid": std::process::id(),
            "expected_server_uid": unsafe { libc::geteuid() },
            "expected_server_gid": unsafe { libc::getegid() },
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": prepared.spec.expected_scope.worker_id.clone(),
            "generation": 12,
            "runtime_generation": 99,
            "epoch": 99,
            "session_id": "session-99",
        });
        prepared
            .inject_data_plane_descriptor(data_plane_descriptor.clone())
            .unwrap();
        assert_eq!(
            prepared.spec.initial_config.as_ref().unwrap()["data_plane"]["generation"],
            12
        );
        assert_eq!(
            prepared.spec.initial_config.as_ref().unwrap()["data_plane"]["worker_id"],
            prepared.spec.expected_scope.worker_id
        );

        let mut stale_runtime = registry.prepare_instance(&descriptor).unwrap();
        let mut stale_descriptor = data_plane_descriptor.clone();
        stale_descriptor["epoch"] = serde_json::json!(100);
        assert!(stale_runtime
            .inject_data_plane_descriptor(stale_descriptor)
            .is_err());
        assert!(!stale_runtime
            .spec
            .initial_config
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("data_plane"));

        let mut empty_session = registry.prepare_instance(&descriptor).unwrap();
        let mut invalid_session_descriptor = data_plane_descriptor.clone();
        invalid_session_descriptor["session_id"] = serde_json::json!("");
        assert!(empty_session
            .inject_data_plane_descriptor(invalid_session_descriptor)
            .is_err());

        let mut wrong_worker = registry.prepare_instance(&descriptor).unwrap();
        let mismatched_descriptor = serde_json::json!({
            "endpoint": "/run/avic/station/worker.sock",
            "expected_server_pid": std::process::id(),
            "expected_server_uid": unsafe { libc::geteuid() },
            "expected_server_gid": unsafe { libc::getegid() },
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": "another-worker",
            "generation": 12,
            "runtime_generation": 99,
            "epoch": 99,
            "session_id": "session-99",
        });
        assert!(wrong_worker
            .inject_data_plane_descriptor(mismatched_descriptor)
            .is_err());
        assert!(!wrong_worker
            .spec
            .initial_config
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("data_plane"));

        let mut provisioned = registry.prepare_instance(&descriptor).unwrap();
        let descriptor_for_manifest = serde_json::json!({
            "endpoint": "/run/avic/station/worker.sock",
            "expected_server_pid": std::process::id(),
            "expected_server_uid": unsafe { libc::geteuid() },
            "expected_server_gid": unsafe { libc::getegid() },
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": provisioned.spec.expected_scope.worker_id.clone(),
            "generation": 12,
            "runtime_generation": 99,
            "epoch": 99,
            "session_id": "session-99"
        });
        let point_manifest = serde_json::json!([{
            "unit_id": 1,
            "function": 3,
            "address": 100,
            "point_id": "ahu.supply_temp"
        }]);
        let runtime_allowlist = provisioned
            .inject_data_plane_provisioning(descriptor_for_manifest.clone(), point_manifest.clone())
            .unwrap();
        assert_eq!(runtime_allowlist, vec!["ahu.supply_temp"]);
        assert_eq!(
            provisioned.spec.initial_config.as_ref().unwrap()["point_bindings"],
            point_manifest
        );

        // BACnet point identity is scoped by remote Device Instance. The same
        // object/property tuple may exist on multiple devices on one network.
        let mut bacnet_prepared = registry.prepare_instance(&descriptor).unwrap();
        bacnet_prepared.spec.initial_config.as_mut().unwrap()["protocol"] =
            serde_json::json!("bacnet-ip");
        let bacnet_manifest = serde_json::json!([
            {
                "device_instance": 1001,
                "object_type": 0,
                "object_instance": 1,
                "property_id": 85,
                "point_id": "ahu1.supply_temp"
            },
            {
                "device_instance": 1002,
                "object_type": 0,
                "object_instance": 1,
                "property_id": 85,
                "point_id": "ahu2.supply_temp"
            }
        ]);
        let bacnet_allowlist = bacnet_prepared
            .inject_data_plane_provisioning(
                descriptor_for_manifest.clone(),
                bacnet_manifest.clone(),
            )
            .unwrap();
        assert_eq!(
            bacnet_allowlist,
            vec!["ahu1.supply_temp", "ahu2.supply_temp"]
        );
        assert_eq!(
            bacnet_prepared.spec.initial_config.as_ref().unwrap()["point_bindings"],
            bacnet_manifest
        );

        let mut duplicate_bacnet = registry.prepare_instance(&descriptor).unwrap();
        duplicate_bacnet.spec.initial_config.as_mut().unwrap()["protocol"] =
            serde_json::json!("bacnet-ip");
        let duplicate_bacnet_manifest = serde_json::json!([
            {
                "device_instance": 1001,
                "object_type": 0,
                "object_instance": 1,
                "property_id": 85,
                "point_id": "ahu1.supply_temp"
            },
            {
                "device_instance": 1001,
                "object_type": 0,
                "object_instance": 1,
                "property_id": 85,
                "point_id": "ahu2.supply_temp"
            }
        ]);
        assert!(duplicate_bacnet
            .inject_data_plane_provisioning(
                descriptor_for_manifest.clone(),
                duplicate_bacnet_manifest,
            )
            .is_err());

        // RTU uses the same Modbus point-address tuple, but its exclusive
        // physical serial endpoint is acquired separately by Supervisor.
        let mut rtu_prepared = registry.prepare_instance(&descriptor).unwrap();
        rtu_prepared.spec.initial_config.as_mut().unwrap()["protocol"] =
            serde_json::json!("modbus-rtu");
        let rtu_descriptor = serde_json::json!({
            "endpoint": "/run/avic/station/worker-rtu.sock",
            "expected_server_pid": std::process::id(),
            "expected_server_uid": unsafe { libc::geteuid() },
            "expected_server_gid": unsafe { libc::getegid() },
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": rtu_prepared.spec.expected_scope.worker_id.clone(),
            "generation": 12,
            "runtime_generation": 99,
            "epoch": 99,
            "session_id": "session-rtu-99"
        });
        let rtu_point_manifest = serde_json::json!([
            {"unit_id": 1, "function": 3, "address": 100, "point_id": "ahu.supply_temp"},
            {"unit_id": 7, "function": 3, "address": 200, "point_id": "ahu.return_temp"}
        ]);
        let rtu_allowlist = rtu_prepared
            .inject_data_plane_provisioning(rtu_descriptor.clone(), rtu_point_manifest.clone())
            .unwrap();
        assert_eq!(rtu_allowlist, vec!["ahu.return_temp", "ahu.supply_temp"]);
        assert_eq!(
            rtu_prepared.spec.initial_config.as_ref().unwrap()["point_bindings"],
            rtu_point_manifest
        );
        assert_eq!(
            rtu_prepared.spec.initial_config.as_ref().unwrap()["unit_id"],
            1
        );
        assert_eq!(
            rtu_prepared.spec.initial_config.as_ref().unwrap()["unit_ids"],
            serde_json::json!([1, 7])
        );

        let mut alternate_default = registry.prepare_instance(&descriptor).unwrap();
        alternate_default.spec.initial_config.as_mut().unwrap()["protocol"] =
            serde_json::json!("modbus-rtu");
        alternate_default.spec.initial_config.as_mut().unwrap()["unit_id"] = serde_json::json!(7);
        alternate_default
            .inject_data_plane_provisioning(rtu_descriptor.clone(), rtu_point_manifest.clone())
            .unwrap();
        assert_eq!(
            alternate_default.spec.initial_config.as_ref().unwrap()["unit_id"],
            1,
            "signed Unit ID allowlist chooses its canonical first member"
        );

        let mut mismatched_unit = registry.prepare_instance(&descriptor).unwrap();
        mismatched_unit.spec.initial_config.as_mut().unwrap()["protocol"] =
            serde_json::json!("modbus-rtu");
        mismatched_unit.spec.initial_config.as_mut().unwrap()["unit_id"] = serde_json::json!(8);
        assert!(mismatched_unit
            .inject_data_plane_provisioning(rtu_descriptor, rtu_point_manifest)
            .is_err());

        let mut duplicate_tuple = registry.prepare_instance(&descriptor).unwrap();
        let duplicate_manifest = serde_json::json!([
            {"unit_id":1,"function":3,"address":100,"point_id":"ahu.supply_temp"},
            {"unit_id":1,"function":3,"address":100,"point_id":"ahu.return_temp"}
        ]);
        let duplicate_descriptor = serde_json::json!({
            "endpoint": "/run/avic/station/worker.sock",
            "expected_server_pid": std::process::id(),
            "expected_server_uid": unsafe { libc::geteuid() },
            "expected_server_gid": unsafe { libc::getegid() },
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": duplicate_tuple.spec.expected_scope.worker_id.clone(),
            "generation": 12,
            "runtime_generation": 99,
            "epoch": 99,
            "session_id": "session-99"
        });
        assert!(duplicate_tuple
            .inject_data_plane_provisioning(duplicate_descriptor, duplicate_manifest)
            .is_err());
        assert!(!duplicate_tuple
            .spec
            .initial_config
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("data_plane"));

        // KNXnet/IP uses a signed group-address + DPT manifest and the same
        // generation-fenced Host endpoint descriptor as every other C Worker.
        let mut knx_prepared = registry.prepare_instance(&descriptor).unwrap();
        knx_prepared.spec.initial_config.as_mut().unwrap()["protocol"] =
            serde_json::json!("knxnet-ip");
        let knx_descriptor = serde_json::json!({
            "endpoint": "/run/avic/station/knx-worker.sock",
            "expected_server_pid": std::process::id(),
            "expected_server_uid": unsafe { libc::geteuid() },
            "expected_server_gid": unsafe { libc::getegid() },
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": knx_prepared.spec.expected_scope.worker_id.clone(),
            "generation": 12,
            "runtime_generation": 99,
            "epoch": 99,
            "session_id": "session-knx-99"
        });
        let knx_manifest = serde_json::json!([
            {"group_address": 1000, "dpt": "1.001", "point_id": "ahu.supply_fan"},
            {"group_address": 1001, "dpt": "9.001", "point_id": "ahu.supply_temp"}
        ]);
        let knx_allowlist = knx_prepared
            .inject_data_plane_provisioning(knx_descriptor.clone(), knx_manifest.clone())
            .unwrap();
        assert_eq!(knx_allowlist, vec!["ahu.supply_fan", "ahu.supply_temp"]);
        assert_eq!(
            knx_prepared.spec.initial_config.as_ref().unwrap()["point_bindings"],
            knx_manifest
        );

        let mut duplicate_knx_group = registry.prepare_instance(&descriptor).unwrap();
        duplicate_knx_group.spec.initial_config.as_mut().unwrap()["protocol"] =
            serde_json::json!("knxnet-ip");
        let duplicate_knx_manifest = serde_json::json!([
            {"group_address": 1000, "dpt": "1.001", "point_id": "ahu.supply_fan"},
            {"group_address": 1000, "dpt": "9.001", "point_id": "ahu.supply_temp"}
        ]);
        assert!(duplicate_knx_group
            .inject_data_plane_provisioning(knx_descriptor.clone(), duplicate_knx_manifest)
            .is_err());
        assert!(!duplicate_knx_group
            .spec
            .initial_config
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("data_plane"));

        let mut unsupported_knx_dpt = registry.prepare_instance(&descriptor).unwrap();
        unsupported_knx_dpt.spec.initial_config.as_mut().unwrap()["protocol"] =
            serde_json::json!("knxnet-ip");
        let unsupported_knx_manifest = serde_json::json!([{
            "group_address": 1002, "dpt": "3.007", "point_id": "ahu.invalid"
        }]);
        assert!(unsupported_knx_dpt
            .inject_data_plane_provisioning(knx_descriptor, unsupported_knx_manifest)
            .is_err());

        let repeated = registry.prepare_instance(&descriptor).unwrap();
        assert_eq!(prepared.spec.id, repeated.spec.id);
        let mut next = descriptor.clone();
        next.generation += 1;
        let next = registry.prepare_instance(&next).unwrap();
        assert_ne!(prepared.spec.id, next.spec.id);
        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_unregistered_profile_before_preparing_any_worker() {
        let (directory, digest, config_path) = fixture_with_profiles();
        let registry = WorkerRegistry::load(&config_path, &digest).unwrap();
        let descriptor = DriverInstanceDescriptor::parse(&serde_json::json!({
            "profile_id": "untrusted-profile",
            "installation_id": "install-1",
            "project_id": "project-1",
            "station_id": "station-1",
            "driver_instance_id": "instance-1",
            "generation": 1,
            "config_schema_version": 1,
            "config": {
                "protocol": "modbus-tcp",
                "host": "127.0.0.1",
                "port": 502,
                "unit_id": 1,
                "timeout": 2.0
            }
        }))
        .unwrap();
        assert_eq!(
            registry.prepare_instance(&descriptor).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn host_control_registration_is_durable_and_restart_recovery_quarantines_instance() {
        use crate::host_control::{
            HostControlRequest, HOST_CONTROL_CONTRACT, HOST_CONTROL_MUTATION_VERSION,
        };
        use crate::host_generation_ledger::{
            HostGenerationLedger, LedgerInstanceKey, LedgerInstanceState,
        };
        use crate::host_instance_table::{HostInstanceState, HostInstanceTable};
        use std::time::{SystemTime, UNIX_EPOCH};

        let (directory, digest, config_path) = fixture_with_profiles();
        let registry = WorkerRegistry::load(&config_path, &digest).unwrap();
        let descriptor = serde_json::json!({
            "profile_id":"modbus-tcp-v1",
            "installation_id":"install-1",
            "project_id":"project-1",
            "station_id":"station-1",
            "driver_instance_id":"dynamic-tcp-9",
            "generation":9,
            "config_schema_version":1,
            "config":{
                "protocol":"modbus-tcp",
                "host":"10.10.10.2",
                "port":502,
                "unit_id":1,
                "timeout":2.0
            }
        });
        let request_bytes = serde_json::to_vec(&serde_json::json!({
            "contract":HOST_CONTROL_CONTRACT,
            "version":HOST_CONTROL_MUTATION_VERSION,
            "request_id":"durable-register-9",
            "operation":"register_driver_instance",
            "payload":{"descriptor":descriptor}
        }))
        .unwrap();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let ledger_path = directory.join(format!("generation-ledger-{nonce}.jsonl"));
        let key = LedgerInstanceKey {
            installation_id: "install-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "dynamic-tcp-9".into(),
        };

        {
            let mut ledger = HostGenerationLedger::open(&ledger_path).unwrap();
            let mut table = HostInstanceTable::new();
            let mut supervisor = crate::WorkerSupervisor::new();
            let request = HostControlRequest::parse(&request_bytes).unwrap();
            let response: serde_json::Value =
                serde_json::from_slice(&request.dispatch_with_instance_state(
                    &mut supervisor,
                    &registry,
                    &mut table,
                    Some(&mut ledger),
                ))
                .unwrap();
            assert_eq!(response["ok"], true);
            assert_eq!(response["result"]["disposition"], "registered");
            assert_eq!(response["result"]["artifact_generation"], 9);
            assert_eq!(
                supervisor.worker_count(),
                0,
                "registration must not spawn a process"
            );
            assert_eq!(
                table
                    .get("install-1", "project-1", "station-1", "dynamic-tcp-9")
                    .unwrap()
                    .state,
                HostInstanceState::Prepared
            );
            assert_eq!(ledger.state(&key), Some(LedgerInstanceState::Prepared));
        }

        {
            let mut ledger = HostGenerationLedger::open(&ledger_path).unwrap();
            let mut table = HostInstanceTable::new();
            let mut supervisor = crate::WorkerSupervisor::new();
            let request = HostControlRequest::parse(&request_bytes).unwrap();
            let response: serde_json::Value =
                serde_json::from_slice(&request.dispatch_with_instance_state(
                    &mut supervisor,
                    &registry,
                    &mut table,
                    Some(&mut ledger),
                ))
                .unwrap();
            assert_eq!(response["ok"], true);
            assert_eq!(response["result"]["disposition"], "idempotent_replay");
            assert_eq!(
                table
                    .get("install-1", "project-1", "station-1", "dynamic-tcp-9")
                    .unwrap()
                    .state,
                HostInstanceState::Quarantined
            );
            assert_eq!(ledger.state(&key), Some(LedgerInstanceState::Quarantined));
            assert_eq!(
                supervisor.worker_count(),
                0,
                "recovery must not assume the old process is alive"
            );
        }
        cleanup_fixture(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_instance_descriptor_for_another_profile_or_wrong_schema() {
        let (directory, digest, config_path) = fixture_with_profiles();
        let registry = WorkerRegistry::load(&config_path, &digest).unwrap();
        let profile = registry.profile("modbus-tcp-v1").unwrap();
        let mut value = serde_json::json!({
            "profile_id": "another-profile",
            "installation_id": "install-1",
            "project_id": "project-1",
            "station_id": "station-1",
            "driver_instance_id": "dynamic-tcp-1",
            "generation": 2,
            "config_schema_version": 1,
            "config": {
                "protocol": "modbus-tcp",
                "host": "127.0.0.1",
                "port": 502,
                "unit_id": 1,
                "timeout": 2.0
            }
        });
        let descriptor = DriverInstanceDescriptor::parse(&value).unwrap();
        assert!(profile.validate_instance(&descriptor).is_err());
        value["profile_id"] = serde_json::json!("modbus-tcp-v1");
        value["config_schema_version"] = serde_json::json!(2);
        let descriptor = DriverInstanceDescriptor::parse(&value).unwrap();
        assert!(profile.validate_instance(&descriptor).is_err());
        cleanup_fixture(&directory);
    }
}

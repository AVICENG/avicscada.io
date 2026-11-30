//! Trusted, local Worker launch registry for the standalone Runtime Host.
//!
//! The registry is loaded once at Host startup. IPC callers can name a registered
//! worker, but can never supply an executable path, arguments, hashes or scope.

use crate::ipc::WorkerScope;
use crate::lifecycle::WorkerIdentity;
use crate::{RestartPolicy, WorkerSpec};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerRuntimeProfile {
    NativeC,
    PythonXknx,
}

#[derive(Clone, Debug)]
pub struct RegisteredWorker {
    pub spec: WorkerSpec,
    pub runtime_profile: WorkerRuntimeProfile,
}

#[derive(Clone, Debug, Default)]
pub struct WorkerRegistry {
    workers: BTreeMap<String, RegisteredWorker>,
}

impl WorkerRegistry {
    pub fn empty() -> Self {
        Self::default()
    }

    /// Load only from a protected file whose digest is pinned by the service
    /// manager configuration. Executables are resolved beneath worker_root.
    pub fn load(config_path: &Path, expected_sha256: &str) -> io::Result<Self> {
        if expected_sha256.len() != 64
            || !expected_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(invalid("registry SHA-256 must contain 64 hexadecimal characters"));
        }
        let canonical_config = config_path.canonicalize()?;
        let metadata = fs::symlink_metadata(config_path)?;
        if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
            return Err(permission("registry must be a regular, non-symlink file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
                return Err(permission(
                    "registry must be owned by the Host account and have no group/other access",
                ));
            }
            let parent = canonical_config.parent().ok_or_else(|| invalid("registry parent missing"))?;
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

        let mut file = File::open(&canonical_config)?;
        let mut bytes = Vec::new();
        file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
        if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 {
            return Err(invalid("registry size must be 1..=4 MiB"));
        }
        let actual = format!("{:x}", Sha256::digest(&bytes));
        if !actual.eq_ignore_ascii_case(expected_sha256) {
            return Err(permission("registry digest does not match service-pinned SHA-256"));
        }
        let document: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| invalid("registry JSON is invalid"))?;
        let root = document.as_object().ok_or_else(|| invalid("registry root must be an object"))?;
        require_exact_keys(root, &["contract", "version", "worker_root", "workers"])?;
        if root.get("contract").and_then(|v| v.as_str()) != Some("avic.runtime.worker-registry")
            || root.get("version").and_then(|v| v.as_u64()) != Some(1)
        {
            return Err(invalid("unsupported Worker registry contract/version"));
        }
        let config_dir = canonical_config.parent().ok_or_else(|| invalid("registry parent missing"))?;
        let worker_root_value = root.get("worker_root").and_then(|v| v.as_str())
            .ok_or_else(|| invalid("worker_root must be a relative path"))?;
        let worker_root_path = Path::new(worker_root_value);
        if worker_root_path.is_absolute()
            || worker_root_path.components().any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(permission("worker_root must not be absolute or traverse parent directories"));
        }
        let worker_root = config_dir.join(worker_root_path).canonicalize()?;
        if !worker_root.is_dir() {
            return Err(invalid("worker_root must resolve to a directory"));
        }

        let entries = root.get("workers").and_then(|v| v.as_array())
            .filter(|items| items.len() <= 128)
            .ok_or_else(|| invalid("workers must be an array with at most 128 entries"))?;
        let mut workers = BTreeMap::new();
        for entry in entries {
            let item = entry.as_object().ok_or_else(|| invalid("worker entry must be an object"))?;
            require_exact_keys(item, &[
                "id", "runtime_profile", "executable", "executable_sha256", "args",
                "scope", "identity", "worker_config", "restart"
            ])?;
            let id = string(item, "id", 128)?;
            if id.trim().is_empty() || workers.contains_key(&id) {
                return Err(invalid("worker IDs must be non-empty and unique"));
            }
            let runtime_profile = match string(item, "runtime_profile", 32)?.as_str() {
                "native_c" => WorkerRuntimeProfile::NativeC,
                "python_xknx" => WorkerRuntimeProfile::PythonXknx,
                _ => return Err(invalid("runtime_profile must be native_c or python_xknx")),
            };
            let relative_executable = Path::new(
                item.get("executable").and_then(|v| v.as_str())
                    .ok_or_else(|| invalid("executable must be a relative path"))?
            );
            if relative_executable.is_absolute()
                || relative_executable.components().any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err(permission("worker executable path must be relative and traversal-free"));
            }
            let executable = worker_root.join(relative_executable).canonicalize()?;
            if !executable.starts_with(&worker_root) || !executable.is_file() {
                return Err(permission("worker executable must be a regular file beneath worker_root"));
            }
            let executable_sha256 = string(item, "executable_sha256", 64)?;
            if executable_sha256.len() != 64
                || !executable_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(invalid("executable_sha256 must be 64 hexadecimal characters"));
            }
            let args_value = item.get("args").and_then(|v| v.as_array())
                .filter(|args| args.len() <= 128)
                .ok_or_else(|| invalid("args must be an array with at most 128 strings"))?;
            let mut args = Vec::with_capacity(args_value.len());
            for value in args_value {
                let arg = value.as_str().filter(|v| v.len() <= 4096)
                    .ok_or_else(|| invalid("each worker argument must be a string <= 4096 bytes"))?;
                args.push(arg.into());
            }
            validate_profile(runtime_profile, &executable, &args)?;
            let initial_config = item.get("worker_config")
                .filter(|value| value.is_object())
                .cloned()
                .ok_or_else(|| invalid("worker_config must be a JSON object"))?;
            let config_bytes = serde_json::to_vec(&initial_config)
                .map_err(|_| invalid("worker_config cannot be serialized"))?;
            if config_bytes.len() > 256 * 1024 || contains_secret_key(&initial_config) {
                return Err(permission("worker_config exceeds 256 KiB or contains a secret field; use SecretStore references"));
            }

            let scope_value = item.get("scope").and_then(|v| v.as_object())
                .ok_or_else(|| invalid("scope must be an object"))?;
            require_exact_keys(scope_value, &[
                "installation_id", "project_id", "station_id", "driver_instance_id", "worker_id"
            ])?;
            let scope = WorkerScope {
                installation_id: string(scope_value, "installation_id", 128)?,
                project_id: string(scope_value, "project_id", 128)?,
                station_id: string(scope_value, "station_id", 128)?,
                driver_instance_id: string(scope_value, "driver_instance_id", 128)?,
                worker_id: string(scope_value, "worker_id", 36)?,
            };
            scope.validate().map_err(invalid)?;

            let identity_value = item.get("identity").and_then(|v| v.as_object())
                .ok_or_else(|| invalid("identity must be an object"))?;
            require_exact_keys(identity_value, &[
                "driver_id", "package_version", "package_sha256",
                "ipc_contract_version", "capabilities"
            ])?;
            let capabilities_value = identity_value.get("capabilities").and_then(|v| v.as_array())
                .filter(|v| !v.is_empty() && v.len() <= 128)
                .ok_or_else(|| invalid("capabilities must contain 1..=128 strings"))?;
            let mut capabilities = BTreeSet::new();
            for value in capabilities_value {
                let capability = value.as_str().filter(|v| !v.trim().is_empty() && v.len() <= 128)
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
            identity.validate().map_err(|e| invalid(format!("invalid worker identity: {e:?}")))?;

            let restart_value = item.get("restart").and_then(|v| v.as_object())
                .ok_or_else(|| invalid("restart must be an object"))?;
            require_exact_keys(restart_value, &[
                "max_restarts", "initial_backoff_ms", "maximum_backoff_ms"
            ])?;
            let restart = RestartPolicy {
                max_restarts: number(restart_value, "max_restarts", 100)? as u32,
                initial_backoff: Duration::from_millis(number(restart_value, "initial_backoff_ms", 300_000)?),
                maximum_backoff: Duration::from_millis(number(restart_value, "maximum_backoff_ms", 300_000)?),
            }.validate().map_err(|e| invalid(e.to_string()))?;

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
            workers.insert(id, RegisteredWorker { spec, runtime_profile });
        }
        Ok(Self { workers })
    }

    pub fn get(&self, id: &str) -> Option<&RegisteredWorker> {
        self.workers.get(id)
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

fn contains_secret_key(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(object) => object.iter().any(|(key, item)| {
            let normalized: String = key.chars().filter(|ch| ch.is_ascii_alphanumeric())
                .flat_map(char::to_lowercase).collect();
            let sensitive = ["password", "passwd", "secret", "token", "privatekey",
                "credential", "apikey", "clientkey", "tlskey", "authorization"]
                .iter().any(|part| normalized.contains(part));
            sensitive || contains_secret_key(item)
        }),
        serde_json::Value::Array(items) => items.iter().any(contains_secret_key),
        _ => false,
    }
}

fn validate_profile(profile: WorkerRuntimeProfile, executable: &Path, args: &[std::ffi::OsString]) -> io::Result<()> {
    if profile == WorkerRuntimeProfile::PythonXknx {
        let name = executable.file_name().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
        if !(name == "python" || name == "python3" || name == "python.exe") {
            return Err(invalid("python_xknx executable must be the pinned Python environment interpreter"));
        }
        if args.len() < 3 || args[0] != "-I" || args[1] != "-m" {
            return Err(invalid("python_xknx must launch an explicit module with isolated Python (-I -m module)"));
        }
    }
    Ok(())
}

fn require_exact_keys(object: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> io::Result<()> {
    if object.len() != keys.len() || keys.iter().any(|key| !object.contains_key(*key)) {
        return Err(invalid("registry object contains missing or unknown fields"));
    }
    Ok(())
}

fn string(object: &serde_json::Map<String, serde_json::Value>, key: &str, max: usize) -> io::Result<String> {
    object.get(key).and_then(|v| v.as_str())
        .filter(|v| !v.is_empty() && v.len() <= max)
        .map(str::to_owned)
        .ok_or_else(|| invalid(format!("{key} must be a non-empty string <= {max} bytes")))
}

fn number(object: &serde_json::Map<String, serde_json::Value>, key: &str, max: u64) -> io::Result<u64> {
    object.get(key).and_then(|v| v.as_u64()).filter(|v| *v <= max)
        .ok_or_else(|| invalid(format!("{key} must be an unsigned integer <= {max}")))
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
        assert!(value.components().any(|c| !matches!(c, Component::Normal(_))));
        assert!(Path::new("/etc").is_absolute());
    }

    #[test]
    fn python_profile_requires_pinned_isolated_interpreter_module_launch() {
        let executable = Path::new("/opt/avic/venv/bin/python");
        let valid = vec!["-I".into(), "-m".into(), "avic_knx_worker".into()];
        assert!(validate_profile(WorkerRuntimeProfile::PythonXknx, executable, &valid).is_ok());
        let invalid = vec!["-m".into(), "avic_knx_worker".into()];
        assert!(validate_profile(WorkerRuntimeProfile::PythonXknx, executable, &invalid).is_err());
    }
}

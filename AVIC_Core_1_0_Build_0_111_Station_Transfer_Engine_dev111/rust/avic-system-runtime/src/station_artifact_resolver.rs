//! Strict Station Artifact parsing, cryptographic authentication and filesystem trust.
//!
//! Unix resolution uses descriptor-relative, no-follow opens and bounded reads.
//! Windows deliberately remains fail-closed until equivalent HANDLE/DACL checks
//! are implemented; this module must not be treated as cross-platform-ready yet.

use crate::driver_admission::DriverProtocol;
use crate::host_control::ResolvedPointManifest;
use crate::ipc::WorkerScope;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const MAX_STATION_MANIFEST_BYTES: usize = 1024 * 1024;
pub const STATION_MANIFEST_VERSION: u64 = 1;
pub const MAX_STATION_POINT_BINDINGS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtifactResolveError {
    InvalidTrustConfig(&'static str),
    InvalidIdentifier(&'static str),
    ManifestTooLarge,
    ManifestParseFailed,
    UnsupportedSchemaVersion,
    ScopeMismatch,
    GenerationMismatch,
    UnsupportedProtocol,
    InvalidPointBindings(&'static str),
    DuplicatePointId,
    DuplicateBindingTuple,
    UntrustedSigningKey,
    InvalidSignatureEnvelope,
    InvalidPublicKey,
    SignatureVerificationFailed,
    DigestMismatch,
}

impl ArtifactResolveError {
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::InvalidTrustConfig(code)
            | Self::InvalidIdentifier(code)
            | Self::InvalidPointBindings(code) => code,
            Self::ManifestTooLarge => "station_manifest_too_large",
            Self::ManifestParseFailed => "station_manifest_parse_failed",
            Self::UnsupportedSchemaVersion => "station_manifest_unsupported_version",
            Self::ScopeMismatch => "station_manifest_scope_mismatch",
            Self::GenerationMismatch => "station_manifest_generation_mismatch",
            Self::UnsupportedProtocol => "station_manifest_unsupported_protocol",
            Self::DuplicatePointId => "station_manifest_duplicate_point_id",
            Self::DuplicateBindingTuple => "station_manifest_duplicate_binding_tuple",
            Self::UntrustedSigningKey => "station_manifest_untrusted_signing_key",
            Self::InvalidSignatureEnvelope => "station_manifest_signature_envelope_invalid",
            Self::InvalidPublicKey => "station_manifest_public_key_invalid",
            Self::SignatureVerificationFailed => "station_manifest_signature_invalid",
            Self::DigestMismatch => "station_manifest_sha256_mismatch",
        }
    }
}

/// Service-pinned configuration. No constructor accepts IPC-derived paths or keys.
#[derive(Clone, Debug)]
pub struct TrustStoreConfig {
    trust_root: PathBuf,
    trusted_key_ids: BTreeSet<String>,
}

impl TrustStoreConfig {
    pub fn new(
        trust_root: impl Into<PathBuf>,
        trusted_key_ids: impl IntoIterator<Item = String>,
    ) -> Result<Self, ArtifactResolveError> {
        let trust_root = trust_root.into();
        if !trust_root.is_absolute() {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "trust_root_must_be_absolute",
            ));
        }

        let mut keys = BTreeSet::new();
        for key_id in trusted_key_ids {
            validate_artifact_identifier(&key_id, "invalid_trusted_key_id")?;
            if !keys.insert(key_id) {
                return Err(ArtifactResolveError::InvalidTrustConfig(
                    "duplicate_trusted_key_id",
                ));
            }
        }
        if keys.is_empty() {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "trusted_key_ids_empty",
            ));
        }

        let config = Self {
            trust_root,
            trusted_key_ids: keys,
        };
        config.validate_trust_root()?;
        Ok(config)
    }

    pub fn trust_root(&self) -> &Path {
        &self.trust_root
    }

    pub fn is_key_trusted(&self, key_id: &str) -> bool {
        self.trusted_key_ids.contains(key_id)
    }

    pub fn validate_trust_root(&self) -> Result<(), ArtifactResolveError> {
        validate_trust_root_metadata(&self.trust_root)
    }
}

/// IDs used as path components must be one conservative ASCII token.
/// Reject any ".." sequence, not merely the exact parent component.
pub fn validate_artifact_identifier(
    value: &str,
    code: &'static str,
) -> Result<(), ArtifactResolveError> {
    if value.is_empty()
        || value.len() > 128
        || value == "."
        || value == ".."
        || value.contains("..")
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(ArtifactResolveError::InvalidIdentifier(code));
    }
    Ok(())
}

#[cfg(unix)]
fn validate_trust_root_metadata(path: &Path) -> Result<(), ArtifactResolveError> {
    let _root = unix_secure_open_trust_root(path)?;
    Ok(())
}

#[cfg(unix)]
fn unix_validate_directory_fd(
    fd: std::os::fd::RawFd,
    require_service_owner: bool,
) -> Result<(), ArtifactResolveError> {
    use std::os::unix::fs::MetadataExt;
    let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0
        || (stat.st_mode & libc::S_IFMT) != libc::S_IFDIR
    {
        return Err(ArtifactResolveError::InvalidTrustConfig("trust_directory_metadata_invalid"));
    }
    let euid = unsafe { libc::geteuid() };
    // A root-owned sticky ancestor such as /tmp is accepted: the sticky bit
    // prevents another UID from replacing this service-owned child directory.
    // The configured trust root and all descendants remain service-owned and
    // must not be group/other writable.
    let sticky_root_ancestor = !require_service_owner
        && stat.st_uid == 0
        && (stat.st_mode & 0o1000) != 0;
    if ((stat.st_mode & 0o022) != 0 && !sticky_root_ancestor)
        || (require_service_owner && stat.st_uid != euid)
        || (!require_service_owner && stat.st_uid != euid && stat.st_uid != 0)
    {
        return Err(ArtifactResolveError::InvalidTrustConfig("trust_directory_owner_invalid"));
    }
    Ok(())
}

#[cfg(unix)]
fn unix_open_dir_at(
    parent_fd: std::os::fd::RawFd,
    segment: &std::ffi::OsStr,
    require_service_owner: bool,
) -> Result<std::os::fd::OwnedFd, ArtifactResolveError> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(segment.as_bytes())
        .map_err(|_| ArtifactResolveError::InvalidTrustConfig("trust_path_component_invalid"))?;
    let fd = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(ArtifactResolveError::InvalidTrustConfig("trust_directory_open_failed"));
    }
    let owned = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
    unix_validate_directory_fd(owned.as_raw_fd(), require_service_owner)?;
    Ok(owned)
}

#[cfg(unix)]
fn unix_secure_open_trust_root(
    path: &Path,
) -> Result<std::os::fd::OwnedFd, ArtifactResolveError> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::path::Component;
    if !path.is_absolute() {
        return Err(ArtifactResolveError::InvalidTrustConfig("trust_root_must_be_absolute"));
    }
    let root_name = std::ffi::CString::new("/").expect("static path");
    let root_fd = unsafe {
        libc::open(
            root_name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if root_fd < 0 {
        return Err(ArtifactResolveError::InvalidTrustConfig("trust_root_unavailable"));
    }
    let mut current = unsafe { std::os::fd::OwnedFd::from_raw_fd(root_fd) };
    unix_validate_directory_fd(current.as_raw_fd(), false)?;
    let components = path.components().collect::<Vec<_>>();
    let normal_count = components.iter().filter(|part| matches!(part, Component::Normal(_))).count();
    let mut seen_normal = 0usize;
    for component in components {
        match component {
            Component::RootDir => {}
            Component::Normal(segment) => {
                seen_normal += 1;
                current = unix_open_dir_at(current.as_raw_fd(), segment, seen_normal == normal_count)?;
            }
            _ => return Err(ArtifactResolveError::InvalidTrustConfig("trust_root_path_component_invalid")),
        }
    }
    if normal_count == 0 {
        return Err(ArtifactResolveError::InvalidTrustConfig("trust_root_is_filesystem_root"));
    }
    Ok(current)
}

#[cfg(unix)]
fn unix_read_file_at(
    parent_fd: std::os::fd::RawFd,
    name: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ArtifactResolveError> {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::MetadataExt;
    let name = std::ffi::CString::new(name)
        .map_err(|_| ArtifactResolveError::InvalidIdentifier("invalid_artifact_file_name"))?;
    let fd = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(ArtifactResolveError::InvalidTrustConfig("station_artifact_file_open_failed"));
    }
    let owned = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
    let mut before = unsafe { std::mem::zeroed::<libc::stat>() };
    if unsafe { libc::fstat(owned.as_raw_fd(), &mut before) } != 0
        || (before.st_mode & libc::S_IFMT) != libc::S_IFREG
        || before.st_uid != unsafe { libc::geteuid() }
        || (before.st_mode & 0o022) != 0
        || before.st_size < 0
        || before.st_size as u128 > max_bytes as u128
    {
        return Err(ArtifactResolveError::InvalidTrustConfig("station_artifact_file_metadata_invalid"));
    }
    let mut file = std::fs::File::from(owned);
    let mut bytes = Vec::with_capacity((before.st_size as usize).min(max_bytes));
    file.by_ref()
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ArtifactResolveError::InvalidTrustConfig("station_artifact_file_read_failed"))?;
    if bytes.len() > max_bytes || bytes.len() as u64 != before.st_size as u64 {
        return Err(ArtifactResolveError::ManifestTooLarge);
    }
    let mut after = unsafe { std::mem::zeroed::<libc::stat>() };
    if unsafe { libc::fstat(file.as_raw_fd(), &mut after) } != 0
        || after.st_dev != before.st_dev
        || after.st_ino != before.st_ino
        || after.st_size != before.st_size
        || after.st_mtime != before.st_mtime
        || after.st_ctime != before.st_ctime
    {
        return Err(ArtifactResolveError::InvalidTrustConfig("station_artifact_file_changed_during_read"));
    }
    Ok(bytes)
}

#[cfg(unix)]
fn unix_open_child_dir(
    parent_fd: std::os::fd::RawFd,
    segment: &str,
) -> Result<std::os::fd::OwnedFd, ArtifactResolveError> {
    unix_open_dir_at(parent_fd, std::ffi::OsStr::new(segment), true)
}

#[cfg(unix)]
fn unix_open_manifest_directory(
    config: &TrustStoreConfig,
    scope: &WorkerScope,
    manifest_id: &str,
) -> Result<std::os::fd::OwnedFd, ArtifactResolveError> {
    use std::os::fd::AsRawFd;
    for (value, code) in [
        (scope.installation_id.as_str(), "invalid_installation_id"),
        (scope.project_id.as_str(), "invalid_project_id"),
        (scope.station_id.as_str(), "invalid_station_id"),
        (manifest_id, "invalid_manifest_id"),
    ] {
        validate_artifact_identifier(value, code)?;
    }
    let root = unix_secure_open_trust_root(config.trust_root())?;
    let artifacts = unix_open_child_dir(root.as_raw_fd(), "station-artifacts")?;
    let installation = unix_open_child_dir(artifacts.as_raw_fd(), &scope.installation_id)?;
    let project = unix_open_child_dir(installation.as_raw_fd(), &scope.project_id)?;
    let station = unix_open_child_dir(project.as_raw_fd(), &scope.station_id)?;
    unix_open_child_dir(station.as_raw_fd(), manifest_id)
}

#[cfg(windows)]
fn validate_trust_root_metadata(_path: &Path) -> Result<(), ArtifactResolveError> {
    // Fail closed until handle-based reparse-point and service-SID DACL
    // validation is implemented. A path-based metadata check is not enough.
    Err(ArtifactResolveError::InvalidTrustConfig(
        "windows_trust_root_handle_validation_pending",
    ))
}

#[cfg(not(any(unix, windows)))]
fn validate_trust_root_metadata(_path: &Path) -> Result<(), ArtifactResolveError> {
    Err(ArtifactResolveError::InvalidTrustConfig(
        "trust_root_platform_validation_unsupported",
    ))
}

fn object_with_exact_keys<'a>(
    value: &'a Value,
    required: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>, ArtifactResolveError> {
    let object = value
        .as_object()
        .ok_or(ArtifactResolveError::ManifestParseFailed)?;
    if required.iter().any(|key| !object.contains_key(*key))
        || object.keys().any(|key| {
            !required.contains(&key.as_str()) && !optional.contains(&key.as_str())
        })
    {
        return Err(ArtifactResolveError::ManifestParseFailed);
    }
    Ok(object)
}

fn required_string<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a str, ArtifactResolveError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or(ArtifactResolveError::ManifestParseFailed)
}

fn required_u64(
    object: &Map<String, Value>,
    key: &str,
) -> Result<u64, ArtifactResolveError> {
    object
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(ArtifactResolveError::ManifestParseFailed)
}

fn validate_point_id(point_id: &str) -> Result<(), ArtifactResolveError> {
    if point_id.trim().is_empty()
        || point_id.len() > 128
        || point_id.chars().any(char::is_control)
    {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_manifest_point_id",
        ));
    }
    Ok(())
}

fn parse_modbus_binding(
    value: &Value,
) -> Result<(String, Value, (u64, u64, u64)), ArtifactResolveError> {
    let object = object_with_exact_keys(
        value,
        &["unit_id", "function", "address", "point_id"],
        &[],
    )?;
    let unit_id = required_u64(object, "unit_id")?;
    let function = required_u64(object, "function")?;
    let address = required_u64(object, "address")?;
    let point_id = required_string(object, "point_id")?;
    if unit_id > 247 || !(1..=4).contains(&function) || address > u16::MAX as u64 {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_modbus_binding_range",
        ));
    }
    validate_point_id(point_id)?;
    let normalized = serde_json::json!({
        "unit_id": unit_id,
        "function": function,
        "address": address,
        "point_id": point_id,
    });
    Ok((
        point_id.to_owned(),
        normalized,
        (unit_id, function, address),
    ))
}

fn parse_bacnet_binding(
    value: &Value,
) -> Result<(String, Value, (u64, u64, u64, u64)), ArtifactResolveError> {
    let object = object_with_exact_keys(
        value,
        &["object_type", "object_instance", "property_id", "point_id"],
        &["array_index"],
    )?;
    let object_type = required_u64(object, "object_type")?;
    let object_instance = required_u64(object, "object_instance")?;
    let property_id = required_u64(object, "property_id")?;
    let array_index = match object.get("array_index") {
        Some(value) => value
            .as_u64()
            .ok_or(ArtifactResolveError::ManifestParseFailed)?,
        None => u32::MAX as u64,
    };
    let point_id = required_string(object, "point_id")?;
    if object_type > u32::MAX as u64
        || object_instance > u32::MAX as u64
        || property_id > u32::MAX as u64
        || array_index > u32::MAX as u64
    {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_bacnet_binding_range",
        ));
    }
    validate_point_id(point_id)?;

    // Preserve the wire shape: an omitted array_index stays omitted. The
    // uniqueness key uses UINT32_MAX, matching the C publisher and Registry.
    let mut normalized = serde_json::Map::new();
    normalized.insert("object_type".into(), serde_json::json!(object_type));
    normalized.insert(
        "object_instance".into(),
        serde_json::json!(object_instance),
    );
    normalized.insert("property_id".into(), serde_json::json!(property_id));
    if object.contains_key("array_index") {
        normalized.insert("array_index".into(), serde_json::json!(array_index));
    }
    normalized.insert("point_id".into(), serde_json::json!(point_id));

    Ok((
        point_id.to_owned(),
        Value::Object(normalized),
        (object_type, object_instance, property_id, array_index),
    ))
}

/// Strictly parses Station Manifest v1 after the caller has authenticated its
/// exact raw bytes. This function itself performs no cryptographic verification.
pub fn parse_and_validate_station_manifest_v1(
    raw_bytes: &[u8],
    expected_scope: &WorkerScope,
    expected_profile_id: &str,
    expected_artifact_generation: u64,
) -> Result<ResolvedPointManifest, ArtifactResolveError> {
    if raw_bytes.is_empty() || raw_bytes.len() > MAX_STATION_MANIFEST_BYTES {
        return Err(ArtifactResolveError::ManifestTooLarge);
    }
    expected_scope
        .validate()
        .map_err(|_| ArtifactResolveError::ScopeMismatch)?;

    let value: Value = serde_json::from_slice(raw_bytes)
        .map_err(|_| ArtifactResolveError::ManifestParseFailed)?;
    let root = object_with_exact_keys(
        &value,
        &[
            "manifest_version",
            "installation_id",
            "project_id",
            "station_id",
            "driver_instance_id",
            "profile_id",
            "protocol",
            "artifact_generation",
            "source_id",
            "point_bindings",
        ],
        &[],
    )?;

    if required_u64(root, "manifest_version")? != STATION_MANIFEST_VERSION {
        return Err(ArtifactResolveError::UnsupportedSchemaVersion);
    }

    for (field, expected) in [
        ("installation_id", expected_scope.installation_id.as_str()),
        ("project_id", expected_scope.project_id.as_str()),
        ("station_id", expected_scope.station_id.as_str()),
        (
            "driver_instance_id",
            expected_scope.driver_instance_id.as_str(),
        ),
        ("profile_id", expected_profile_id),
    ] {
        let actual = required_string(root, field)?;
        validate_artifact_identifier(actual, "invalid_manifest_identifier")?;
        if actual != expected {
            return Err(ArtifactResolveError::ScopeMismatch);
        }
    }
    validate_artifact_identifier(expected_profile_id, "invalid_expected_profile_id")?;

    let artifact_generation = required_u64(root, "artifact_generation")?;
    if artifact_generation == 0
        || (expected_artifact_generation != 0 && artifact_generation != expected_artifact_generation)
    {
        return Err(ArtifactResolveError::GenerationMismatch);
    }

    let source_id = required_string(root, "source_id")?;
    if source_id.trim().is_empty()
        || source_id.len() > 128
        || source_id.chars().any(char::is_control)
    {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_manifest_source_id",
        ));
    }

    let protocol = match required_string(root, "protocol")? {
        "modbus-tcp" => DriverProtocol::ModbusTcp,
        "bacnet-ip" => DriverProtocol::BacnetIp,
        _ => return Err(ArtifactResolveError::UnsupportedProtocol),
    };

    let bindings = root
        .get("point_bindings")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty() && items.len() <= MAX_STATION_POINT_BINDINGS)
        .ok_or(ArtifactResolveError::InvalidPointBindings(
            "point_bindings_count_out_of_bounds",
        ))?;

    let mut point_ids = Vec::with_capacity(bindings.len());
    let mut seen_point_ids = BTreeSet::new();
    let mut normalized_bindings = Vec::with_capacity(bindings.len());

    match protocol {
        DriverProtocol::ModbusTcp => {
            let mut seen_tuples = BTreeSet::new();
            for binding in bindings {
                let (point_id, normalized, tuple) = parse_modbus_binding(binding)?;
                if !seen_point_ids.insert(point_id.clone()) {
                    return Err(ArtifactResolveError::DuplicatePointId);
                }
                if !seen_tuples.insert(tuple) {
                    return Err(ArtifactResolveError::DuplicateBindingTuple);
                }
                point_ids.push(point_id);
                normalized_bindings.push(normalized);
            }
        }
        DriverProtocol::BacnetIp => {
            let mut seen_tuples = BTreeSet::new();
            for binding in bindings {
                let (point_id, normalized, tuple) = parse_bacnet_binding(binding)?;
                if !seen_point_ids.insert(point_id.clone()) {
                    return Err(ArtifactResolveError::DuplicatePointId);
                }
                if !seen_tuples.insert(tuple) {
                    return Err(ArtifactResolveError::DuplicateBindingTuple);
                }
                point_ids.push(point_id);
                normalized_bindings.push(normalized);
            }
        }
        _ => return Err(ArtifactResolveError::UnsupportedProtocol),
    }

    Ok(ResolvedPointManifest {
        artifact_generation,
        protocol,
        source_id: source_id.to_owned(),
        point_ids,
        point_bindings: Value::Array(normalized_bindings),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scope() -> WorkerScope {
        WorkerScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_id: "00000000-0000-4000-8000-000000000001".into(),
        }
    }

    fn manifest(protocol: &str, point_bindings: Value) -> Value {
        json!({
            "manifest_version": 1,
            "installation_id": "install-a",
            "project_id": "project-a",
            "station_id": "station-a",
            "driver_instance_id": "driver-a",
            "profile_id": "bacnet-profile-v1",
            "protocol": protocol,
            "artifact_generation": 12,
            "source_id": "source-a",
            "point_bindings": point_bindings
        })
    }

    #[test]
    fn manifest_parser_accepts_valid_modbus_tcp_v1() {
        let value = manifest(
            "modbus-tcp",
            json!([{"unit_id": 1, "function": 3, "address": 40001, "point_id": "supply_temp"}]),
        );
        let parsed = parse_and_validate_station_manifest_v1(
            value.to_string().as_bytes(),
            &scope(),
            "bacnet-profile-v1",
            12,
        )
        .unwrap();
        assert_eq!(parsed.protocol, DriverProtocol::ModbusTcp);
        assert_eq!(parsed.artifact_generation, 12);
        assert_eq!(parsed.point_ids, vec!["supply_temp"]);
    }

    #[test]
    fn manifest_parser_accepts_valid_bacnet_ip_v1_and_preserves_omitted_array_index() {
        let value = manifest(
            "bacnet-ip",
            json!([{
                "object_type": 2,
                "object_instance": 1001,
                "property_id": 85,
                "point_id": "ahu_supply_temp"
            }]),
        );
        let parsed = parse_and_validate_station_manifest_v1(
            value.to_string().as_bytes(),
            &scope(),
            "bacnet-profile-v1",
            12,
        )
        .unwrap();
        assert_eq!(parsed.protocol, DriverProtocol::BacnetIp);
        assert!(parsed.point_bindings[0].get("array_index").is_none());
    }

    #[test]
    fn manifest_parser_rejects_unknown_fields_and_wrong_schema_version() {
        let mut unknown = manifest(
            "modbus-tcp",
            json!([{"unit_id": 1, "function": 3, "address": 1, "point_id": "p1"}]),
        );
        unknown["unexpected"] = json!(true);
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                unknown.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12,
            ).unwrap_err(),
            ArtifactResolveError::ManifestParseFailed
        );

        let mut wrong_version = manifest(
            "modbus-tcp",
            json!([{"unit_id": 1, "function": 3, "address": 1, "point_id": "p1"}]),
        );
        wrong_version["manifest_version"] = json!(2);
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                wrong_version.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12,
            ).unwrap_err(),
            ArtifactResolveError::UnsupportedSchemaVersion
        );
    }

    #[test]
    fn manifest_parser_rejects_scope_or_artifact_generation_mismatch() {
        let value = manifest(
            "modbus-tcp",
            json!([{"unit_id": 1, "function": 3, "address": 1, "point_id": "p1"}]),
        );
        let mut wrong_scope = scope();
        wrong_scope.station_id = "other-station".into();
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                value.to_string().as_bytes(),
                &wrong_scope,
                "bacnet-profile-v1",
                12,
            ).unwrap_err(),
            ArtifactResolveError::ScopeMismatch
        );
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                value.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                13,
            ).unwrap_err(),
            ArtifactResolveError::GenerationMismatch
        );
    }

    #[test]
    fn manifest_parser_rejects_duplicate_point_id_and_bacnet_tuple_with_omitted_array_index() {
        let duplicate_point = manifest(
            "modbus-tcp",
            json!([
                {"unit_id": 1, "function": 3, "address": 1, "point_id": "same"},
                {"unit_id": 1, "function": 3, "address": 2, "point_id": "same"}
            ]),
        );
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                duplicate_point.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12,
            ).unwrap_err(),
            ArtifactResolveError::DuplicatePointId
        );

        let duplicate_bacnet_tuple = manifest(
            "bacnet-ip",
            json!([
                {"object_type": 2, "object_instance": 1001, "property_id": 85, "point_id": "p1"},
                {"object_type": 2, "object_instance": 1001, "property_id": 85, "array_index": 4294967295, "point_id": "p2"}
            ]),
        );
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                duplicate_bacnet_tuple.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12,
            ).unwrap_err(),
            ArtifactResolveError::DuplicateBindingTuple
        );
    }

    #[test]
    fn artifact_identifier_rejects_traversal_and_non_ascii() {
        for value in ["", ".", "..", "a..b", "a/../b", r"a\b", "é", "a\u{0000}b"] {
            assert!(validate_artifact_identifier(value, "bad_id").is_err(), "{value:?}");
        }
        assert!(validate_artifact_identifier("valid-1.a_b", "bad_id").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn trust_store_config_rejects_relative_path_and_empty_or_traversal_key_ids() {
        assert!(TrustStoreConfig::new("relative/trust", vec!["key-a".into()]).is_err());
        assert!(TrustStoreConfig::new("/tmp/avic-trust", Vec::<String>::new()).is_err());
        assert!(TrustStoreConfig::new("/tmp/avic-trust", vec!["../key".into()]).is_err());

        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!(
            "avic-trust-store-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let config = TrustStoreConfig::new(&root, vec!["release-key-1".into()]).unwrap();
        assert!(config.is_key_trusted("release-key-1"));
        assert!(!config.is_key_trusted("other-key"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DetachedSignatureEnvelope { key_id: String, signature_hex: String }

fn decode_fixed_hex<const N: usize>(input: &str) -> Result<[u8; N], ArtifactResolveError> {
    if input.len() != N * 2 || !input.is_ascii() { return Err(ArtifactResolveError::InvalidSignatureEnvelope); }
    let mut output = [0u8; N];
    for index in 0..N {
        let high = hex_nibble(input.as_bytes()[index * 2]).ok_or(ArtifactResolveError::InvalidSignatureEnvelope)?;
        let low = hex_nibble(input.as_bytes()[index * 2 + 1]).ok_or(ArtifactResolveError::InvalidSignatureEnvelope)?;
        output[index] = (high << 4) | low;
    }
    Ok(output)
}
fn hex_nibble(byte: u8) -> Option<u8> {
    match byte { b'0'..=b'9' => Some(byte-b'0'), b'a'..=b'f' => Some(byte-b'a'+10), b'A'..=b'F' => Some(byte-b'A'+10), _ => None }
}
fn constant_time_eq_32(left: &[u8;32], right: &[u8;32]) -> bool {
    left.iter().zip(right.iter()).fold(0u8, |d,(a,b)| d | (a ^ b)) == 0
}

/// Crypto boundary for exact manifest bytes. The public key must be read only
/// from the service-owned trust store by the forthcoming secure file reader.
pub fn authenticate_and_parse_station_manifest_v1(
    raw_manifest_bytes: &[u8],
    raw_signature_envelope: &[u8],
    expected_sha256_hex: &str,
    config: &TrustStoreConfig,
    trusted_public_key_bytes: &[u8],
    expected_scope: &WorkerScope,
    expected_profile_id: &str,
    expected_artifact_generation: u64,
) -> Result<ResolvedPointManifest, ArtifactResolveError> {
    use ed25519_dalek::{Signature, VerifyingKey};
    use sha2::{Digest, Sha256};
    config.validate_trust_root()?;
    if raw_manifest_bytes.is_empty() || raw_manifest_bytes.len() > MAX_STATION_MANIFEST_BYTES {
        return Err(ArtifactResolveError::ManifestTooLarge);
    }
    let expected_digest = decode_fixed_hex::<32>(expected_sha256_hex).map_err(|_| ArtifactResolveError::DigestMismatch)?;
    let actual_digest: [u8;32] = Sha256::digest(raw_manifest_bytes).into();
    if !constant_time_eq_32(&actual_digest, &expected_digest) { return Err(ArtifactResolveError::DigestMismatch); }

    let envelope: DetachedSignatureEnvelope = serde_json::from_slice(raw_signature_envelope)
        .map_err(|_| ArtifactResolveError::InvalidSignatureEnvelope)?;
    validate_artifact_identifier(&envelope.key_id, "invalid_signature_key_id")?;
    if !config.is_key_trusted(&envelope.key_id) { return Err(ArtifactResolveError::UntrustedSigningKey); }

    let public_key: [u8;32] = trusted_public_key_bytes.try_into().map_err(|_| ArtifactResolveError::InvalidPublicKey)?;
    let verifying_key = VerifyingKey::from_bytes(&public_key).map_err(|_| ArtifactResolveError::InvalidPublicKey)?;
    let signature_bytes = decode_fixed_hex::<64>(&envelope.signature_hex)?;
    let signature = Signature::from_bytes(&signature_bytes);
    verifying_key.verify_strict(raw_manifest_bytes, &signature)
        .map_err(|_| ArtifactResolveError::SignatureVerificationFailed)?;

    // JSON parsing is reachable only after digest and signature verification.
    parse_and_validate_station_manifest_v1(raw_manifest_bytes, expected_scope, expected_profile_id, expected_artifact_generation)
}

#[cfg(all(test, unix))]
mod unix_reader_tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn temp_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "avic-fs-reader-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn rejects_symlinked_trust_root_component() {
        let real = temp_dir("real");
        let parent = temp_dir("parent");
        let link = parent.join("linked-root");
        symlink(&real, &link).unwrap();
        assert!(unix_secure_open_trust_root(&link).is_err());
        std::fs::remove_dir_all(real).unwrap();
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn rejects_symlinked_manifest_file() {
        let dir = temp_dir("file-link");
        let outside = dir.join("outside");
        let target = dir.join("manifest.json");
        std::fs::write(&outside, b"{}").unwrap();
        symlink(&outside, &target).unwrap();
        let fd = std::fs::File::open(&dir).unwrap();
        assert!(unix_read_file_at(fd.as_raw_fd(), "manifest.json", 1024).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_group_or_world_writable_trust_root() {
        let dir = temp_dir("writable");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(unix_secure_open_trust_root(&dir).is_err());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_oversized_file_before_unbounded_read() {
        let dir = temp_dir("oversized");
        std::fs::write(dir.join("manifest.json"), vec![b'x'; 1025]).unwrap();
        let fd = std::fs::File::open(&dir).unwrap();
        assert!(unix_read_file_at(fd.as_raw_fd(), "manifest.json", 1024).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod crypto_tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;
    use sha2::{Digest, Sha256};

    #[cfg(unix)]
    fn config(trusted: bool) -> (TrustStoreConfig, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("avic-crypto-trust-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let ids = if trusted { vec!["release-key-1".to_owned()] } else { vec!["other-key".to_owned()] };
        (TrustStoreConfig::new(&root, ids).unwrap(), root)
    }
    fn scope() -> WorkerScope {
        WorkerScope { installation_id:"install-a".into(), project_id:"project-a".into(), station_id:"station-a".into(),
            driver_instance_id:"driver-a".into(), worker_id:"00000000-0000-4000-8000-000000000001".into() }
    }
    fn signed_fixture() -> (Vec<u8>, Vec<u8>, [u8;32], [u8;32]) {
        let manifest = json!({"manifest_version":1,"installation_id":"install-a","project_id":"project-a",
            "station_id":"station-a","driver_instance_id":"driver-a","profile_id":"profile-a","protocol":"modbus-tcp",
            "artifact_generation":7,"source_id":"source-a","point_bindings":[{"unit_id":1,"function":3,"address":100,"point_id":"p1"}]})
            .to_string().into_bytes();
        let key = SigningKey::from_bytes(&[7u8;32]);
        let sig = key.sign(&manifest);
        let envelope = json!({"key_id":"release-key-1","signature_hex":sig.to_bytes().iter().map(|b|format!("{b:02x}")).collect::<String>()}).to_string().into_bytes();
        let digest: [u8;32] = Sha256::digest(&manifest).into();
        (manifest,envelope,digest,key.verifying_key().to_bytes())
    }
    fn hex(bytes:&[u8])->String { bytes.iter().map(|b|format!("{b:02x}")).collect() }

    #[cfg(unix)]
    #[test] fn crypto_accepts_exact_signed_manifest_and_digest() {
        let (cfg,root)=config(true); let (m,s,d,k)=signed_fixture();
        let parsed=authenticate_and_parse_station_manifest_v1(&m,&s,&hex(&d),&cfg,&k,&scope(),"profile-a",7).unwrap();
        assert_eq!(parsed.artifact_generation,7); std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test] fn crypto_rejects_modified_manifest_before_json_parse() {
        let (cfg,root)=config(true); let (mut m,s,d,k)=signed_fixture(); m[0]^=1;
        assert_eq!(authenticate_and_parse_station_manifest_v1(&m,&s,&hex(&d),&cfg,&k,&scope(),"profile-a",7).unwrap_err(),ArtifactResolveError::DigestMismatch);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test] fn crypto_rejects_untrusted_key_id() {
        let (cfg,root)=config(false); let (m,s,d,k)=signed_fixture();
        assert_eq!(authenticate_and_parse_station_manifest_v1(&m,&s,&hex(&d),&cfg,&k,&scope(),"profile-a",7).unwrap_err(),ArtifactResolveError::UntrustedSigningKey);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test] fn crypto_rejects_wrong_expected_digest() {
        let (cfg,root)=config(true); let (m,s,_d,k)=signed_fixture();
        assert_eq!(authenticate_and_parse_station_manifest_v1(&m,&s,&"00".repeat(32),&cfg,&k,&scope(),"profile-a",7).unwrap_err(),ArtifactResolveError::DigestMismatch);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn crypto_rejects_modified_manifest_when_digest_is_recomputed_but_signature_is_stale() {
        let (cfg, root) = config(true);
        let (mut manifest, envelope, _digest, public_key) = signed_fixture();
        manifest[0] ^= 1;
        let changed_digest: [u8; 32] = Sha256::digest(&manifest).into();
        assert_eq!(
            authenticate_and_parse_station_manifest_v1(
                &manifest, &envelope, &hex(&changed_digest), &cfg, &public_key,
                &scope(), "profile-a", 7,
            ).unwrap_err(),
            ArtifactResolveError::SignatureVerificationFailed
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test] fn crypto_rejects_bad_signature_and_public_key_lengths() {
        let (cfg,root)=config(true); let (m,s,d,k)=signed_fixture();
        let bad=br#"{"key_id":"release-key-1","signature_hex":"abcd"}"#;
        assert_eq!(authenticate_and_parse_station_manifest_v1(&m,bad,&hex(&d),&cfg,&k,&scope(),"profile-a",7).unwrap_err(),ArtifactResolveError::InvalidSignatureEnvelope);
        assert_eq!(authenticate_and_parse_station_manifest_v1(&m,&s,&hex(&d),&cfg,&[1,2,3],&scope(),"profile-a",7).unwrap_err(),ArtifactResolveError::InvalidPublicKey);
        std::fs::remove_dir_all(root).unwrap();
    }
}


/// Filesystem-backed production resolver. The trust root is pinned at Host
/// startup and is never supplied through Host Control IPC.
pub struct FsStationArtifactManifestResolver {
    config: TrustStoreConfig,
}

impl FsStationArtifactManifestResolver {
    pub fn new(config: TrustStoreConfig) -> Result<Self, ArtifactResolveError> {
        config.validate_trust_root()?;
        Ok(Self { config })
    }
}

#[cfg(unix)]
impl crate::host_control::TrustedManifestResolver for FsStationArtifactManifestResolver {
    fn resolve(
        &self,
        scope: &WorkerScope,
        profile_id: &str,
        manifest_id: &str,
        manifest_sha256: &str,
    ) -> Result<ResolvedPointManifest, &'static str> {
        use std::os::fd::AsRawFd;
        self.config.validate_trust_root().map_err(|e| e.as_code())?;
        validate_artifact_identifier(profile_id, "invalid_profile_id").map_err(|e| e.as_code())?;
        let directory = unix_open_manifest_directory(&self.config, scope, manifest_id)
            .map_err(|e| e.as_code())?;
        let signature_bytes = unix_read_file_at(directory.as_raw_fd(), "manifest.sig", 4 * 1024)
            .map_err(|e| e.as_code())?;
        let envelope: DetachedSignatureEnvelope = serde_json::from_slice(&signature_bytes)
            .map_err(|_| "station_manifest_signature_envelope_invalid")?;
        validate_artifact_identifier(&envelope.key_id, "invalid_signature_key_id")
            .map_err(|e| e.as_code())?;
        if !self.config.is_key_trusted(&envelope.key_id) {
            return Err("station_manifest_untrusted_signing_key");
        }
        let root = unix_secure_open_trust_root(self.config.trust_root())
            .map_err(|e| e.as_code())?;
        let keys = unix_open_child_dir(root.as_raw_fd(), "keys").map_err(|e| e.as_code())?;
        let key_name = format!("{}.pub", envelope.key_id);
        let public_key_hex = unix_read_file_at(keys.as_raw_fd(), &key_name, 64)
            .map_err(|e| e.as_code())?;
        if public_key_hex.len() != 64 || !public_key_hex.is_ascii() {
            return Err("station_manifest_public_key_invalid");
        }
        let public_key_hex = std::str::from_utf8(&public_key_hex)
            .map_err(|_| "station_manifest_public_key_invalid")?;
        if public_key_hex.bytes().any(|byte| byte.is_ascii_uppercase()) {
            return Err("station_manifest_public_key_invalid");
        }
        let public_key = decode_fixed_hex::<32>(public_key_hex)
            .map_err(|_| "station_manifest_public_key_invalid")?;
        let manifest_bytes = unix_read_file_at(
            directory.as_raw_fd(),
            "manifest.json",
            MAX_STATION_MANIFEST_BYTES,
        ).map_err(|e| e.as_code())?;
        // Zero means "validate nonzero here"; Host Control compares the
        // authenticated generation with PreparedWorkerInstance before effects.
        authenticate_and_parse_station_manifest_v1(
            &manifest_bytes,
            &signature_bytes,
            manifest_sha256,
            &self.config,
            &public_key,
            scope,
            profile_id,
            0,
        ).map_err(|e| e.as_code())
    }
}

#[cfg(windows)]
impl crate::host_control::TrustedManifestResolver for FsStationArtifactManifestResolver {
    fn resolve(
        &self,
        _scope: &WorkerScope,
        _profile_id: &str,
        _manifest_id: &str,
        _manifest_sha256: &str,
    ) -> Result<ResolvedPointManifest, &'static str> {
        // Deliberately fail closed until the HANDLE/reparse/DACL reader exists.
        Err("windows_trust_root_handle_validation_pending")
    }
}

#[cfg(not(any(unix, windows)))]
impl crate::host_control::TrustedManifestResolver for FsStationArtifactManifestResolver {
    fn resolve(
        &self,
        _scope: &WorkerScope,
        _profile_id: &str,
        _manifest_id: &str,
        _manifest_sha256: &str,
    ) -> Result<ResolvedPointManifest, &'static str> {
        Err("trust_root_platform_validation_unsupported")
    }
}

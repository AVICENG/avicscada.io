//! Strict Station Artifact parsing, cryptographic authentication and filesystem trust.
//!
//! Unix and Windows resolution use platform-native, handle-relative/no-follow
//! opens, bounded reads, security-descriptor validation and the same signature
//! and WorkerScope checks. Windows production acceptance still requires CI and
//! supported-OS filesystem validation; implementation alone is not certification.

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
    let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 || (stat.st_mode & libc::S_IFMT) != libc::S_IFDIR
    {
        return Err(ArtifactResolveError::InvalidTrustConfig(
            "trust_directory_metadata_invalid",
        ));
    }
    let euid = unsafe { libc::geteuid() };
    // Every opened directory, including ancestors of the configured root,
    // must be non-group/non-other-writable. Ancestors may be root-owned;
    // the configured trust root and its descendants must be service-owned.
    if (stat.st_mode & 0o022) != 0
        || (require_service_owner && stat.st_uid != euid)
        || (stat.st_uid != euid && stat.st_uid != 0)
    {
        return Err(ArtifactResolveError::InvalidTrustConfig(
            "trust_directory_owner_invalid",
        ));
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
        return Err(ArtifactResolveError::InvalidTrustConfig(
            "trust_directory_open_failed",
        ));
    }
    let owned = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
    unix_validate_directory_fd(owned.as_raw_fd(), require_service_owner)?;
    Ok(owned)
}

#[cfg(unix)]
fn unix_secure_open_trust_root(path: &Path) -> Result<std::os::fd::OwnedFd, ArtifactResolveError> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::path::Component;
    if !path.is_absolute() {
        return Err(ArtifactResolveError::InvalidTrustConfig(
            "trust_root_must_be_absolute",
        ));
    }
    let root_name = std::ffi::CString::new("/").expect("static path");
    let root_fd = unsafe {
        libc::open(
            root_name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if root_fd < 0 {
        return Err(ArtifactResolveError::InvalidTrustConfig(
            "trust_root_unavailable",
        ));
    }
    let mut current = unsafe { std::os::fd::OwnedFd::from_raw_fd(root_fd) };
    unix_validate_directory_fd(current.as_raw_fd(), false)?;
    let components = path.components().collect::<Vec<_>>();
    let normal_count = components
        .iter()
        .filter(|part| matches!(part, Component::Normal(_)))
        .count();
    let mut seen_normal = 0usize;
    for component in components {
        match component {
            Component::RootDir => {}
            Component::Normal(segment) => {
                seen_normal += 1;
                current =
                    unix_open_dir_at(current.as_raw_fd(), segment, seen_normal == normal_count)?;
            }
            _ => {
                return Err(ArtifactResolveError::InvalidTrustConfig(
                    "trust_root_path_component_invalid",
                ))
            }
        }
    }
    if normal_count == 0 {
        return Err(ArtifactResolveError::InvalidTrustConfig(
            "trust_root_is_filesystem_root",
        ));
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
        return Err(ArtifactResolveError::InvalidTrustConfig(
            "station_artifact_file_open_failed",
        ));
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
        return Err(ArtifactResolveError::InvalidTrustConfig(
            "station_artifact_file_metadata_invalid",
        ));
    }
    let mut file = std::fs::File::from(owned);
    let mut bytes = Vec::with_capacity((before.st_size as usize).min(max_bytes));
    std::io::Read::take(&mut file, max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            ArtifactResolveError::InvalidTrustConfig("station_artifact_file_read_failed")
        })?;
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
        return Err(ArtifactResolveError::InvalidTrustConfig(
            "station_artifact_file_changed_during_read",
        ));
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
#[allow(dead_code)]
mod windows_trust_io {
    use super::ArtifactResolveError;
    use std::ffi::c_void;
    use std::path::Path;
    use std::ptr;

    type Handle = *mut c_void;
    type Sid = *mut c_void;
    type AclPtr = *mut Acl;
    type SecurityDescriptor = *mut c_void;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER_CLASS: u32 = 1;
    const SE_FILE_OBJECT: u32 = 1;
    const OWNER_SECURITY_INFORMATION: u32 = 0x0000_0001;
    const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
    const ACL_SIZE_INFORMATION_CLASS: u32 = 2;
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;
    const OBJECT_INHERIT_ACE: u8 = 0x01;
    const CONTAINER_INHERIT_ACE: u8 = 0x02;
    const INHERIT_ONLY_ACE: u8 = 0x08;
    const INHERITED_ACE: u8 = 0x10;
    const SUPPORTED_DACL_ACE_FLAGS: u8 = 0x1f;
    const MIN_SID_HEADER_BYTES: usize = 8;
    const MAX_SID_SUB_AUTHORITIES: usize = 15;
    const SID_REVISION: u8 = 1;
    const ACL_HEADER_BYTES: usize = 8;
    const ACE_SID_OFFSET: usize = 8;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const GENERIC_EXECUTE: u32 = 0x2000_0000;
    const GENERIC_ALL: u32 = 0x1000_0000;
    const FILE_READ_DATA: u32 = 0x0001;
    const FILE_WRITE_DATA: u32 = 0x0002;
    const FILE_APPEND_DATA: u32 = 0x0004;
    const FILE_READ_EA: u32 = 0x0008;
    const FILE_WRITE_EA: u32 = 0x0010;
    const FILE_EXECUTE: u32 = 0x0020;
    const FILE_DELETE_CHILD: u32 = 0x0040;
    const FILE_READ_ATTRIBUTES: u32 = 0x0080;
    const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
    const DELETE_RIGHT: u32 = 0x0001_0000;
    const READ_CONTROL: u32 = 0x0002_0000;
    const WRITE_DAC_RIGHT: u32 = 0x0004_0000;
    const WRITE_OWNER_RIGHT: u32 = 0x0008_0000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const FILE_GENERIC_READ: u32 =
        READ_CONTROL | FILE_READ_DATA | FILE_READ_ATTRIBUTES | FILE_READ_EA | SYNCHRONIZE;
    const FILE_GENERIC_WRITE: u32 = READ_CONTROL
        | FILE_WRITE_DATA
        | FILE_APPEND_DATA
        | FILE_WRITE_ATTRIBUTES
        | FILE_WRITE_EA
        | SYNCHRONIZE;
    const FILE_GENERIC_EXECUTE: u32 =
        READ_CONTROL | FILE_EXECUTE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    const FILE_ALL_ACCESS: u32 = 0x001f_01ff;
    const FORBIDDEN_WRITE_OR_DELETE_MASK: u32 = FILE_WRITE_DATA
        | FILE_APPEND_DATA
        | FILE_WRITE_EA
        | FILE_WRITE_ATTRIBUTES
        | FILE_DELETE_CHILD
        | DELETE_RIGHT
        | WRITE_DAC_RIGHT
        | WRITE_OWNER_RIGHT;
    // On ancestor directories FILE_WRITE_DATA/FILE_APPEND_DATA mean
    // FILE_ADD_FILE/FILE_ADD_SUBDIRECTORY. They permit creating siblings but
    // do not grant rights to replace or mutate the already-open trust child.
    // The final trust root and every artifact below it keep the strict mask.
    const ANCESTOR_FORBIDDEN_WRITE_OR_DELETE_MASK: u32 =
        FORBIDDEN_WRITE_OR_DELETE_MASK & !(FILE_WRITE_DATA | FILE_APPEND_DATA);

    #[repr(C)]
    struct SidAndAttributes {
        sid: Sid,
        attributes: u32,
    }

    #[repr(C)]
    struct TokenUser {
        user: SidAndAttributes,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AceHeader {
        ace_type: u8,
        ace_flags: u8,
        ace_size: u16,
    }

    #[repr(C)]
    struct Acl {
        acl_revision: u8,
        sbz1: u8,
        acl_size: u16,
        ace_count: u16,
        sbz2: u16,
    }

    #[repr(C)]
    struct AclSizeInformation {
        ace_count: u32,
        acl_bytes_in_use: u32,
        acl_bytes_free: u32,
    }

    #[repr(C)]
    struct GenericMapping {
        generic_read: u32,
        generic_write: u32,
        generic_execute: u32,
        generic_all: u32,
    }

    const FILE_GENERIC_MAPPING: GenericMapping = GenericMapping {
        generic_read: FILE_GENERIC_READ,
        generic_write: FILE_GENERIC_WRITE,
        generic_execute: FILE_GENERIC_EXECUTE,
        generic_all: FILE_ALL_ACCESS,
    };

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *mut u16,
    }

    #[repr(C)]
    struct ObjectAttributes {
        length: u32,
        root_directory: Handle,
        object_name: *const UnicodeString,
        attributes: u32,
        security_descriptor: *const c_void,
        security_quality_of_service: *const c_void,
    }

    #[repr(C)]
    union IoStatusBlockStatus {
        status: i32,
        pointer: *mut c_void,
    }

    #[repr(C)]
    struct IoStatusBlock {
        status: IoStatusBlockStatus,
        information: usize,
    }

    #[repr(C)]
    #[derive(Default)]
    struct FileAttributeTagInfo {
        file_attributes: u32,
        reparse_tag: u32,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy, PartialEq, Eq)]
    struct FileStandardInfo {
        allocation_size: i64,
        end_of_file: i64,
        number_of_links: u32,
        delete_pending: u8,
        directory: u8,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy, PartialEq, Eq)]
    struct FileBasicInfo {
        creation_time: i64,
        last_access_time: i64,
        last_write_time: i64,
        change_time: i64,
        file_attributes: u32,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy, PartialEq, Eq)]
    struct FileIdInfo {
        volume_serial_number: u64,
        file_id: [u8; 16],
    }

    const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;
    const FILE_OPEN: u32 = 1;
    const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
    const FILE_READ_ATTRIBUTES_RIGHT: u32 = 0x0000_0080;
    const FILE_READ_DATA_RIGHT: u32 = 0x0000_0001;
    const FILE_BASIC_INFO_CLASS: u32 = 0;
    const FILE_STANDARD_INFO_CLASS: u32 = 1;
    const FILE_ID_INFO_CLASS: u32 = 18;
    const FILE_ATTRIBUTE_TAG_INFO_CLASS: u32 = 9;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    // Directory handles used during trust-root traversal deny concurrent
    // write/delete opens while still permitting readers. This pins each
    // validated ancestor against rename/replacement until traversal completes.
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_ALL: u32 = 0x0000_0007;

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtCreateFile(
            file_handle: *mut Handle,
            desired_access: u32,
            object_attributes: *const ObjectAttributes,
            io_status_block: *mut IoStatusBlock,
            allocation_size: *const i64,
            file_attributes: u32,
            share_access: u32,
            create_disposition: u32,
            create_options: u32,
            ea_buffer: *const c_void,
            ea_length: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CloseHandle(handle: Handle) -> i32;
        fn GetCurrentProcess() -> Handle;
        fn LocalFree(memory: Handle) -> Handle;
        fn GetFileInformationByHandleEx(
            file: Handle,
            information_class: u32,
            information: *mut c_void,
            buffer_size: u32,
        ) -> i32;
        fn ReadFile(
            file: Handle,
            buffer: *mut u8,
            bytes_to_read: u32,
            bytes_read: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(
            token: Handle,
            information_class: u32,
            information: *mut c_void,
            information_length: u32,
            return_length: *mut u32,
        ) -> i32;
        fn IsValidSid(sid: Sid) -> i32;
        fn GetLengthSid(sid: Sid) -> u32;
        fn EqualSid(left: Sid, right: Sid) -> i32;
        #[cfg(test)]
        fn ConvertSidToStringSidW(sid: Sid, string_sid: *mut *mut u16) -> i32;
        fn CreateWellKnownSid(sid_type: u32, domain_sid: Sid, sid: Sid, sid_size: *mut u32) -> i32;
        fn GetSecurityInfo(
            handle: Handle,
            object_type: u32,
            security_information: u32,
            owner: *mut Sid,
            group: *mut Sid,
            dacl: *mut AclPtr,
            sacl: *mut AclPtr,
            security_descriptor: *mut SecurityDescriptor,
        ) -> u32;
        fn GetAclInformation(
            acl: AclPtr,
            information: *mut c_void,
            information_length: u32,
            information_class: u32,
        ) -> i32;
        fn GetAce(acl: AclPtr, ace_index: u32, ace: *mut *mut c_void) -> i32;
        fn MapGenericMask(access_mask: *mut u32, mapping: *const GenericMapping);
        fn InitializeAcl(acl: AclPtr, acl_length: u32, acl_revision: u32) -> i32;
        fn AddAccessAllowedAce(acl: AclPtr, acl_revision: u32, access_mask: u32, sid: Sid) -> i32;
        fn AddAccessAllowedAceEx(
            acl: AclPtr,
            acl_revision: u32,
            ace_flags: u32,
            access_mask: u32,
            sid: Sid,
        ) -> i32;
    }

    /// Validate the raw configured path before translating it into a sequence
    /// of single-component HANDLE-relative opens. This is lexical validation
    /// only; it does not establish filesystem trust or replace handle checks.
    pub(super) fn validate_trust_root_path_shape(path: &Path) -> Result<(), ArtifactResolveError> {
        let value = path
            .to_str()
            .ok_or(ArtifactResolveError::InvalidTrustConfig(
                "windows_trust_root_path_not_unicode",
            ))?;
        let bytes = value.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || !matches!(bytes[2], b'\\' | b'/')
            || value.starts_with("\\\\")
            || value.contains("\\\\?\\")
            || value.contains("\\\\.\\")
            || value.chars().any(char::is_control)
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_trust_root_path_form_unsupported",
            ));
        }

        let remainder = &value[3..];
        let components = remainder
            .split(['\\', '/'])
            .filter(|component| !component.is_empty())
            .collect::<Vec<_>>();
        if components.is_empty() {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_trust_root_is_volume_root",
            ));
        }

        for component in components {
            let utf16_len = component.encode_utf16().count();
            let device_stem = component
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end_matches([' ', '.'])
                .to_ascii_uppercase();
            let reserved_device = matches!(device_stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || ["COM", "LPT"].iter().any(|prefix| {
                    device_stem.strip_prefix(*prefix).is_some_and(|suffix| {
                        matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
                    })
                });
            if component.is_empty()
                || component == "."
                || component == ".."
                || component.contains(':')
                || component.ends_with(' ')
                || component.ends_with('.')
                || utf16_len > 255
                || reserved_device
            {
                return Err(ArtifactResolveError::InvalidTrustConfig(
                    "windows_trust_root_component_invalid",
                ));
            }
        }
        Ok(())
    }

    pub(super) struct OwnedNtHandle(Handle);

    impl OwnedNtHandle {
        pub(super) fn from_raw(handle: Handle) -> Result<Self, ArtifactResolveError> {
            if handle.is_null() || handle as isize == -1 {
                return Err(ArtifactResolveError::InvalidTrustConfig(
                    "windows_invalid_native_handle",
                ));
            }
            Ok(Self(handle))
        }

        pub(super) fn raw(&self) -> Handle {
            self.0
        }
    }

    impl Drop for OwnedNtHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 as isize != -1 {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn native_open_component(
        parent: Handle,
        name: &[u16],
    ) -> Result<OwnedNtHandle, ArtifactResolveError> {
        let byte_len = name
            .len()
            .checked_mul(std::mem::size_of::<u16>())
            .filter(|length| *length <= u16::MAX as usize)
            .ok_or(ArtifactResolveError::InvalidTrustConfig(
                "windows_native_path_component_too_long",
            ))?;
        if name.is_empty() || name.contains(&0) {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_native_path_component_invalid",
            ));
        }

        let name_string = UnicodeString {
            length: byte_len as u16,
            maximum_length: byte_len as u16,
            buffer: name.as_ptr() as *mut u16,
        };
        let attributes = ObjectAttributes {
            length: std::mem::size_of::<ObjectAttributes>() as u32,
            root_directory: parent,
            object_name: &name_string,
            // ObjectName is exactly one validated component, so there are no
            // intermediate path segments; FILE_OPEN_REPARSE_POINT opens the
            // final reparse object itself for the explicit tag rejection below.
            attributes: OBJ_CASE_INSENSITIVE,
            security_descriptor: ptr::null(),
            security_quality_of_service: ptr::null(),
        };
        let mut io_status: IoStatusBlock = unsafe { std::mem::zeroed() };
        let mut raw_handle: Handle = ptr::null_mut();
        let status = unsafe {
            NtCreateFile(
                &mut raw_handle,
                FILE_READ_ATTRIBUTES_RIGHT | READ_CONTROL | SYNCHRONIZE,
                &attributes,
                &mut io_status,
                ptr::null(),
                0,
                FILE_SHARE_READ,
                FILE_OPEN,
                FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
                ptr::null(),
                0,
            )
        };
        if status < 0 {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_handle_relative_open_failed",
            ));
        }
        let handle = OwnedNtHandle::from_raw(raw_handle)?;
        let mut tag_info = FileAttributeTagInfo::default();
        if unsafe {
            GetFileInformationByHandleEx(
                handle.raw(),
                FILE_ATTRIBUTE_TAG_INFO_CLASS,
                (&mut tag_info as *mut FileAttributeTagInfo).cast(),
                std::mem::size_of::<FileAttributeTagInfo>() as u32,
            )
        } == 0
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_handle_attribute_query_failed",
            ));
        }
        if (tag_info.file_attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_reparse_point_rejected",
            ));
        }
        if (tag_info.file_attributes & FILE_ATTRIBUTE_DIRECTORY) == 0 {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_trust_path_component_not_directory",
            ));
        }
        Ok(handle)
    }

    fn open_trusted_child_directory(
        parent: Handle,
        name: &str,
    ) -> Result<OwnedNtHandle, ArtifactResolveError> {
        let encoded = name.encode_utf16().collect::<Vec<_>>();
        let child = native_open_component(parent, &encoded)?;
        verify_handle_security(child.raw())?;
        Ok(child)
    }

    fn query_handle_info<T: Default>(
        handle: Handle,
        information_class: u32,
    ) -> Result<T, ArtifactResolveError> {
        let mut info = T::default();
        if unsafe {
            GetFileInformationByHandleEx(
                handle,
                information_class,
                (&mut info as *mut T).cast(),
                std::mem::size_of::<T>() as u32,
            )
        } == 0
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_file_metadata_query_failed",
            ));
        }
        Ok(info)
    }

    fn open_trusted_file_handle(
        parent: Handle,
        name: &str,
    ) -> Result<OwnedNtHandle, ArtifactResolveError> {
        if name.is_empty()
            || name.chars().any(|ch| matches!(ch, '\\' | '/' | ':'))
            || name == "."
            || name == ".."
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_artifact_filename_invalid",
            ));
        }
        let encoded = name.encode_utf16().collect::<Vec<_>>();
        let byte_len = encoded
            .len()
            .checked_mul(std::mem::size_of::<u16>())
            .filter(|length| *length <= u16::MAX as usize)
            .ok_or(ArtifactResolveError::InvalidTrustConfig(
                "windows_artifact_filename_too_long",
            ))?;
        let name_string = UnicodeString {
            length: byte_len as u16,
            maximum_length: byte_len as u16,
            buffer: encoded.as_ptr() as *mut u16,
        };
        let attributes = ObjectAttributes {
            length: std::mem::size_of::<ObjectAttributes>() as u32,
            root_directory: parent,
            object_name: &name_string,
            attributes: OBJ_CASE_INSENSITIVE,
            security_descriptor: ptr::null(),
            security_quality_of_service: ptr::null(),
        };
        let mut io_status: IoStatusBlock = unsafe { std::mem::zeroed() };
        let mut raw_handle: Handle = ptr::null_mut();
        let status = unsafe {
            NtCreateFile(
                &mut raw_handle,
                FILE_READ_DATA_RIGHT | FILE_READ_ATTRIBUTES_RIGHT | READ_CONTROL | SYNCHRONIZE,
                &attributes,
                &mut io_status,
                ptr::null(),
                0,
                0,
                FILE_OPEN,
                FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
                ptr::null(),
                0,
            )
        };
        if status < 0 {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_artifact_file_open_failed",
            ));
        }
        let file = OwnedNtHandle::from_raw(raw_handle)?;
        let tag: FileAttributeTagInfo =
            query_handle_info(file.raw(), FILE_ATTRIBUTE_TAG_INFO_CLASS)?;
        if (tag.file_attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
            || (tag.file_attributes & FILE_ATTRIBUTE_DIRECTORY) != 0
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_artifact_file_type_invalid",
            ));
        }
        Ok(file)
    }

    pub(super) fn read_trusted_file_at(
        parent: Handle,
        name: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, ArtifactResolveError> {
        let file = open_trusted_file_handle(parent, name)?;
        let before: FileStandardInfo = query_handle_info(file.raw(), FILE_STANDARD_INFO_CLASS)?;
        let basic_before: FileBasicInfo = query_handle_info(file.raw(), FILE_BASIC_INFO_CLASS)?;
        let id_before: FileIdInfo = query_handle_info(file.raw(), FILE_ID_INFO_CLASS)?;
        if before.delete_pending != 0
            || before.directory != 0
            || before.number_of_links != 1
            || before.end_of_file < 0
            || before.end_of_file as u128 > max_bytes as u128
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_artifact_file_metadata_invalid",
            ));
        }
        verify_handle_security(file.raw())?;

        let expected = before.end_of_file as usize;
        let mut bytes = vec![0u8; expected];
        let mut offset = 0usize;
        while offset < expected {
            let remaining = expected - offset;
            let request = remaining.min(u32::MAX as usize) as u32;
            let mut received = 0u32;
            if unsafe {
                ReadFile(
                    file.raw(),
                    bytes.as_mut_ptr().add(offset),
                    request,
                    &mut received,
                    ptr::null_mut(),
                )
            } == 0
                || received == 0
                || received > request
            {
                return Err(ArtifactResolveError::InvalidTrustConfig(
                    "windows_artifact_file_read_failed",
                ));
            }
            offset = offset.checked_add(received as usize).ok_or(
                ArtifactResolveError::InvalidTrustConfig(
                    "windows_artifact_file_read_length_overflow",
                ),
            )?;
        }
        let mut extra = [0u8; 1];
        let mut extra_read = 0u32;
        if unsafe {
            ReadFile(
                file.raw(),
                extra.as_mut_ptr(),
                1,
                &mut extra_read,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_artifact_file_read_failed",
            ));
        }
        if extra_read != 0 {
            return Err(ArtifactResolveError::ManifestTooLarge);
        }

        let after: FileStandardInfo = query_handle_info(file.raw(), FILE_STANDARD_INFO_CLASS)?;
        let basic_after: FileBasicInfo = query_handle_info(file.raw(), FILE_BASIC_INFO_CLASS)?;
        let id_after: FileIdInfo = query_handle_info(file.raw(), FILE_ID_INFO_CLASS)?;
        if before != after
            || id_before != id_after
            || basic_before.creation_time != basic_after.creation_time
            || basic_before.last_write_time != basic_after.last_write_time
            || basic_before.change_time != basic_after.change_time
            || basic_before.file_attributes != basic_after.file_attributes
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_artifact_file_changed_during_read",
            ));
        }
        Ok(bytes)
    }

    pub(super) fn open_manifest_directory(
        config: &super::TrustStoreConfig,
        scope: &super::WorkerScope,
        manifest_id: &str,
    ) -> Result<OwnedNtHandle, ArtifactResolveError> {
        for (value, code) in [
            (scope.installation_id.as_str(), "invalid_installation_id"),
            (scope.project_id.as_str(), "invalid_project_id"),
            (scope.station_id.as_str(), "invalid_station_id"),
            (manifest_id, "invalid_manifest_id"),
        ] {
            super::validate_artifact_identifier(value, code)?;
        }
        let root = open_trust_root_directory(config.trust_root())?;
        let artifacts = open_trusted_child_directory(root.raw(), "station-artifacts")?;
        let installation = open_trusted_child_directory(artifacts.raw(), &scope.installation_id)?;
        let project = open_trusted_child_directory(installation.raw(), &scope.project_id)?;
        let station = open_trusted_child_directory(project.raw(), &scope.station_id)?;
        open_trusted_child_directory(station.raw(), manifest_id)
    }

    pub(super) fn open_keys_directory(
        config: &super::TrustStoreConfig,
    ) -> Result<OwnedNtHandle, ArtifactResolveError> {
        let root = open_trust_root_directory(config.trust_root())?;
        open_trusted_child_directory(root.raw(), "keys")
    }

    fn volume_root_nt_path(drive: char) -> String {
        format!("\\??\\{}:\\", drive)
    }

    pub(super) fn open_trust_root_directory(
        path: &Path,
    ) -> Result<OwnedNtHandle, ArtifactResolveError> {
        validate_trust_root_path_shape(path)?;
        let value = path
            .to_str()
            .ok_or(ArtifactResolveError::InvalidTrustConfig(
                "windows_trust_root_path_not_unicode",
            ))?;
        let drive = value.as_bytes()[0] as char;
        let volume_root = volume_root_nt_path(drive);
        let root_utf16 = volume_root.encode_utf16().collect::<Vec<_>>();
        let byte_len = root_utf16.len() * std::mem::size_of::<u16>();
        let root_name = UnicodeString {
            length: byte_len as u16,
            maximum_length: byte_len as u16,
            buffer: root_utf16.as_ptr() as *mut u16,
        };
        let attributes = ObjectAttributes {
            length: std::mem::size_of::<ObjectAttributes>() as u32,
            root_directory: ptr::null_mut(),
            object_name: &root_name,
            // The initial DOS drive mapping (`\\??\\C:`) is a system symbolic link;
            // resolve that one trusted namespace hop, then reject reparse points
            // on the opened volume-root HANDLE and every HANDLE-relative child.
            attributes: OBJ_CASE_INSENSITIVE,
            security_descriptor: ptr::null(),
            security_quality_of_service: ptr::null(),
        };
        let mut io_status: IoStatusBlock = unsafe { std::mem::zeroed() };
        let mut raw_handle: Handle = ptr::null_mut();
        let status = unsafe {
            NtCreateFile(
                &mut raw_handle,
                FILE_READ_ATTRIBUTES_RIGHT | READ_CONTROL | SYNCHRONIZE,
                &attributes,
                &mut io_status,
                ptr::null(),
                0,
                FILE_SHARE_READ,
                FILE_OPEN,
                FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
                ptr::null(),
                0,
            )
        };
        if status < 0 {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_volume_root_open_failed",
            ));
        }
        let mut current = OwnedNtHandle::from_raw(raw_handle)?;
        // Keep every ancestor HANDLE alive until the final trust-root HANDLE
        // has been opened and validated. Releasing a parent early would allow
        // a concurrent rename/replacement of that ancestor during traversal.
        let mut ancestor_handles: Vec<OwnedNtHandle> = Vec::new();
        let mut root_info = FileAttributeTagInfo::default();
        if unsafe {
            GetFileInformationByHandleEx(
                current.raw(),
                FILE_ATTRIBUTE_TAG_INFO_CLASS,
                (&mut root_info as *mut FileAttributeTagInfo).cast(),
                std::mem::size_of::<FileAttributeTagInfo>() as u32,
            )
        } == 0
            || (root_info.file_attributes & FILE_ATTRIBUTE_DIRECTORY) == 0
            || (root_info.file_attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_volume_root_metadata_invalid",
            ));
        }

        // Validate the volume root and every ancestor on the configured path.
        // Ancestors may be owned by the service, LocalSystem, or Administrators,
        // but their DACL must still reject write/delete grants to all other SIDs.
        verify_ancestor_handle_security(current.raw())?;
        for component in value[3..].split(['\\', '/']) {
            if component.is_empty() {
                continue;
            }
            let name = component.encode_utf16().collect::<Vec<_>>();
            let child = native_open_component(current.raw(), &name)?;
            verify_ancestor_handle_security(child.raw())?;
            ancestor_handles.push(current);
            current = child;
        }
        // The configured trust root itself has the stricter service-owner policy.
        verify_handle_security(current.raw())?;
        // Drop ancestors only after the final root has passed all checks.
        drop(ancestor_handles);
        Ok(current)
    }

    struct OwnedWin32Handle(Handle);

    impl Drop for OwnedWin32Handle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 as isize != -1 {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    struct OwnedSecurityDescriptor(SecurityDescriptor);

    impl Drop for OwnedSecurityDescriptor {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(self.0);
                }
            }
        }
    }

    struct AlignedBuffer {
        words: Vec<usize>,
        byte_len: usize,
    }

    impl AlignedBuffer {
        fn new(byte_len: usize) -> Self {
            let word_size = std::mem::size_of::<usize>();
            Self {
                words: vec![0; byte_len.div_ceil(word_size).max(1)],
                byte_len,
            }
        }

        fn as_mut_ptr(&mut self) -> *mut u8 {
            self.words.as_mut_ptr().cast()
        }

        fn as_ptr(&self) -> *const u8 {
            self.words.as_ptr().cast()
        }
    }

    pub(super) struct ProcessUserSid {
        buffer: AlignedBuffer,
        offset: usize,
        length: usize,
    }

    impl ProcessUserSid {
        pub(super) fn as_ptr(&self) -> Sid {
            unsafe { self.buffer.as_ptr().add(self.offset) as Sid }
        }

        #[cfg(test)]
        fn bytes(&self) -> &[u8] {
            unsafe {
                std::slice::from_raw_parts(self.buffer.as_ptr().add(self.offset), self.length)
            }
        }
    }

    fn validate_sid_bytes(bytes: &[u8]) -> Result<usize, ArtifactResolveError> {
        if bytes.len() < MIN_SID_HEADER_BYTES || bytes[0] != SID_REVISION {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_sid_header_invalid",
            ));
        }
        let count = bytes[1] as usize;
        if count > MAX_SID_SUB_AUTHORITIES {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_sid_sub_authority_count_invalid",
            ));
        }
        let required =
            MIN_SID_HEADER_BYTES
                .checked_add(count.checked_mul(4).ok_or(
                    ArtifactResolveError::InvalidTrustConfig("windows_sid_length_overflow"),
                )?)
                .ok_or(ArtifactResolveError::InvalidTrustConfig(
                    "windows_sid_length_overflow",
                ))?;
        if required > bytes.len() {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_sid_truncated",
            ));
        }
        Ok(required)
    }

    pub(super) fn current_process_user_sid() -> Result<ProcessUserSid, ArtifactResolveError> {
        let mut token: Handle = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0
            || token.is_null()
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_process_token_unavailable",
            ));
        }
        let token = OwnedWin32Handle(token);
        let mut needed = 0u32;
        unsafe {
            let _ = GetTokenInformation(token.0, TOKEN_USER_CLASS, ptr::null_mut(), 0, &mut needed);
        }
        let minimum = std::mem::size_of::<TokenUser>() + MIN_SID_HEADER_BYTES;
        if (needed as usize) < minimum || needed > 4096 {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_token_user_size_invalid",
            ));
        }
        let mut buffer = AlignedBuffer::new(needed as usize);
        let mut returned = 0u32;
        if unsafe {
            GetTokenInformation(
                token.0,
                TOKEN_USER_CLASS,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut returned,
            )
        } == 0
            || returned as usize > needed as usize
            || (returned as usize) < minimum
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_token_user_query_failed",
            ));
        }
        buffer.byte_len = returned as usize;
        if std::mem::size_of::<TokenUser>() > buffer.byte_len {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_token_user_header_truncated",
            ));
        }
        let token_user = unsafe { &*(buffer.as_ptr().cast::<TokenUser>()) };
        let sid_addr = token_user.user.sid as usize;
        let base_addr = buffer.as_ptr() as usize;
        let end_addr = base_addr.checked_add(buffer.byte_len).ok_or(
            ArtifactResolveError::InvalidTrustConfig("windows_token_user_bounds_overflow"),
        )?;
        let sid_header_end = sid_addr.checked_add(MIN_SID_HEADER_BYTES).ok_or(
            ArtifactResolveError::InvalidTrustConfig("windows_token_user_sid_bounds_overflow"),
        )?;
        if token_user.user.sid.is_null()
            || sid_addr < base_addr + std::mem::size_of::<TokenUser>()
            || sid_header_end > end_addr
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_token_user_sid_header_out_of_bounds",
            ));
        }
        let offset = sid_addr - base_addr;
        let available = &unsafe {
            std::slice::from_raw_parts(buffer.as_ptr().add(offset), buffer.byte_len - offset)
        };
        let sid_len = validate_sid_bytes(available)?;
        if unsafe { IsValidSid(token_user.user.sid) } == 0
            || unsafe { GetLengthSid(token_user.user.sid) } as usize != sid_len
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_token_user_sid_invalid",
            ));
        }
        Ok(ProcessUserSid {
            buffer,
            offset,
            length: sid_len,
        })
    }

    fn well_known_sid(sid_type: u32) -> Result<AlignedBuffer, ArtifactResolveError> {
        let capacity = MIN_SID_HEADER_BYTES + MAX_SID_SUB_AUTHORITIES * 4;
        let mut buffer = AlignedBuffer::new(capacity);
        let mut size = capacity as u32;
        if unsafe {
            CreateWellKnownSid(
                sid_type,
                ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        } == 0
            || size as usize > capacity
            || (size as usize) < MIN_SID_HEADER_BYTES
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_well_known_sid_failed",
            ));
        }
        buffer.byte_len = size as usize;
        let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr(), buffer.byte_len) };
        let expected = validate_sid_bytes(bytes)?;
        if expected != buffer.byte_len || unsafe { IsValidSid(buffer.as_mut_ptr().cast()) } == 0 {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_well_known_sid_invalid",
            ));
        }
        Ok(buffer)
    }

    fn trusted_installer_sid() -> Result<AlignedBuffer, ArtifactResolveError> {
        // NT SERVICE\\TrustedInstaller (S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464).
        let bytes: [u8; 32] = [
            1, 6, 0, 0, 0, 0, 0, 5, 0x50, 0, 0, 0, 0xb5, 0x89, 0xfb, 0x38, 0x19, 0x84, 0xc2, 0xcb,
            0x5c, 0x6c, 0x23, 0x6d, 0x57, 0x00, 0x77, 0x6e, 0xc0, 0x02, 0x64, 0x87,
        ];
        let mut buffer = AlignedBuffer::new(bytes.len());
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), buffer.as_mut_ptr(), bytes.len()) };
        buffer.byte_len = bytes.len();
        if validate_sid_bytes(&bytes)? != bytes.len()
            || unsafe { IsValidSid(buffer.as_mut_ptr().cast()) } == 0
            || unsafe { GetLengthSid(buffer.as_mut_ptr().cast()) } as usize != bytes.len()
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_trusted_installer_sid_invalid",
            ));
        }
        Ok(buffer)
    }

    fn validate_owner_sid(owner: Sid, expected: Sid) -> Result<(), ArtifactResolveError> {
        if owner.is_null() || expected.is_null() {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_owner_sid_invalid",
            ));
        }
        // GetSecurityInfo returns owner inside its allocated descriptor. Read
        // the fixed SID header first, bound the complete sub-authority extent,
        // and only then call the native SID routines.
        let header =
            unsafe { std::slice::from_raw_parts(owner.cast::<u8>(), MIN_SID_HEADER_BYTES) };
        let count = header[1] as usize;
        if header[0] != SID_REVISION || count > MAX_SID_SUB_AUTHORITIES {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_owner_sid_header_invalid",
            ));
        }
        let length = MIN_SID_HEADER_BYTES + count * 4;
        let bytes = unsafe { std::slice::from_raw_parts(owner.cast::<u8>(), length) };
        if validate_sid_bytes(bytes)? != length
            || unsafe { IsValidSid(owner) } == 0
            || unsafe { GetLengthSid(owner) } as usize != length
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_owner_sid_invalid",
            ));
        }
        if !sid_equal_bounded(owner, expected) {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_trust_object_owner_mismatch",
            ));
        }
        Ok(())
    }

    fn sid_equal_bounded(left: Sid, right: Sid) -> bool {
        if left.is_null() || right.is_null() {
            return false;
        }
        // Both pointers originate from the current token or CreateWellKnownSid
        // buffers, whose complete SID lengths were validated before this call.
        unsafe { EqualSid(left, right) != 0 }
    }

    fn map_file_rights(mask: u32) -> u32 {
        let mut mapped = mask;
        unsafe {
            MapGenericMask(&mut mapped, &FILE_GENERIC_MAPPING);
        }
        mapped
    }

    fn ace_rank(ace_type: u8, ace_flags: u8) -> Result<u8, ArtifactResolveError> {
        // Standard DACL ACEs support only inheritance flags. Audit and
        // unknown flag bits are not meaningful here and fail closed.
        if ace_flags & !SUPPORTED_DACL_ACE_FLAGS != 0 {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_acl_ace_flags_unsupported",
            ));
        }
        let inherited = ace_flags & INHERITED_ACE != 0;
        match (inherited, ace_type) {
            (false, ACCESS_DENIED_ACE_TYPE) => Ok(0),
            (false, ACCESS_ALLOWED_ACE_TYPE) => Ok(1),
            (true, ACCESS_DENIED_ACE_TYPE) => Ok(2),
            (true, ACCESS_ALLOWED_ACE_TYPE) => Ok(3),
            _ => Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_acl_ace_type_unsupported",
            )),
        }
    }

    fn validate_ace_bounds_and_order(
        ace_type: u8,
        ace_flags: u8,
        ace_size: usize,
        remaining_bytes: usize,
        previous_rank: &mut Option<u8>,
    ) -> Result<(), ArtifactResolveError> {
        if ace_size < ACE_SID_OFFSET + MIN_SID_HEADER_BYTES || ace_size > remaining_bytes {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_acl_ace_size_invalid",
            ));
        }
        let rank = ace_rank(ace_type, ace_flags)?;
        if previous_rank.is_some_and(|previous| rank < previous) {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_acl_noncanonical_ace_order",
            ));
        }
        *previous_rank = Some(rank);
        Ok(())
    }

    #[cfg(test)]
    fn is_forbidden_broad_principal(mask: u32, is_broad_principal: bool) -> bool {
        is_forbidden_broad_principal_with_mask(
            mask,
            is_broad_principal,
            FORBIDDEN_WRITE_OR_DELETE_MASK,
        )
    }

    fn is_forbidden_broad_principal_with_mask(
        mask: u32,
        is_broad_principal: bool,
        forbidden_mask: u32,
    ) -> bool {
        is_broad_principal && (map_file_rights(mask) & forbidden_mask) != 0
    }

    #[derive(Clone, Copy)]
    struct DaclSidSet {
        process: Sid,
        system: Sid,
        admins: Sid,
        users: Sid,
        world: Sid,
        trusted_installer: Sid,
    }

    fn validate_dacl(
        dacl: AclPtr,
        process_sid: Sid,
        system_sid: Sid,
        admins_sid: Sid,
        users_sid: Sid,
        world_sid: Sid,
        trusted_installer_sid: Sid,
    ) -> Result<(), ArtifactResolveError> {
        validate_dacl_with_mask(
            dacl,
            DaclSidSet {
                process: process_sid,
                system: system_sid,
                admins: admins_sid,
                users: users_sid,
                world: world_sid,
                trusted_installer: trusted_installer_sid,
            },
            FORBIDDEN_WRITE_OR_DELETE_MASK,
        )
    }

    fn validate_ancestor_dacl(
        dacl: AclPtr,
        process_sid: Sid,
        system_sid: Sid,
        admins_sid: Sid,
        users_sid: Sid,
        world_sid: Sid,
        trusted_installer_sid: Sid,
    ) -> Result<(), ArtifactResolveError> {
        validate_dacl_with_mask(
            dacl,
            DaclSidSet {
                process: process_sid,
                system: system_sid,
                admins: admins_sid,
                users: users_sid,
                world: world_sid,
                trusted_installer: trusted_installer_sid,
            },
            ANCESTOR_FORBIDDEN_WRITE_OR_DELETE_MASK,
        )
    }

    fn validate_dacl_with_mask(
        dacl: AclPtr,
        sids: DaclSidSet,
        forbidden_mask: u32,
    ) -> Result<(), ArtifactResolveError> {
        if dacl.is_null() {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_null_dacl_rejected",
            ));
        }
        let mut info: AclSizeInformation = unsafe { std::mem::zeroed() };
        if unsafe {
            GetAclInformation(
                dacl,
                (&mut info as *mut AclSizeInformation).cast(),
                std::mem::size_of::<AclSizeInformation>() as u32,
                ACL_SIZE_INFORMATION_CLASS,
            )
        } == 0
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_acl_info_failed",
            ));
        }
        if info.ace_count == 0
            || (info.acl_bytes_in_use as usize) < ACL_HEADER_BYTES
            || info.acl_bytes_in_use as usize > unsafe { (*dacl).acl_size as usize }
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_acl_size_invalid",
            ));
        }
        let acl_base = dacl as usize;
        let acl_end = acl_base.checked_add(info.acl_bytes_in_use as usize).ok_or(
            ArtifactResolveError::InvalidTrustConfig("windows_acl_bounds_overflow"),
        )?;
        let mut previous_rank = None;
        for index in 0..info.ace_count {
            let mut raw_ace: *mut c_void = ptr::null_mut();
            if unsafe { GetAce(dacl, index, &mut raw_ace) } == 0 || raw_ace.is_null() {
                return Err(ArtifactResolveError::InvalidTrustConfig(
                    "windows_get_ace_failed",
                ));
            }
            let ace_addr = raw_ace as usize;
            let header_end = ace_addr
                .checked_add(std::mem::size_of::<AceHeader>())
                .ok_or(ArtifactResolveError::InvalidTrustConfig(
                    "windows_ace_bounds_overflow",
                ))?;
            if ace_addr < acl_base + ACL_HEADER_BYTES || header_end > acl_end {
                return Err(ArtifactResolveError::InvalidTrustConfig(
                    "windows_ace_header_out_of_bounds",
                ));
            }
            let header = unsafe { ptr::read_unaligned(raw_ace.cast::<AceHeader>()) };
            let ace_size = header.ace_size as usize;
            let ace_end =
                ace_addr
                    .checked_add(ace_size)
                    .ok_or(ArtifactResolveError::InvalidTrustConfig(
                        "windows_ace_bounds_overflow",
                    ))?;
            if ace_end > acl_end {
                return Err(ArtifactResolveError::InvalidTrustConfig(
                    "windows_ace_out_of_bounds",
                ));
            }
            validate_ace_bounds_and_order(
                header.ace_type,
                header.ace_flags,
                ace_size,
                acl_end - ace_addr,
                &mut previous_rank,
            )?;
            let mask = unsafe { ptr::read_unaligned((raw_ace as *const u8).add(4).cast::<u32>()) };
            let sid_ptr = unsafe { (raw_ace as *mut u8).add(ACE_SID_OFFSET).cast::<c_void>() };
            let sid_available = ace_size - ACE_SID_OFFSET;
            let sid_header =
                unsafe { std::slice::from_raw_parts(sid_ptr.cast::<u8>(), sid_available) };
            let sid_len = validate_sid_bytes(sid_header)?;
            if unsafe { IsValidSid(sid_ptr) } == 0
                || unsafe { GetLengthSid(sid_ptr) } as usize != sid_len
            {
                return Err(ArtifactResolveError::InvalidTrustConfig(
                    "windows_ace_sid_invalid",
                ));
            }
            // INHERIT_ONLY ACEs do not grant rights on this object. Every
            // descendant is opened and checked independently, where Windows
            // has already applied inheritance and creator-owner substitution.
            if header.ace_flags & INHERIT_ONLY_ACE != 0 {
                continue;
            }
            if header.ace_type == ACCESS_ALLOWED_ACE_TYPE {
                let mapped_mask = map_file_rights(mask);
                let grants_write_or_delete = (mapped_mask & forbidden_mask) != 0;
                let trusted_write_principal = sid_equal_bounded(sid_ptr, sids.process)
                    || sid_equal_bounded(sid_ptr, sids.system)
                    || sid_equal_bounded(sid_ptr, sids.admins)
                    || sid_equal_bounded(sid_ptr, sids.trusted_installer);

                // Do not blacklist only Everyone/BUILTIN\\Users: a custom SID
                // (including a local or domain account) can receive the same
                // write/delete rights. Any principal outside the explicit
                // service/System/Administrators allowlist must be read-only.
                if grants_write_or_delete && !trusted_write_principal {
                    #[cfg(test)]
                    eprintln!(
                        "AVIC ACL rejected ACE: index={}, type={}, size={}, sid={}, process={}, system={}, admins={}, trusted_installer={}, mask={:#010x}, mapped_mask={:#010x}, flags={:#04x}, process_match={}, system_match={}, admins_match={}, trusted_installer_match={}",
                        index,
                        header.ace_type,
                        ace_size,
                        sid_string_for_test(sid_ptr),
                        sid_string_for_test(sids.process),
                        sid_string_for_test(sids.system),
                        sid_string_for_test(sids.admins),
                        sid_string_for_test(sids.trusted_installer),
                        mask,
                        mapped_mask,
                        header.ace_flags,
                        sid_equal_bounded(sid_ptr, sids.process),
                        sid_equal_bounded(sid_ptr, sids.system),
                        sid_equal_bounded(sid_ptr, sids.admins),
                        sid_equal_bounded(sid_ptr, sids.trusted_installer),
                    );
                    return Err(ArtifactResolveError::InvalidTrustConfig(
                        "windows_acl_untrusted_principal_write_access",
                    ));
                }

                // Keep explicit broad-principal detection as a stable,
                // more-specific diagnostic for the common insecure ACL case.
                let broad = sid_equal_bounded(sid_ptr, sids.users)
                    || sid_equal_bounded(sid_ptr, sids.world);
                if is_forbidden_broad_principal_with_mask(mask, broad, forbidden_mask) {
                    return Err(ArtifactResolveError::InvalidTrustConfig(
                        "windows_acl_broad_principal_write_access",
                    ));
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn secure_test_directory(path: &Path) {
        use std::process::Command;

        let process_sid = current_process_user_sid().expect("test process SID must be available");
        let process_sid = sid_string_for_test(process_sid.as_ptr());
        assert!(
            !process_sid.starts_with('<'),
            "could not resolve test process SID"
        );
        let inheritance = Command::new("icacls.exe")
            .arg(path)
            .arg("/inheritance:r")
            .output()
            .expect("icacls.exe must be available on the Windows test runner");
        assert!(
            inheritance.status.success(),
            "could not disable inherited test ACLs: {}",
            String::from_utf8_lossy(&inheritance.stderr)
        );
        // Windows CI runners may expose an explicit Authenticated Users
        // append ACE on the temp root even after inheritance is disabled.
        // Remove that grant from this test-only trust fixture; production
        // validation continues to reject the same ACE on real artifacts.
        let remove_authenticated_users = Command::new("icacls.exe")
            .arg(path)
            .args(["/remove:g", "*S-1-5-11"])
            .output()
            .expect("icacls.exe must be available on the Windows test runner");
        assert!(
            remove_authenticated_users.status.success(),
            "could not remove Authenticated Users from test trust ACL: {}",
            String::from_utf8_lossy(&remove_authenticated_users.stderr)
        );
        for grant in [
            format!("*{process_sid}:(OI)(CI)F"),
            "*S-1-5-18:(OI)(CI)F".to_owned(),
            "*S-1-5-32-544:(OI)(CI)F".to_owned(),
        ] {
            let output = Command::new("icacls.exe")
                .arg(path)
                .args(["/grant:r", &grant])
                .output()
                .expect("icacls.exe must be available on the Windows test runner");
            assert!(
                output.status.success(),
                "could not grant protected test ACL {grant}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let effective_acl = Command::new("icacls.exe")
            .arg(path)
            .output()
            .expect("icacls.exe must be available on the Windows test runner");
        assert!(
            effective_acl.status.success(),
            "could not inspect protected test ACL: {}",
            String::from_utf8_lossy(&effective_acl.stderr)
        );
        eprintln!(
            "AVIC test trust fixture ACL {}: {}",
            path.display(),
            String::from_utf8_lossy(&effective_acl.stdout)
        );
    }

    pub(super) fn verify_handle_security(handle: Handle) -> Result<(), ArtifactResolveError> {
        if handle.is_null() || handle as isize == -1 {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_invalid_security_handle",
            ));
        }
        let process_sid = current_process_user_sid()?;
        // WELL_KNOWN_SID_TYPE: LocalSystem=22, BuiltinAdministrators=26,
        // BuiltinUsers=27, World=1. TrustedInstaller is a fixed service SID.
        let mut system = well_known_sid(22)?;
        let mut admins = well_known_sid(26)?;
        let mut users = well_known_sid(27)?;
        let mut world = well_known_sid(1)?;
        let mut trusted_installer = trusted_installer_sid()?;

        let mut owner: Sid = ptr::null_mut();
        let mut dacl: AclPtr = ptr::null_mut();
        let mut descriptor: SecurityDescriptor = ptr::null_mut();
        let status = unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != 0 || descriptor.is_null() {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_get_security_info_failed",
            ));
        }
        let _descriptor = OwnedSecurityDescriptor(descriptor);
        // Administrators is already an explicit trusted write principal in
        // the protected DACL policy. Elevated service runners may create roots
        // with BUILTIN\\Administrators as owner and lack privilege to rewrite it.
        if validate_owner_sid(owner, process_sid.as_ptr()).is_err()
            && validate_owner_sid(owner, admins.as_mut_ptr().cast()).is_err()
            && validate_owner_sid(owner, trusted_installer.as_mut_ptr().cast()).is_err()
        {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_trust_object_owner_mismatch",
            ));
        }
        validate_dacl(
            dacl,
            process_sid.as_ptr(),
            system.as_mut_ptr().cast(),
            admins.as_mut_ptr().cast(),
            users.as_mut_ptr().cast(),
            world.as_mut_ptr().cast(),
            trusted_installer.as_mut_ptr().cast(),
        )
    }

    #[cfg(test)]
    fn sid_string_for_test(sid: Sid) -> String {
        if sid.is_null() {
            return "<null>".to_owned();
        }
        let mut text: *mut u16 = ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 || text.is_null() {
            return "<sid-conversion-failed>".to_owned();
        }
        let mut length = 0usize;
        unsafe {
            while *text.add(length) != 0 {
                length += 1;
            }
        }
        let value = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
        unsafe { LocalFree(text.cast()) };
        value
    }

    fn validate_ancestor_owner_sid(
        owner: Sid,
        process_sid: Sid,
        system_sid: Sid,
        admins_sid: Sid,
        trusted_installer_sid: Sid,
    ) -> Result<(), ArtifactResolveError> {
        if owner.is_null()
            || (validate_owner_sid(owner, process_sid).is_err()
                && validate_owner_sid(owner, system_sid).is_err()
                && validate_owner_sid(owner, admins_sid).is_err()
                && validate_owner_sid(owner, trusted_installer_sid).is_err())
        {
            #[cfg(test)]
            eprintln!(
                "AVIC Windows trust ancestor owner rejected: owner={}, process={}, system={}, admins={}, trusted_installer={}",
                sid_string_for_test(owner),
                sid_string_for_test(process_sid),
                sid_string_for_test(system_sid),
                sid_string_for_test(admins_sid),
                sid_string_for_test(trusted_installer_sid),
            );
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_trust_ancestor_owner_invalid",
            ));
        }
        Ok(())
    }

    fn verify_ancestor_handle_security(handle: Handle) -> Result<(), ArtifactResolveError> {
        if handle.is_null() || handle as isize == -1 {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_invalid_security_handle",
            ));
        }
        let process_sid = current_process_user_sid()?;
        // Ancestors on a standard Windows installation may be owned by
        // LocalSystem, Builtin Administrators, or TrustedInstaller rather than
        // the AVIC service. These owners never relax the DACL write-access checks.
        let mut system = well_known_sid(22)?;
        let mut admins = well_known_sid(26)?;
        let mut users = well_known_sid(27)?;
        let mut world = well_known_sid(1)?;
        let mut trusted_installer = trusted_installer_sid()?;

        let mut owner: Sid = ptr::null_mut();
        let mut dacl: AclPtr = ptr::null_mut();
        let mut descriptor: SecurityDescriptor = ptr::null_mut();
        let status = unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != 0 || descriptor.is_null() {
            return Err(ArtifactResolveError::InvalidTrustConfig(
                "windows_get_security_info_failed",
            ));
        }
        let _descriptor = OwnedSecurityDescriptor(descriptor);
        validate_ancestor_owner_sid(
            owner,
            process_sid.as_ptr(),
            system.as_mut_ptr().cast(),
            admins.as_mut_ptr().cast(),
            trusted_installer.as_mut_ptr().cast(),
        )?;
        validate_ancestor_dacl(
            dacl,
            process_sid.as_ptr(),
            system.as_mut_ptr().cast(),
            admins.as_mut_ptr().cast(),
            users.as_mut_ptr().cast(),
            world.as_mut_ptr().cast(),
            trusted_installer.as_mut_ptr().cast(),
        )
    }

    #[cfg(test)]
    pub(super) fn create_test_trust_root(label: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(1);
        let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock must be after UNIX epoch")
            .as_nanos();
        let drive = std::env::var_os("SystemDrive")
            .or_else(|| {
                std::env::var_os("USERPROFILE").and_then(|profile| {
                    std::path::Path::new(&profile)
                        .components()
                        .next()
                        .map(|component| component.as_os_str().to_os_string())
                })
            })
            .expect("Windows test runner must provide SystemDrive or USERPROFILE");
        let drive = drive.to_string_lossy();
        let drive = drive.trim_end_matches(['\\', '/']);
        let path = std::path::PathBuf::from(format!(
            "{drive}\\avic-windows-trust-{label}-{}-{nonce}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        secure_test_directory(&path);
        path
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn temporary_trust_root(label: &str) -> std::path::PathBuf {
            create_test_trust_root(label)
        }

        #[test]
        fn bounded_reader_reads_owned_file_and_rejects_oversized_file() {
            let root = temporary_trust_root("reader");
            std::fs::write(root.join("manifest.sig"), b"abc").unwrap();
            let root_handle = open_trust_root_directory(&root).unwrap();
            assert_eq!(
                read_trusted_file_at(root_handle.raw(), "manifest.sig", 3).unwrap(),
                b"abc"
            );
            assert!(read_trusted_file_at(root_handle.raw(), "manifest.sig", 2).is_err());
            drop(root_handle);
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn trusted_file_handle_denies_concurrent_reopen_for_write_or_delete() {
            use std::fs::OpenOptions;

            let root = temporary_trust_root("exclusive-file-handle");
            let path = root.join("manifest.sig");
            std::fs::write(&path, b"immutable").unwrap();
            let root_handle = open_trust_root_directory(&root).unwrap();
            let file_handle = open_trusted_file_handle(root_handle.raw(), "manifest.sig").unwrap();

            assert!(
                OpenOptions::new().write(true).open(&path).is_err(),
                "exclusive trust handle must deny a concurrent writable open"
            );
            let renamed = root.join("manifest-renamed.sig");
            assert!(
                std::fs::rename(&path, &renamed).is_err(),
                "exclusive trust handle must deny rename while pinned"
            );

            drop(file_handle);
            drop(root_handle);
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn bounded_reader_rejects_directory_as_artifact_file() {
            let root = temporary_trust_root("directory-as-file");
            std::fs::create_dir(root.join("manifest.sig")).unwrap();
            let root_handle = open_trust_root_directory(&root).unwrap();
            assert!(read_trusted_file_at(root_handle.raw(), "manifest.sig", 4096).is_err());
            drop(root_handle);
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn bounded_reader_rejects_hard_linked_artifact_file() {
            let root = temporary_trust_root("hard-link");
            let original = root.join("manifest.sig");
            let alias = root.join("manifest-alias.sig");
            std::fs::write(&original, b"trusted").unwrap();
            std::fs::hard_link(&original, &alias).unwrap();

            let root_handle = open_trust_root_directory(&root).unwrap();
            assert!(read_trusted_file_at(root_handle.raw(), "manifest.sig", 4096).is_err());
            assert!(read_trusted_file_at(root_handle.raw(), "manifest-alias.sig", 4096).is_err());

            drop(root_handle);
            std::fs::remove_dir_all(root).unwrap();
        }

        fn grant_modify_to_builtin_users(path: &std::path::Path) {
            use std::process::Command;

            // Modify is intentionally granted to BUILTIN\\Users (S-1-5-32-545).
            // The resolver must reject this real NTFS ACL, not only synthetic ACE buffers.
            let output = Command::new("icacls.exe")
                .arg(path)
                .args(["/grant", "*S-1-5-32-545:(M)"])
                .output()
                .expect("icacls.exe must be available on the Windows test runner");
            assert!(
                output.status.success(),
                "could not set test ACL: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        #[test]
        fn trust_root_rejects_real_ntfs_users_modify_ace() {
            let root = temporary_trust_root("users-modify-root");
            grant_modify_to_builtin_users(&root);

            assert!(open_trust_root_directory(&root).is_err());

            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn artifact_reader_rejects_real_ntfs_users_modify_ace() {
            let root = temporary_trust_root("users-modify-file");
            let artifact = root.join("manifest.sig");
            std::fs::write(&artifact, b"signed").unwrap();
            grant_modify_to_builtin_users(&artifact);

            let root_handle = open_trust_root_directory(&root).unwrap();
            assert!(read_trusted_file_at(root_handle.raw(), "manifest.sig", 4096).is_err());

            drop(root_handle);
            std::fs::remove_dir_all(root).unwrap();
        }

        fn create_directory_junction(link: &std::path::Path, target: &std::path::Path) {
            use std::process::Command;

            // Use PowerShell's argument-aware New-Item instead of passing a
            // nested quoted mklink command through cmd.exe. This avoids cmd
            // quoting ambiguity for drive-qualified paths on hosted runners.
            // Fixture paths contain only generated ASCII labels and digits.
            let quote = |path: &std::path::Path| format!("'{}'", path.display());
            let command = format!(
                "New-Item -ItemType Junction -Path {} -Target {} | Out-Null",
                quote(link),
                quote(target)
            );
            let output = Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", &command])
                .output()
                .expect("powershell.exe must be available on the Windows test runner");
            assert!(
                output.status.success(),
                "could not create test junction: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        #[test]
        fn trust_root_rejects_junction_at_final_component() {
            let root = temporary_trust_root("final-junction");
            let target = root.join("target");
            let link = root.join("link");
            std::fs::create_dir(&target).unwrap();
            create_directory_junction(&link, &target);

            assert!(open_trust_root_directory(&link).is_err());

            std::fs::remove_dir(&link).unwrap();
            std::fs::remove_dir(&target).unwrap();
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn trust_root_rejects_junction_in_ancestor_component() {
            let root = temporary_trust_root("ancestor-junction");
            let target = root.join("target");
            let link = root.join("link");
            std::fs::create_dir(&target).unwrap();
            std::fs::create_dir(target.join("trust")).unwrap();
            create_directory_junction(&link, &target);

            assert!(open_trust_root_directory(&link.join("trust")).is_err());

            std::fs::remove_dir(&link).unwrap();
            std::fs::remove_dir_all(target).unwrap();
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn trust_root_rejects_final_directory_symlink() {
            use std::os::windows::fs::symlink_dir;

            let root = temporary_trust_root("final-symlink");
            let target = root.join("target");
            let link = root.join("link");
            std::fs::create_dir(&target).unwrap();
            symlink_dir(&target, &link).unwrap();

            assert!(open_trust_root_directory(&link).is_err());

            std::fs::remove_dir(&link).unwrap();
            std::fs::remove_dir(&target).unwrap();
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn trust_root_rejects_symlink_in_ancestor_component() {
            use std::os::windows::fs::symlink_dir;

            let root = temporary_trust_root("ancestor-symlink");
            let target = root.join("target");
            let link = root.join("link");
            std::fs::create_dir(&target).unwrap();
            std::fs::create_dir(target.join("trust")).unwrap();
            symlink_dir(&target, &link).unwrap();

            assert!(open_trust_root_directory(&link.join("trust")).is_err());

            std::fs::remove_dir(&link).unwrap();
            std::fs::remove_dir_all(target).unwrap();
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn native_volume_root_path_uses_single_nt_namespace_prefix() {
            assert_eq!(volume_root_nt_path('C'), r"\??\C:\");
        }

        #[test]
        fn trust_root_path_shape_accepts_local_drive_absolute_path() {
            assert!(
                validate_trust_root_path_shape(Path::new(r"C:\ProgramData\AVIC\trust")).is_ok()
            );
            assert!(validate_trust_root_path_shape(Path::new(r"D:/AVIC/trust-root")).is_ok());
        }

        #[test]
        fn trust_root_path_shape_rejects_unc_device_and_relative_paths() {
            for path in [
                r"\\server\share\AVIC",
                r"\\?\C:\AVIC",
                r"\\.\C:\AVIC",
                r"C:AVIC\trust",
                r"relative\trust",
                r"C:\",
            ] {
                assert!(
                    validate_trust_root_path_shape(Path::new(path)).is_err(),
                    "path must be rejected: {path}",
                );
            }
        }

        #[test]
        fn trust_root_path_shape_rejects_ambiguous_components() {
            for path in [
                r"C:\AVIC\..\outside",
                r"C:\AVIC\.\trust",
                r"C:\AVIC\folder. ",
                r"C:\AVIC\folder ",
                r"C:\AVIC\NUL",
                r"C:\AVIC\COM1",
                r"C:\AVIC\stream:secret",
            ] {
                assert!(
                    validate_trust_root_path_shape(Path::new(path)).is_err(),
                    "component must be rejected: {path}",
                );
            }
        }

        #[test]
        fn rejects_noncanonical_deny_after_allow() {
            let mut rank = None;
            validate_ace_bounds_and_order(ACCESS_ALLOWED_ACE_TYPE, 0, 16, 16, &mut rank).unwrap();
            assert!(
                validate_ace_bounds_and_order(ACCESS_DENIED_ACE_TYPE, 0, 16, 16, &mut rank)
                    .is_err()
            );
        }

        #[test]
        fn rejects_truncated_ace_size() {
            let mut rank = None;
            assert!(
                validate_ace_bounds_and_order(ACCESS_ALLOWED_ACE_TYPE, 0, 12, 12, &mut rank)
                    .is_err()
            );
            assert!(
                validate_ace_bounds_and_order(ACCESS_ALLOWED_ACE_TYPE, 0, 16, 12, &mut rank)
                    .is_err()
            );
        }

        #[test]
        fn rejects_unknown_ace_type() {
            let mut rank = None;
            assert!(validate_ace_bounds_and_order(0x7f, 0, 16, 16, &mut rank).is_err());
        }

        #[test]
        fn rejects_unsupported_dacl_ace_flags() {
            let mut rank = None;
            assert!(validate_ace_bounds_and_order(
                ACCESS_ALLOWED_ACE_TYPE,
                0x20,
                16,
                16,
                &mut rank,
            )
            .is_err());
            assert!(
                validate_ace_bounds_and_order(ACCESS_DENIED_ACE_TYPE, 0x80, 16, 16, &mut rank,)
                    .is_err()
            );
        }

        #[test]
        fn accepts_supported_inheritance_flags() {
            let mut rank = None;
            validate_ace_bounds_and_order(ACCESS_ALLOWED_ACE_TYPE, 0x03, 16, 16, &mut rank)
                .unwrap();
        }

        #[test]
        fn generic_write_for_broad_principal_is_rejected() {
            assert!(is_forbidden_broad_principal(GENERIC_WRITE, true));
            assert!(is_forbidden_broad_principal(GENERIC_ALL, true));
            assert!(!is_forbidden_broad_principal(GENERIC_READ, true));
            assert!(!is_forbidden_broad_principal(GENERIC_WRITE, false));
        }

        #[test]
        fn every_mutating_file_right_is_in_the_forbidden_mask() {
            for right in [
                FILE_WRITE_DATA,
                FILE_APPEND_DATA,
                FILE_WRITE_EA,
                FILE_WRITE_ATTRIBUTES,
                FILE_DELETE_CHILD,
                DELETE_RIGHT,
                WRITE_DAC_RIGHT,
                WRITE_OWNER_RIGHT,
            ] {
                assert_ne!(
                    map_file_rights(right) & FORBIDDEN_WRITE_OR_DELETE_MASK,
                    0,
                    "mutating right {right:#x} must be rejected for untrusted SIDs",
                );
            }
        }

        #[test]
        fn generic_all_maps_to_mutating_file_rights() {
            let mapped = map_file_rights(GENERIC_ALL);
            assert_eq!(
                mapped & FORBIDDEN_WRITE_OR_DELETE_MASK,
                FORBIDDEN_WRITE_OR_DELETE_MASK
            );
        }

        #[test]
        fn ancestor_directory_policy_allows_child_creation_but_rejects_child_deletion() {
            let process_sid = current_process_user_sid().unwrap();
            let mut system = well_known_sid(22).unwrap();
            let mut admins = well_known_sid(26).unwrap();
            let mut users = well_known_sid(27).unwrap();
            let mut world = well_known_sid(1).unwrap();
            let mut trusted_installer = trusted_installer_sid().unwrap();
            let mut acl_storage = AlignedBuffer::new(1024);
            let acl = acl_storage.as_mut_ptr().cast::<Acl>();
            assert_ne!(unsafe { InitializeAcl(acl, 1024, 2) }, 0);
            assert_ne!(
                unsafe { AddAccessAllowedAce(acl, 2, FILE_APPEND_DATA, users.as_mut_ptr().cast()) },
                0
            );
            validate_ancestor_dacl(
                acl,
                process_sid.as_ptr(),
                system.as_mut_ptr().cast(),
                admins.as_mut_ptr().cast(),
                users.as_mut_ptr().cast(),
                world.as_mut_ptr().cast(),
                trusted_installer.as_mut_ptr().cast(),
            )
            .unwrap();

            let mut delete_acl_storage = AlignedBuffer::new(1024);
            let delete_acl = delete_acl_storage.as_mut_ptr().cast::<Acl>();
            assert_ne!(unsafe { InitializeAcl(delete_acl, 1024, 2) }, 0);
            assert_ne!(
                unsafe {
                    AddAccessAllowedAce(delete_acl, 2, FILE_DELETE_CHILD, users.as_mut_ptr().cast())
                },
                0
            );
            assert!(validate_ancestor_dacl(
                delete_acl,
                process_sid.as_ptr(),
                system.as_mut_ptr().cast(),
                admins.as_mut_ptr().cast(),
                users.as_mut_ptr().cast(),
                world.as_mut_ptr().cast(),
                trusted_installer.as_mut_ptr().cast(),
            )
            .is_err());
        }

        #[test]
        fn arbitrary_non_allowlisted_sid_cannot_receive_write_or_delete_rights() {
            let write_mask = map_file_rights(GENERIC_WRITE);
            let delete_mask = map_file_rights(DELETE_RIGHT);
            assert_ne!(write_mask & FORBIDDEN_WRITE_OR_DELETE_MASK, 0);
            assert_ne!(delete_mask & FORBIDDEN_WRITE_OR_DELETE_MASK, 0);
            // The allowlist is identity-based, not a short list of broad
            // built-in groups; every other SID is rejected by validate_dacl.
        }

        #[test]
        fn trusted_installer_sid_matches_documented_service_sid() {
            let sid = trusted_installer_sid().unwrap();
            let expected = [
                1u8, 6, 0, 0, 0, 0, 0, 5, 0x50, 0, 0, 0, 0xb5, 0x89, 0xfb, 0x38, 0x19, 0x84, 0xc2,
                0xcb, 0x5c, 0x6c, 0x23, 0x6d, 0x57, 0x00, 0x77, 0x6e, 0xc0, 0x02, 0x64, 0x87,
            ];
            assert_eq!(
                unsafe { std::slice::from_raw_parts(sid.as_ptr(), sid.byte_len) },
                expected
            );
        }

        #[test]
        fn ancestor_owner_policy_accepts_service_system_administrators_and_trusted_installer() {
            let service = current_process_user_sid().unwrap();
            let mut system = well_known_sid(22).unwrap();
            let mut admins = well_known_sid(26).unwrap();
            let mut trusted_installer = trusted_installer_sid().unwrap();
            for sid in [
                service.as_ptr(),
                system.as_mut_ptr().cast(),
                admins.as_mut_ptr().cast(),
                trusted_installer.as_mut_ptr().cast(),
            ] {
                validate_ancestor_owner_sid(
                    sid,
                    service.as_ptr(),
                    system.as_mut_ptr().cast(),
                    admins.as_mut_ptr().cast(),
                    trusted_installer.as_mut_ptr().cast(),
                )
                .unwrap();
            }
        }

        #[test]
        fn ancestor_owner_policy_rejects_arbitrary_custom_account_sid() {
            let service = current_process_user_sid().unwrap();
            let mut system = well_known_sid(22).unwrap();
            let mut admins = well_known_sid(26).unwrap();
            let mut trusted_installer = trusted_installer_sid().unwrap();
            // Valid account SID S-1-5-21-42 must not become a trusted owner.
            let mut custom = AlignedBuffer::new(12);
            let custom_bytes = [1u8, 1, 0, 0, 0, 0, 0, 5, 42, 0, 0, 0];
            unsafe {
                ptr::copy_nonoverlapping(
                    custom_bytes.as_ptr(),
                    custom.as_mut_ptr(),
                    custom_bytes.len(),
                );
            }
            assert_ne!(unsafe { IsValidSid(custom.as_mut_ptr().cast()) }, 0);
            assert!(validate_ancestor_owner_sid(
                custom.as_mut_ptr().cast(),
                service.as_ptr(),
                system.as_mut_ptr().cast(),
                admins.as_mut_ptr().cast(),
                trusted_installer.as_mut_ptr().cast(),
            )
            .is_err());
        }

        #[test]
        fn ancestor_owner_policy_rejects_builtin_users() {
            let service = current_process_user_sid().unwrap();
            let mut system = well_known_sid(22).unwrap();
            let mut admins = well_known_sid(26).unwrap();
            let mut users = well_known_sid(27).unwrap();
            let mut trusted_installer = trusted_installer_sid().unwrap();
            assert!(validate_ancestor_owner_sid(
                users.as_mut_ptr().cast(),
                service.as_ptr(),
                system.as_mut_ptr().cast(),
                admins.as_mut_ptr().cast(),
                trusted_installer.as_mut_ptr().cast(),
            )
            .is_err());
        }

        #[test]
        fn accepts_valid_service_owner_sid() {
            let service_sid = current_process_user_sid().unwrap();
            validate_owner_sid(service_sid.as_ptr(), service_sid.as_ptr()).unwrap();
        }

        #[test]
        fn accepts_valid_owner_dacl_with_read_only_service_ace() {
            let process_sid = current_process_user_sid().unwrap();
            let mut system = well_known_sid(22).unwrap();
            let mut admins = well_known_sid(26).unwrap();
            let mut users = well_known_sid(27).unwrap();
            let mut world = well_known_sid(1).unwrap();
            let mut trusted_installer = trusted_installer_sid().unwrap();
            let mut acl_storage = AlignedBuffer::new(1024);
            let acl = acl_storage.as_mut_ptr().cast::<Acl>();
            assert_ne!(unsafe { InitializeAcl(acl, 1024, 2) }, 0);
            assert_ne!(
                unsafe { AddAccessAllowedAce(acl, 2, FILE_GENERIC_READ, process_sid.as_ptr()) },
                0
            );
            validate_dacl(
                acl,
                process_sid.as_ptr(),
                system.as_mut_ptr().cast(),
                admins.as_mut_ptr().cast(),
                users.as_mut_ptr().cast(),
                world.as_mut_ptr().cast(),
                trusted_installer.as_mut_ptr().cast(),
            )
            .unwrap();
        }

        #[test]
        fn trusted_installer_may_own_and_write_protected_installation_objects() {
            let mut trusted_installer = trusted_installer_sid().unwrap();
            validate_owner_sid(
                trusted_installer.as_mut_ptr().cast(),
                trusted_installer.as_mut_ptr().cast(),
            )
            .unwrap();

            let process_sid = current_process_user_sid().unwrap();
            let mut system = well_known_sid(22).unwrap();
            let mut admins = well_known_sid(26).unwrap();
            let mut users = well_known_sid(27).unwrap();
            let mut world = well_known_sid(1).unwrap();
            let mut acl_storage = AlignedBuffer::new(1024);
            let acl = acl_storage.as_mut_ptr().cast::<Acl>();
            assert_ne!(unsafe { InitializeAcl(acl, 1024, 2) }, 0);
            assert_ne!(
                unsafe {
                    AddAccessAllowedAce(acl, 2, GENERIC_ALL, trusted_installer.as_mut_ptr().cast())
                },
                0
            );
            validate_dacl(
                acl,
                process_sid.as_ptr(),
                system.as_mut_ptr().cast(),
                admins.as_mut_ptr().cast(),
                users.as_mut_ptr().cast(),
                world.as_mut_ptr().cast(),
                trusted_installer.as_mut_ptr().cast(),
            )
            .unwrap();
        }

        #[test]
        fn inherit_only_write_grant_does_not_apply_to_current_object() {
            let process_sid = current_process_user_sid().unwrap();
            let mut system = well_known_sid(22).unwrap();
            let mut admins = well_known_sid(26).unwrap();
            let mut users = well_known_sid(27).unwrap();
            let mut world = well_known_sid(1).unwrap();
            let mut trusted_installer = trusted_installer_sid().unwrap();
            let mut custom_sid = AlignedBuffer::new(12);
            let sid_bytes = [1u8, 1, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0];
            unsafe {
                ptr::copy_nonoverlapping(
                    sid_bytes.as_ptr(),
                    custom_sid.as_mut_ptr(),
                    sid_bytes.len(),
                );
            }
            let mut acl_storage = AlignedBuffer::new(1024);
            let acl = acl_storage.as_mut_ptr().cast::<Acl>();
            assert_ne!(unsafe { InitializeAcl(acl, 1024, 2) }, 0);
            assert_ne!(
                unsafe {
                    AddAccessAllowedAceEx(
                        acl,
                        2,
                        (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE | INHERIT_ONLY_ACE) as u32,
                        GENERIC_WRITE,
                        custom_sid.as_mut_ptr().cast(),
                    )
                },
                0
            );

            validate_dacl(
                acl,
                process_sid.as_ptr(),
                system.as_mut_ptr().cast(),
                admins.as_mut_ptr().cast(),
                users.as_mut_ptr().cast(),
                world.as_mut_ptr().cast(),
                trusted_installer.as_mut_ptr().cast(),
            )
            .unwrap();
        }

        #[test]
        fn rejects_write_grant_to_arbitrary_custom_sid() {
            let process_sid = current_process_user_sid().unwrap();
            let mut system = well_known_sid(22).unwrap();
            let mut admins = well_known_sid(26).unwrap();
            let mut users = well_known_sid(27).unwrap();
            let mut world = well_known_sid(1).unwrap();
            let mut trusted_installer = trusted_installer_sid().unwrap();

            // A syntactically valid custom SID (S-1-5-21), not one of the
            // explicitly trusted write principals.
            let mut custom_sid = AlignedBuffer::new(12);
            let sid_bytes = [1u8, 1, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0];
            unsafe {
                ptr::copy_nonoverlapping(
                    sid_bytes.as_ptr(),
                    custom_sid.as_mut_ptr(),
                    sid_bytes.len(),
                );
            }
            let custom_sid_ptr = custom_sid.as_mut_ptr().cast::<c_void>();
            assert_ne!(unsafe { IsValidSid(custom_sid_ptr) }, 0);

            let mut acl_storage = AlignedBuffer::new(1024);
            let acl = acl_storage.as_mut_ptr().cast::<Acl>();
            assert_ne!(unsafe { InitializeAcl(acl, 1024, 2) }, 0);
            assert_ne!(
                unsafe { AddAccessAllowedAce(acl, 2, GENERIC_WRITE, custom_sid_ptr) },
                0
            );

            assert!(validate_dacl(
                acl,
                process_sid.as_ptr(),
                system.as_mut_ptr().cast(),
                admins.as_mut_ptr().cast(),
                users.as_mut_ptr().cast(),
                world.as_mut_ptr().cast(),
                trusted_installer.as_mut_ptr().cast(),
            )
            .is_err());
        }

        #[test]
        fn sid_parser_checks_full_subauthority_extent_before_native_validation() {
            let valid = [1u8, 2, 0, 0, 0, 0, 0, 5, 1, 0, 0, 0, 2, 0, 0, 0];
            assert_eq!(validate_sid_bytes(&valid).unwrap(), valid.len());
            assert!(validate_sid_bytes(&valid[..11]).is_err());
            let too_many = [1u8, 16, 0, 0, 0, 0, 0, 5];
            assert!(validate_sid_bytes(&too_many).is_err());
        }
    }
}

#[cfg(windows)]
fn validate_trust_root_metadata(path: &Path) -> Result<(), ArtifactResolveError> {
    let _root = windows_trust_io::open_trust_root_directory(path)?;
    Ok(())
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
        || object
            .keys()
            .any(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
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

fn required_u64(object: &Map<String, Value>, key: &str) -> Result<u64, ArtifactResolveError> {
    object
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(ArtifactResolveError::ManifestParseFailed)
}

fn validate_point_id(point_id: &str) -> Result<(), ArtifactResolveError> {
    if point_id.trim().is_empty() || point_id.len() > 128 || point_id.chars().any(char::is_control)
    {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_manifest_point_id",
        ));
    }
    Ok(())
}

type ModbusBindingKey = (u64, u64, u64);
type BacnetBindingKey = (u64, u64, u64, u64, u64);
type ParsedBinding<K> = (String, Value, K);

fn parse_signed_bacnet_network_ports(
    value: &Value,
) -> Result<
    Vec<avic_engineering_core::bacnet_port_contract::BacnetPortDispatch>,
    ArtifactResolveError,
> {
    use avic_engineering_core::bacnet_port_contract::{
        dispatch_bacnet_network, BacnetNetworkPort, BacnetPortTransport,
    };
    let ports: Vec<BacnetNetworkPort> = serde_json::from_value(value.clone())
        .map_err(|_| ArtifactResolveError::InvalidPointBindings("invalid_bacnet_network_ports"))?;
    /* WorkerProcess inherits at most 32 serial handles on Unix and
     * Windows. One signed BACnet Network may therefore contain one IP
     * uplink plus at most 32 MS/TP links. Enforce this at artifact resolution,
     * before deployment reaches Host lease acquisition. */
    if ports.is_empty() || ports.len() > 33 {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_bacnet_network_port_count",
        ));
    }
    let network = dispatch_bacnet_network(&ports)
        .map_err(|_| ArtifactResolveError::InvalidPointBindings("invalid_bacnet_network_ports"))?;
    let ip_count = network
        .ports
        .iter()
        .filter(|port| port.transport == BacnetPortTransport::Ip)
        .count();
    let mstp_count = network
        .ports
        .iter()
        .filter(|port| port.transport == BacnetPortTransport::Mstp)
        .count();
    if ip_count != 1 || mstp_count + 1 != network.ports.len() || mstp_count > 32 {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_bacnet_network_topology",
        ));
    }
    Ok(network.ports)
}

fn parse_signed_serial_config(value: &Value) -> Result<Value, ArtifactResolveError> {
    let object = object_with_exact_keys(
        value,
        &[
            "endpoint",
            "baud_rate",
            "parity",
            "data_bits",
            "stop_bits",
            "rts_mode",
            "timeout",
        ],
        &[],
    )?;
    let endpoint = required_string(object, "endpoint")?;
    if endpoint.trim().is_empty() || endpoint.len() > 4096 || endpoint.chars().any(char::is_control)
    {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_modbus_rtu_serial_endpoint",
        ));
    }
    let baud_rate = required_u64(object, "baud_rate")?;
    if !matches!(
        baud_rate,
        1200 | 2400 | 4800 | 9600 | 19200 | 38400 | 57600 | 115200
    ) {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_modbus_rtu_baud_rate",
        ));
    }
    let parity = required_string(object, "parity")?;
    if !matches!(parity, "N" | "E" | "O") {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_modbus_rtu_parity",
        ));
    }
    let data_bits = required_u64(object, "data_bits")?;
    let stop_bits = required_u64(object, "stop_bits")?;
    if !(5..=8).contains(&data_bits) || !matches!(stop_bits, 1 | 2) {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_modbus_rtu_framing",
        ));
    }
    let rts_mode = required_string(object, "rts_mode")?;
    if !matches!(rts_mode, "none" | "up" | "down") {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "invalid_modbus_rtu_rts_mode",
        ));
    }
    let timeout = object
        .get("timeout")
        .and_then(Value::as_f64)
        .filter(|seconds| (0.1..=10.0).contains(seconds))
        .ok_or(ArtifactResolveError::InvalidPointBindings(
            "invalid_modbus_rtu_timeout",
        ))?;
    Ok(serde_json::json!({
        "endpoint": endpoint, "baud_rate": baud_rate, "parity": parity,
        "data_bits": data_bits, "stop_bits": stop_bits, "rts_mode": rts_mode,
        "timeout": timeout
    }))
}

fn parse_modbus_binding(
    value: &Value,
) -> Result<ParsedBinding<ModbusBindingKey>, ArtifactResolveError> {
    let object =
        object_with_exact_keys(value, &["unit_id", "function", "address", "point_id"], &[])?;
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
) -> Result<ParsedBinding<BacnetBindingKey>, ArtifactResolveError> {
    let object = object_with_exact_keys(
        value,
        &[
            "device_instance",
            "object_type",
            "object_instance",
            "property_id",
            "point_id",
        ],
        &["array_index"],
    )?;
    let device_instance = required_u64(object, "device_instance")?;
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
    if device_instance > 4_194_302
        || object_type >= 64
        || object_instance > 4_194_302
        || property_id > 4_194_303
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
    normalized.insert("device_instance".into(), serde_json::json!(device_instance));
    normalized.insert("object_type".into(), serde_json::json!(object_type));
    normalized.insert("object_instance".into(), serde_json::json!(object_instance));
    normalized.insert("property_id".into(), serde_json::json!(property_id));
    if object.contains_key("array_index") {
        normalized.insert("array_index".into(), serde_json::json!(array_index));
    }
    normalized.insert("point_id".into(), serde_json::json!(point_id));

    Ok((
        point_id.to_owned(),
        Value::Object(normalized),
        (
            device_instance,
            object_type,
            object_instance,
            property_id,
            array_index,
        ),
    ))
}

fn parse_bacnet_point_ports(
    value: Option<&Value>,
    bindings: &[Value],
    ports: &[avic_engineering_core::bacnet_port_contract::BacnetPortDispatch],
) -> Result<Vec<crate::host_control::BacnetPointPortBinding>, ArtifactResolveError> {
    use crate::host_control::BacnetPointPortBinding;

    if ports.is_empty() {
        return if value.is_none() {
            Ok(Vec::new())
        } else {
            Err(ArtifactResolveError::InvalidPointBindings(
                "bacnet_point_ports_without_network_ports",
            ))
        };
    }

    let mut resolved = Vec::new();
    match value {
        Some(value) => {
            let entries = value
                .as_array()
                .filter(|entries| {
                    !entries.is_empty() && entries.len() <= MAX_STATION_POINT_BINDINGS
                })
                .ok_or(ArtifactResolveError::InvalidPointBindings(
                    "bacnet_point_ports_count_out_of_bounds",
                ))?;
            for entry in entries {
                let object = object_with_exact_keys(
                    entry,
                    &["point_id", "device_instance", "port_id", "network_number"],
                    &[],
                )?;
                let point_id = required_string(object, "point_id")?;
                let device_instance = u32::try_from(required_u64(object, "device_instance")?)
                    .map_err(|_| {
                        ArtifactResolveError::InvalidPointBindings(
                            "bacnet_point_port_device_instance_invalid",
                        )
                    })?;
                if device_instance > 4_194_302 {
                    return Err(ArtifactResolveError::InvalidPointBindings(
                        "bacnet_point_port_device_instance_invalid",
                    ));
                }
                let port_id = required_string(object, "port_id")?;
                let network_number = u16::try_from(required_u64(object, "network_number")?)
                    .map_err(|_| {
                        ArtifactResolveError::InvalidPointBindings(
                            "bacnet_point_port_network_number_invalid",
                        )
                    })?;
                if port_id.trim().is_empty()
                    || port_id.len() > 128
                    || port_id.chars().any(char::is_control)
                    || network_number == 0
                    || network_number == u16::MAX
                {
                    return Err(ArtifactResolveError::InvalidPointBindings(
                        "bacnet_point_port_identity_invalid",
                    ));
                }
                validate_point_id(point_id)?;
                resolved.push(BacnetPointPortBinding {
                    point_id: point_id.to_owned(),
                    device_instance,
                    port_id: port_id.to_owned(),
                    network_number,
                });
            }
        }
        None if ports.len() == 1 => {
            let port = &ports[0];
            for binding in bindings {
                let object = binding
                    .as_object()
                    .ok_or(ArtifactResolveError::ManifestParseFailed)?;
                resolved.push(BacnetPointPortBinding {
                    point_id: required_string(object, "point_id")?.to_owned(),
                    device_instance: u32::try_from(required_u64(object, "device_instance")?)
                        .map_err(|_| {
                            ArtifactResolveError::InvalidPointBindings(
                                "bacnet_point_port_device_instance_invalid",
                            )
                        })?,
                    port_id: port.port_id.clone(),
                    network_number: port.network_number,
                });
            }
        }
        None => {
            return Err(ArtifactResolveError::InvalidPointBindings(
                "bacnet_point_ports_required_for_multi_port_network",
            ));
        }
    }

    if resolved.len() != bindings.len() {
        return Err(ArtifactResolveError::InvalidPointBindings(
            "bacnet_point_ports_binding_count_mismatch",
        ));
    }
    let mut seen = BTreeSet::new();
    for mapping in &resolved {
        if !seen.insert(mapping.point_id.as_str()) {
            return Err(ArtifactResolveError::InvalidPointBindings(
                "duplicate_bacnet_point_port_binding",
            ));
        }
        let binding = bindings
            .iter()
            .find(|binding| {
                binding.get("point_id").and_then(Value::as_str) == Some(mapping.point_id.as_str())
            })
            .ok_or(ArtifactResolveError::InvalidPointBindings(
                "bacnet_point_port_point_not_in_manifest",
            ))?;
        if binding.get("device_instance").and_then(Value::as_u64)
            != Some(u64::from(mapping.device_instance))
            || !ports.iter().any(|port| {
                port.port_id == mapping.port_id && port.network_number == mapping.network_number
            })
        {
            return Err(ArtifactResolveError::InvalidPointBindings(
                "bacnet_point_port_does_not_match_signed_topology",
            ));
        }
    }
    Ok(resolved)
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

    let value: Value =
        serde_json::from_slice(raw_bytes).map_err(|_| ArtifactResolveError::ManifestParseFailed)?;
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
        &[
            "serial_config",
            "fbd_input_bindings",
            "bacnet_network_ports",
            "bacnet_point_ports",
        ],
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
        || (expected_artifact_generation != 0
            && artifact_generation != expected_artifact_generation)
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
        "modbus-rtu" => DriverProtocol::ModbusRtu,
        "bacnet-ip" => DriverProtocol::BacnetIp,
        _ => return Err(ArtifactResolveError::UnsupportedProtocol),
    };

    let serial_config = match protocol {
        DriverProtocol::ModbusRtu => Some(parse_signed_serial_config(
            root.get("serial_config")
                .ok_or(ArtifactResolveError::InvalidPointBindings(
                    "modbus_rtu_serial_config_missing",
                ))?,
        )?),
        _ if root.contains_key("serial_config") => {
            return Err(ArtifactResolveError::InvalidPointBindings(
                "serial_config_only_valid_for_modbus_rtu",
            ));
        }
        _ => None,
    };
    let bacnet_port_dispatches = match protocol {
        DriverProtocol::BacnetIp => match root.get("bacnet_network_ports") {
            Some(ports) => parse_signed_bacnet_network_ports(ports)?,
            None => Vec::new(),
        },
        _ if root.contains_key("bacnet_network_ports") => {
            return Err(ArtifactResolveError::InvalidPointBindings(
                "bacnet_network_ports_only_valid_for_bacnet_ip",
            ));
        }
        _ => Vec::new(),
    };

    let bindings = root
        .get("point_bindings")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty() && items.len() <= MAX_STATION_POINT_BINDINGS)
        .ok_or(ArtifactResolveError::InvalidPointBindings(
            "point_bindings_count_out_of_bounds",
        ))?;

    let is_modbus_rtu = matches!(&protocol, DriverProtocol::ModbusRtu);
    let mut point_ids = Vec::with_capacity(bindings.len());
    let mut seen_point_ids = BTreeSet::new();
    let mut normalized_bindings = Vec::with_capacity(bindings.len());

    match protocol {
        DriverProtocol::ModbusTcp | DriverProtocol::ModbusRtu => {
            let mut seen_tuples = BTreeSet::new();
            for binding in bindings {
                let (point_id, normalized, tuple) = parse_modbus_binding(binding)?;
                if is_modbus_rtu && tuple.0 == 0 {
                    return Err(ArtifactResolveError::InvalidPointBindings(
                        "invalid_modbus_rtu_unit_id",
                    ));
                }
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

    let bacnet_point_ports = match protocol {
        DriverProtocol::BacnetIp => parse_bacnet_point_ports(
            root.get("bacnet_point_ports"),
            bindings,
            &bacnet_port_dispatches,
        )?,
        _ if root.contains_key("bacnet_point_ports") => {
            return Err(ArtifactResolveError::InvalidPointBindings(
                "bacnet_point_ports_only_valid_for_bacnet_ip",
            ));
        }
        _ => Vec::new(),
    };

    let fbd_input_bindings = match root.get("fbd_input_bindings") {
        None => Vec::new(),
        Some(value) => {
            let items = value
                .as_array()
                .filter(|items| items.len() <= MAX_STATION_POINT_BINDINGS)
                .ok_or(ArtifactResolveError::InvalidPointBindings(
                    "fbd_input_bindings_count_out_of_bounds",
                ))?;
            let mut seen_fbd_points = BTreeSet::new();
            let mut seen_fbd_blocks = BTreeSet::new();
            let mut parsed = Vec::with_capacity(items.len());
            for item in items {
                let binding = object_with_exact_keys(item, &["point_id", "block_id"], &[])?;
                let point_id = required_string(binding, "point_id")?;
                let block_id = required_string(binding, "block_id")?;
                if !seen_point_ids.contains(point_id) {
                    return Err(ArtifactResolveError::InvalidPointBindings(
                        "fbd_binding_point_not_in_worker_manifest",
                    ));
                }
                validate_artifact_identifier(block_id, "invalid_fbd_input_block_id")?;
                if !seen_fbd_points.insert(point_id.to_owned()) {
                    return Err(ArtifactResolveError::InvalidPointBindings(
                        "duplicate_fbd_input_point",
                    ));
                }
                if !seen_fbd_blocks.insert(block_id.to_owned()) {
                    return Err(ArtifactResolveError::InvalidPointBindings(
                        "duplicate_fbd_input_block",
                    ));
                }
                parsed.push(crate::host_control::FbdInputBinding {
                    point_id: point_id.to_owned(),
                    block_id: block_id.to_owned(),
                });
            }
            parsed
        }
    };

    Ok(ResolvedPointManifest {
        identity: None,
        verified_manifest_sha256: None,
        artifact_generation,
        protocol,
        source_id: source_id.to_owned(),
        point_ids,
        point_bindings: Value::Array(normalized_bindings),
        fbd_input_bindings,
        bacnet_port_dispatches,
        bacnet_point_ports,
        serial_config,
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
        let mut value = json!({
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
        });
        if protocol == "modbus-rtu" {
            value["serial_config"] = json!({
                "endpoint": "/dev/ttyUSB0", "baud_rate": 9600, "parity": "E",
                "data_bits": 8, "stop_bits": 1, "rts_mode": "none", "timeout": 2.0
            });
        }
        value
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
    fn manifest_parser_accepts_signed_fbd_input_binding_for_declared_point() {
        let mut value = manifest(
            "modbus-tcp",
            json!([{"unit_id": 1, "function": 3, "address": 40001, "point_id": "supply_temp"}]),
        );
        value["fbd_input_bindings"] =
            json!([{"point_id": "supply_temp", "block_id": "ahu_supply_temp_input"}]);
        let parsed = parse_and_validate_station_manifest_v1(
            value.to_string().as_bytes(),
            &scope(),
            "bacnet-profile-v1",
            12,
        )
        .unwrap();
        assert_eq!(parsed.fbd_input_bindings.len(), 1);
        assert_eq!(parsed.fbd_input_bindings[0].point_id, "supply_temp");
        assert_eq!(
            parsed.fbd_input_bindings[0].block_id,
            "ahu_supply_temp_input"
        );
    }

    #[test]
    fn manifest_parser_rejects_fbd_binding_for_undeclared_worker_point() {
        let mut value = manifest(
            "modbus-tcp",
            json!([{"unit_id": 1, "function": 3, "address": 40001, "point_id": "supply_temp"}]),
        );
        value["fbd_input_bindings"] =
            json!([{"point_id": "unauthorized_point", "block_id": "ahu_supply_temp_input"}]);
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                value.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12,
            )
            .unwrap_err(),
            ArtifactResolveError::InvalidPointBindings("fbd_binding_point_not_in_worker_manifest")
        );
    }

    #[test]
    fn manifest_parser_accepts_valid_modbus_rtu_v1() {
        let value = manifest(
            "modbus-rtu",
            json!([{"unit_id": 7, "function": 3, "address": 10, "point_id": "rtu_supply_temp"}]),
        );
        let parsed = parse_and_validate_station_manifest_v1(
            value.to_string().as_bytes(),
            &scope(),
            "bacnet-profile-v1",
            12,
        )
        .unwrap();
        assert_eq!(parsed.protocol, DriverProtocol::ModbusRtu);
        assert_eq!(parsed.point_ids, vec!["rtu_supply_temp"]);
        assert_eq!(parsed.point_bindings[0]["unit_id"], 7);
        assert_eq!(
            parsed.serial_config.as_ref().unwrap()["endpoint"],
            "/dev/ttyUSB0"
        );
        assert_eq!(parsed.serial_config.as_ref().unwrap()["baud_rate"], 9600);
    }

    #[cfg(unix)]
    #[test]
    fn rtu_manifest_requires_signed_serial_config() {
        let mut value = manifest(
            "modbus-rtu",
            json!([{"unit_id": 7, "function": 3, "address": 10, "point_id": "rtu_supply_temp"}]),
        );
        value.as_object_mut().unwrap().remove("serial_config");
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                value.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12
            )
            .unwrap_err(),
            ArtifactResolveError::InvalidPointBindings("modbus_rtu_serial_config_missing")
        );
    }

    #[cfg(unix)]
    #[test]
    fn rtu_manifest_rejects_invalid_signed_serial_settings() {
        let mut value = manifest(
            "modbus-rtu",
            json!([{"unit_id": 7, "function": 3, "address": 10, "point_id": "rtu_supply_temp"}]),
        );
        value["serial_config"]["baud_rate"] = json!(12345);
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                value.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12
            )
            .unwrap_err(),
            ArtifactResolveError::InvalidPointBindings("invalid_modbus_rtu_baud_rate")
        );
    }

    #[test]
    fn manifest_parser_rejects_broadcast_unit_id_for_modbus_rtu() {
        let value = manifest(
            "modbus-rtu",
            json!([{"unit_id": 0, "function": 3, "address": 10, "point_id": "rtu_broadcast"}]),
        );
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                value.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12,
            )
            .unwrap_err(),
            ArtifactResolveError::InvalidPointBindings("invalid_modbus_rtu_unit_id")
        );
    }

    #[test]
    fn manifest_parser_accepts_valid_bacnet_ip_v1_and_preserves_omitted_array_index() {
        let value = manifest(
            "bacnet-ip",
            json!([{
                "device_instance": 2001,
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
    fn manifest_parser_resolves_one_bacnet_network_with_multiple_mstp_ports() {
        let mut value = manifest(
            "bacnet-ip",
            json!([{
                "device_instance": 2001,
                "object_type": 2,
                "object_instance": 1001,
                "property_id": 85,
                "point_id": "ahu_supply_temp"
            }]),
        );
        value["bacnet_network_ports"] = json!([
            {
                "identity": {
                    "network_id": "network-A",
                    "port_id": "ip-main",
                    "network_number": 100
                },
                "transport": "ip",
                "enabled": true,
                "mstp": null
            },
            {
                "identity": {
                    "network_id": "network-A",
                    "port_id": "mstp-east",
                    "network_number": 200
                },
                "transport": "mstp",
                "enabled": true,
                "mstp": {
                    "serial_port": "/dev/ttyS4",
                    "baud_rate": 38400,
                    "node_role": "master",
                    "station_mac": 5,
                    "max_master": 127,
                    "max_info_frames": 1,
                    "direction_control": "kernel_managed"
                }
            },
            {
                "identity": {
                    "network_id": "network-A",
                    "port_id": "mstp-west",
                    "network_number": 201
                },
                "transport": "mstp",
                "enabled": true,
                "mstp": {
                    "serial_port": "/dev/ttyS5",
                    "baud_rate": 76800,
                    "node_role": "slave",
                    "station_mac": 128,
                    "max_master": 127,
                    "max_info_frames": 1,
                    "direction_control": "none"
                }
            }
        ]);
        value["bacnet_point_ports"] = json!([{
            "point_id": "ahu_supply_temp",
            "device_instance": 2001,
            "port_id": "mstp-east",
            "network_number": 200
        }]);
        let parsed = parse_and_validate_station_manifest_v1(
            value.to_string().as_bytes(),
            &scope(),
            "bacnet-profile-v1",
            12,
        )
        .unwrap();
        assert_eq!(parsed.bacnet_port_dispatches.len(), 3);
        assert_eq!(parsed.bacnet_port_dispatches[0].port_id, "ip-main");
        assert_eq!(parsed.bacnet_port_dispatches[1].network_number, 200);
        assert_eq!(parsed.bacnet_port_dispatches[2].port_id, "mstp-west");
        assert_eq!(parsed.bacnet_point_ports[0].network_number, 200);
        let mut missing_point_ports = value.clone();
        missing_point_ports
            .as_object_mut()
            .unwrap()
            .remove("bacnet_point_ports");
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                missing_point_ports.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12,
            )
            .unwrap_err(),
            ArtifactResolveError::InvalidPointBindings(
                "bacnet_point_ports_required_for_multi_port_network"
            )
        );
    }

    #[test]
    fn manifest_parser_rejects_reserved_bacnet_device_instance_in_point_port_map() {
        let mut value = manifest(
            "bacnet-ip",
            json!([{
                "device_instance": 2001,
                "object_type": 2,
                "object_instance": 1001,
                "property_id": 85,
                "point_id": "ahu_supply_temp"
            }]),
        );
        value["bacnet_network_ports"] = json!([{
            "identity": {
                "network_id": "network-A",
                "port_id": "ip-main",
                "network_number": 100
            },
            "transport": "ip",
            "enabled": true,
            "mstp": null
        }]);
        value["bacnet_point_ports"] = json!([{
            "point_id": "ahu_supply_temp",
            "device_instance": 4_194_303_u64,
            "port_id": "ip-main",
            "network_number": 100
        }]);

        assert_eq!(
            parse_and_validate_station_manifest_v1(
                value.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12,
            )
            .unwrap_err(),
            ArtifactResolveError::InvalidPointBindings("bacnet_point_port_device_instance_invalid")
        );
    }

    #[test]
    fn manifest_parser_allows_same_object_tuple_on_distinct_bacnet_devices() {
        let value = manifest(
            "bacnet-ip",
            json!([
                {
                    "device_instance": 2001,
                    "object_type": 2,
                    "object_instance": 1001,
                    "property_id": 85,
                    "point_id": "ahu1_supply_temp"
                },
                {
                    "device_instance": 2002,
                    "object_type": 2,
                    "object_instance": 1001,
                    "property_id": 85,
                    "point_id": "ahu2_supply_temp"
                }
            ]),
        );
        let parsed = parse_and_validate_station_manifest_v1(
            value.to_string().as_bytes(),
            &scope(),
            "bacnet-profile-v1",
            12,
        )
        .unwrap();
        assert_eq!(parsed.point_bindings.as_array().unwrap().len(), 2);
        assert_eq!(parsed.point_bindings[0]["device_instance"], 2001);
        assert_eq!(parsed.point_bindings[1]["device_instance"], 2002);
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
            )
            .unwrap_err(),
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
            )
            .unwrap_err(),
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
            )
            .unwrap_err(),
            ArtifactResolveError::ScopeMismatch
        );
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                value.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                13,
            )
            .unwrap_err(),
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
            )
            .unwrap_err(),
            ArtifactResolveError::DuplicatePointId
        );

        let duplicate_bacnet_tuple = manifest(
            "bacnet-ip",
            json!([
                {"device_instance": 2001, "object_type": 2, "object_instance": 1001, "property_id": 85, "point_id": "p1"},
                {"device_instance": 2001, "object_type": 2, "object_instance": 1001, "property_id": 85, "array_index": 4294967295u32, "point_id": "p2"}
            ]),
        );
        assert_eq!(
            parse_and_validate_station_manifest_v1(
                duplicate_bacnet_tuple.to_string().as_bytes(),
                &scope(),
                "bacnet-profile-v1",
                12,
            )
            .unwrap_err(),
            ArtifactResolveError::DuplicateBindingTuple
        );
    }

    #[test]
    fn artifact_identifier_rejects_traversal_and_non_ascii() {
        for value in ["", ".", "..", "a..b", "a/../b", r"a\b", "é", "a\u{0000}b"] {
            assert!(
                validate_artifact_identifier(value, "bad_id").is_err(),
                "{value:?}"
            );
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
        let root = std::env::current_dir().unwrap().join(format!(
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

#[derive(Clone, Debug)]
struct DetachedSignatureEnvelope {
    key_id: String,
    signature_hex: String,
}

impl DetachedSignatureEnvelope {
    fn parse(raw: &[u8]) -> Result<Self, ArtifactResolveError> {
        let value: serde_json::Value = serde_json::from_slice(raw)
            .map_err(|_| ArtifactResolveError::InvalidSignatureEnvelope)?;
        let object = value
            .as_object()
            .ok_or(ArtifactResolveError::InvalidSignatureEnvelope)?;
        if object.len() != 2 {
            return Err(ArtifactResolveError::InvalidSignatureEnvelope);
        }
        let key_id = object
            .get("key_id")
            .and_then(serde_json::Value::as_str)
            .ok_or(ArtifactResolveError::InvalidSignatureEnvelope)?;
        let signature_hex = object
            .get("signature_hex")
            .and_then(serde_json::Value::as_str)
            .ok_or(ArtifactResolveError::InvalidSignatureEnvelope)?;
        Ok(Self {
            key_id: key_id.to_owned(),
            signature_hex: signature_hex.to_owned(),
        })
    }
}

fn decode_fixed_hex<const N: usize>(input: &str) -> Result<[u8; N], ArtifactResolveError> {
    if input.len() != N * 2 || !input.is_ascii() {
        return Err(ArtifactResolveError::InvalidSignatureEnvelope);
    }
    let mut output = [0u8; N];
    for (index, byte) in output.iter_mut().enumerate() {
        let high = hex_nibble(input.as_bytes()[index * 2])
            .ok_or(ArtifactResolveError::InvalidSignatureEnvelope)?;
        let low = hex_nibble(input.as_bytes()[index * 2 + 1])
            .ok_or(ArtifactResolveError::InvalidSignatureEnvelope)?;
        *byte = (high << 4) | low;
    }
    Ok(output)
}
fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
fn constant_time_eq_32(left: &[u8; 32], right: &[u8; 32]) -> bool {
    left.iter()
        .zip(right.iter())
        .fold(0u8, |d, (a, b)| d | (a ^ b))
        == 0
}

/// Crypto boundary for exact manifest bytes. The public key must be read only
/// from the service-owned trust store by the forthcoming secure file reader.
#[allow(clippy::too_many_arguments)] // Explicitly separates signed bytes from trust and artifact identity context.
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
    let expected_digest = decode_fixed_hex::<32>(expected_sha256_hex)
        .map_err(|_| ArtifactResolveError::DigestMismatch)?;
    let actual_digest: [u8; 32] = Sha256::digest(raw_manifest_bytes).into();
    if !constant_time_eq_32(&actual_digest, &expected_digest) {
        return Err(ArtifactResolveError::DigestMismatch);
    }

    let envelope = DetachedSignatureEnvelope::parse(raw_signature_envelope)?;
    validate_artifact_identifier(&envelope.key_id, "invalid_signature_key_id")?;
    if !config.is_key_trusted(&envelope.key_id) {
        return Err(ArtifactResolveError::UntrustedSigningKey);
    }

    let public_key: [u8; 32] = trusted_public_key_bytes
        .try_into()
        .map_err(|_| ArtifactResolveError::InvalidPublicKey)?;
    let verifying_key = VerifyingKey::from_bytes(&public_key)
        .map_err(|_| ArtifactResolveError::InvalidPublicKey)?;
    let signature_bytes = decode_fixed_hex::<64>(&envelope.signature_hex)?;
    let signature = Signature::from_bytes(&signature_bytes);
    verifying_key
        .verify_strict(raw_manifest_bytes, &signature)
        .map_err(|_| ArtifactResolveError::SignatureVerificationFailed)?;

    // JSON parsing is reachable only after digest and signature verification.
    let mut resolved = parse_and_validate_station_manifest_v1(
        raw_manifest_bytes,
        expected_scope,
        expected_profile_id,
        expected_artifact_generation,
    )?;
    // Only the authenticated byte-level boundary may attach a verified digest.
    resolved.verified_manifest_sha256 = Some(expected_sha256_hex.to_owned());
    Ok(resolved)
}

#[cfg(all(test, unix))]
mod unix_reader_tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn temp_dir(label: &str) -> PathBuf {
        let path = std::env::current_dir().unwrap().join(format!(
            "avic-fs-reader-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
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
    #[cfg(any(unix, windows))]
    use ed25519_dalek::{Signer, SigningKey};
    #[cfg(any(unix, windows))]
    use serde_json::json;
    #[cfg(any(unix, windows))]
    use sha2::{Digest, Sha256};

    #[cfg(unix)]
    fn config(trusted: bool) -> (TrustStoreConfig, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let test_parent = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let root = test_parent.join(format!(
            "avic-crypto-trust-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let ids = if trusted {
            vec!["release-key-1".to_owned()]
        } else {
            vec!["other-key".to_owned()]
        };
        (TrustStoreConfig::new(&root, ids).unwrap(), root)
    }
    #[cfg(windows)]
    fn config(trusted: bool) -> (TrustStoreConfig, std::path::PathBuf) {
        let root = super::windows_trust_io::create_test_trust_root("crypto-trust");
        let ids = if trusted {
            vec!["release-key-1".to_owned()]
        } else {
            vec!["other-key".to_owned()]
        };
        (TrustStoreConfig::new(&root, ids).unwrap(), root)
    }

    #[allow(dead_code)] // Shared WorkerScope fixture for cross-platform crypto tests.
    fn scope() -> WorkerScope {
        WorkerScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_id: "00000000-0000-4000-8000-000000000001".into(),
        }
    }
    #[cfg(any(unix, windows))]
    fn signed_fixture() -> (Vec<u8>, Vec<u8>, [u8; 32], [u8; 32]) {
        let manifest = json!({"manifest_version":1,"installation_id":"install-a","project_id":"project-a",
            "station_id":"station-a","driver_instance_id":"driver-a","profile_id":"profile-a","protocol":"modbus-tcp",
            "artifact_generation":7,"source_id":"source-a","point_bindings":[{"unit_id":1,"function":3,"address":100,"point_id":"p1"}]})
            .to_string().into_bytes();
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let sig = key.sign(&manifest);
        let envelope = json!({"key_id":"release-key-1","signature_hex":sig.to_bytes().iter().map(|b|format!("{b:02x}")).collect::<String>()}).to_string().into_bytes();
        let digest: [u8; 32] = Sha256::digest(&manifest).into();
        (manifest, envelope, digest, key.verifying_key().to_bytes())
    }
    #[cfg(any(unix, windows))]
    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn crypto_accepts_exact_signed_manifest_and_digest() {
        let (cfg, root) = config(true);
        let (m, s, d, k) = signed_fixture();
        let parsed = authenticate_and_parse_station_manifest_v1(
            &m,
            &s,
            &hex(&d),
            &cfg,
            &k,
            &scope(),
            "profile-a",
            7,
        )
        .unwrap();
        assert_eq!(parsed.artifact_generation, 7);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(any(unix, windows))]
    #[test]
    fn crypto_rejects_modified_manifest_before_json_parse() {
        let (cfg, root) = config(true);
        let (mut m, s, d, k) = signed_fixture();
        m[0] ^= 1;
        assert_eq!(
            authenticate_and_parse_station_manifest_v1(
                &m,
                &s,
                &hex(&d),
                &cfg,
                &k,
                &scope(),
                "profile-a",
                7
            )
            .unwrap_err(),
            ArtifactResolveError::DigestMismatch
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(any(unix, windows))]
    #[test]
    fn crypto_rejects_untrusted_key_id() {
        let (cfg, root) = config(false);
        let (m, s, d, k) = signed_fixture();
        assert_eq!(
            authenticate_and_parse_station_manifest_v1(
                &m,
                &s,
                &hex(&d),
                &cfg,
                &k,
                &scope(),
                "profile-a",
                7
            )
            .unwrap_err(),
            ArtifactResolveError::UntrustedSigningKey
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(any(unix, windows))]
    #[test]
    fn crypto_rejects_wrong_expected_digest() {
        let (cfg, root) = config(true);
        let (m, s, _d, k) = signed_fixture();
        assert_eq!(
            authenticate_and_parse_station_manifest_v1(
                &m,
                &s,
                &"00".repeat(32),
                &cfg,
                &k,
                &scope(),
                "profile-a",
                7
            )
            .unwrap_err(),
            ArtifactResolveError::DigestMismatch
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(any(unix, windows))]
    #[test]
    fn crypto_rejects_modified_manifest_when_digest_is_recomputed_but_signature_is_stale() {
        let (cfg, root) = config(true);
        let (mut manifest, envelope, _digest, public_key) = signed_fixture();
        manifest[0] ^= 1;
        let changed_digest: [u8; 32] = Sha256::digest(&manifest).into();
        assert_eq!(
            authenticate_and_parse_station_manifest_v1(
                &manifest,
                &envelope,
                &hex(&changed_digest),
                &cfg,
                &public_key,
                &scope(),
                "profile-a",
                7,
            )
            .unwrap_err(),
            ArtifactResolveError::SignatureVerificationFailed
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn crypto_rejects_bad_signature_and_public_key_lengths() {
        let (cfg, root) = config(true);
        let (m, s, d, k) = signed_fixture();
        let bad = br#"{"key_id":"release-key-1","signature_hex":"abcd"}"#;
        assert_eq!(
            authenticate_and_parse_station_manifest_v1(
                &m,
                bad,
                &hex(&d),
                &cfg,
                &k,
                &scope(),
                "profile-a",
                7
            )
            .unwrap_err(),
            ArtifactResolveError::InvalidSignatureEnvelope
        );
        assert_eq!(
            authenticate_and_parse_station_manifest_v1(
                &m,
                &s,
                &hex(&d),
                &cfg,
                &[1, 2, 3],
                &scope(),
                "profile-a",
                7
            )
            .unwrap_err(),
            ArtifactResolveError::InvalidPublicKey
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// Filesystem-backed production resolver. The trust root is pinned at Host
/// startup and is never supplied through Host Control IPC.
pub struct FsStationArtifactManifestResolver {
    #[cfg_attr(windows, allow(dead_code))]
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
        let envelope = DetachedSignatureEnvelope::parse(&signature_bytes)
            .map_err(|_| "station_manifest_signature_envelope_invalid")?;
        validate_artifact_identifier(&envelope.key_id, "invalid_signature_key_id")
            .map_err(|e| e.as_code())?;
        if !self.config.is_key_trusted(&envelope.key_id) {
            return Err("station_manifest_untrusted_signing_key");
        }
        let root =
            unix_secure_open_trust_root(self.config.trust_root()).map_err(|e| e.as_code())?;
        let keys = unix_open_child_dir(root.as_raw_fd(), "keys").map_err(|e| e.as_code())?;
        let key_name = format!("{}.pub", envelope.key_id);
        let public_key_hex =
            unix_read_file_at(keys.as_raw_fd(), &key_name, 64).map_err(|e| e.as_code())?;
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
        )
        .map_err(|e| e.as_code())?;
        // Zero means "validate nonzero here"; Host Control compares the
        // authenticated generation with PreparedWorkerInstance before effects.
        let mut resolved = authenticate_and_parse_station_manifest_v1(
            &manifest_bytes,
            &signature_bytes,
            manifest_sha256,
            &self.config,
            &public_key,
            scope,
            profile_id,
            0,
        )
        .map_err(|e| e.as_code())?;
        // This identity is minted only after the exact manifest bytes passed
        // digest, trusted-key and Ed25519 verification, and its embedded scope
        // matched the immutable WorkerScope supplied by Host Control.
        resolved.identity = Some(crate::host_control::VerifiedStationArtifactIdentity {
            installation_id: scope.installation_id.clone(),
            project_id: scope.project_id.clone(),
            station_id: scope.station_id.clone(),
            driver_instance_id: scope.driver_instance_id.clone(),
            artifact_id: manifest_id.to_owned(),
            generation: resolved.artifact_generation,
        });
        Ok(resolved)
    }
}

#[cfg(windows)]
impl crate::host_control::TrustedManifestResolver for FsStationArtifactManifestResolver {
    fn resolve(
        &self,
        scope: &WorkerScope,
        profile_id: &str,
        manifest_id: &str,
        manifest_sha256: &str,
    ) -> Result<ResolvedPointManifest, &'static str> {
        self.config
            .validate_trust_root()
            .map_err(|error| error.as_code())?;
        validate_artifact_identifier(profile_id, "invalid_profile_id")
            .map_err(|error| error.as_code())?;
        let directory = windows_trust_io::open_manifest_directory(&self.config, scope, manifest_id)
            .map_err(|error| error.as_code())?;
        let signature_bytes =
            windows_trust_io::read_trusted_file_at(directory.raw(), "manifest.sig", 4 * 1024)
                .map_err(|error| error.as_code())?;
        let envelope = DetachedSignatureEnvelope::parse(&signature_bytes)
            .map_err(|_| "station_manifest_signature_envelope_invalid")?;
        validate_artifact_identifier(&envelope.key_id, "invalid_signature_key_id")
            .map_err(|error| error.as_code())?;
        if !self.config.is_key_trusted(&envelope.key_id) {
            return Err("station_manifest_untrusted_signing_key");
        }

        let keys =
            windows_trust_io::open_keys_directory(&self.config).map_err(|error| error.as_code())?;
        let key_name = format!("{}.pub", envelope.key_id);
        let public_key_hex = windows_trust_io::read_trusted_file_at(keys.raw(), &key_name, 64)
            .map_err(|error| error.as_code())?;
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
        let manifest_bytes = windows_trust_io::read_trusted_file_at(
            directory.raw(),
            "manifest.json",
            MAX_STATION_MANIFEST_BYTES,
        )
        .map_err(|error| error.as_code())?;
        let mut resolved = authenticate_and_parse_station_manifest_v1(
            &manifest_bytes,
            &signature_bytes,
            manifest_sha256,
            &self.config,
            &public_key,
            scope,
            profile_id,
            0,
        )
        .map_err(|error| error.as_code())?;
        resolved.identity = Some(crate::host_control::VerifiedStationArtifactIdentity {
            installation_id: scope.installation_id.clone(),
            project_id: scope.project_id.clone(),
            station_id: scope.station_id.clone(),
            driver_instance_id: scope.driver_instance_id.clone(),
            artifact_id: manifest_id.to_owned(),
            generation: resolved.artifact_generation,
        });
        Ok(resolved)
    }
}

#[cfg(all(test, windows))]
mod windows_resolver_integration_tests {
    use super::*;
    use crate::host_control::TrustedManifestResolver;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;
    use sha2::{Digest, Sha256};
    fn temp_trust_root() -> PathBuf {
        super::windows_trust_io::create_test_trust_root("resolver-e2e")
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn filesystem_resolver_authenticates_manifest_and_mints_worker_identity() {
        let root = temp_trust_root();
        let key = SigningKey::from_bytes(&[19u8; 32]);
        let manifest = json!({
            "manifest_version": 1,
            "installation_id": "install-a",
            "project_id": "project-a",
            "station_id": "station-a",
            "driver_instance_id": "driver-a",
            "profile_id": "modbus-profile-v1",
            "protocol": "modbus-tcp",
            "artifact_generation": 23,
            "source_id": "source-a",
            "point_bindings": [{
                "unit_id": 1,
                "function": 3,
                "address": 40001,
                "point_id": "supply_temp"
            }]
        })
        .to_string()
        .into_bytes();
        let signature = key.sign(&manifest);
        let signature_envelope = json!({
            "key_id": "release-key-1",
            "signature_hex": hex(&signature.to_bytes())
        })
        .to_string()
        .into_bytes();
        let digest = hex(&Sha256::digest(&manifest));

        let artifact_dir = root
            .join("station-artifacts")
            .join("install-a")
            .join("project-a")
            .join("station-a")
            .join("manifest-23");
        let keys_dir = root.join("keys");
        std::fs::create_dir_all(&artifact_dir).unwrap();
        std::fs::create_dir_all(&keys_dir).unwrap();
        std::fs::write(
            keys_dir.join("release-key-1.pub"),
            hex(&key.verifying_key().to_bytes()),
        )
        .unwrap();
        std::fs::write(artifact_dir.join("manifest.json"), &manifest).unwrap();
        std::fs::write(artifact_dir.join("manifest.sig"), &signature_envelope).unwrap();

        let config = TrustStoreConfig::new(&root, vec!["release-key-1".to_owned()]).unwrap();
        let resolver = FsStationArtifactManifestResolver::new(config).unwrap();
        let scope = WorkerScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_id: "00000000-0000-4000-8000-000000000001".into(),
        };

        let resolved = resolver
            .resolve(&scope, "modbus-profile-v1", "manifest-23", &digest)
            .unwrap();

        assert_eq!(resolved.artifact_generation, 23);
        assert_eq!(resolved.point_ids, vec!["supply_temp"]);
        assert_eq!(
            resolved.verified_manifest_sha256.as_deref(),
            Some(digest.as_str())
        );
        let identity = resolved
            .identity
            .expect("identity only after filesystem verification");
        assert_eq!(identity.installation_id, "install-a");
        assert_eq!(identity.project_id, "project-a");
        assert_eq!(identity.station_id, "station-a");
        assert_eq!(identity.driver_instance_id, "driver-a");
        assert_eq!(identity.artifact_id, "manifest-23");
        assert_eq!(identity.generation, 23);

        drop(resolver);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_resolver_rejects_expected_digest_mismatch_before_identity_minting() {
        let root = temp_trust_root();
        let key = SigningKey::from_bytes(&[41u8; 32]);
        let manifest = json!({
            "manifest_version": 1,
            "installation_id": "install-a",
            "project_id": "project-a",
            "station_id": "station-a",
            "driver_instance_id": "driver-a",
            "profile_id": "modbus-profile-v1",
            "protocol": "modbus-tcp",
            "artifact_generation": 41,
            "source_id": "source-a",
            "point_bindings": [{
                "unit_id": 1,
                "function": 3,
                "address": 40001,
                "point_id": "supply_temp"
            }]
        })
        .to_string()
        .into_bytes();
        let signature = key.sign(&manifest);
        let signature_envelope = json!({
            "key_id": "release-key-1",
            "signature_hex": hex(&signature.to_bytes())
        })
        .to_string()
        .into_bytes();

        let artifact_dir = root
            .join("station-artifacts")
            .join("install-a")
            .join("project-a")
            .join("station-a")
            .join("manifest-41");
        let keys_dir = root.join("keys");
        std::fs::create_dir_all(&artifact_dir).unwrap();
        std::fs::create_dir_all(&keys_dir).unwrap();
        std::fs::write(
            keys_dir.join("release-key-1.pub"),
            hex(&key.verifying_key().to_bytes()),
        )
        .unwrap();
        std::fs::write(artifact_dir.join("manifest.json"), &manifest).unwrap();
        std::fs::write(artifact_dir.join("manifest.sig"), &signature_envelope).unwrap();

        let config = TrustStoreConfig::new(&root, vec!["release-key-1".to_owned()]).unwrap();
        let resolver = FsStationArtifactManifestResolver::new(config).unwrap();
        let scope = WorkerScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_id: "00000000-0000-4000-8000-000000000001".into(),
        };

        // The manifest and detached signature are valid, but the caller's
        // expected content address is deliberately wrong. No verified worker
        // identity may be minted from this request.
        let wrong_digest = "00".repeat(32);
        assert_eq!(
            resolver
                .resolve(&scope, "modbus-profile-v1", "manifest-41", &wrong_digest)
                .unwrap_err(),
            "station_manifest_sha256_mismatch"
        );

        drop(resolver);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_resolver_rejects_modified_detached_signature() {
        let root = temp_trust_root();
        let key = SigningKey::from_bytes(&[37u8; 32]);
        let manifest = json!({
            "manifest_version": 1,
            "installation_id": "install-a",
            "project_id": "project-a",
            "station_id": "station-a",
            "driver_instance_id": "driver-a",
            "profile_id": "modbus-profile-v1",
            "protocol": "modbus-tcp",
            "artifact_generation": 37,
            "source_id": "source-a",
            "point_bindings": [{
                "unit_id": 1,
                "function": 3,
                "address": 40001,
                "point_id": "supply_temp"
            }]
        })
        .to_string()
        .into_bytes();
        let signature = key.sign(&manifest);
        let mut signature_bytes = signature.to_bytes();
        signature_bytes[0] ^= 0x01;
        let signature_envelope = json!({
            "key_id": "release-key-1",
            "signature_hex": hex(&signature_bytes)
        })
        .to_string()
        .into_bytes();
        let digest = hex(&Sha256::digest(&manifest));

        let artifact_dir = root
            .join("station-artifacts")
            .join("install-a")
            .join("project-a")
            .join("station-a")
            .join("manifest-37");
        let keys_dir = root.join("keys");
        std::fs::create_dir_all(&artifact_dir).unwrap();
        std::fs::create_dir_all(&keys_dir).unwrap();
        std::fs::write(
            keys_dir.join("release-key-1.pub"),
            hex(&key.verifying_key().to_bytes()),
        )
        .unwrap();
        std::fs::write(artifact_dir.join("manifest.json"), &manifest).unwrap();
        std::fs::write(artifact_dir.join("manifest.sig"), &signature_envelope).unwrap();

        let config = TrustStoreConfig::new(&root, vec!["release-key-1".to_owned()]).unwrap();
        let resolver = FsStationArtifactManifestResolver::new(config).unwrap();
        let scope = WorkerScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_id: "00000000-0000-4000-8000-000000000001".into(),
        };

        assert_eq!(
            resolver
                .resolve(&scope, "modbus-profile-v1", "manifest-37", &digest)
                .unwrap_err(),
            "station_manifest_signature_invalid"
        );
        drop(resolver);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_resolver_rejects_installation_project_and_station_scope_mismatches() {
        let root = temp_trust_root();
        let key = SigningKey::from_bytes(&[31u8; 32]);
        let keys_dir = root.join("keys");
        std::fs::create_dir_all(&keys_dir).unwrap();
        std::fs::write(
            keys_dir.join("release-key-1.pub"),
            hex(&key.verifying_key().to_bytes()),
        )
        .unwrap();

        let config = TrustStoreConfig::new(&root, vec!["release-key-1".to_owned()]).unwrap();
        let resolver = FsStationArtifactManifestResolver::new(config).unwrap();
        let scope = WorkerScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_id: "00000000-0000-4000-8000-000000000001".into(),
        };

        let cases = [
            (
                "install-b",
                "project-a",
                "station-a",
                31u64,
                "manifest-install",
            ),
            (
                "install-a",
                "project-b",
                "station-a",
                32u64,
                "manifest-project",
            ),
            (
                "install-a",
                "project-a",
                "station-b",
                33u64,
                "manifest-station",
            ),
        ];

        for (installation_id, project_id, station_id, generation, manifest_id) in cases {
            let manifest = json!({
                "manifest_version": 1,
                "installation_id": installation_id,
                "project_id": project_id,
                "station_id": station_id,
                "driver_instance_id": "driver-a",
                "profile_id": "modbus-profile-v1",
                "protocol": "modbus-tcp",
                "artifact_generation": generation,
                "source_id": "source-a",
                "point_bindings": [{
                    "unit_id": 1,
                    "function": 3,
                    "address": 40001,
                    "point_id": "supply_temp"
                }]
            })
            .to_string()
            .into_bytes();
            let signature = key.sign(&manifest);
            let signature_envelope = json!({
                "key_id": "release-key-1",
                "signature_hex": hex(&signature.to_bytes())
            })
            .to_string()
            .into_bytes();
            let digest = hex(&Sha256::digest(&manifest));
            let artifact_dir = root
                .join("station-artifacts")
                .join("install-a")
                .join("project-a")
                .join("station-a")
                .join(manifest_id);
            std::fs::create_dir_all(&artifact_dir).unwrap();
            std::fs::write(artifact_dir.join("manifest.json"), &manifest).unwrap();
            std::fs::write(artifact_dir.join("manifest.sig"), &signature_envelope).unwrap();

            assert_eq!(
                resolver
                    .resolve(&scope, "modbus-profile-v1", manifest_id, &digest)
                    .unwrap_err(),
                "station_manifest_scope_mismatch",
                "scope mismatch must be rejected for manifest {manifest_id}"
            );
        }

        drop(resolver);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_resolver_rejects_manifest_id_path_traversal_before_open() {
        let root = temp_trust_root();
        let config = TrustStoreConfig::new(&root, vec!["release-key-1".to_owned()]).unwrap();
        let resolver = FsStationArtifactManifestResolver::new(config).unwrap();
        let scope = WorkerScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_id: "00000000-0000-4000-8000-000000000001".into(),
        };

        assert_eq!(
            resolver
                .resolve(&scope, "modbus-profile-v1", "../outside", &"0".repeat(64))
                .unwrap_err(),
            "invalid_manifest_id"
        );
        drop(resolver);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_resolver_rejects_signed_manifest_outside_requested_worker_scope() {
        let root = temp_trust_root();
        let key = SigningKey::from_bytes(&[21u8; 32]);
        let manifest = json!({
            "manifest_version": 1,
            "installation_id": "install-a",
            "project_id": "project-a",
            "station_id": "station-a",
            "driver_instance_id": "another-driver",
            "profile_id": "modbus-profile-v1",
            "protocol": "modbus-tcp",
            "artifact_generation": 24,
            "source_id": "source-a",
            "point_bindings": [{
                "unit_id": 1,
                "function": 3,
                "address": 40001,
                "point_id": "supply_temp"
            }]
        })
        .to_string()
        .into_bytes();
        let signature = key.sign(&manifest);
        let signature_envelope = json!({
            "key_id": "release-key-1",
            "signature_hex": hex(&signature.to_bytes())
        })
        .to_string()
        .into_bytes();
        let digest = hex(&Sha256::digest(&manifest));

        let artifact_dir = root
            .join("station-artifacts")
            .join("install-a")
            .join("project-a")
            .join("station-a")
            .join("manifest-24");
        let keys_dir = root.join("keys");
        std::fs::create_dir_all(&artifact_dir).unwrap();
        std::fs::create_dir_all(&keys_dir).unwrap();
        std::fs::write(
            keys_dir.join("release-key-1.pub"),
            hex(&key.verifying_key().to_bytes()),
        )
        .unwrap();
        std::fs::write(artifact_dir.join("manifest.json"), &manifest).unwrap();
        std::fs::write(artifact_dir.join("manifest.sig"), &signature_envelope).unwrap();

        let config = TrustStoreConfig::new(&root, vec!["release-key-1".to_owned()]).unwrap();
        let resolver = FsStationArtifactManifestResolver::new(config).unwrap();
        let scope = WorkerScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "driver-a".into(),
            worker_id: "00000000-0000-4000-8000-000000000001".into(),
        };

        assert_eq!(
            resolver
                .resolve(&scope, "modbus-profile-v1", "manifest-24", &digest)
                .unwrap_err(),
            "station_manifest_scope_mismatch"
        );
        drop(resolver);
        std::fs::remove_dir_all(root).unwrap();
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

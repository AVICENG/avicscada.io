//! Windows service-account DPAPI Station Control credential store.
use crate::session_auth::SessionContext;
use crate::station_control_handshake::{StationControlSecretStore, StoredStationControlCredential};
use serde::Deserialize;
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSidToSidW, GetNamedSecurityInfoW, GetSecurityInfo, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use windows_sys::Win32::Security::{
    EqualSid, GetAce, GetLengthSid, GetSecurityDescriptorDacl, IsValidSid, ACCESS_ALLOWED_ACE,
    ACE_HEADER, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
use windows_sys::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;
use zeroize::{Zeroize, Zeroizing};

const MAX_PROTECTED_FILE_BYTES: u64 = 16 * 1024;
const MAX_PLAINTEXT_BYTES: usize = 8 * 1024;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

const DELETE_ACCESS: u32 = 0x0001_0000;
const FILE_DISPOSITION_INFO_CLASS: i32 = 4;

#[repr(C)]
struct FileDispositionInfo {
    delete_file: u8,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetFileInformationByHandle(
        file: *mut c_void,
        information_class: i32,
        information: *const c_void,
        buffer_size: u32,
    ) -> i32;
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct CredentialFile {
    schema: u32,
    key_id: String,
    context: SessionContext,
    capability_digest_hex: String,
    secret_hex: String,
}

pub struct WindowsStationControlSecretStore {
    root: PathBuf,
    service_sid: Vec<u8>,
}

impl WindowsStationControlSecretStore {
    /// service_sid comes only from trusted SCM startup composition.
    pub fn open(root: impl AsRef<Path>, service_sid: &str) -> io::Result<Self> {
        let root = root.as_ref();
        if !root.is_absolute() || root.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(invalid(
                "credential root must be absolute and traversal-free",
            ));
        }
        let canonical = std::fs::canonicalize(root)?;
        if canonical != root {
            return Err(denied("credential root must not traverse reparse points"));
        }
        let metadata = std::fs::symlink_metadata(&canonical)?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(denied(
                "credential root must be a real non-reparse directory",
            ));
        }
        let sid = parse_sid(service_sid)?;
        verify_service_acl(&canonical, &sid)?;
        Ok(Self {
            root: canonical,
            service_sid: sid,
        })
    }

    /// Provision one credential under the already ACL-protected service directory.
    /// This operation is create-only: rotation must revoke/remove the old record
    /// through a separately audited installer transaction before reprovisioning.
    pub fn provision(
        &self,
        key_id: &str,
        context: SessionContext,
        mut capability_digest: [u8; 32],
        mut secret: Vec<u8>,
    ) -> io::Result<()> {
        if context.validate().is_err()
            || !(32..=4096).contains(&secret.len())
            || capability_digest.iter().all(|byte| *byte == 0)
        {
            secret.zeroize();
            capability_digest.zeroize();
            return Err(invalid("credential scope or material rejected"));
        }
        let filename = match Self::filename(key_id) {
            Ok(value) => value,
            Err(error) => {
                secret.zeroize();
                return Err(error);
            }
        };
        let mut record = CredentialFile {
            schema: 1,
            key_id: key_id.to_owned(),
            context,
            capability_digest_hex: encode_hex(&capability_digest),
            secret_hex: encode_hex(&secret),
        };
        secret.zeroize();
        capability_digest.zeroize();
        let plaintext_result = serde_json::to_vec(&record);
        record.secret_hex.zeroize();
        record.capability_digest_hex.zeroize();
        let mut plaintext = Zeroizing::new(
            plaintext_result.map_err(|_| invalid("credential record serialization failed"))?,
        );
        let entropy_bytes = key_id.as_bytes();
        let input = CRYPT_INTEGER_BLOB {
            cbData: plaintext.len() as u32,
            pbData: plaintext.as_mut_ptr(),
        };
        let entropy = CRYPT_INTEGER_BLOB {
            cbData: entropy_bytes.len() as u32,
            pbData: entropy_bytes.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        plaintext.zeroize();
        if ok == 0
            || output.pbData.is_null()
            || output.cbData == 0
            || output.cbData as u64 > MAX_PROTECTED_FILE_BYTES
        {
            if !output.pbData.is_null() {
                unsafe {
                    zero_and_free_dpapi(output.pbData, output.cbData as usize);
                }
            }
            return Err(denied("DPAPI service-account protection failed"));
        }
        let mut protected = unsafe {
            Zeroizing::new(
                std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec(),
            )
        };
        unsafe {
            zero_and_free_dpapi(output.pbData, output.cbData as usize);
        }
        let path = self.root.join(filename);
        let write_result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&path)?;
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            {
                return Err(denied(
                    "new credential file is not a regular non-reparse file",
                ));
            }
            verify_service_acl_handle(file.as_raw_handle(), &self.service_sid)?;
            file.write_all(&protected)?;
            file.sync_all()?;
            Ok(())
        })();
        protected.zeroize();
        if write_result.is_err() {
            let _ = std::fs::remove_file(&path);
        }
        write_result
    }

    /// Mark the verified credential object for deletion through its opened
    /// handle, avoiding a path-based verify-then-delete race. Active sessions
    /// must be fenced and endpoints disarmed by the caller before this call.
    pub fn revoke(&self, key_id: &str) -> io::Result<()> {
        let path = self.root.join(Self::filename(key_id)?);
        let file = OpenOptions::new()
            .read(true)
            .access_mode(DELETE_ACCESS | 0x0000_0080) // DELETE | FILE_READ_ATTRIBUTES
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || metadata.len() == 0
            || metadata.len() > MAX_PROTECTED_FILE_BYTES
        {
            return Err(denied(
                "credential revocation target type, reparse state or size rejected",
            ));
        }
        let handle = file.as_raw_handle();
        verify_service_acl_handle(handle, &self.service_sid)?;
        let disposition = FileDispositionInfo { delete_file: 1 };
        let ok = unsafe {
            SetFileInformationByHandle(
                handle,
                FILE_DISPOSITION_INFO_CLASS,
                &disposition as *const _ as *const c_void,
                std::mem::size_of::<FileDispositionInfo>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        drop(file);
        Ok(())
    }

    fn filename(key_id: &str) -> io::Result<String> {
        if key_id.is_empty()
            || key_id.len() > 96
            || !key_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            || key_id == "."
            || key_id == ".."
        {
            return Err(invalid("invalid credential key ID"));
        }
        Ok(format!("credential-{key_id}.dpapi"))
    }
}

impl StationControlSecretStore for WindowsStationControlSecretStore {
    fn load(&self, key_id: &str) -> io::Result<StoredStationControlCredential> {
        let path = self.root.join(Self::filename(key_id)?);
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || metadata.len() == 0
            || metadata.len() > MAX_PROTECTED_FILE_BYTES
        {
            return Err(denied(
                "credential file type, reparse state or size rejected",
            ));
        }
        verify_service_acl_handle(file.as_raw_handle(), &self.service_sid)?;
        let mut protected = Zeroizing::new(Vec::with_capacity(metadata.len() as usize));
        file.take(MAX_PROTECTED_FILE_BYTES + 1)
            .read_to_end(&mut protected)?;
        if protected.len() as u64 > MAX_PROTECTED_FILE_BYTES {
            return Err(invalid_data("DPAPI credential exceeds size limit"));
        }
        let entropy_bytes = key_id.as_bytes();
        let input = CRYPT_INTEGER_BLOB {
            cbData: protected.len() as u32,
            pbData: protected.as_mut_ptr(),
        };
        let entropy = CRYPT_INTEGER_BLOB {
            cbData: entropy_bytes.len() as u32,
            pbData: entropy_bytes.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        protected.zeroize();
        if ok == 0 {
            return Err(denied("DPAPI service-account decryption failed"));
        }
        if output.pbData.is_null()
            || output.cbData == 0
            || output.cbData as usize > MAX_PLAINTEXT_BYTES
        {
            if !output.pbData.is_null() {
                unsafe {
                    zero_and_free_dpapi(output.pbData, output.cbData as usize);
                }
            }
            return Err(invalid_data("DPAPI plaintext length rejected"));
        }
        let mut plaintext = unsafe {
            Zeroizing::new(
                std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec(),
            )
        };
        unsafe {
            zero_and_free_dpapi(output.pbData, output.cbData as usize);
        }
        let mut record: CredentialFile = serde_json::from_slice(&plaintext)
            .map_err(|_| invalid_data("DPAPI credential record malformed"))?;
        plaintext.zeroize();
        if record.schema != 1 || record.key_id != key_id || record.context.validate().is_err() {
            record.secret_hex.zeroize();
            record.capability_digest_hex.zeroize();
            return Err(denied("DPAPI credential scope rejected"));
        }
        let mut secret = match decode_hex(&record.secret_hex) {
            Ok(v) => v,
            Err(e) => {
                record.secret_hex.zeroize();
                record.capability_digest_hex.zeroize();
                return Err(e);
            }
        };
        let mut capability = match decode_hex(&record.capability_digest_hex) {
            Ok(v) => v,
            Err(e) => {
                secret.zeroize();
                record.secret_hex.zeroize();
                record.capability_digest_hex.zeroize();
                return Err(e);
            }
        };
        record.secret_hex.zeroize();
        record.capability_digest_hex.zeroize();
        if !(32..=4096).contains(&secret.len()) || capability.len() != 32 {
            secret.zeroize();
            capability.zeroize();
            return Err(invalid_data("DPAPI credential material length rejected"));
        }
        let mut digest = [0u8; 32];
        digest.copy_from_slice(&capability);
        capability.zeroize();
        let result = StoredStationControlCredential::new(
            record.key_id,
            record.context,
            digest,
            std::mem::take(&mut secret),
        );
        secret.zeroize();
        Ok(result)
    }
}

fn verify_service_acl_handle(handle: *mut c_void, service_sid: &[u8]) -> io::Result<()> {
    let mut owner = std::ptr::null_mut();
    let mut dacl = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let result = validate_security_descriptor(owner, dacl, descriptor, service_sid);
    unsafe {
        LocalFree(descriptor);
    }
    result
}

/// Verify Host-managed files/directories. Unlike the credential store, Host
/// data permits explicit SYSTEM and local Administrators ACEs. The configured
/// Host account remains the owner/primary writer; Core and other principals
/// are rejected. The ACL must be explicit (no inherited ACEs).
pub fn verify_host_object_acl(path: &Path, service_sid: &str) -> io::Result<()> {
    let host_sid = parse_sid(service_sid)?;
    let system_sid = parse_sid("S-1-5-18")?;
    let administrators_sid = parse_sid("S-1-5-32-544")?;
    verify_host_acl(path, &host_sid, &system_sid, &administrators_sid)
}

fn verify_host_acl(
    path: &Path,
    host_sid: &[u8],
    system_sid: &[u8],
    administrators_sid: &[u8],
) -> io::Result<()> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut owner = std::ptr::null_mut();
    let mut dacl = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let result = validate_host_security_descriptor(
        owner,
        dacl,
        descriptor,
        host_sid,
        system_sid,
        administrators_sid,
    );
    unsafe {
        LocalFree(descriptor);
    }
    result
}

fn validate_host_security_descriptor(
    owner: *mut c_void,
    dacl: *mut windows_sys::Win32::Security::ACL,
    descriptor: *mut c_void,
    host_sid: &[u8],
    system_sid: &[u8],
    administrators_sid: &[u8],
) -> io::Result<()> {
    let owner_allowed = [host_sid, system_sid, administrators_sid]
        .iter()
        .any(|sid| {
            !owner.is_null()
                && unsafe { IsValidSid(owner) } != 0
                && unsafe { EqualSid(owner, sid.as_ptr() as *mut _) } != 0
        });
    if !owner_allowed || dacl.is_null() {
        return Err(denied("Host object owner or DACL is not trusted"));
    }
    let mut present = 0;
    let mut descriptor_dacl = std::ptr::null_mut();
    let mut defaulted = 0;
    if unsafe {
        GetSecurityDescriptorDacl(
            descriptor,
            &mut present,
            &mut descriptor_dacl,
            &mut defaulted,
        )
    } == 0
        || present == 0
        || descriptor_dacl.is_null()
        || descriptor_dacl != dacl
    {
        return Err(denied("Host object has missing or null DACL"));
    }
    if unsafe { (*dacl).AceCount } == 0 {
        return Err(denied("Host object DACL is empty"));
    }
    for index in 0..unsafe { (*dacl).AceCount } {
        let mut ace = std::ptr::null_mut();
        if unsafe { GetAce(dacl, index as u32, &mut ace) } == 0 || ace.is_null() {
            return Err(denied("Host object DACL ACE could not be inspected"));
        }
        let header = unsafe { &*(ace as *const ACE_HEADER) };
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE as u8 || header.AceFlags & 0x10 != 0 {
            return Err(denied("Host object DACL has unsupported or inherited ACE"));
        }
        let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
        let sid_ptr = &allowed.SidStart as *const u32 as *mut _;
        if unsafe { IsValidSid(sid_ptr) } == 0 {
            return Err(denied("Host object DACL contains invalid SID"));
        }
        let is_host = unsafe { EqualSid(sid_ptr, host_sid.as_ptr() as *mut _) } != 0;
        let is_privileged = unsafe { EqualSid(sid_ptr, system_sid.as_ptr() as *mut _) } != 0
            || unsafe { EqualSid(sid_ptr, administrators_sid.as_ptr() as *mut _) } != 0;
        if !is_host && !is_privileged {
            return Err(denied(
                "Host object DACL grants access outside Host/SYSTEM/Administrators",
            ));
        }
        if is_host {
            validate_service_ace_mask(allowed.Mask)?;
        } else if allowed.Mask == 0 {
            return Err(denied("Host object privileged ACE has empty access mask"));
        }
    }
    Ok(())
}

fn verify_service_acl(path: &Path, service_sid: &[u8]) -> io::Result<()> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut owner = std::ptr::null_mut();
    let mut dacl = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let result = validate_security_descriptor(owner, dacl, descriptor, service_sid);
    unsafe {
        LocalFree(descriptor);
    }
    result
}

fn validate_security_descriptor(
    owner: *mut c_void,
    dacl: *mut windows_sys::Win32::Security::ACL,
    descriptor: *mut c_void,
    service_sid: &[u8],
) -> io::Result<()> {
    if owner.is_null()
        || dacl.is_null()
        || unsafe { IsValidSid(owner) } == 0
        || unsafe { EqualSid(owner, service_sid.as_ptr() as *mut _) } == 0
    {
        return Err(denied(
            "credential object owner is not configured service SID",
        ));
    }
    let mut present = 0;
    let mut descriptor_dacl = std::ptr::null_mut();
    let mut defaulted = 0;
    if unsafe {
        GetSecurityDescriptorDacl(
            descriptor,
            &mut present,
            &mut descriptor_dacl,
            &mut defaulted,
        )
    } == 0
        || present == 0
        || descriptor_dacl.is_null()
        || descriptor_dacl != dacl
    {
        return Err(denied("credential object has missing or null DACL"));
    }
    let ace_count = unsafe { (*dacl).AceCount };
    if ace_count == 0 {
        return Err(denied("credential DACL grants no explicit service access"));
    }
    for index in 0..ace_count {
        let mut ace = std::ptr::null_mut();
        if unsafe { GetAce(dacl, index as u32, &mut ace) } == 0 || ace.is_null() {
            return Err(denied("credential DACL ACE could not be inspected"));
        }
        let header = unsafe { &*(ace as *const ACE_HEADER) };
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE as u8 {
            return Err(denied("credential DACL contains unsupported ACE type"));
        }
        // Inherited ACEs make the effective access depend on parent ACL state.
        // Require an explicit, service-local ACL and reject rights that would
        // let the service rewrite its own security boundary or take ownership.
        if header.AceFlags & 0x10 != 0 {
            return Err(denied("credential DACL contains inherited ACE"));
        }
        let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
        validate_service_ace_mask(allowed.Mask)?;
        let sid_ptr = &allowed.SidStart as *const u32 as *mut _;
        if unsafe { IsValidSid(sid_ptr) } == 0
            || unsafe { EqualSid(sid_ptr, service_sid.as_ptr() as *mut _) } == 0
        {
            return Err(denied("credential DACL grants access outside service SID"));
        }
    }
    Ok(())
}

fn validate_service_ace_mask(mask: u32) -> io::Result<()> {
    const WRITE_DAC: u32 = 0x0004_0000;
    const WRITE_OWNER: u32 = 0x0008_0000;
    const ACCESS_SYSTEM_SECURITY: u32 = 0x0100_0000;
    const GENERIC_ALL: u32 = 0x1000_0000;
    if mask == 0 || mask & (WRITE_DAC | WRITE_OWNER | ACCESS_SYSTEM_SECURITY | GENERIC_ALL) != 0 {
        return Err(denied(
            "credential DACL ACE contains empty or security-boundary rights",
        ));
    }
    Ok(())
}

fn parse_sid(value: &str) -> io::Result<Vec<u8>> {
    if !value.starts_with("S-1-") || value.len() > 184 {
        return Err(invalid("invalid service SID"));
    }
    let wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut sid = std::ptr::null_mut();
    if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 || sid.is_null() {
        return Err(denied("service SID conversion failed"));
    }
    let length = unsafe { GetLengthSid(sid) } as usize;
    let bytes = unsafe { std::slice::from_raw_parts(sid as *const u8, length) }.to_vec();
    unsafe {
        LocalFree(sid);
    }
    Ok(bytes)
}

unsafe fn zero_and_free_dpapi(ptr: *mut u8, len: usize) {
    std::ptr::write_bytes(ptr, 0, len);
    LocalFree(ptr as *mut c_void);
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

fn decode_hex(value: &str) -> io::Result<Vec<u8>> {
    if value.is_empty()
        || !value.len().is_multiple_of(2)
        || value.len() > 8192
        || !value.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(invalid_data("credential hex encoding rejected"));
    }
    let digit = |b: u8| -> u8 {
        match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => 0,
        }
    };
    Ok(value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| (digit(p[0]) << 4) | digit(p[1]))
        .collect())
}

fn invalid(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s)
}
fn denied(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, s)
}
fn invalid_data(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_non_sid_service_identity() {
        assert!(parse_sid("not-a-sid").is_err());
    }
    #[test]
    fn rejects_path_traversal_key_ids() {
        assert!(WindowsStationControlSecretStore::filename("../escape").is_err());
        assert!(WindowsStationControlSecretStore::filename("valid-key").is_ok());
    }

    #[test]
    fn windows_revoke_uses_handle_disposition_contract() {
        assert_eq!(FILE_DISPOSITION_INFO_CLASS, 4);
        assert_eq!(std::mem::size_of::<FileDispositionInfo>(), 1);
    }

    #[test]
    fn rejects_dacl_masks_that_can_rewrite_the_security_boundary() {
        assert!(validate_service_ace_mask(0).is_err());
        assert!(validate_service_ace_mask(0x0004_0000).is_err()); // WRITE_DAC
        assert!(validate_service_ace_mask(0x0008_0000).is_err()); // WRITE_OWNER
        assert!(validate_service_ace_mask(0x1000_0000).is_err()); // GENERIC_ALL
        assert!(validate_service_ace_mask(0x0012_0089).is_ok()); // bounded data access
    }
}

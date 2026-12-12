//! Native Windows IdentityStore file security primitives.
//!
//! Files and directories are created with a protected DACL at creation time.
//! Existing objects are opened without following reparse points and their
//! owner/DACL are inspected through the same HANDLE used for subsequent I/O.
//! This module is intentionally not wired into IdentityStore until the
//! complete lifecycle (parent, lock, database, temp, backup and replace) is
//! migrated together.

#![cfg(windows)]

use std::{
    ffi::c_void,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::FromRawHandle,
    },
    path::Path,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, LocalFree, HANDLE, INVALID_HANDLE_VALUE,
    },
    Security::{
        EqualSid, GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        PSID, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED,
    },
    Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
    },
    Storage::FileSystem::{
        CreateDirectoryW, CreateFileW, GetFileInformationByHandle,
        BY_HANDLE_FILE_INFORMATION, CREATE_NEW, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING, READ_CONTROL,
    },
};

const ERROR_SUCCESS: u32 = 0;
const FILE_ALL_ACCESS_MASK: u32 = 0x001F_01FF;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0x00;


// Compile-time probe for the pinned windows-sys 0.59 generated NT API surface.
// This deliberately references Microsoft's generated bindings rather than
// maintaining handwritten NT ABI declarations in AVIC.
#[allow(dead_code)]
fn windows_nt_api_binding_compile_probe() {
    let _nt_create_file = windows_sys::Wdk::Storage::FileSystem::NtCreateFile as *const () as usize;
    let _object_attributes_size =
        std::mem::size_of::<windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES>();
    let _io_status_block_size =
        std::mem::size_of::<windows_sys::Win32::System::IO::IO_STATUS_BLOCK>();
}

struct LocalSecurityDescriptor(PSECURITY_DESCRIPTOR);

impl Drop for LocalSecurityDescriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0 as _) };
        }
    }
}

struct SecurityInfo(PSECURITY_DESCRIPTOR);

impl Drop for SecurityInfo {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0 as _) };
        }
    }
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"));
    }
    wide.push(0);
    Ok(wide)
}

fn sid_string(service_sid: &[u8]) -> io::Result<Vec<u16>> {
    if service_sid.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty service SID"));
    }
    let mut text = null_mut();
    let ok = unsafe { ConvertSidToStringSidW(service_sid.as_ptr() as PSID, &mut text) };
    if ok == 0 || text.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut result = Vec::new();
    let mut cursor = text;
    unsafe {
        while *cursor != 0 {
            result.push(*cursor);
            cursor = cursor.add(1);
        }
        LocalFree(text as _);
    }
    Ok(result)
}

fn build_sddl(service_sid: &str) -> String {
    format!("O:{service_sid}D:P(A;;FA;;;SY)(A;;FA;;;{service_sid})")
}

fn descriptor(service_sid: &[u8]) -> io::Result<(LocalSecurityDescriptor, Vec<u16>)> {
    let service = sid_string(service_sid)?;
    let service_text = String::from_utf16(&service)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid service SID text"))?;
    // Explicit owner and protected, non-inheriting DACL. Administrators are
    // deliberately excluded; only the service SID and LocalSystem are allowed.
    let sddl = build_sddl(&service_text);
    let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut raw = null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            SDDL_REVISION_1,
            &mut raw,
            null_mut(),
        )
    };
    if ok == 0 || raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok((LocalSecurityDescriptor(raw), service))
}

fn verify_handle(handle: HANDLE, service_sid: &[u8], expect_directory: bool) -> io::Result<()> {
    // SAFETY: this Win32 output structure is fully initialized by the API on success.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let attrs = info.dwFileAttributes;
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (attrs & FILE_ATTRIBUTE_DIRECTORY != 0) != expect_directory
    {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "unexpected file type or reparse point"));
    }

    let mut owner: PSID = null_mut();
    let mut dacl: *mut ACL = null_mut();
    let mut raw_sd: PSECURITY_DESCRIPTOR = null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut raw_sd,
        )
    };
    if status != ERROR_SUCCESS || raw_sd.is_null() {
        if !raw_sd.is_null() { unsafe { LocalFree(raw_sd as _) }; }
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let info = SecurityInfo(raw_sd);

    if owner.is_null() || unsafe { EqualSid(owner, service_sid.as_ptr() as PSID) } == 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "identity file owner is not the configured service SID"));
    }

    let mut control = 0u16;
    let mut revision = 0u32;
    if unsafe { GetSecurityDescriptorControl(info.0, &mut control, &mut revision) } == 0
        || control & SE_DACL_PROTECTED == 0
    {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "identity file DACL is not protected"));
    }
    let mut dacl_present = 0i32;
    let mut dacl_defaulted = 0i32;
    if unsafe { GetSecurityDescriptorDacl(info.0, &mut dacl_present, &mut dacl, &mut dacl_defaulted) } == 0
        || dacl_present == 0
        || dacl_defaulted != 0
        || dacl.is_null()
    {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "identity file has a null or absent DACL"));
    }
    if unsafe { (*dacl).AceCount } != 2 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "identity file DACL contains unexpected ACEs"));
    }

    let mut service_allowed = false;
    let mut system_allowed = false;
    for index in 0..2u32 {
        let mut ace_ptr: *mut c_void = null_mut();
        if unsafe { GetAce(dacl, index, &mut ace_ptr) } == 0 || ace_ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let header = unsafe { &*(ace_ptr as *const ACE_HEADER) };
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE || header.AceFlags != 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "unsupported or inherited ACE in identity DACL"));
        }
        let ace = unsafe { &*(ace_ptr as *const ACCESS_ALLOWED_ACE) };
        if ace.Mask != FILE_ALL_ACCESS_MASK {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "unexpected identity DACL access mask"));
        }
        let sid = &ace.SidStart as *const u32 as PSID;
        if unsafe { EqualSid(sid, service_sid.as_ptr() as PSID) } != 0 {
            service_allowed = true;
        } else {
            // LocalSystem SID is fixed and validated using its binary form.
            let system = [1u8, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
            if unsafe { EqualSid(sid, system.as_ptr() as PSID) } != 0 {
                system_allowed = true;
            } else {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "unexpected principal in identity DACL"));
            }
        }
    }
    if !service_allowed || !system_allowed {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "required service/System ACE missing"));
    }
    Ok(())
}

/// Creates a new file with a restrictive owner and DACL at creation time.
/// The returned File owns the same HANDLE used for ACL verification and I/O.
pub fn create_new_protected_file(path: &Path, service_sid: &[u8]) -> io::Result<std::fs::File> {
    let (sd, _) = descriptor(service_sid)?;
    let attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let path_wide = wide_path(path)?;
    let handle = unsafe {
        CreateFileW(
            path_wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &attrs,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let owned = OwnedHandle(handle);
    verify_handle(owned.0, service_sid, false)?;
    let raw = owned.0;
    std::mem::forget(owned);
    Ok(unsafe { std::fs::File::from_raw_handle(raw as _) })
}

/// Opens an existing file without following a reparse point, then validates
/// its owner and exact protected DACL on that same HANDLE.
pub fn open_existing_protected_file(path: &Path, service_sid: &[u8]) -> io::Result<std::fs::File> {
    let path_wide = wide_path(path)?;
    let handle = unsafe {
        CreateFileW(
            path_wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let owned = OwnedHandle(handle);
    verify_handle(owned.0, service_sid, false)?;
    let raw = owned.0;
    std::mem::forget(owned);
    Ok(unsafe { std::fs::File::from_raw_handle(raw as _) })
}

/// Creates a directory with a protected DACL, or verifies an existing
/// directory using a reparse-safe handle. Parent components must be processed
/// one at a time by the caller; this function never recursively trusts paths.
pub fn create_or_open_protected_directory(path: &Path, service_sid: &[u8]) -> io::Result<std::fs::File> {
    let (sd, _) = descriptor(service_sid)?;
    let attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let path_wide = wide_path(path)?;
    let created = unsafe { CreateDirectoryW(path_wide.as_ptr(), &attrs) };
    if created == 0 {
        let error = unsafe { GetLastError() };
        // ERROR_ALREADY_EXISTS only: never treat arbitrary creation failure as success.
        if error != 183 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
    }

    let handle = unsafe {
        CreateFileW(
            path_wide.as_ptr(),
            READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let owned = OwnedHandle(handle);
    verify_handle(owned.0, service_sid, true)?;
    // Keep the validated directory HANDLE alive so subsequent operations can
    // be anchored to this exact directory object rather than reopening a path.
    let raw = owned.0;
    std::mem::forget(owned);
    Ok(unsafe { std::fs::File::from_raw_handle(raw as _) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sddl_is_protected_and_allows_only_service_sid_and_system() {
        let sddl = build_sddl("S-1-5-80-123-456-789-101-112");
        assert_eq!(sddl, "O:S-1-5-80-123-456-789-101-112D:P(A;;FA;;;SY)(A;;FA;;;S-1-5-80-123-456-789-101-112)");
        assert!(!sddl.contains(";;;WD)"));
        assert!(!sddl.contains(";;;BU)"));
        assert!(!sddl.contains(";;;AU)"));
        assert!(!sddl.contains(";;;BA)"));
        assert_eq!(FILE_ALL_ACCESS_MASK, 0x001F_01FF);
    }
}

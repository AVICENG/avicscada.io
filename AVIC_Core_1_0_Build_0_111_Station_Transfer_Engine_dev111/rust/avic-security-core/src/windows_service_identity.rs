//! Fail-closed resolution of the configured Windows service SID.
//!
//! The service name must come from trusted SCM deployment configuration.
//! The SID must be enabled in the current process token and carry
//! SE_GROUP_OWNER before AVIC may use it as the owner of protected files.

use std::{ffi::c_void, fmt, mem, ptr::null_mut, slice};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, HANDLE},
    Security::{
        EqualSid, GetTokenInformation, LookupAccountNameW, SID_AND_ATTRIBUTES, TokenGroups,
        TOKEN_GROUPS, TOKEN_QUERY,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

// TOKEN_GROUPS attributes from the Windows SDK (winnt.h). windows-sys 0.59
// does not currently re-export these SE_GROUP_* constants.
const SE_GROUP_ENABLED: u32 = 0x0000_0004;
const SE_GROUP_OWNER: u32 = 0x0000_0008;
const SE_GROUP_USE_FOR_DENY_ONLY: u32 = 0x0000_0010;

const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const MAX_TOKEN_GROUP_BUFFER: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceIdentityError {
    InvalidServiceName,
    SidLookupFailed(u32),
    TokenOpenFailed(u32),
    TokenGroupsQueryFailed(u32),
    ServiceSidNotOwnerEnabled,
}

impl fmt::Display for ServiceIdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidServiceName => f.write_str("invalid configured Windows service name"),
            Self::SidLookupFailed(code) => write!(f, "Windows service SID lookup failed ({code})"),
            Self::TokenOpenFailed(code) => write!(f, "process token open failed ({code})"),
            Self::TokenGroupsQueryFailed(code) => write!(f, "process token group query failed ({code})"),
            Self::ServiceSidNotOwnerEnabled => f.write_str(
                "configured Windows service SID is not enabled with SE_GROUP_OWNER in the process token",
            ),
        }
    }
}

impl std::error::Error for ServiceIdentityError {}

/// Resolves NT SERVICE\\{service_name} and verifies that the exact SID is
/// enabled and has SE_GROUP_OWNER in the current process token.
/// service_name must come from trusted SCM installation configuration.
///
/// CheckTokenMembership alone is insufficient: it does not establish that
/// the SID is permitted to own securable objects. This function inspects the
/// TOKEN_GROUPS attributes and fails closed if owner capability is absent.
pub fn resolve_enabled_service_sid(service_name: &str) -> Result<Vec<u8>, ServiceIdentityError> {
    if service_name.is_empty()
        || service_name.trim() != service_name
        || service_name.chars().any(|c| c.is_control() || c == '\\' || c == '/' || c == ':')
    {
        return Err(ServiceIdentityError::InvalidServiceName);
    }

    let account = format!("NT SERVICE\\{service_name}");
    let account_wide: Vec<u16> = account.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sid_len = 0u32;
    let mut domain_len = 0u32;
    let mut use_type = 0i32;

    // First call obtains the required buffer sizes.
    unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            account_wide.as_ptr(),
            null_mut(),
            &mut sid_len,
            null_mut(),
            &mut domain_len,
            &mut use_type,
        );
    }
    if sid_len == 0 || domain_len == 0 {
        return Err(ServiceIdentityError::SidLookupFailed(unsafe { GetLastError() }));
    }

    let mut sid = vec![0u8; sid_len as usize];
    let mut domain = vec![0u16; domain_len as usize];
    let mut actual_sid_len = sid_len;
    let mut actual_domain_len = domain_len;
    let ok = unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            account_wide.as_ptr(),
            sid.as_mut_ptr() as *mut c_void,
            &mut actual_sid_len,
            domain.as_mut_ptr(),
            &mut actual_domain_len,
            &mut use_type,
        )
    };
    if ok == 0 || actual_sid_len == 0 || actual_sid_len as usize > sid.len() {
        return Err(ServiceIdentityError::SidLookupFailed(unsafe { GetLastError() }));
    }
    sid.truncate(actual_sid_len as usize);

    let mut token: HANDLE = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(ServiceIdentityError::TokenOpenFailed(unsafe { GetLastError() }));
    }

    let validation = token_has_owner_enabled_sid(token, sid.as_mut_ptr() as *mut c_void);
    unsafe {
        CloseHandle(token);
    }
    validation?;
    Ok(sid)
}

fn token_has_owner_enabled_sid(
    token: HANDLE,
    expected_sid: *mut c_void,
) -> Result<(), ServiceIdentityError> {
    let mut required = 0u32;
    let first_call = unsafe {
        GetTokenInformation(token, TokenGroups, null_mut(), 0, &mut required)
    };
    if first_call != 0 || required == 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return Err(ServiceIdentityError::TokenGroupsQueryFailed(unsafe { GetLastError() }));
    }
    let required = required as usize;
    if required > MAX_TOKEN_GROUP_BUFFER {
        return Err(ServiceIdentityError::TokenGroupsQueryFailed(ERROR_INSUFFICIENT_BUFFER));
    }

    // Vec<usize> provides pointer alignment for TOKEN_GROUPS and its entries.
    let words = required.div_ceil(mem::size_of::<usize>());
    let mut storage = vec![0usize; words];
    let capacity = (storage.len() * mem::size_of::<usize>()) as u32;
    let mut returned = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenGroups,
            storage.as_mut_ptr() as *mut c_void,
            capacity,
            &mut returned,
        )
    };
    if ok == 0 || returned as usize > capacity as usize {
        return Err(ServiceIdentityError::TokenGroupsQueryFailed(unsafe { GetLastError() }));
    }

    let groups = storage.as_ptr() as *const TOKEN_GROUPS;
    let group_count = unsafe { (*groups).GroupCount as usize };
    let entries = unsafe { (*groups).Groups.as_ptr() };
    let entries_offset = entries as usize - storage.as_ptr() as usize;
    let entries_bytes = group_count
        .checked_mul(mem::size_of::<SID_AND_ATTRIBUTES>())
        .and_then(|size| entries_offset.checked_add(size))
        .ok_or(ServiceIdentityError::TokenGroupsQueryFailed(0))?;
    if entries_bytes > returned as usize {
        return Err(ServiceIdentityError::TokenGroupsQueryFailed(0));
    }

    let entries = unsafe { slice::from_raw_parts(entries, group_count) };
    let matched = entries.iter().any(|entry| {
        !entry.Sid.is_null()
            && unsafe { EqualSid(entry.Sid, expected_sid) } != 0
            && owner_capable_enabled_group(entry.Attributes)
    });
    if matched {
        Ok(())
    } else {
        Err(ServiceIdentityError::ServiceSidNotOwnerEnabled)
    }
}

fn owner_capable_enabled_group(attributes: u32) -> bool {
    attributes & SE_GROUP_ENABLED != 0
        && attributes & SE_GROUP_OWNER != 0
        && attributes & SE_GROUP_USE_FOR_DENY_ONLY == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_sid_requires_enabled_owner_attribute_and_not_deny_only() {
        assert!(owner_capable_enabled_group(SE_GROUP_ENABLED | SE_GROUP_OWNER));
        assert!(!owner_capable_enabled_group(SE_GROUP_ENABLED));
        assert!(!owner_capable_enabled_group(SE_GROUP_OWNER));
        assert!(!owner_capable_enabled_group(
            SE_GROUP_ENABLED | SE_GROUP_OWNER | SE_GROUP_USE_FOR_DENY_ONLY
        ));
    }

    #[test]
    fn rejects_untrusted_or_malformed_service_names_before_windows_calls() {
        for name in ["", " service", "service ", "a\\b", "a/b", "a:b", "a\\n"] {
            assert_eq!(
                resolve_enabled_service_sid(name),
                Err(ServiceIdentityError::InvalidServiceName)
            );
        }
    }
}

//! Fail-closed resolution of the configured Windows service SID.
//!
//! The service name must come from trusted SCM deployment configuration.
//! This module deliberately does not substitute the process account SID for
//! the service SID: the configured NT SERVICE\\name SID must be enabled in
//! the current process token or startup is rejected.

use std::{ffi::c_void, fmt, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, HANDLE},
    Security::{CheckTokenMembership, LookupAccountNameW, TOKEN_QUERY},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceIdentityError {
    InvalidServiceName,
    SidLookupFailed(u32),
    TokenOpenFailed(u32),
    MembershipCheckFailed(u32),
    ServiceSidNotEnabled,
}

impl fmt::Display for ServiceIdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidServiceName => f.write_str("invalid configured Windows service name"),
            Self::SidLookupFailed(code) => write!(f, "Windows service SID lookup failed ({code})"),
            Self::TokenOpenFailed(code) => write!(f, "process token open failed ({code})"),
            Self::MembershipCheckFailed(code) => write!(f, "service SID token membership check failed ({code})"),
            Self::ServiceSidNotEnabled => f.write_str("configured Windows service SID is not enabled in the process token"),
        }
    }
}

impl std::error::Error for ServiceIdentityError {}

/// Resolves `NT SERVICE\\{service_name}` and verifies it is enabled in the
/// current process token. `service_name` must be supplied by trusted service
/// installation configuration, never by an unauthenticated request.
///
/// Returns the binary SID only after successful token-membership validation.
/// A service running without its configured service SID enabled fails closed.
pub fn resolve_enabled_service_sid(service_name: &str) -> Result<Vec<u8>, ServiceIdentityError> {
    if service_name.is_empty()
        || service_name.trim() != service_name
        || service_name.chars().any(|c| c.is_control() || c == '\\\\' || c == '/' || c == ':')
    {
        return Err(ServiceIdentityError::InvalidServiceName);
    }

    let account = format!("NT SERVICE\\\\{service_name}");
    let account_wide: Vec<u16> = account.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sid_len = 0u32;
    let mut domain_len = 0u32;
    let mut use_type = 0i32;

    // First call obtains the required buffer sizes. Failure is expected when
    // the output buffers are null; the returned lengths must be nonzero.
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

    let mut is_member = 0;
    let check = unsafe { CheckTokenMembership(token, sid.as_mut_ptr() as *mut c_void, &mut is_member) };
    let check_error = if check == 0 { Some(unsafe { GetLastError() }) } else { None };
    unsafe { CloseHandle(token); }

    if let Some(code) = check_error {
        return Err(ServiceIdentityError::MembershipCheckFailed(code));
    }
    if is_member == 0 {
        return Err(ServiceIdentityError::ServiceSidNotEnabled);
    }
    Ok(sid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_untrusted_or_malformed_service_names_before_windows_calls() {
        for name in ["", " service", "service ", "a\\\\b", "a/b", "a:b", "a\\n"] {
            assert_eq!(resolve_enabled_service_sid(name), Err(ServiceIdentityError::InvalidServiceName));
        }
    }
}
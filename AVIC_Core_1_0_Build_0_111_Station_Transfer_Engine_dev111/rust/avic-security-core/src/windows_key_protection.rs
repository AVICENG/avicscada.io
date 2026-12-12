//! Windows Data Protection API adapter for wrapping AVIC encryption keys.
//!
//! Uses the current service/user identity (DPAPI CurrentUser scope). The
//! returned protected blob may be persisted, but its containing file and parent
//! directory still require restrictive Windows DACL enforcement.

use std::{
    ffi::c_void,
    fmt,
    ptr::{null, null_mut},
    slice,
    sync::atomic::{compiler_fence, Ordering},
};
use zeroize::Zeroizing;

const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;
const ENTROPY: &[u8] = b"AVIC/SecretStore/DPAPI/v1";

#[repr(C)]
struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[link(name = "Crypt32")]
extern "system" {
    fn CryptProtectData(
        data_in: *const DataBlob,
        data_description: *const u16,
        optional_entropy: *const DataBlob,
        reserved: *mut c_void,
        prompt_struct: *const c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;

    fn CryptUnprotectData(
        data_in: *const DataBlob,
        data_description: *mut *mut u16,
        optional_entropy: *const DataBlob,
        reserved: *mut c_void,
        prompt_struct: *const c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;
}

#[link(name = "Kernel32")]
extern "system" {
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DpapiError {
    InputTooLarge,
    ProtectFailed,
    UnprotectFailed,
    InvalidKeyLength,
}

impl fmt::Display for DpapiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge => f.write_str("DPAPI input exceeds the supported size"),
            Self::ProtectFailed => f.write_str("Windows DPAPI key protection failed"),
            Self::UnprotectFailed => f.write_str("Windows DPAPI key unprotection failed"),
            Self::InvalidKeyLength => f.write_str("unprotected key has an invalid length"),
        }
    }
}

impl std::error::Error for DpapiError {}

/// Wraps and unwraps a 256-bit SecretStore key using the current Windows
/// account's DPAPI master key. No plaintext key is written to disk by this
/// adapter. Callers must persist only the returned protected blob.
pub struct WindowsDpapiKeyProtector;

impl WindowsDpapiKeyProtector {
    pub fn protect_key(key: &[u8; 32]) -> Result<Vec<u8>, DpapiError> {
        protect(key)
    }

    pub fn unprotect_key(blob: &[u8]) -> Result<Zeroizing<[u8; 32]>, DpapiError> {
        let plaintext = unprotect(blob)?;
        if plaintext.len() != 32 {
            return Err(DpapiError::InvalidKeyLength);
        }
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&plaintext);
        Ok(key)
    }
}

fn protect(input: &[u8]) -> Result<Vec<u8>, DpapiError> {
    if input.len() > u32::MAX as usize || ENTROPY.len() > u32::MAX as usize {
        return Err(DpapiError::InputTooLarge);
    }
    let input_blob = DataBlob { cb_data: input.len() as u32, pb_data: input.as_ptr() as *mut u8 };
    let entropy_blob = DataBlob { cb_data: ENTROPY.len() as u32, pb_data: ENTROPY.as_ptr() as *mut u8 };
    let mut output = DataBlob { cb_data: 0, pb_data: null_mut() };

    // SAFETY: all input blobs point to live immutable buffers for the duration
    // of the call; output is initialized by DPAPI and freed with LocalFree.
    let ok = unsafe {
        CryptProtectData(
            &input_blob,
            null(),
            &entropy_blob,
            null_mut(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        if !output.pb_data.is_null() {
            // SAFETY: if DPAPI returned a partial allocation, release it even
            // on failure. This output contains protected (not plaintext) data.
            unsafe { LocalFree(output.pb_data as *mut c_void); }
        }
        return Err(DpapiError::ProtectFailed);
    }
    let result = if output.pb_data.is_null() || output.cb_data == 0 {
        Err(DpapiError::ProtectFailed)
    } else {
        // SAFETY: DPAPI returned cb_data bytes at pb_data on success.
        Ok(unsafe { slice::from_raw_parts(output.pb_data, output.cb_data as usize) }.to_vec())
    };
    if !output.pb_data.is_null() {
        // SAFETY: DPAPI allocates output with the Windows local allocator.
        unsafe { LocalFree(output.pb_data as *mut c_void); }
    }
    result
}

fn unprotect(input: &[u8]) -> Result<Zeroizing<Vec<u8>>, DpapiError> {
    if input.is_empty() || input.len() > u32::MAX as usize || ENTROPY.len() > u32::MAX as usize {
        return Err(DpapiError::InputTooLarge);
    }
    let input_blob = DataBlob { cb_data: input.len() as u32, pb_data: input.as_ptr() as *mut u8 };
    let entropy_blob = DataBlob { cb_data: ENTROPY.len() as u32, pb_data: ENTROPY.as_ptr() as *mut u8 };
    let mut output = DataBlob { cb_data: 0, pb_data: null_mut() };
    let mut description: *mut u16 = null_mut();

    // SAFETY: input and entropy remain valid during the call; DPAPI owns output.
    let ok = unsafe {
        CryptUnprotectData(
            &input_blob,
            &mut description,
            &entropy_blob,
            null_mut(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if !description.is_null() {
        // SAFETY: DPAPI allocates the optional description using LocalAlloc.
        unsafe { LocalFree(description as *mut c_void); }
    }
    if ok == 0 {
        if !output.pb_data.is_null() {
            // Defensive cleanup: do not assume a failing API left the output
            // pointer null. If present, it may contain partially produced key
            // material, so wipe it before releasing the LocalAlloc buffer.
            unsafe { wipe_local_buffer(output.pb_data, output.cb_data as usize); }
            // SAFETY: DPAPI allocates output with the Windows local allocator.
            unsafe { LocalFree(output.pb_data as *mut c_void); }
        }
        return Err(DpapiError::UnprotectFailed);
    }
    let result = if output.pb_data.is_null() || output.cb_data == 0 {
        Err(DpapiError::UnprotectFailed)
    } else {
        // SAFETY: DPAPI returned cb_data bytes at pb_data on success. Copy
        // directly into zeroizing Rust memory before wiping the DPAPI buffer.
        Ok(Zeroizing::new(unsafe {
            slice::from_raw_parts(output.pb_data, output.cb_data as usize).to_vec()
        }))
    };
    if !output.pb_data.is_null() {
        // DPAPI's LocalAlloc buffer contains plaintext key material. Wipe it
        // with volatile writes before releasing it to the Windows heap.
        unsafe { wipe_local_buffer(output.pb_data, output.cb_data as usize); }
        // SAFETY: DPAPI allocates output with the Windows local allocator.
        unsafe { LocalFree(output.pb_data as *mut c_void); }
    }
    result
}

/// Best-effort secure wipe for a DPAPI-owned plaintext allocation.
/// Volatile writes prevent the compiler from eliding the clearing operation.
unsafe fn wipe_local_buffer(buffer: *mut u8, length: usize) {
    for offset in 0..length {
        // SAFETY: caller guarantees the DPAPI allocation is valid for length bytes.
        unsafe { buffer.add(offset).write_volatile(0); }
    }
    compiler_fence(Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wipes_dpapi_plaintext_allocation_before_release() {
        let mut allocation = vec![0xA5u8; 32];
        // SAFETY: allocation is writable and valid for its full length.
        unsafe { wipe_local_buffer(allocation.as_mut_ptr(), allocation.len()); }
        assert!(allocation.iter().all(|byte| *byte == 0));
    }
}

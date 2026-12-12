//! Security descriptor that admits only the user who mounts the drive.

use std::ptr::null_mut;

use netdisk::locale::{Language, current};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetSecurityDescriptorLength, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};

use crate::rules::sddl;

// Declared here because windows-sys keeps it behind the Win32_System_Threading feature.
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: HANDLE, access: u32, token: *mut HANDLE) -> i32;
}

struct Token(HANDLE);
impl Drop for Token {
    fn drop(&mut self) {
        // The handle was opened by `OpenProcessToken` and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

fn failure(what: &str) -> String {
    let os = std::io::Error::last_os_error();
    match current() {
        Language::English => format!("Could not protect the drive for your user ({what}: {os})."),
        Language::Spanish => {
            format!("No se pudo proteger la unidad para tu usuario ({what}: {os}).")
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// The current user's SID as `S-1-5-...`.
fn user_sid() -> Result<String, String> {
    // SAFETY: every pointer below refers to a live local buffer or an
    // allocation released with `LocalFree` before returning.
    unsafe {
        // `GetCurrentProcess()` is the constant pseudo handle -1.
        let mut token = null_mut();
        if OpenProcessToken(usize::MAX as HANDLE, TOKEN_QUERY, &mut token) == 0 {
            return Err(failure("OpenProcessToken"));
        }
        let token = Token(token);
        let mut len = 0;
        GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut len);
        // u64 elements keep TOKEN_USER aligned.
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        if GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) == 0 {
            return Err(failure("GetTokenInformation"));
        }
        let user = &*buf.as_ptr().cast::<TOKEN_USER>();
        let mut text = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err(failure("ConvertSidToStringSid"));
        }
        let mut n = 0;
        while *text.add(n) != 0 {
            n += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
        LocalFree(text.cast());
        Ok(sid)
    }
}

/// Self-relative descriptor granting full control to the current user only.
pub(crate) fn user_only() -> Result<Vec<u8>, String> {
    let sddl = wide(&sddl(&user_sid()?));
    // SAFETY: `sddl` is NUL-terminated; the returned descriptor is copied
    // and its LocalAlloc block released.
    unsafe {
        let mut descriptor = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(failure("ConvertStringSecurityDescriptor"));
        }
        let len = GetSecurityDescriptorLength(descriptor) as usize;
        let bytes = std::slice::from_raw_parts(descriptor.cast::<u8>(), len).to_vec();
        LocalFree(descriptor);
        Ok(bytes)
    }
}

//! Owner-SID and integrity-hardened Windows Named Pipe DACL helper (shared by #93 and #96).

#[cfg(target_os = "windows")]
use std::ffi::c_void;
use std::io;
#[cfg(target_os = "windows")]
use std::ptr;

#[cfg(target_os = "windows")]
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, INVALID_HANDLE_VALUE};
#[cfg(target_os = "windows")]
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
#[cfg(target_os = "windows")]
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
#[cfg(target_os = "windows")]
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
#[cfg(target_os = "windows")]
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
#[cfg(target_os = "windows")]
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Validates that a pipe name is a local ATLAS Named Pipe (`\\.\pipe\atlas-...`)
/// with no traversal segments or extra path separators.
pub fn validate_atlas_pipe_name(pipe_name: &str) -> Result<(), String> {
    const PREFIX: &str = r"\\.\pipe\atlas-";
    if !pipe_name.starts_with(PREFIX) {
        return Err(format!("Pipe name must start with '{PREFIX}'"));
    }
    let suffix = &pipe_name[PREFIX.len()..];
    if suffix.is_empty() || suffix.len() > 120 {
        return Err("Pipe name suffix must be 1..=120 bytes".to_string());
    }
    if !suffix
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
    {
        return Err("Pipe name contains invalid characters".to_string());
    }
    if suffix.contains("..") {
        return Err("Pipe name must not contain '..'".to_string());
    }
    Ok(())
}

/// Validates a Windows SID string (`S-1-...`).
pub fn validate_sid_string(sid: &str) -> Result<(), String> {
    let s = sid.trim();
    if !s.starts_with("S-1-") || s.len() > 184 {
        return Err(format!("Invalid Windows SID format: '{s}'"));
    }
    if !s[2..].bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return Err(format!("Invalid characters in Windows SID: '{s}'"));
    }
    Ok(())
}

/// Builds a protected DACL SDDL string granting `GENERIC_ALL` exclusively to `owner_sid`.
/// `D:P(A;;GA;;;<owner_sid>)` prevents inherited ACEs and denies all non-owner accounts.
pub fn build_owner_only_sddl(owner_sid: &str) -> Result<String, String> {
    let sid = owner_sid.trim();
    validate_sid_string(sid)?;
    Ok(format!("D:P(A;;GA;;;{sid})"))
}

/// Returns the current process token user SID as a string (e.g. `"S-1-5-21-..."`).
#[cfg(target_os = "windows")]
pub fn current_user_sid_string() -> Result<String, String> {
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(format!(
                "OpenProcessToken failed: {}",
                io::Error::last_os_error()
            ));
        }

        let mut needed: u32 = 0;
        let _ = GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
        if needed == 0 {
            CloseHandle(token);
            return Err(format!(
                "GetTokenInformation size query failed: {}",
                io::Error::last_os_error()
            ));
        }

        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast::<c_void>(),
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return Err(format!(
                "GetTokenInformation(TokenUser) failed: {}",
                io::Error::last_os_error()
            ));
        }

        let token_user = &*(buf.as_ptr().cast::<TOKEN_USER>());
        let mut str_sid: *mut u16 = ptr::null_mut();
        if ConvertSidToStringSidW(token_user.User.Sid, &mut str_sid) == 0 || str_sid.is_null() {
            return Err(format!(
                "ConvertSidToStringSidW failed: {}",
                io::Error::last_os_error()
            ));
        }

        let mut len = 0usize;
        while *str_sid.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(str_sid, len));
        LocalFree(str_sid.cast::<c_void>());
        Ok(sid)
    }
}

#[cfg(not(target_os = "windows"))]
pub fn current_user_sid_string() -> Result<String, String> {
    Err("Windows SID lookup is only supported on Windows".to_string())
}

/// RAII wrapper around a `LocalAlloc`-allocated Windows Security Descriptor.
#[cfg(target_os = "windows")]
pub struct OwnedSecurityDescriptor {
    ptr: *mut c_void,
}

#[cfg(target_os = "windows")]
impl OwnedSecurityDescriptor {
    pub fn from_sddl(sddl: &str) -> Result<Self, String> {
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd: *mut c_void = ptr::null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                ptr::null_mut(),
            )
        };
        if ok == 0 || sd.is_null() {
            return Err(format!(
                "ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {}",
                io::Error::last_os_error()
            ));
        }
        Ok(Self { ptr: sd })
    }

    pub fn as_security_attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.ptr,
            bInheritHandle: 0,
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for OwnedSecurityDescriptor {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                LocalFree(self.ptr);
            }
        }
    }
}

/// RAII wrapper around a raw Win32 `HANDLE`.
#[cfg(target_os = "windows")]
pub struct OwnedPipeHandle(pub HANDLE);

#[cfg(target_os = "windows")]
unsafe impl Send for OwnedPipeHandle {}

#[cfg(target_os = "windows")]
impl Drop for OwnedPipeHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Creates a secure local Named Pipe instance restricted strictly to `owner_sid`
/// with `PIPE_REJECT_REMOTE_CLIENTS`. Sets `FILE_FLAG_FIRST_PIPE_INSTANCE` when `first_instance`
/// is `true` so a squatter cannot pre-create the pipe.
#[cfg(target_os = "windows")]
pub fn create_owner_only_pipe(
    pipe_name: &str,
    owner_sid: &str,
    first_instance: bool,
    max_instances: u32,
    buf_size: u32,
) -> Result<OwnedPipeHandle, String> {
    create_owner_only_pipe_inner(
        pipe_name,
        owner_sid,
        first_instance,
        false,
        max_instances,
        buf_size,
    )
}

/// Same as `create_owner_only_pipe` but includes `FILE_FLAG_OVERLAPPED` for Tokio async IOCP.
#[cfg(target_os = "windows")]
pub fn create_owner_only_pipe_async(
    pipe_name: &str,
    owner_sid: &str,
    first_instance: bool,
    max_instances: u32,
    buf_size: u32,
) -> Result<OwnedPipeHandle, String> {
    create_owner_only_pipe_inner(
        pipe_name,
        owner_sid,
        first_instance,
        true,
        max_instances,
        buf_size,
    )
}

#[cfg(target_os = "windows")]
fn create_owner_only_pipe_inner(
    pipe_name: &str,
    owner_sid: &str,
    first_instance: bool,
    overlapped: bool,
    max_instances: u32,
    buf_size: u32,
) -> Result<OwnedPipeHandle, String> {
    validate_atlas_pipe_name(pipe_name)?;
    let sddl = build_owner_only_sddl(owner_sid)?;
    let sd = OwnedSecurityDescriptor::from_sddl(&sddl)?;
    let sa = sd.as_security_attributes();

    let wide: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut open_mode = PIPE_ACCESS_DUPLEX;
    if first_instance {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    if overlapped {
        open_mode |= FILE_FLAG_OVERLAPPED;
    }
    let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;

    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            open_mode,
            pipe_mode,
            max_instances,
            buf_size,
            buf_size,
            0,
            &sa,
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return Err(format!(
            "CreateNamedPipeW('{pipe_name}') failed: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(OwnedPipeHandle(handle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_pipe_names_and_owner_only_sddl() {
        assert!(validate_atlas_pipe_name(r"\\.\pipe\atlas-ipc-alice").is_ok());
        assert!(validate_atlas_pipe_name(r"\\.\pipe\atlas-mft-1234").is_ok());
        assert!(validate_atlas_pipe_name(r"\\.\pipe\other-app").is_err());
        assert!(validate_atlas_pipe_name(r"\\.\pipe\atlas-..\evil").is_err());
        assert!(validate_atlas_pipe_name(r"\\.\pipe\atlas-foo\bar").is_err());

        let sddl = build_owner_only_sddl("S-1-5-21-100-200-300-1001").unwrap();
        assert_eq!(sddl, "D:P(A;;GA;;;S-1-5-21-100-200-300-1001)");
        assert!(!sddl.contains("WD"), "SDDL must never grant Everyone (WD)");
        assert!(!sddl.contains("BU"), "SDDL must never grant Users (BU)");
        assert!(build_owner_only_sddl("S-1-5-21;evil").is_err());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn owner_only_pipe_creates_valid_dacl_without_everyone_access() {
        let sid = current_user_sid_string().expect("current user sid");
        validate_sid_string(&sid).expect("valid SID format");

        let sddl = build_owner_only_sddl(&sid).unwrap();
        let sd = OwnedSecurityDescriptor::from_sddl(&sddl).expect("valid SD from SDDL");
        let sa = sd.as_security_attributes();
        assert!(!sa.lpSecurityDescriptor.is_null());

        let pipe_name = format!(r"\\.\pipe\atlas-dacl-test-{}", std::process::id());
        let pipe = create_owner_only_pipe(&pipe_name, &sid, true, 1, 4096)
            .expect("create owner-only pipe");

        // Second creation with FILE_FLAG_FIRST_PIPE_INSTANCE must fail (anti-squatting).
        assert!(create_owner_only_pipe(&pipe_name, &sid, true, 1, 4096).is_err());
        drop(pipe);
    }
}

//! Read-only Windows Restart Manager file-lock inspector (#139).
//!
//! Strictly read-only: uses `RmStartSession`, `RmRegisterResources`, `RmGetList`, and
//! RAII `RmEndSession`. Never calls `RmShutdown` or terminates any process.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockingProcess {
    pub pid: u32,
    pub app_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_short_name: Option<String>,
    pub app_type: String,
}

#[cfg(target_os = "windows")]
mod win_rm {
    use super::LockingProcess;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    const CCH_RM_SESSION_KEY: usize = 32;
    const CCH_RM_MAX_APP_NAME: usize = 255;
    const CCH_RM_MAX_SVC_NAME: usize = 63;
    const ERROR_SUCCESS: u32 = 0;
    const ERROR_MORE_DATA: u32 = 234;

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(clippy::upper_case_acronyms)]
    struct FILETIME {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RM_UNIQUE_PROCESS {
        dw_process_id: u32,
        process_start_time: FILETIME,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RM_PROCESS_INFO {
        process: RM_UNIQUE_PROCESS,
        str_app_name: [u16; CCH_RM_MAX_APP_NAME + 1],
        str_service_short_name: [u16; CCH_RM_MAX_SVC_NAME + 1],
        application_type: i32,
        app_status: u32,
        ts_session_id: u32,
        b_restartable: i32,
    }

    #[link(name = "rstrtmgr")]
    extern "system" {
        fn RmStartSession(
            p_session_handle: *mut u32,
            dw_session_flags: u32,
            str_session_key: *mut u16,
        ) -> u32;
        fn RmEndSession(dw_session_handle: u32) -> u32;
        fn RmRegisterResources(
            dw_session_handle: u32,
            n_files: u32,
            rgs_file_names: *const *const u16,
            n_applications: u32,
            rg_applications: *const RM_UNIQUE_PROCESS,
            n_services: u32,
            rgs_service_names: *const *const u16,
        ) -> u32;
        fn RmGetList(
            dw_session_handle: u32,
            pn_proc_info_needed: *mut u32,
            pn_proc_info: *mut u32,
            rg_affected_apps: *mut RM_PROCESS_INFO,
            lpdw_reboot_reasons: *mut u32,
        ) -> u32;
    }

    struct RmSessionGuard(u32);

    impl Drop for RmSessionGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = RmEndSession(self.0);
            }
        }
    }

    fn utf16_z_to_string(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn app_type_label(code: i32) -> &'static str {
        match code {
            0 => "unknown",
            1 => "main_window",
            2 => "other_window",
            3 => "service",
            4 => "explorer",
            5 => "console",
            1000 => "critical",
            _ => "unknown",
        }
    }

    pub fn inspect(path: &Path) -> Vec<LockingProcess> {
        let mut session_handle: u32 = 0;
        let mut session_key = [0u16; CCH_RM_SESSION_KEY + 1];
        let start_rc = unsafe { RmStartSession(&mut session_handle, 0, session_key.as_mut_ptr()) };
        if start_rc != ERROR_SUCCESS {
            return Vec::new();
        }
        let _guard = RmSessionGuard(session_handle);

        let wide_path: Vec<u16> = OsStr::new(path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let files = [wide_path.as_ptr()];
        let reg_rc = unsafe {
            RmRegisterResources(
                session_handle,
                1,
                files.as_ptr(),
                0,
                ptr::null(),
                0,
                ptr::null(),
            )
        };
        if reg_rc != ERROR_SUCCESS {
            return Vec::new();
        }

        let mut needed: u32 = 0;
        let mut count: u32 = 0;
        let mut reboot_reasons: u32 = 0;
        let first_rc = unsafe {
            RmGetList(
                session_handle,
                &mut needed,
                &mut count,
                ptr::null_mut(),
                &mut reboot_reasons,
            )
        };
        if first_rc == ERROR_SUCCESS || needed == 0 {
            return Vec::new();
        }
        if first_rc != ERROR_MORE_DATA {
            return Vec::new();
        }

        // Bounded retry in case another process opens the file between the two calls.
        let mut cap = needed.min(256);
        for _ in 0..3 {
            let mut infos: Vec<RM_PROCESS_INFO> = vec![unsafe { std::mem::zeroed() }; cap as usize];
            count = cap;
            needed = 0;
            let rc = unsafe {
                RmGetList(
                    session_handle,
                    &mut needed,
                    &mut count,
                    infos.as_mut_ptr(),
                    &mut reboot_reasons,
                )
            };
            if rc == ERROR_SUCCESS {
                return infos
                    .into_iter()
                    .take(count as usize)
                    .map(|info| {
                        let svc = utf16_z_to_string(&info.str_service_short_name);
                        let name = utf16_z_to_string(&info.str_app_name);
                        LockingProcess {
                            pid: info.process.dw_process_id,
                            app_name: if name.is_empty() {
                                format!("PID {}", info.process.dw_process_id)
                            } else {
                                name
                            },
                            service_short_name: if svc.is_empty() { None } else { Some(svc) },
                            app_type: app_type_label(info.application_type).to_string(),
                        }
                    })
                    .collect();
            }
            if rc != ERROR_MORE_DATA || needed == 0 || needed > 256 {
                break;
            }
            cap = needed;
        }
        Vec::new()
    }
}

/// Returns the list of processes currently holding open handles to `path`.
/// Never kills or shuts down any process; returns an empty list on directories,
/// missing files, non-Windows hosts, or Restart Manager errors.
pub fn inspect_locking_processes(path: &Path) -> Vec<LockingProcess> {
    if !path.is_file() {
        return Vec::new();
    }
    #[cfg(target_os = "windows")]
    {
        win_rm::inspect(path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;

    #[cfg(target_os = "windows")]
    #[test]
    fn detects_current_process_holding_open_file_without_terminating() {
        use std::os::windows::fs::OpenOptionsExt;

        let path = std::env::temp_dir().join(format!(
            "atlas_rm_lock_test_{}_{}.tmp",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .share_mode(0) // exclusive lock
            .open(&path)
            .expect("open exclusive test file");

        let locks = inspect_locking_processes(&path);
        let my_pid = std::process::id();
        assert!(
            locks.iter().any(|p| p.pid == my_pid),
            "Expected current PID {my_pid} in locks, got: {locks:?}"
        );

        drop(file);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_or_dir_path_returns_empty() {
        assert!(inspect_locking_processes(Path::new(&std::env::temp_dir())).is_empty());
        assert!(inspect_locking_processes(
            &std::env::temp_dir().join("atlas_definitely_missing_file_12345.tmp")
        )
        .is_empty());
    }
}

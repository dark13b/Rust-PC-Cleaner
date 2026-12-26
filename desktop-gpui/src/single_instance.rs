//! Single-instance lock, focus wakeup, and minimal Win32 tray thread (#144).
//! Uses zero external crates (direct Win32 FFI via kernel32/user32/shell32).

use std::sync::mpsc::{self, Receiver};
use std::thread;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    QuickScan,
    Exit,
}

/// FNV-1a 64-bit hex digest for deterministic per-user/per-install mutex & event names.
pub fn instance_hash(seed: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in seed.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

pub fn mutex_name_for_hash(hash: &str) -> String {
    format!(r"Local\ATLAS_Desktop_Instance_{hash}")
}

pub fn focus_event_name_for_hash(hash: &str) -> String {
    format!(r"Local\ATLAS_Desktop_Focus_{hash}")
}

/// Parses the decimal `Flags` value from `HKCU\Control Panel\Accessibility\HighContrast`
/// and checks bit 0 (`HCF_HIGHCONTRASTON = 1`).
pub fn parse_high_contrast_flags(raw: &str) -> bool {
    raw.trim()
        .parse::<u32>()
        .map(|flags| (flags & 1) != 0)
        .unwrap_or(false)
}

pub enum AcquireOutcome {
    Primary(SingleInstanceGuard),
    AlreadyRunning,
}

/// Structured activation request forwarded from a secondary instance to the primary instance (A28).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActivationRequest {
    FocusOnly,
    FocusPath(String),
    CheckLocks(String),
}

impl ActivationRequest {
    pub fn serialize(&self) -> Option<String> {
        match self {
            Self::FocusOnly => None,
            Self::FocusPath(p) => {
                let clean = p.trim().replace(['\r', '\n'], "");
                (!clean.is_empty()).then(|| format!("focus-path\t{clean}"))
            }
            Self::CheckLocks(p) => {
                let clean = p.trim().replace(['\r', '\n'], "");
                (!clean.is_empty()).then(|| format!("check-locks\t{clean}"))
            }
        }
    }

    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if let Some(p) = trimmed.strip_prefix("check-locks\t") {
            let clean = p.trim();
            if !clean.is_empty() {
                return Self::CheckLocks(clean.to_string());
            }
        } else if let Some(p) = trimmed.strip_prefix("focus-path\t") {
            let clean = p.trim();
            if !clean.is_empty() {
                return Self::FocusPath(clean.to_string());
            }
        } else if !trimmed.is_empty() {
            return Self::FocusPath(trimmed.to_string());
        }
        Self::FocusOnly
    }
}

pub(crate) fn enqueue_activation_in_dir(
    queue_dir: &std::path::Path,
    req: &ActivationRequest,
) {
    let Some(payload) = req.serialize() else {
        return;
    };
    let _ = std::fs::create_dir_all(queue_dir);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let fname = format!("{nanos:020}-{}-{seq}.act", std::process::id());
    let tmp = queue_dir.join(format!("{fname}.tmp"));
    let final_path = queue_dir.join(fname);
    if std::fs::write(&tmp, payload.as_bytes()).is_ok() {
        let _ = std::fs::rename(&tmp, &final_path);
    }
}

pub(crate) fn drain_activations_in_dir(queue_dir: &std::path::Path) -> Vec<ActivationRequest> {
    let Ok(rd) = std::fs::read_dir(queue_dir) else {
        return Vec::new();
    };
    let mut paths: Vec<std::path::PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("act"))
        .collect();
    paths.sort();
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        if let Ok(text) = std::fs::read_to_string(&p) {
            out.push(ActivationRequest::parse(&text));
        }
        let _ = std::fs::remove_file(&p);
    }
    out
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;

    const ERROR_ALREADY_EXISTS: u32 = 183;
    const WAIT_OBJECT_0: u32 = 0;
    const INFINITE: u32 = u32::MAX;
    const EVENT_MODIFY_STATE: u32 = 0x0002;

    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_COMMAND: u32 = 0x0111;
    const WM_USER: u32 = 0x0400;
    const WM_TRAYICON: u32 = WM_USER + 101;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_CONTEXTMENU: u32 = 0x007B;

    const NIM_ADD: u32 = 0x0000_0000;
    const NIM_DELETE: u32 = 0x0000_0002;
    const NIF_MESSAGE: u32 = 0x0000_0001;
    const NIF_ICON: u32 = 0x0000_0002;
    const NIF_TIP: u32 = 0x0000_0004;

    const MF_STRING: u32 = 0x0000_0000;
    const MF_SEPARATOR: u32 = 0x0000_0800;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_RETURNCMD: u32 = 0x0100;
    const TPM_NONOTIFY: u32 = 0x0080;

    const CMD_OPEN: usize = 1001;
    const CMD_QUICK_SCAN: usize = 1002;
    const CMD_EXIT: usize = 1003;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: Point,
    }

    #[repr(C)]
    struct WndClassW {
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: *mut c_void,
        h_icon: *mut c_void,
        h_cursor: *mut c_void,
        hbr_background: *mut c_void,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        h_wnd: *mut c_void,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: *mut c_void,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: [u8; 16],
        h_balloon_icon: *mut c_void,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
        fn CreateEventW(
            attrs: *const c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn OpenEventW(desired_access: u32, inherit: i32, name: *const u16) -> *mut c_void;
        fn SetEvent(handle: *mut c_void) -> i32;
        fn WaitForMultipleObjects(
            count: u32,
            handles: *const *mut c_void,
            wait_all: i32,
            milliseconds: u32,
        ) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetLastError() -> u32;
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(wc: *const WndClassW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: *mut c_void,
            menu: *mut c_void,
            instance: *mut c_void,
            param: *mut c_void,
        ) -> *mut c_void;
        fn DefWindowProcW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn PostQuitMessage(exit_code: i32);
        fn PostMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> i32;
        fn LoadIconW(instance: *mut c_void, icon_name: *const u16) -> *mut c_void;
        fn CreatePopupMenu() -> *mut c_void;
        fn AppendMenuW(menu: *mut c_void, flags: u32, id: usize, item: *const u16) -> i32;
        fn DestroyMenu(menu: *mut c_void) -> i32;
        fn GetCursorPos(pt: *mut Point) -> i32;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
        fn TrackPopupMenu(
            menu: *mut c_void,
            flags: u32,
            x: i32,
            y: i32,
            reserved: i32,
            hwnd: *mut c_void,
            rect: *const c_void,
        ) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(message: u32, data: *mut NotifyIconDataW) -> i32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            hkey: isize,
            lp_sub_key: *const u16,
            lp_value: *const u16,
            dw_flags: u32,
            pdw_type: *mut u32,
            pv_data: *mut c_void,
            pcb_data: *mut u32,
        ) -> i32;
    }

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const RRF_RT_REG_DWORD: u32 = 0x0000_0010;
    const REG_DWORD: u32 = 4;

    /// Detects Windows OS High Contrast mode by inspecting
    /// `HKCU\Control Panel\Accessibility\HighContrast` value `"Flags"` (`Flags & 1`, HCF_HIGHCONTRASTON).
    pub fn detect_windows_high_contrast() -> bool {
        let subkey = to_wide_null(r"Control Panel\Accessibility\HighContrast");
        let value = to_wide_null("Flags");
        let mut reg_type: u32 = 0;
        let mut buf = [0u16; 64];
        let mut byte_len: u32 = (buf.len() * std::mem::size_of::<u16>()) as u32;
        // SAFETY: Valid NUL-terminated UTF-16 key/value names and properly sized output buffer.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ | RRF_RT_REG_DWORD,
                &mut reg_type,
                buf.as_mut_ptr().cast::<c_void>(),
                &mut byte_len,
            )
        };
        if status != 0 {
            return false;
        }
        if reg_type == REG_DWORD && byte_len >= 4 {
            let flags = u32::from_ne_bytes([
                (buf[0] & 0xFF) as u8,
                (buf[0] >> 8) as u8,
                (buf[1] & 0xFF) as u8,
                (buf[1] >> 8) as u8,
            ]);
            return (flags & 1) != 0;
        }
        let u16_len = (byte_len as usize / 2).min(buf.len());
        let trimmed = &buf[..u16_len];
        let nul_pos = trimmed
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(trimmed.len());
        let text = String::from_utf16_lossy(&trimmed[..nul_pos]);
        crate::single_instance::parse_high_contrast_flags(&text)
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    static TRAY_SENDER: std::sync::Mutex<Option<mpsc::Sender<TrayAction>>> =
        std::sync::Mutex::new(None);

    fn emit_tray(action: TrayAction) {
        if let Some(tx) = TRAY_SENDER
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            let _ = tx.send(action);
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: *mut c_void,
        msg: u32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        match msg {
            WM_TRAYICON => {
                let ev = (l_param & 0xFFFF) as u32;
                if ev == WM_LBUTTONDBLCLK {
                    emit_tray(TrayAction::Open);
                } else if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                    let menu = CreatePopupMenu();
                    if !menu.is_null() {
                        let open_w = to_wide_null("Open");
                        let scan_w = to_wide_null("Quick Scan");
                        let exit_w = to_wide_null("Exit");
                        AppendMenuW(menu, MF_STRING, CMD_OPEN, open_w.as_ptr());
                        AppendMenuW(menu, MF_STRING, CMD_QUICK_SCAN, scan_w.as_ptr());
                        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
                        AppendMenuW(menu, MF_STRING, CMD_EXIT, exit_w.as_ptr());
                        let mut pt = Point { x: 0, y: 0 };
                        GetCursorPos(&mut pt);
                        SetForegroundWindow(hwnd);
                        let cmd = TrackPopupMenu(
                            menu,
                            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            ptr::null(),
                        ) as usize;
                        DestroyMenu(menu);
                        match cmd {
                            CMD_OPEN => emit_tray(TrayAction::Open),
                            CMD_QUICK_SCAN => emit_tray(TrayAction::QuickScan),
                            CMD_EXIT => emit_tray(TrayAction::Exit),
                            _ => {}
                        }
                    }
                }
                0
            }
            WM_COMMAND => {
                match w_param & 0xFFFF {
                    CMD_OPEN => emit_tray(TrayAction::Open),
                    CMD_QUICK_SCAN => emit_tray(TrayAction::QuickScan),
                    CMD_EXIT => emit_tray(TrayAction::Exit),
                    _ => {}
                }
                0
            }
            WM_CLOSE | WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w_param, l_param),
        }
    }

    pub struct SingleInstanceGuard {
        mutex: isize,
        focus_event: isize,
        shutdown_event: isize,
        activation_dir: std::path::PathBuf,
    }

    fn activation_dir_for_hash(hash: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("atlas-gpui-act-{hash}"))
    }

    impl SingleInstanceGuard {
        #[allow(dead_code)]
        pub fn acquire(seed: &str) -> AcquireOutcome {
            Self::acquire_with_activation(seed, None)
        }

        pub fn acquire_with_activation(
            seed: &str,
            activation: Option<&ActivationRequest>,
        ) -> AcquireOutcome {
            let hash = instance_hash(seed);
            let m_name = to_wide_null(&mutex_name_for_hash(&hash));
            let e_name = to_wide_null(&focus_event_name_for_hash(&hash));
            let activation_dir = activation_dir_for_hash(&hash);
            let mutex = unsafe { CreateMutexW(ptr::null(), 0, m_name.as_ptr()) };
            if mutex.is_null() {
                // Fail open rather than blocking launch if Win32 rejects mutex creation.
                return AcquireOutcome::Primary(Self {
                    mutex: 0,
                    focus_event: 0,
                    shutdown_event: 0,
                    activation_dir,
                });
            }
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                if let Some(req) = activation {
                    enqueue_activation_in_dir(&activation_dir, req);
                }
                unsafe {
                    let ev = OpenEventW(EVENT_MODIFY_STATE, 0, e_name.as_ptr());
                    if !ev.is_null() {
                        SetEvent(ev);
                        CloseHandle(ev);
                    }
                    CloseHandle(mutex);
                }
                return AcquireOutcome::AlreadyRunning;
            }
            let _ = drain_activations_in_dir(&activation_dir);
            let focus_event = unsafe { CreateEventW(ptr::null(), 0, 0, e_name.as_ptr()) };
            let shutdown_event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            AcquireOutcome::Primary(Self {
                mutex: mutex as isize,
                focus_event: focus_event as isize,
                shutdown_event: shutdown_event as isize,
                activation_dir,
            })
        }

        pub fn spawn_focus_listener(&self) -> Option<Receiver<ActivationRequest>> {
            if self.focus_event == 0 || self.shutdown_event == 0 {
                return None;
            }
            let focus_h = self.focus_event;
            let shut_h = self.shutdown_event;
            let activation_dir = self.activation_dir.clone();
            let (tx, rx) = mpsc::channel();
            thread::Builder::new()
                .name("atlas-gpui-focus".to_string())
                .spawn(move || {
                    let handles = [focus_h as *mut c_void, shut_h as *mut c_void];
                    loop {
                        let wait =
                            unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                        if wait == WAIT_OBJECT_0 {
                            let queued = drain_activations_in_dir(&activation_dir);
                            if queued.is_empty() {
                                if tx.send(ActivationRequest::FocusOnly).is_err() {
                                    break;
                                }
                            } else {
                                for req in queued {
                                    if tx.send(req).is_err() {
                                        return;
                                    }
                                }
                            }
                        } else {
                            break;
                        }
                    }
                })
                .ok()?;
            Some(rx)
        }
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            unsafe {
                if self.shutdown_event != 0 {
                    SetEvent(self.shutdown_event as *mut c_void);
                    CloseHandle(self.shutdown_event as *mut c_void);
                }
                if self.focus_event != 0 {
                    CloseHandle(self.focus_event as *mut c_void);
                }
                if self.mutex != 0 {
                    CloseHandle(self.mutex as *mut c_void);
                }
            }
        }
    }

    pub struct TrayHandle {
        hwnd: std::sync::Arc<std::sync::atomic::AtomicIsize>,
        pub rx: Receiver<TrayAction>,
    }

    impl Drop for TrayHandle {
        fn drop(&mut self) {
            let h = self.hwnd.load(std::sync::atomic::Ordering::Acquire);
            if h != 0 {
                unsafe {
                    PostMessageW(h as *mut c_void, WM_CLOSE, 0, 0);
                }
            }
        }
    }

    pub fn spawn_tray_thread() -> TrayHandle {
        let (tx, rx) = mpsc::channel();
        *TRAY_SENDER.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let hwnd_slot = std::sync::Arc::new(std::sync::atomic::AtomicIsize::new(0));
        let hwnd_out = hwnd_slot.clone();

        let _ = thread::Builder::new()
            .name("atlas-gpui-tray".to_string())
            .spawn(move || unsafe {
                let h_instance = GetModuleHandleW(ptr::null());
                let class_name = to_wide_null("ATLASDesktopTrayWnd");
                let wc = WndClassW {
                    style: 0,
                    lpfn_wnd_proc: Some(tray_wnd_proc),
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance,
                    h_icon: ptr::null_mut(),
                    h_cursor: ptr::null_mut(),
                    hbr_background: ptr::null_mut(),
                    lpsz_menu_name: ptr::null(),
                    lpsz_class_name: class_name.as_ptr(),
                };
                let _ = RegisterClassW(&wc);
                let title = to_wide_null("ATLAS Tray");
                let hwnd = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    h_instance,
                    ptr::null_mut(),
                );
                if hwnd.is_null() {
                    return;
                }
                hwnd_slot.store(hwnd as isize, std::sync::atomic::Ordering::Release);

                let mut nid: NotifyIconDataW = std::mem::zeroed();
                nid.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
                nid.h_wnd = hwnd;
                nid.u_id = 1;
                nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
                nid.u_callback_message = WM_TRAYICON;
                // IDI_APPLICATION = 32512
                nid.h_icon = LoadIconW(ptr::null_mut(), 32512usize as *const u16);
                let tip = to_wide_null("ATLAS — System Intelligence");
                for (i, ch) in tip.iter().take(nid.sz_tip.len()).enumerate() {
                    nid.sz_tip[i] = *ch;
                }
                let _ = Shell_NotifyIconW(NIM_ADD, &mut nid);

                let mut msg: Msg = std::mem::zeroed();
                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let _ = Shell_NotifyIconW(NIM_DELETE, &mut nid);
            });

        TrayHandle { hwnd: hwnd_out, rx }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub struct SingleInstanceGuard;
    impl SingleInstanceGuard {
        #[allow(dead_code)]
        pub fn acquire(_seed: &str) -> AcquireOutcome {
            AcquireOutcome::Primary(Self)
        }
        pub fn acquire_with_activation(
            _seed: &str,
            _activation: Option<&ActivationRequest>,
        ) -> AcquireOutcome {
            AcquireOutcome::Primary(Self)
        }
        pub fn spawn_focus_listener(&self) -> Option<Receiver<ActivationRequest>> {
            None
        }
    }
    pub struct TrayHandle {
        pub rx: Receiver<TrayAction>,
    }
    pub fn spawn_tray_thread() -> TrayHandle {
        let (_tx, rx) = mpsc::channel();
        TrayHandle { rx }
    }
    pub fn detect_windows_high_contrast() -> bool {
        false
    }
}

pub use imp::{detect_windows_high_contrast, spawn_tray_thread, SingleInstanceGuard};

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn activation_queue_preserves_multiple_concurrent_requests_and_kinds() {
        let dir = std::env::temp_dir().join(format!(
            "atlas-gpui-act-test-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let r1 = ActivationRequest::FocusPath(r"C:\Users\demo\Downloads".to_string());
        let r2 = ActivationRequest::CheckLocks(r"C:\Temp\locked.db".to_string());
        enqueue_activation_in_dir(&dir, &r1);
        enqueue_activation_in_dir(&dir, &r2);
        let drained = drain_activations_in_dir(&dir);
        assert_eq!(drained, vec![r1, r2]);
        assert!(drain_activations_in_dir(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn instance_names_follow_contract() {
        let h = instance_hash("test-seed");
        assert_eq!(h.len(), 16);
        assert_eq!(
            mutex_name_for_hash(&h),
            format!(r"Local\ATLAS_Desktop_Instance_{h}")
        );
        assert_eq!(
            focus_event_name_for_hash(&h),
            format!(r"Local\ATLAS_Desktop_Focus_{h}")
        );
    }

    #[cfg(windows)]
    #[test]
    fn second_launch_blocks_and_signals_focus_event() {
        let seed = format!("atlas-gpui-single-test-{}-{}", std::process::id(), line!());
        let AcquireOutcome::Primary(guard) = SingleInstanceGuard::acquire(&seed) else {
            panic!("first acquire must succeed as Primary");
        };
        let rx = guard
            .spawn_focus_listener()
            .expect("focus listener should start");

        match SingleInstanceGuard::acquire(&seed) {
            AcquireOutcome::AlreadyRunning => {}
            AcquireOutcome::Primary(_) => panic!("second acquire must report AlreadyRunning"),
        }

        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "second launch must wake primary instance focus event"
        );
    }

    #[test]
    fn parse_high_contrast_flags_checks_bit_zero() {
        assert!(!parse_high_contrast_flags(""));
        assert!(!parse_high_contrast_flags("invalid"));
        assert!(!parse_high_contrast_flags("0"));
        assert!(!parse_high_contrast_flags("126"));
        assert!(parse_high_contrast_flags("1"));
        assert!(parse_high_contrast_flags("127"));
        assert!(parse_high_contrast_flags("  127 \n"));
    }
}

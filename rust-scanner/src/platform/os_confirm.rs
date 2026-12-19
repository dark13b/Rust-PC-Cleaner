//! Native OS confirmation dialog (`MessageBoxW`) for high-risk actions (#95).
//!
//! Runs locally on the host desktop so a browser/CSRF script alone cannot unlock
//! Danger Mode or wipe all exclusions. CI/tests can override deterministically via
//! `set_test_override` or `ATLAS_TEST_OS_CONFIRM=allow|deny`.

#[cfg(test)]
use std::cell::Cell;
#[cfg(test)]
use std::sync::atomic::{AtomicU8, Ordering};
#[cfg(test)]
use std::sync::{Mutex, MutexGuard};

#[cfg(test)]
thread_local! {
    static TEST_CONFIRM_OVERRIDE: Cell<Option<bool>> = const { Cell::new(None) };
}

#[cfg(test)]
static GLOBAL_TEST_OVERRIDE: AtomicU8 = AtomicU8::new(0); // 0=none, 1=deny, 2=allow
#[cfg(test)]
static GLOBAL_TEST_LOCK: Mutex<()> = Mutex::new(());

/// RAII guard for deterministic unit-test overrides of native OS confirmation prompts.
#[cfg(test)]
pub struct TestConfirmGuard {
    prev: Option<bool>,
}

#[cfg(test)]
impl Drop for TestConfirmGuard {
    fn drop(&mut self) {
        TEST_CONFIRM_OVERRIDE.with(|c| c.set(self.prev));
    }
}

#[cfg(test)]
pub fn override_for_test(answer: bool) -> TestConfirmGuard {
    let prev = TEST_CONFIRM_OVERRIDE.with(|c| {
        let p = c.get();
        c.set(Some(answer));
        p
    });
    TestConfirmGuard { prev }
}

/// Cross-thread RAII override for async `spawn_blocking` handler tests.
#[cfg(test)]
pub struct GlobalTestConfirmGuard {
    _lock: MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for GlobalTestConfirmGuard {
    fn drop(&mut self) {
        GLOBAL_TEST_OVERRIDE.store(0, Ordering::SeqCst);
    }
}

#[cfg(test)]
pub fn override_global_for_test(answer: bool) -> GlobalTestConfirmGuard {
    let lock = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    GLOBAL_TEST_OVERRIDE.store(if answer { 2 } else { 1 }, Ordering::SeqCst);
    GlobalTestConfirmGuard { _lock: lock }
}

fn check_test_hook() -> Option<bool> {
    #[cfg(test)]
    {
        if let Some(v) = TEST_CONFIRM_OVERRIDE.with(|c| c.get()) {
            return Some(v);
        }
        match GLOBAL_TEST_OVERRIDE.load(Ordering::SeqCst) {
            1 => return Some(false),
            2 => return Some(true),
            _ => {}
        }
    }
    if let Ok(raw) = std::env::var("ATLAS_TEST_OS_CONFIRM") {
        let v = raw.trim().to_ascii_lowercase();
        if matches!(v.as_str(), "1" | "true" | "yes" | "allow") {
            return Some(true);
        }
        if matches!(v.as_str(), "0" | "false" | "no" | "deny") {
            return Some(false);
        }
    }
    None
}

/// Displays a native OS warning dialog (`Yes`/`No`, default `No`).
/// Returns `true` only if the user explicitly clicks Yes.
pub fn prompt_native_confirmation(title: &str, message: &str) -> bool {
    if let Some(hooked) = check_test_hook() {
        return hooked;
    }

    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_SYSTEMMODAL,
            MB_YESNO,
        };

        let title_w: Vec<u16> = OsStr::new(title)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let msg_w: Vec<u16> = OsStr::new(message)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let rc = unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                msg_w.as_ptr(),
                title_w.as_ptr(),
                MB_ICONWARNING | MB_YESNO | MB_DEFBUTTON2 | MB_SYSTEMMODAL | MB_SETFOREGROUND,
            )
        };
        rc == IDYES
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, message);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_override_returns_configured_answer_and_restores() {
        {
            let _g = override_for_test(false);
            assert!(!prompt_native_confirmation("Danger", "Unlock?"));
        }
        {
            let _g = override_for_test(true);
            assert!(prompt_native_confirmation("Danger", "Unlock?"));
        }
    }
}

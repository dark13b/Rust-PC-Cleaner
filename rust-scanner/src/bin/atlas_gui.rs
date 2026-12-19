//! Console-free GUI launcher shim for ATLAS (P1.3).
//! Resolves the sibling `atlas.exe` or `atlas-windows-x64.exe` binary and spawns it with
//! `CREATE_NO_WINDOW` while forwarding all CLI arguments, eliminating the black console flash on
//! double-click/Start Menu/GitHub Release launches without affecting `atlas.exe` stdio for CLI
//! and `atlas mcp`.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
const SIBLING_CANDIDATES: &[&str] = &["atlas.exe", "atlas-windows-x64.exe"];
#[cfg(not(windows))]
const SIBLING_CANDIDATES: &[&str] = &["atlas", "atlas-windows-x64"];

fn resolve_sibling_atlas_binary_in_dir(dir: &Path) -> PathBuf {
    for name in SIBLING_CANDIDATES {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    dir.join(SIBLING_CANDIDATES[0])
}

fn resolve_sibling_atlas_binary() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(resolve_sibling_atlas_binary_in_dir))
        .unwrap_or_else(|| PathBuf::from(SIBLING_CANDIDATES[0]))
}

#[cfg(windows)]
fn show_launch_error_dialog(title: &str, message: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let title_w: Vec<u16> = OsStr::new(title)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let msg_w: Vec<u16> = OsStr::new(message)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            msg_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn show_launch_error_dialog(title: &str, message: &str) {
    eprintln!("{title}: {message}");
}

fn main() {
    let _ = atlas_scanner::platform::harden_windows_process();

    let atlas_bin = resolve_sibling_atlas_binary();
    let mut cmd = Command::new(&atlas_bin);
    cmd.args(env::args_os().skip(1))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    if let Err(err) = cmd.spawn() {
        let msg = format!(
            "Failed to launch ATLAS backend executable:\n{}\n\nError: {}\n\nEnsure atlas.exe (or atlas-windows-x64.exe) is located in the same folder as atlas-gui.exe.",
            atlas_bin.display(),
            err
        );
        show_launch_error_dialog("ATLAS Launch Error", &msg);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn resolves_atlas_exe_or_windows_x64_sibling() {
        let base = std::env::temp_dir().join(format!(
            "atlas_gui_resolve_{}_{}",
            std::process::id(),
            atlas_scanner::journal::new_item_id()
        ));
        fs::create_dir_all(&base).unwrap();

        // Fallback when neither exists
        assert_eq!(
            resolve_sibling_atlas_binary_in_dir(&base),
            base.join(SIBLING_CANDIDATES[0])
        );

        // Finds atlas-windows-x64.exe when atlas.exe is absent
        let x64_bin = base.join(SIBLING_CANDIDATES[1]);
        fs::write(&x64_bin, b"stub").unwrap();
        assert_eq!(resolve_sibling_atlas_binary_in_dir(&base), x64_bin);

        // Prefers atlas.exe when both exist
        let primary = base.join(SIBLING_CANDIDATES[0]);
        fs::write(&primary, b"stub").unwrap();
        assert_eq!(resolve_sibling_atlas_binary_in_dir(&base), primary);

        let _ = fs::remove_dir_all(&base);
    }
}

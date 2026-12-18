//! Console-free GUI launcher shim for ATLAS (P1.3).
//! Resolves the sibling `atlas.exe` binary and spawns it with `CREATE_NO_WINDOW`
//! while forwarding all CLI arguments, eliminating the black console flash on
//! double-click/Start Menu/WinGet/Scoop launches without affecting `atlas.exe`
//! stdio for CLI and `atlas mcp`.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::env;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn resolve_sibling_atlas_binary() -> PathBuf {
    #[cfg(windows)]
    let bin_name = "atlas.exe";
    #[cfg(not(windows))]
    let bin_name = "atlas";

    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join(bin_name)))
        .unwrap_or_else(|| PathBuf::from(bin_name))
}

fn main() {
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

    if cmd.spawn().is_err() {
        std::process::exit(1);
    }
}

pub mod context_menu;
pub mod desktop;
pub mod linux;
pub mod macos;
#[cfg(target_os = "windows")]
pub mod registry;
pub mod tray;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Resolves a Windows built-in executable strictly under `%SystemRoot%\System32`
/// via `GetSystemDirectoryW` to prevent PATH / application-directory hijacking.
#[cfg(target_os = "windows")]
pub fn resolve_system32_exe(rel_exe: &str) -> PathBuf {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemDirectoryW(lpBuffer: *mut u16, uSize: u32) -> u32;
    }

    let mut buf = vec![0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let sys_dir = if len > 0 && len < buf.len() {
        PathBuf::from(String::from_utf16_lossy(&buf[..len]))
    } else if len >= buf.len() {
        let mut big = vec![0u16; len + 1];
        let len2 = unsafe { GetSystemDirectoryW(big.as_mut_ptr(), big.len() as u32) } as usize;
        if len2 > 0 && len2 < big.len() {
            PathBuf::from(String::from_utf16_lossy(&big[..len2]))
        } else {
            fallback_system32_dir()
        }
    } else {
        fallback_system32_dir()
    };
    sys_dir.join(rel_exe)
}

#[cfg(target_os = "windows")]
fn fallback_system32_dir() -> PathBuf {
    std::env::var("SystemRoot")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(|v| PathBuf::from(v).join("System32"))
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32"))
}

/// Expands Windows `%VAR%` environment variables using `ExpandEnvironmentStringsW`.
#[cfg(target_os = "windows")]
pub fn expand_env_strings_win(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn ExpandEnvironmentStringsW(lpSrc: *const u16, lpDst: *mut u16, nSize: u32) -> u32;
    }
    let wide: Vec<u16> = input.encode_utf16().chain(std::iter::once(0)).collect();
    let needed = unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    if needed == 0 || needed > 32_768 {
        return input.to_string();
    }
    let mut dst = vec![0u16; needed as usize];
    let written = unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), dst.as_mut_ptr(), needed) };
    if written == 0 || written > needed {
        return input.to_string();
    }
    let end = dst
        .iter()
        .position(|&c| c == 0)
        .unwrap_or((written as usize).saturating_sub(1));
    String::from_utf16_lossy(&dst[..end])
}

/// Decodes Windows ANSI (`CP_ACP`) bytes into a UTF-8 `String` via `MultiByteToWideChar`.
#[cfg(target_os = "windows")]
pub fn decode_ansi_cp_acp(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if bytes.is_ascii() {
        return String::from_utf8_lossy(bytes).to_string();
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn MultiByteToWideChar(
            CodePage: u32,
            dwFlags: u32,
            lpMultiByteStr: *const u8,
            cbMultiByte: i32,
            lpWideCharStr: *mut u16,
            cchWideChar: i32,
        ) -> i32;
    }
    const CP_ACP: u32 = 0;
    let Ok(in_len) = i32::try_from(bytes.len()) else {
        return String::from_utf8_lossy(bytes).to_string();
    };
    let needed =
        unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), in_len, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return String::from_utf8_lossy(bytes).to_string();
    }
    let mut wide = vec![0u16; needed as usize];
    let written =
        unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), in_len, wide.as_mut_ptr(), needed) };
    if written <= 0 {
        return String::from_utf8_lossy(bytes).to_string();
    }
    String::from_utf16_lossy(&wide[..written as usize])
}

#[cfg(not(target_os = "windows"))]
pub fn decode_ansi_cp_acp(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

/// Runs a command with piped stdin bytes and a hard wall-clock timeout, killing hung children.
pub(crate) fn run_command_with_stdin_timeout(
    cmd: &mut Command,
    stdin_bytes: &[u8],
    timeout: Duration,
) -> Result<Output, String> {
    use std::io::{Read, Write};

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn process: {}", e))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(stdin_bytes);
    }

    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "Missing child stdout pipe".to_string())?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| "Missing child stderr pipe".to_string())?;

    const MAX_CAPTURE: u64 = 4 * 1024 * 1024;
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.take(MAX_CAPTURE).read_to_end(&mut buf);
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.take(MAX_CAPTURE).read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(format!("Process timed out after {}s", timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_handle.join();
                let _ = err_handle.join();
                return Err(format!("Process wait failed: {}", e));
            }
        }
    };

    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlatformKind {
    Windows,
    MacOs,
    Linux,
    Other,
}

impl PlatformKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::MacOs => "macos",
            Self::Linux => "linux",
            Self::Other => "other",
        }
    }
}

pub fn current_platform() -> PlatformKind {
    #[cfg(target_os = "windows")]
    {
        PlatformKind::Windows
    }
    #[cfg(target_os = "macos")]
    {
        PlatformKind::MacOs
    }
    #[cfg(target_os = "linux")]
    {
        PlatformKind::Linux
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        PlatformKind::Other
    }
}

/// A cross-platform, dry-run-safe cleaner candidate reported by OS-native modules.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlatformCleanerTarget {
    pub id: String,
    pub platform: PlatformKind,
    pub category: String,
    pub label: String,
    pub path: String,
    pub size_bytes: u64,
    pub file_count: u64,
    pub risk: String,
    pub reversible_trash: bool,
    pub advisory_command: Option<String>,
    pub notes: String,
}

/// Tracks `(device_id, inode)` pairs to prevent double-counting hardlinked files
/// (and tracks logical vs allocated bytes for sparse/APFS-cloned files).
#[derive(Debug, Default)]
pub struct InodeAccounting {
    seen: std::collections::HashSet<(u64, u64)>,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub deduplicated_hardlinks: u64,
}

impl InodeAccounting {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a file's `(device_id, inode, logical_bytes, allocated_bytes)`.
    /// Returns `true` if this inode was newly counted, `false` if already counted (hardlink).
    pub fn record(
        &mut self,
        device_id: u64,
        inode: u64,
        logical_bytes: u64,
        allocated_bytes: u64,
    ) -> bool {
        if inode != 0 && !self.seen.insert((device_id, inode)) {
            self.deduplicated_hardlinks = self.deduplicated_hardlinks.saturating_add(1);
            return false;
        }
        self.logical_bytes = self.logical_bytes.saturating_add(logical_bytes);
        self.allocated_bytes = self.allocated_bytes.saturating_add(allocated_bytes);
        true
    }
}

/// Recursively sums `(bytes, file_count)` of a directory safely without following symlinks.
pub fn dir_size_no_follow(root: &Path, max_depth: usize) -> (u64, u64) {
    fn walk(path: &Path, depth: usize, max_depth: usize, bytes: &mut u64, files: &mut u64) {
        if depth > max_depth {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.file_type().is_symlink() {
            return;
        }
        if meta.is_file() {
            *bytes = bytes.saturating_add(meta.len());
            *files = files.saturating_add(1);
            return;
        }
        if meta.is_dir() {
            let Ok(entries) = std::fs::read_dir(path) else {
                return;
            };
            for entry in entries.flatten() {
                walk(&entry.path(), depth + 1, max_depth, bytes, files);
            }
        }
    }
    let mut bytes = 0u64;
    let mut files = 0u64;
    walk(root, 0, max_depth, &mut bytes, &mut files);
    (bytes, files)
}

/// Cross-platform Trash move dispatch.
/// - On macOS: moves to macOS Trash (`~/.Trash` / NSFileManager Trash).
/// - On Linux: moves to FreeDesktop.org Trash with `.trashinfo` metadata.
/// - On Windows: callers should use `crate::action::recycle_paths_with_journal` (IFileOperation).
pub fn move_to_platform_trash(path: &Path) -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    {
        macos::move_to_macos_trash(path)
    }
    #[cfg(target_os = "linux")]
    {
        linux::move_to_freedesktop_trash(path)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = path;
        Err("On Windows, use crate::action::recycle_paths_with_journal (IFileOperation Recycle Bin)".to_string())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        Err("Trash is not supported on this platform".to_string())
    }
}

/// Scans native platform-specific cleaner targets for the active OS (always read-only dry-run).
pub fn scan_current_platform_cleaners() -> Vec<PlatformCleanerTarget> {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            return macos::scan_macos_cleaners(&home);
        }
        Vec::new()
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            return linux::scan_linux_cleaners(&home, Path::new("/"));
        }
        Vec::new()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inode_accounting_deduplicates_hardlinks() {
        let mut acc = InodeAccounting::new();
        assert!(acc.record(1, 42, 4096, 4096));
        // Second hardlink to same (dev=1, ino=42) must not double-count
        assert!(!acc.record(1, 42, 4096, 4096));
        // Different inode on same device is counted
        assert!(acc.record(1, 43, 8192, 4096));
        assert_eq!(acc.logical_bytes, 12288);
        assert_eq!(acc.allocated_bytes, 8192);
        assert_eq!(acc.deduplicated_hardlinks, 1);
    }

    #[test]
    fn current_platform_matches_target_os() {
        #[cfg(target_os = "windows")]
        assert_eq!(current_platform(), PlatformKind::Windows);
        #[cfg(target_os = "macos")]
        assert_eq!(current_platform(), PlatformKind::MacOs);
        #[cfg(target_os = "linux")]
        assert_eq!(current_platform(), PlatformKind::Linux);
    }
}

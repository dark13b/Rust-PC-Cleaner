pub mod context_menu;
pub mod desktop;
pub mod file_locks;
pub mod ipc_dacl;
pub mod linux;
pub mod macos;
pub mod mft_helper;
pub mod os_confirm;
#[cfg(target_os = "windows")]
pub mod registry;
pub mod tray;
pub mod uninstall_sentinel;
pub mod update_checker;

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

/// Decodes Windows ANSI (`CP_ACP`) or OEM (`CP_OEMCP`) bytes into a UTF-8 `String` via `MultiByteToWideChar`.
#[cfg(target_os = "windows")]
fn decode_windows_codepage(bytes: &[u8], codepage: u32) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    if bytes.is_ascii() {
        return Some(String::from_utf8_lossy(bytes).to_string());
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
    let in_len = i32::try_from(bytes.len()).ok()?;
    let needed = unsafe {
        MultiByteToWideChar(codepage, 0, bytes.as_ptr(), in_len, std::ptr::null_mut(), 0)
    };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    let written = unsafe {
        MultiByteToWideChar(
            codepage,
            0,
            bytes.as_ptr(),
            in_len,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&wide[..written as usize]))
}

/// Decodes Windows ANSI (`CP_ACP`) bytes into a UTF-8 `String` via `MultiByteToWideChar`.
#[cfg(target_os = "windows")]
pub fn decode_ansi_cp_acp(bytes: &[u8]) -> String {
    const CP_ACP: u32 = 0;
    decode_windows_codepage(bytes, CP_ACP)
        .unwrap_or_else(|| String::from_utf8_lossy(bytes).to_string())
}

#[cfg(not(target_os = "windows"))]
pub fn decode_ansi_cp_acp(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

/// Decodes Windows CLI command output (e.g., `schtasks.exe`) handling UTF-16LE/BE (with or
/// without BOM), UTF-8 (with optional BOM), and Windows OEM/ANSI codepages on localized systems.
pub fn decode_windows_cli_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    // 1. UTF-16LE BOM
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let (chunks, _) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = chunks
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    // 2. UTF-16BE BOM
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let (chunks, _) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = chunks
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    // 3. BOM-less UTF-16LE heuristic (e.g., `schtasks /XML` emitting UTF-16 without BOM)
    if bytes.len() >= 4 && bytes.len().is_multiple_of(2) {
        let sample_pairs = (bytes.len() / 2).min(64);
        let odd_nuls = (0..sample_pairs).filter(|&i| bytes[i * 2 + 1] == 0).count();
        let even_nonzero = (0..sample_pairs).filter(|&i| bytes[i * 2] != 0).count();
        if odd_nuls * 4 >= sample_pairs * 3 && even_nonzero * 4 >= sample_pairs * 3 {
            let (chunks, _) = bytes.as_chunks::<2>();
            let units: Vec<u16> = chunks
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return String::from_utf16_lossy(&units);
        }
    }
    // 4. UTF-8 (strip optional UTF-8 BOM)
    let utf8_slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(utf8_slice) {
        return s.to_string();
    }
    // 5. Windows OEM console codepage (`CP_OEMCP`), then ANSI (`CP_ACP`)
    #[cfg(target_os = "windows")]
    {
        const CP_OEMCP: u32 = 1;
        if let Some(decoded) = decode_windows_codepage(bytes, CP_OEMCP) {
            return decoded;
        }
        decode_ansi_cp_acp(bytes)
    }
    #[cfg(not(target_os = "windows"))]
    {
        String::from_utf8_lossy(utf8_slice).to_string()
    }
}

/// Summary of Win32 process hardening & DLL search-order lockdown applied at startup (#100).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessHardeningStatus {
    pub default_dll_dirs_locked: bool,
    pub cwd_dll_dir_cleared: bool,
    pub image_load_policy_applied: bool,
}

/// Locks down the Windows DLL search order (`SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS)`
/// and `SetDllDirectoryW("")`) and applies COM/Shell-compatible `SetProcessMitigationPolicy` flags
/// (`ProcessImageLoadPolicy` disallowing remote and low-mandatory-label images, preferring System32)
/// at process startup (#100). Deliberately omits `ProcessStrictHandleCheckPolicy`, which causes
/// uncatchable `STATUS_INVALID_HANDLE` crashes when third-party Shell extensions or AV hooks are
/// loaded in-process by COM `IFileOperation` / `SHOpenFolderAndSelectItems`.
#[cfg(target_os = "windows")]
pub fn harden_windows_process() -> ProcessHardeningStatus {
    const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;
    const PROCESS_IMAGE_LOAD_POLICY: u32 = 10;

    #[repr(C)]
    struct ProcessMitigationImageLoadPolicy {
        flags: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn SetDefaultDllDirectories(DirectoryFlags: u32) -> i32;
        fn SetDllDirectoryW(lpPathName: *const u16) -> i32;
        fn SetProcessMitigationPolicy(
            MitigationPolicy: u32,
            lpBuffer: *const core::ffi::c_void,
            dwLength: usize,
        ) -> i32;
    }

    unsafe {
        let default_dll_dirs_locked =
            SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) != 0;
        let empty_wide: [u16; 1] = [0];
        let cwd_dll_dir_cleared = SetDllDirectoryW(empty_wide.as_ptr()) != 0;

        // Disallow remote UNC/WebDAV images (bit 0) and low-integrity/mandatory-label images (bit 1),
        // preferring System32 images (bit 2) when supported by the OS build.
        let img_policy_full = ProcessMitigationImageLoadPolicy {
            flags: 0x01 | 0x02 | 0x04,
        };
        let mut image_load_policy_applied = SetProcessMitigationPolicy(
            PROCESS_IMAGE_LOAD_POLICY,
            (&img_policy_full as *const ProcessMitigationImageLoadPolicy)
                .cast::<core::ffi::c_void>(),
            std::mem::size_of::<ProcessMitigationImageLoadPolicy>(),
        ) != 0;
        if !image_load_policy_applied {
            let img_policy_compat = ProcessMitigationImageLoadPolicy { flags: 0x01 | 0x02 };
            image_load_policy_applied = SetProcessMitigationPolicy(
                PROCESS_IMAGE_LOAD_POLICY,
                (&img_policy_compat as *const ProcessMitigationImageLoadPolicy)
                    .cast::<core::ffi::c_void>(),
                std::mem::size_of::<ProcessMitigationImageLoadPolicy>(),
            ) != 0;
        }

        ProcessHardeningStatus {
            default_dll_dirs_locked,
            cwd_dll_dir_cleared,
            image_load_policy_applied,
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn harden_windows_process() -> ProcessHardeningStatus {
    ProcessHardeningStatus::default()
}

/// Returns true if `meta` represents a symlink or Windows reparse point (NTFS junction,
/// mount point, cloud placeholder reparse point, etc.) that must never be followed.
pub fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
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

const MAX_DIR_SIZE_WALK_ENTRIES: usize = 100_000;

/// Recursively sums `(bytes, file_count)` of a directory safely without following symlinks
/// or Windows reparse points/junctions, capped at `max_entries` visited filesystem entries.
pub fn dir_size_no_follow_bounded(root: &Path, max_depth: usize, max_entries: usize) -> (u64, u64) {
    fn walk(
        path: &Path,
        depth: usize,
        max_depth: usize,
        max_entries: usize,
        visited: &mut usize,
        bytes: &mut u64,
        files: &mut u64,
    ) {
        if depth > max_depth || *visited >= max_entries {
            return;
        }
        *visited += 1;
        let win_path = crate::safety::to_win32_path(path);
        let Ok(meta) = std::fs::symlink_metadata(&win_path) else {
            return;
        };
        if is_reparse_or_symlink(&meta) {
            return;
        }
        if meta.is_file() {
            *bytes = bytes.saturating_add(meta.len());
            *files = files.saturating_add(1);
            return;
        }
        if meta.is_dir() {
            let Ok(entries) = std::fs::read_dir(&win_path) else {
                return;
            };
            for entry in entries.flatten() {
                if *visited >= max_entries {
                    break;
                }
                walk(
                    &path.join(entry.file_name()),
                    depth + 1,
                    max_depth,
                    max_entries,
                    visited,
                    bytes,
                    files,
                );
            }
        }
    }
    let mut visited = 0usize;
    let mut bytes = 0u64;
    let mut files = 0u64;
    walk(
        root,
        0,
        max_depth,
        max_entries,
        &mut visited,
        &mut bytes,
        &mut files,
    );
    (bytes, files)
}

/// Recursively sums `(bytes, file_count)` of a directory safely without following symlinks
/// or Windows reparse points/junctions (bounded to `MAX_DIR_SIZE_WALK_ENTRIES`).
pub fn dir_size_no_follow(root: &Path, max_depth: usize) -> (u64, u64) {
    dir_size_no_follow_bounded(root, max_depth, MAX_DIR_SIZE_WALK_ENTRIES)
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

    #[test]
    fn decode_windows_cli_output_handles_utf16le_and_utf8_bom() {
        // UTF-16LE with BOM
        let mut utf16_bom = vec![0xFFu8, 0xFEu8];
        for u in "<Task><URI>\\Test</URI></Task>".encode_utf16() {
            utf16_bom.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(
            decode_windows_cli_output(&utf16_bom),
            "<Task><URI>\\Test</URI></Task>"
        );

        // BOM-less UTF-16LE
        let mut utf16_nobom = Vec::new();
        for u in "<?xml version=\"1.0\"?>".encode_utf16() {
            utf16_nobom.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(
            decode_windows_cli_output(&utf16_nobom),
            "<?xml version=\"1.0\"?>"
        );

        // UTF-8 with BOM
        let utf8_bom = b"\xEF\xBB\xBFhello world";
        assert_eq!(decode_windows_cli_output(utf8_bom), "hello world");
    }

    #[test]
    fn dir_size_no_follow_respects_entry_cap_and_skips_junctions() {
        let base = std::env::temp_dir().join(format!(
            "atlas_dir_size_cap_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("huge.bin"), vec![0u8; 4096]).unwrap();
        for i in 0..10 {
            std::fs::write(root.join(format!("f{i}.txt")), b"12345").unwrap();
        }

        #[cfg(target_os = "windows")]
        {
            let junction = root.join("junc_out");
            let status = std::process::Command::new(resolve_system32_exe("cmd.exe"))
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &junction.to_string_lossy(),
                    &outside.to_string_lossy(),
                ])
                .status()
                .expect("mklink /J");
            assert!(status.success());

            // Must NOT follow junction into `outside/huge.bin` (4096 bytes)
            let (bytes, files) = dir_size_no_follow(&root, 8);
            assert_eq!(bytes, 50);
            assert_eq!(files, 10);

            let _ = std::process::Command::new(resolve_system32_exe("cmd.exe"))
                .args(["/C", "rmdir", &junction.to_string_lossy()])
                .status();
        }

        // Cap at 4 entries (root + 3 children)
        let (capped_bytes, capped_files) = dir_size_no_follow_bounded(&root, 8, 4);
        assert!(capped_files <= 3);
        assert!(capped_bytes <= 15);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn harden_windows_process_locks_dll_search_and_mitigations() {
        let status = harden_windows_process();
        assert!(
            status.default_dll_dirs_locked,
            "SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) should succeed"
        );
        assert!(
            status.cwd_dll_dir_cleared,
            "SetDllDirectoryW(\"\") should succeed"
        );
        assert!(
            status.image_load_policy_applied,
            "SetProcessMitigationPolicy(ProcessImageLoadPolicy) should succeed"
        );

        #[link(name = "kernel32")]
        extern "system" {
            fn GetDllDirectoryW(nBufferLength: u32, lpBuffer: *mut u16) -> u32;
            fn GetCurrentProcess() -> *mut core::ffi::c_void;
            fn GetProcessMitigationPolicy(
                hProcess: *mut core::ffi::c_void,
                MitigationPolicy: u32,
                lpBuffer: *mut core::ffi::c_void,
                dwLength: usize,
            ) -> i32;
        }

        unsafe {
            let mut buf = [0u16; 260];
            let len = GetDllDirectoryW(buf.len() as u32, buf.as_mut_ptr());
            assert_eq!(
                len, 0,
                "DLL search directory must be empty after SetDllDirectoryW(\"\")"
            );

            let mut img_flags: u32 = 0;
            let ok = GetProcessMitigationPolicy(
                GetCurrentProcess(),
                10,
                (&mut img_flags as *mut u32).cast::<core::ffi::c_void>(),
                std::mem::size_of::<u32>(),
            );
            assert_ne!(ok, 0);
            assert_eq!(
                img_flags & 0x03,
                0x03,
                "NoRemoteImages and NoLowMandatoryLabelImages must be active"
            );

            // ProcessStrictHandleCheckPolicy (3) must NOT be enabled to remain COM/Shell-safe.
            let mut handle_flags: u32 = 0;
            let ok_handle = GetProcessMitigationPolicy(
                GetCurrentProcess(),
                3,
                (&mut handle_flags as *mut u32).cast::<core::ffi::c_void>(),
                std::mem::size_of::<u32>(),
            );
            if ok_handle != 0 {
                assert_eq!(
                    handle_flags & 0x01,
                    0,
                    "ProcessStrictHandleCheckPolicy must remain disabled for COM/Shell compatibility"
                );
            }
        }
    }
}

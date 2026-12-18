pub mod context_menu;
pub mod desktop;
pub mod linux;
pub mod macos;
#[cfg(target_os = "windows")]
pub mod registry;
pub mod tray;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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

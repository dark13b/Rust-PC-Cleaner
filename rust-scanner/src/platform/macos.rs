//! macOS native port (#66):
//! - APFS clone/sparse/allocated size awareness (prevents double-counting clones & hardlinks)
//! - Reversible Trash deletion (NSFileManager / Finder Trash semantics)
//! - macOS developer & system cleaners (Xcode DerivedData/Archives, CoreSimulator,
//!   Homebrew, CocoaPods, ~/Library/Caches safe targets, `.DS_Store` hygiene)
//!
//! Pure scanning and APFS accounting helpers are compiled on all platforms so they
//! can be deterministically unit-tested in CI on Windows/Linux/macOS; macOS-only
//! syscalls and Trash invocation are gated behind `#[cfg(target_os = "macos")]`.

use crate::platform::{dir_size_no_follow, InodeAccounting, PlatformCleanerTarget, PlatformKind};
use serde::{Deserialize, Serialize};
use std::path::Path;
#[cfg(any(target_os = "macos", test))]
use std::path::PathBuf;

/// File size accounting on APFS volumes distinguishing logical size from physical blocks.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApfsFileMetrics {
    pub device_id: u64,
    pub inode: u64,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub is_sparse_or_compressed: bool,
}

impl ApfsFileMetrics {
    pub fn from_raw(device_id: u64, inode: u64, logical_bytes: u64, blocks_512: u64) -> Self {
        let allocated_bytes = blocks_512.saturating_mul(512);
        Self {
            device_id,
            inode,
            logical_bytes,
            allocated_bytes,
            is_sparse_or_compressed: logical_bytes > 0 && allocated_bytes < logical_bytes,
        }
    }
}

/// Queries APFS logical vs physical allocated size on macOS using `stat` (`st_blocks * 512`).
#[cfg(target_os = "macos")]
pub fn inspect_apfs_file(path: &Path) -> std::io::Result<ApfsFileMetrics> {
    use std::os::macos::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path)?;
    Ok(ApfsFileMetrics::from_raw(
        meta.st_dev(),
        meta.st_ino(),
        meta.st_size(),
        meta.st_blocks(),
    ))
}

/// Summarizes APFS directory accounting without double-counting hardlinks or over-reporting sparse files.
pub fn summarize_apfs_metrics(entries: &[ApfsFileMetrics]) -> InodeAccounting {
    let mut acc = InodeAccounting::new();
    for e in entries {
        acc.record(e.device_id, e.inode, e.logical_bytes, e.allocated_bytes);
    }
    acc
}

/// Moves a file or directory to the macOS Trash reversibly (using `osascript` / Finder Trash
/// which delegates to `NSFileManager.trashItem` semantics without permanent deletion).
/// Returns the resulting Trash path when available.
#[cfg(target_os = "macos")]
pub fn move_to_macos_trash(path: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| {
        format!(
            "Path does not exist or is inaccessible ({}): {}",
            path.display(),
            e
        )
    })?;
    // Never canonicalize/follow symlinks into Finder Trash (prevents trashing symlink target — SYS-06).
    if meta.file_type().is_symlink() {
        return Err(format!(
            "Refusing to move symlink '{}' via Finder Trash (would dereference target)",
            path.display()
        ));
    }
    let abs = std::fs::canonicalize(path)
        .map_err(|e| format!("Failed to canonicalize {}: {}", path.display(), e))?;
    let abs_str = abs
        .to_str()
        .ok_or_else(|| "Path contains invalid UTF-8".to_string())?;

    // Pass path via argv (`on run argv`) so filenames with quotes/metacharacters cannot inject AppleScript.
    let script = r#"on run argv
        set targetPath to POSIX file (item 1 of argv)
        tell application "Finder"
            set trashedItem to move targetPath to trash
            return POSIX path of (trashedItem as alias)
        end tell
    end run"#;

    let mut cmd = std::process::Command::new("/usr/bin/osascript");
    cmd.arg("-e").arg(script).arg("--").arg(abs_str);
    let output = crate::project_guard::run_command_with_timeout(
        &mut cmd,
        std::time::Duration::from_secs(30),
    )
    .ok_or_else(|| "osascript timed out or failed to invoke macOS Trash".to_string())?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("macOS Trash move failed: {}", stderr.trim()));
    }
    let trashed = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if trashed.is_empty() {
        let fallback = std::env::var_os("HOME")
            .map(|h| {
                PathBuf::from(h)
                    .join(".Trash")
                    .join(abs.file_name().unwrap_or_default())
            })
            .unwrap_or_else(|| PathBuf::from("~/.Trash"));
        Ok(fallback)
    } else {
        Ok(PathBuf::from(trashed))
    }
}

struct MacCleanerSpec {
    id: &'static str,
    category: &'static str,
    label: &'static str,
    rel_path: &'static str,
    risk: &'static str,
    notes: &'static str,
}

const MACOS_CLEANER_SPECS: &[MacCleanerSpec] = &[
    MacCleanerSpec {
        id: "macos_xcode_derived_data",
        category: "xcode",
        label: "Xcode DerivedData",
        rel_path: "Library/Developer/Xcode/DerivedData",
        risk: "safe",
        notes: "Rebuilt automatically by Xcode on next build.",
    },
    MacCleanerSpec {
        id: "macos_xcode_archives",
        category: "xcode",
        label: "Xcode Archives",
        rel_path: "Library/Developer/Xcode/Archives",
        risk: "review",
        notes: "Contains historical .xcarchive app bundles and dSYMs; review before trashing.",
    },
    MacCleanerSpec {
        id: "macos_core_simulator_caches",
        category: "ios_simulator",
        label: "iOS CoreSimulator Caches",
        rel_path: "Library/Developer/CoreSimulator/Caches",
        risk: "safe",
        notes: "Cached simulator dyld and runtime artifacts; safely regenerated.",
    },
    MacCleanerSpec {
        id: "macos_homebrew_cache",
        category: "homebrew",
        label: "Homebrew Download Cache",
        rel_path: "Library/Caches/Homebrew",
        risk: "safe",
        notes: "Downloaded bottles and tarballs (`brew cleanup`).",
    },
    MacCleanerSpec {
        id: "macos_cocoapods_cache",
        category: "cocoapods",
        label: "CocoaPods Cache",
        rel_path: "Library/Caches/CocoaPods",
        risk: "safe",
        notes: "Downloaded pod specs and archives; re-fetched on `pod install`.",
    },
];

/// Scans known safe macOS developer/cache locations under `home_dir` in strict dry-run mode.
/// Also counts `.DS_Store` clutter under `home_dir/Desktop` and `home_dir/Downloads`.
pub fn scan_macos_cleaners(home_dir: &Path) -> Vec<PlatformCleanerTarget> {
    let mut results = Vec::new();

    for spec in MACOS_CLEANER_SPECS {
        let full = home_dir.join(spec.rel_path);
        if !full.exists() {
            continue;
        }
        let (size_bytes, file_count) = dir_size_no_follow(&full, 12);
        if size_bytes == 0 && file_count == 0 {
            continue;
        }
        results.push(PlatformCleanerTarget {
            id: spec.id.to_string(),
            platform: PlatformKind::MacOs,
            category: spec.category.to_string(),
            label: spec.label.to_string(),
            path: full.to_string_lossy().to_string(),
            size_bytes,
            file_count,
            risk: spec.risk.to_string(),
            reversible_trash: true,
            advisory_command: if spec.id == "macos_homebrew_cache" {
                Some("brew cleanup --prune=all".to_string())
            } else {
                None
            },
            notes: spec.notes.to_string(),
        });
    }

    // `.DS_Store` hygiene across user Downloads & Desktop (bounded depth, never follows symlinks)
    let mut ds_bytes = 0u64;
    let mut ds_count = 0u64;
    for sub in ["Desktop", "Downloads"] {
        let root = home_dir.join(sub);
        if root.is_dir() {
            count_ds_store(&root, 0, 5, &mut ds_bytes, &mut ds_count);
        }
    }
    if ds_count > 0 {
        // Never mark `$HOME` as `safe` / `reversible_trash: true` — summary is advisory only (SYS-06).
        results.push(PlatformCleanerTarget {
            id: "macos_ds_store_hygiene".to_string(),
            platform: PlatformKind::MacOs,
            category: "hygiene".to_string(),
            label: ".DS_Store Metadata Files (Desktop/Downloads)".to_string(),
            path: home_dir.join("Downloads").to_string_lossy().to_string(),
            size_bytes: ds_bytes,
            file_count: ds_count,
            risk: "advisory".to_string(),
            reversible_trash: false,
            advisory_command: Some(
                "find ~/Desktop ~/Downloads -maxdepth 5 -name '.DS_Store' -type f -delete"
                    .to_string(),
            ),
            notes: "Advisory summary of Finder .DS_Store files under Desktop/Downloads (never trash parent directories)."
                .to_string(),
        });
    }

    results.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    results
}

fn count_ds_store(dir: &Path, depth: usize, max_depth: usize, bytes: &mut u64, count: &mut u64) {
    if depth > max_depth {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() && entry.file_name() == ".DS_Store" {
            *bytes = bytes.saturating_add(meta.len());
            *count = count.saturating_add(1);
        } else if meta.is_dir() {
            count_ds_store(&p, depth + 1, max_depth, bytes, count);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_home(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "atlas_macos_test_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn apfs_metrics_detects_sparse_and_deduplicates_hardlinks() {
        let f1 = ApfsFileMetrics::from_raw(10, 1001, 10_000, 8); // 4096 allocated < 10000 logical
        assert!(f1.is_sparse_or_compressed);
        assert_eq!(f1.allocated_bytes, 4096);

        let f1_dup = ApfsFileMetrics::from_raw(10, 1001, 10_000, 8);
        let f2 = ApfsFileMetrics::from_raw(10, 1002, 2048, 4);
        assert!(!f2.is_sparse_or_compressed);

        let acc = summarize_apfs_metrics(&[f1, f1_dup, f2]);
        assert_eq!(acc.logical_bytes, 12_048);
        assert_eq!(acc.allocated_bytes, 6_144);
        assert_eq!(acc.deduplicated_hardlinks, 1);
    }

    #[test]
    fn scan_macos_cleaners_finds_xcode_homebrew_and_ds_store() {
        let home = make_temp_home("cleaners");
        let derived = home.join("Library/Developer/Xcode/DerivedData/MyApp");
        let brew = home.join("Library/Caches/Homebrew");
        let dl = home.join("Downloads/sub");
        fs::create_dir_all(&derived).unwrap();
        fs::create_dir_all(&brew).unwrap();
        fs::create_dir_all(&dl).unwrap();

        fs::write(derived.join("build.o"), vec![0u8; 4096]).unwrap();
        fs::write(brew.join("pkg.bottle.tar.gz"), vec![1u8; 8192]).unwrap();
        fs::write(dl.join(".DS_Store"), vec![2u8; 128]).unwrap();

        let targets = scan_macos_cleaners(&home);
        let ids: Vec<&str> = targets.iter().map(|t| t.id.as_str()).collect();
        assert!(ids.contains(&"macos_xcode_derived_data"));
        assert!(ids.contains(&"macos_homebrew_cache"));
        assert!(ids.contains(&"macos_ds_store_hygiene"));
        // Sorted descending by size_bytes
        assert_eq!(targets[0].id, "macos_homebrew_cache");
        assert_eq!(targets[0].size_bytes, 8192);

        let _ = fs::remove_dir_all(&home);
    }
}

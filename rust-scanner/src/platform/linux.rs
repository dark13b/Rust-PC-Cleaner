//! Linux native port (#67):
//! - Hardlink-aware disk accounting for ext4, btrfs, and ZFS
//! - FreeDesktop.org Trash specification v1.0 (`files/` + `info/*.trashinfo`) with Undo restore
//! - Linux native cleaners: `systemd-journald` vacuum advisor, `apt`/`pacman`/`dnf` caches,
//!   Flatpak/Snap user caches, and `~/.cache` safe targets.
//!
//! All pure logic (FreeDesktop Trash spec, hardlink accounting, cleaner scanners) is
//! parameterized by paths so it compiles and passes unit tests on Windows as well as Linux.

use crate::platform::{dir_size_no_follow, PlatformCleanerTarget, PlatformKind};
use chrono::Utc;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// Percent-encodes a path per RFC 2396 / FreeDesktop.org Trash Spec v1.0 for `.trashinfo` `Path=`.
pub fn encode_trashinfo_path(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    for &b in raw.as_bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{:02X}", b);
        }
    }
    out
}

/// Decodes a percent-encoded `.trashinfo` `Path=` string back to UTF-8.
pub fn decode_trashinfo_path(encoded: &str) -> Result<String, String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("Truncated percent-encoding in .trashinfo Path".to_string());
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                .map_err(|_| "Invalid UTF-8 in percent-encoding".to_string())?;
            let val = u8::from_str_radix(hex, 16)
                .map_err(|_| format!("Invalid hex '%{}' in .trashinfo Path", hex))?;
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|e| format!("Decoded .trashinfo Path is not valid UTF-8: {}", e))
}

/// Resolves the FreeDesktop.org Trash root (`$XDG_DATA_HOME/Trash` or `$HOME/.local/share/Trash`).
pub fn resolve_freedesktop_trash_dir() -> Result<PathBuf, String> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        let p = PathBuf::from(xdg);
        if !p.as_os_str().is_empty() {
            return Ok(p.join("Trash"));
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME environment variable not set".to_string())?;
    Ok(home.join(".local/share/Trash"))
}

/// Moves `source` into `trash_root` following the FreeDesktop.org Trash Spec v1.0:
/// writes `info/<unique>.trashinfo` exclusively (`create_new`) before moving into `files/<unique>`,
/// without dereferencing symlinks via `canonicalize` (SYS-06).
/// Returns the trashed file path inside `trash_root/files/`.
pub fn move_to_freedesktop_trash_in(source: &Path, trash_root: &Path) -> Result<PathBuf, String> {
    let meta = fs::symlink_metadata(source).map_err(|e| {
        format!(
            "Source path does not exist or is inaccessible ({}): {}",
            source.display(),
            e
        )
    })?;
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    fs::create_dir_all(&files_dir)
        .map_err(|e| format!("Failed to create Trash/files dir: {}", e))?;
    fs::create_dir_all(&info_dir).map_err(|e| format!("Failed to create Trash/info dir: {}", e))?;

    let orig_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| "Cannot trash path without a valid filename".to_string())?;

    // Do NOT canonicalize symlinks (keep logical absolute path so we record the symlink, not target)
    let abs_source = if meta.file_type().is_symlink() {
        if source.is_absolute() {
            source.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(source))
                .unwrap_or_else(|_| source.to_path_buf())
        }
    } else {
        fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf())
    };
    let encoded_path = encode_trashinfo_path(&abs_source.to_string_lossy().replace('\\', "/"));
    let deletion_date = Utc::now().format("%Y-%m-%dT%H:%M:%S");
    let trashinfo_content = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encoded_path, deletion_date
    );

    // Atomically reserve a collision-free `.trashinfo` file via `create_new(true)` (O_EXCL — SYS-06).
    let mut candidate = orig_name.to_string();
    let mut suffix = 1u32;
    let (info_path, dest_path) = loop {
        let info_p = info_dir.join(format!("{}.trashinfo", candidate));
        let dest_p = files_dir.join(&candidate);
        if dest_p.symlink_metadata().is_ok() {
            candidate = format!("{}.{}", orig_name, suffix);
            suffix = suffix.saturating_add(1);
            continue;
        }
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info_p)
        {
            Ok(mut f) => {
                if let Err(e) = f.write_all(trashinfo_content.as_bytes()) {
                    let _ = fs::remove_file(&info_p);
                    return Err(format!("Failed to write .trashinfo: {}", e));
                }
                break (info_p, dest_p);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                candidate = format!("{}.{}", orig_name, suffix);
                suffix = suffix.saturating_add(1);
            }
            Err(e) => return Err(format!("Failed to create .trashinfo: {}", e)),
        }
    };

    if let Err(rename_err) = fs::rename(source, &dest_path) {
        // Clean up orphan .trashinfo if rename fails (e.g. cross-device EXDEV)
        let _ = fs::remove_file(&info_path);
        return Err(format!(
            "Failed to move {} to FreeDesktop Trash: {}",
            source.display(),
            rename_err
        ));
    }

    Ok(dest_path)
}

/// Restores a previously trashed item from `trash_root` back to its recorded `Path=`,
/// removing its `.trashinfo` file on success. Refuses traversal, relative targets, or overwrites.
pub fn restore_from_freedesktop_trash_in(
    trashed_name: &str,
    trash_root: &Path,
) -> Result<PathBuf, String> {
    if trashed_name.is_empty()
        || trashed_name == "."
        || trashed_name == ".."
        || trashed_name.contains('/')
        || trashed_name.contains('\\')
        || trashed_name.contains("..")
        || trashed_name.contains('\0')
    {
        return Err("Invalid trashed item name".to_string());
    }
    let files_path = trash_root.join("files").join(trashed_name);
    let info_path = trash_root
        .join("info")
        .join(format!("{}.trashinfo", trashed_name));
    if files_path.symlink_metadata().is_err() || !info_path.exists() {
        return Err(format!("Trash entry '{}' not found", trashed_name));
    }
    let info_raw =
        fs::read_to_string(&info_path).map_err(|e| format!("Failed to read .trashinfo: {}", e))?;
    let encoded = info_raw
        .lines()
        .find_map(|l| l.strip_prefix("Path="))
        .ok_or_else(|| "Malformed .trashinfo: missing Path=".to_string())?;
    let decoded = decode_trashinfo_path(encoded)?;
    if decoded.contains('\0') {
        return Err("Invalid .trashinfo Path: contains NUL byte".to_string());
    }
    let original = PathBuf::from(&decoded);
    if !original.is_absolute()
        || original
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(format!(
            "Refusing unsafe .trashinfo restore path '{}': must be absolute with no '..'",
            decoded
        ));
    }
    if original.symlink_metadata().is_ok() {
        return Err(format!(
            "Refusing to overwrite existing path at {}",
            original.display()
        ));
    }
    if let Some(parent) = original.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::rename(&files_path, &original)
        .map_err(|e| format!("Failed to restore from Trash: {}", e))?;
    let _ = fs::remove_file(&info_path);
    Ok(original)
}

/// Moves `source` to the active user's FreeDesktop.org Trash on Linux.
#[cfg(target_os = "linux")]
pub fn move_to_freedesktop_trash(source: &Path) -> Result<PathBuf, String> {
    let trash_root = resolve_freedesktop_trash_dir()?;
    move_to_freedesktop_trash_in(source, &trash_root)
}

/// Scans Linux package caches, journald logs (advisory), Flatpak/Snap caches, and safe `~/.cache` targets.
/// Always read-only dry-run; system-owned caches include an advisory CLI command rather than attempting root writes.
pub fn scan_linux_cleaners(home_dir: &Path, root_dir: &Path) -> Vec<PlatformCleanerTarget> {
    let mut results = Vec::new();

    let system_advisories: &[(&str, &str, &str, &str, &str, &str)] = &[
        (
            "linux_journald_logs",
            "journald",
            "systemd-journald Logs",
            "var/log/journal",
            "sudo journalctl --vacuum-size=200M",
            "Read-only advisor: use journalctl vacuum to cap persistent journal size safely.",
        ),
        (
            "linux_apt_cache",
            "package_cache",
            "APT Package Archive Cache",
            "var/cache/apt/archives",
            "sudo apt-get clean",
            "Downloaded .deb package archives; safe to clear via apt-get clean.",
        ),
        (
            "linux_pacman_cache",
            "package_cache",
            "Pacman Package Cache",
            "var/cache/pacman/pkg",
            "sudo paccache -rk2",
            "Cached Arch/Manjaro packages; paccache keeps the latest 2 versions for rollback.",
        ),
        (
            "linux_dnf_cache",
            "package_cache",
            "DNF Package Cache",
            "var/cache/dnf",
            "sudo dnf clean all",
            "Cached Fedora/RHEL metadata and RPM packages.",
        ),
    ];

    for (id, category, label, rel, cmd, notes) in system_advisories {
        let full = root_dir.join(rel);
        if !full.exists() {
            continue;
        }
        let (size_bytes, file_count) = dir_size_no_follow(&full, 8);
        if size_bytes == 0 && file_count == 0 {
            continue;
        }
        results.push(PlatformCleanerTarget {
            id: (*id).to_string(),
            platform: PlatformKind::Linux,
            category: (*category).to_string(),
            label: (*label).to_string(),
            path: full.to_string_lossy().to_string(),
            size_bytes,
            file_count,
            risk: "advisory".to_string(),
            reversible_trash: false,
            advisory_command: Some((*cmd).to_string()),
            notes: (*notes).to_string(),
        });
    }

    type UserCacheSpec<'a> = (&'a str, &'a str, &'a str, &'a str, Option<&'a str>, &'a str);
    // User-level safe caches (FreeDesktop Trash reversible)
    let user_caches: &[UserCacheSpec<'_>] = &[
        (
            "linux_thumbnails_cache",
            "user_cache",
            "FreeDesktop Thumbnails Cache",
            ".cache/thumbnails",
            None,
            "Cached image/video thumbnails regenerated automatically by file managers.",
        ),
        (
            "linux_flatpak_user_cache",
            "flatpak",
            "Flatpak User App Caches",
            ".var/app",
            Some("flatpak uninstall --unused"),
            "Per-app Flatpak caches; run `flatpak uninstall --unused` to prune orphaned runtimes.",
        ),
        (
            "linux_snap_user_cache",
            "snap",
            "Snap User Cache",
            "snap",
            Some("snap list --all"),
            "Snap user data/caches; check disabled revisions via `snap list --all`.",
        ),
    ];

    for (id, category, label, rel, cmd, notes) in user_caches {
        let full = home_dir.join(rel);
        if !full.exists() {
            continue;
        }
        if *id == "linux_flatpak_user_cache" {
            // Never emit `~/.var/app` as a trashable `safe` target (it contains app config/data).
            // Emit individual `.var/app/<app>/cache` directories instead (SYS-06).
            let cache_entries = collect_flatpak_cache_dirs(&full);
            for (idx, (app_id, cache_dir, sz, fc)) in cache_entries.into_iter().enumerate() {
                if sz == 0 && fc == 0 {
                    continue;
                }
                let item_id = if idx == 0 {
                    (*id).to_string()
                } else {
                    format!("{}:{}", id, app_id)
                };
                results.push(PlatformCleanerTarget {
                    id: item_id,
                    platform: PlatformKind::Linux,
                    category: (*category).to_string(),
                    label: format!("Flatpak Cache ({})", app_id),
                    path: cache_dir.to_string_lossy().to_string(),
                    size_bytes: sz,
                    file_count: fc,
                    risk: "safe".to_string(),
                    reversible_trash: true,
                    advisory_command: cmd.map(str::to_string),
                    notes: (*notes).to_string(),
                });
            }
            continue;
        }
        let (size_bytes, file_count) = dir_size_no_follow(&full, 8);
        if size_bytes == 0 && file_count == 0 {
            continue;
        }
        results.push(PlatformCleanerTarget {
            id: (*id).to_string(),
            platform: PlatformKind::Linux,
            category: (*category).to_string(),
            label: (*label).to_string(),
            path: full.to_string_lossy().to_string(),
            size_bytes,
            file_count,
            risk: if *id == "linux_snap_user_cache" {
                "review".to_string()
            } else {
                "safe".to_string()
            },
            reversible_trash: *id != "linux_snap_user_cache",
            advisory_command: cmd.map(str::to_string),
            notes: (*notes).to_string(),
        });
    }

    results.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    results
}

fn collect_flatpak_cache_dirs(var_app: &Path) -> Vec<(String, PathBuf, u64, u64)> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(var_app) else {
        return out;
    };
    for entry in entries.flatten() {
        let app_dir = entry.path();
        if fs::symlink_metadata(&app_dir)
            .map(|m| m.file_type().is_symlink() || !m.is_dir())
            .unwrap_or(true)
        {
            continue;
        }
        let cache_dir = app_dir.join("cache");
        if fs::symlink_metadata(&cache_dir)
            .map(|m| m.is_dir() && !m.file_type().is_symlink())
            .unwrap_or(false)
        {
            let (b, f) = dir_size_no_follow(&cache_dir, 8);
            let app_id = entry.file_name().to_string_lossy().to_string();
            out.push((app_id, cache_dir, b, f));
        }
    }
    out.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "atlas_linux_test_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn trashinfo_percent_encoding_roundtrip() {
        let orig = "/home/user/My Documents/photo #1 (2026).png";
        let enc = encode_trashinfo_path(orig);
        assert!(enc.contains("%20"));
        assert!(enc.contains("%23"));
        assert_eq!(decode_trashinfo_path(&enc).unwrap(), orig);
    }

    #[test]
    fn freedesktop_trash_move_and_restore_roundtrip() {
        let root = make_temp("trash");
        let trash_dir = root.join("Trash");
        let work_file = root.join("hello world.txt");
        fs::write(&work_file, b"atlas-undo-test").unwrap();

        let trashed = move_to_freedesktop_trash_in(&work_file, &trash_dir).unwrap();
        assert!(!work_file.exists());
        assert!(trashed.exists());
        let info = trash_dir.join("info/hello world.txt.trashinfo");
        assert!(info.exists());
        let info_txt = fs::read_to_string(&info).unwrap();
        assert!(info_txt.starts_with("[Trash Info]\nPath="));
        assert!(info_txt.contains("DeletionDate="));

        let restored = restore_from_freedesktop_trash_in("hello world.txt", &trash_dir).unwrap();
        assert!(restored.exists());
        assert_eq!(fs::read(&restored).unwrap(), b"atlas-undo-test");
        assert!(!info.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_linux_cleaners_detects_journald_apt_and_flatpak_caches() {
        let sandbox = make_temp("cleaners");
        let fake_root = sandbox.join("root");
        let fake_home = sandbox.join("home");
        fs::create_dir_all(fake_root.join("var/log/journal/abc")).unwrap();
        fs::create_dir_all(fake_root.join("var/cache/apt/archives")).unwrap();
        fs::create_dir_all(fake_home.join(".var/app/org.test.App/cache")).unwrap();
        fs::create_dir_all(fake_home.join(".var/app/org.test.App/config")).unwrap();

        fs::write(
            fake_root.join("var/log/journal/abc/sys.journal"),
            vec![0u8; 4096],
        )
        .unwrap();
        fs::write(
            fake_root.join("var/cache/apt/archives/foo.deb"),
            vec![1u8; 2048],
        )
        .unwrap();
        fs::write(
            fake_home.join(".var/app/org.test.App/cache/c.bin"),
            vec![2u8; 1024],
        )
        .unwrap();
        // Config must NOT be counted in Flatpak cache size
        fs::write(
            fake_home.join(".var/app/org.test.App/config/user.ini"),
            vec![3u8; 9999],
        )
        .unwrap();

        let targets = scan_linux_cleaners(&fake_home, &fake_root);
        let ids: Vec<&str> = targets.iter().map(|t| t.id.as_str()).collect();
        assert!(ids.contains(&"linux_journald_logs"));
        assert!(ids.contains(&"linux_apt_cache"));
        assert!(ids.contains(&"linux_flatpak_user_cache"));

        let flatpak = targets
            .iter()
            .find(|t| t.id == "linux_flatpak_user_cache")
            .unwrap();
        assert_eq!(flatpak.size_bytes, 1024);

        let _ = fs::remove_dir_all(&sandbox);
    }
}

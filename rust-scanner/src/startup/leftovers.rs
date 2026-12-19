use super::uninstaller::parse_uninstall_command;
use super::{
    LeftoverFileEntry, LeftoverRegistryKey, LeftoverScanResult, UninstallHive, GENERIC_STOPWORDS,
    MAX_LEFTOVER_DIR_WALK,
};
use crate::platform::registry::{RegKey, KEY_READ};
use crate::safety::{check_deletable_with_context, SafetyContext};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
// ============================================================================
// Leftover scanner (Temp-dir testable + check_deletable)
// ============================================================================

fn normalize_identifier(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn extract_significant_tokens(s: &str) -> Vec<String> {
    let stopwords: HashSet<&str> = GENERIC_STOPWORDS.iter().copied().collect();
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .map(|tok| tok.to_ascii_lowercase())
        .filter(|tok| {
            tok.len() >= 4
                && !stopwords.contains(tok.as_str())
                && !tok.chars().all(|c| c.is_ascii_digit())
        })
        .collect()
}

fn count_alpha_words(s: &str) -> usize {
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|tok| tok.len() >= 2 && tok.chars().any(|c| c.is_ascii_alphabetic()))
        .count()
}

fn dir_name_matches_app(dir_name: &str, app_name: &str) -> bool {
    let dir_norm = normalize_identifier(dir_name);
    let app_norm = normalize_identifier(app_name);
    if dir_norm.len() < 4 || app_norm.len() < 4 {
        return false;
    }
    let stopwords: HashSet<&str> = GENERIC_STOPWORDS.iter().copied().collect();
    if stopwords.contains(dir_norm.as_str()) {
        return false;
    }
    if dir_norm == app_norm {
        return true;
    }
    // Only allow forward containment (full app name >= 6 chars contained inside dir_name, e.g.
    // "AcmeWidget" matching "AcmeWidget-Cache"). NEVER allow reverse containment
    // (`app_norm.contains(&dir_norm)`), which falsely matches multi-app vendor folders like
    // `%APPDATA%\Mozilla` when uninstalling "Mozilla Thunderbird" (SYS-02).
    if app_norm.len() >= 6 && dir_norm.contains(&app_norm) {
        return true;
    }
    // Check significant multi-token match
    let app_tokens = extract_significant_tokens(app_name);
    let dir_tokens = extract_significant_tokens(dir_name);
    if app_tokens.is_empty() || dir_tokens.is_empty() {
        return false;
    }
    // Single-token fallback is ONLY allowed when the original app name itself was a single
    // non-numeric word (prevents "Microsoft Visual Studio 2022" -> ["visual"] from matching
    // unrelated apps — SYS-02).
    if app_tokens.len() == 1 {
        if count_alpha_words(app_name) > 1 {
            return false;
        }
        let tok = &app_tokens[0];
        return tok.len() >= 5 && dir_tokens.iter().any(|dt| dt == tok);
    }
    // Multi-token app name: require at least 2 matching significant tokens
    let matches = app_tokens
        .iter()
        .filter(|at| dir_tokens.iter().any(|dt| dt == *at))
        .count();
    matches >= 2
}

fn is_non_reparse_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.is_dir() && (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0)
        .unwrap_or(false)
}

fn dir_name_matches_publisher(dir_name: &str, publisher: &str) -> bool {
    let dir_norm = normalize_identifier(dir_name);
    let pub_norm = normalize_identifier(publisher);
    if dir_norm.len() < 4 || pub_norm.len() < 4 {
        return false;
    }
    if dir_norm == pub_norm {
        return true;
    }
    let pub_tokens = extract_significant_tokens(publisher);
    let dir_tokens = extract_significant_tokens(dir_name);
    pub_tokens
        .first()
        .is_some_and(|pt| pt.len() >= 4 && dir_tokens.iter().any(|dt| dt == pt))
}

fn measure_path_size_and_count(path: &Path) -> (u64, usize) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (0, 0);
    };
    if crate::platform::is_reparse_or_symlink(&meta) {
        return (0, 0);
    }
    if meta.is_file() {
        return (meta.len(), 1);
    }
    if !meta.is_dir() {
        return (0, 0);
    }
    let mut total_bytes = 0u64;
    let mut count = 0usize;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            count += 1;
            if count >= MAX_LEFTOVER_DIR_WALK {
                return (total_bytes, count);
            }
            let p = entry.path();
            if let Ok(m) = fs::symlink_metadata(&p) {
                if crate::platform::is_reparse_or_symlink(&m) {
                    continue;
                }
                if m.is_file() {
                    total_bytes = total_bytes.saturating_add(m.len());
                } else if m.is_dir() {
                    stack.push(p);
                }
            }
        }
    }
    (total_bytes, count)
}

/// Scans the given root directories (e.g. `%APPDATA%`, `%LOCALAPPDATA%`, `%ProgramData%` in prod,
/// or temporary directories in tests) for leftover folders/files matching `app_name` (and
/// `<Publisher>/<AppName>` two-level folders). Every candidate is validated through
/// `safety::check_deletable_with_context`.
pub fn scan_leftover_dirs_in_roots(
    app_name: &str,
    publisher: Option<&str>,
    roots: &[(&str, PathBuf)],
    safety_ctx: &SafetyContext,
) -> Vec<LeftoverFileEntry> {
    let mut found: Vec<LeftoverFileEntry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (root_label, root_path) in roots {
        let Ok(rd) = fs::read_dir(root_path) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(entry_meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if (entry_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();

            let mut candidates: Vec<PathBuf> = Vec::new();
            let matches_pub = publisher
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some_and(|pub_str| dir_name_matches_publisher(&name, pub_str));

            // Never flag a publisher parent folder directly — only descend into it to check
            // child folders matching the uninstalled app (SYS-02).
            if matches_pub && entry_meta.is_dir() {
                if let Ok(sub_rd) = fs::read_dir(&p) {
                    for sub_entry in sub_rd.flatten() {
                        let sub_path = sub_entry.path();
                        let Ok(sub_meta) = fs::symlink_metadata(&sub_path) else {
                            continue;
                        };
                        if (sub_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                            continue;
                        }
                        let sub_name = sub_entry.file_name().to_string_lossy().to_string();
                        if dir_name_matches_app(&sub_name, app_name) {
                            candidates.push(sub_path);
                        }
                    }
                }
            } else if dir_name_matches_app(&name, app_name) {
                candidates.push(p.clone());
            }

            for cand in candidates {
                let key = cand.to_string_lossy().to_lowercase();
                if !seen.insert(key) {
                    continue;
                }
                let is_dir = is_non_reparse_dir(&cand);
                let (size_bytes, file_count) = measure_path_size_and_count(&cand);
                let (deletable, block_reason) =
                    match check_deletable_with_context(&cand, safety_ctx) {
                        Ok(_) => (true, None),
                        Err(reason) => (false, Some(reason.message)),
                    };
                found.push(LeftoverFileEntry {
                    path: cand.to_string_lossy().to_string(),
                    root_label: (*root_label).to_string(),
                    is_dir,
                    size_bytes,
                    file_count,
                    deletable,
                    block_reason,
                    risk: "moderate".to_string(),
                });
            }
        }
    }

    found.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    found
}

fn default_leftover_roots() -> Vec<(&'static str, PathBuf)> {
    let mut roots = Vec::new();
    if let Ok(v) = env::var("APPDATA") {
        if !v.trim().is_empty() {
            roots.push(("%APPDATA%", PathBuf::from(v)));
        }
    }
    if let Ok(v) = env::var("LOCALAPPDATA") {
        if !v.trim().is_empty() {
            roots.push(("%LOCALAPPDATA%", PathBuf::from(v)));
        }
    }
    if let Ok(v) = env::var("ProgramData") {
        if !v.trim().is_empty() {
            roots.push(("%ProgramData%", PathBuf::from(v)));
        }
    }
    roots
}

/// Scans Windows Uninstall registry roots for keys matching `app_name` (or orphaned keys whose
/// `InstallLocation` and uninstaller binary no longer exist on disk). Read-only.
pub fn scan_orphaned_uninstall_keys(app_name_filter: Option<&str>) -> Vec<LeftoverRegistryKey> {
    let mut out = Vec::new();
    let filter_norm = app_name_filter.map(str::trim).filter(|s| !s.is_empty());

    for hive in [
        UninstallHive::Hklm,
        UninstallHive::Hklm32,
        UninstallHive::Hkcu,
    ] {
        let root = RegKey::predef(hive.hkey());
        let Ok(key) = root.open_subkey_with_flags(hive.uninstall_subkey(), KEY_READ) else {
            continue;
        };
        for sub_name in key.enum_keys().flatten() {
            let Ok(app_key) = key.open_subkey_with_flags(&sub_name, KEY_READ) else {
                continue;
            };
            let display_name: String = app_key.get_value("DisplayName").unwrap_or_default();
            let display_trimmed = display_name.trim().to_string();
            let effective_name = if display_trimmed.is_empty() {
                sub_name.clone()
            } else {
                display_trimmed.clone()
            };

            let publisher: Option<String> = app_key
                .get_value::<String>("Publisher")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let install_location: Option<String> = app_key
                .get_value::<String>("InstallLocation")
                .ok()
                .map(|s| s.trim().trim_matches('"').to_string())
                .filter(|s| !s.is_empty());
            let uninstall_string: Option<String> = app_key
                .get_value::<String>("UninstallString")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            let install_missing = install_location
                .as_deref()
                .is_some_and(|loc| !Path::new(loc).exists());
            let uninstaller_missing = uninstall_string
                .as_deref()
                .and_then(|u| parse_uninstall_command(u).ok())
                .is_some_and(|(exe, _, _)| {
                    let p = Path::new(&exe);
                    p.is_absolute() && !p.exists()
                });

            if let Some(target_app) = filter_norm {
                let matched = dir_name_matches_app(&effective_name, target_app)
                    || dir_name_matches_app(&sub_name, target_app);
                if !matched {
                    continue;
                }
                let reason = if install_missing && uninstaller_missing {
                    "Orphaned: InstallLocation and uninstaller binary no longer exist".to_string()
                } else if install_missing {
                    "InstallLocation folder no longer exists on disk".to_string()
                } else if uninstaller_missing {
                    "Uninstaller binary no longer exists on disk".to_string()
                } else {
                    "Matching Uninstall registry key (verify app is uninstalled before removing)"
                        .to_string()
                };
                out.push(LeftoverRegistryKey {
                    hive: hive.as_str().to_string(),
                    subkey: sub_name.clone(),
                    full_path: hive.full_key_path(&sub_name),
                    display_name: effective_name,
                    publisher,
                    install_location,
                    uninstall_string,
                    reason,
                });
            } else if install_missing && uninstaller_missing {
                out.push(LeftoverRegistryKey {
                    hive: hive.as_str().to_string(),
                    subkey: sub_name.clone(),
                    full_path: hive.full_key_path(&sub_name),
                    display_name: effective_name,
                    publisher,
                    install_location,
                    uninstall_string,
                    reason: "Orphaned: InstallLocation and uninstaller binary no longer exist"
                        .to_string(),
                });
            }
        }
    }

    out.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });
    out
}

pub fn scan_app_leftovers(
    data_dir: &Path,
    app_name: &str,
    publisher: Option<&str>,
) -> LeftoverScanResult {
    let trimmed = app_name.trim();
    let roots = default_leftover_roots();
    let safety_ctx = SafetyContext {
        data_dir: Some(data_dir.to_path_buf()),
        settings_dir: Some(data_dir.to_path_buf()),
        ..Default::default()
    };

    let files = if trimmed.is_empty() {
        Vec::new()
    } else {
        scan_leftover_dirs_in_roots(trimmed, publisher, &roots, &safety_ctx)
    };
    let registry_keys = scan_orphaned_uninstall_keys(if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    });
    let total_deletable_bytes = files
        .iter()
        .filter(|f| f.deletable)
        .map(|f| f.size_bytes)
        .sum();

    LeftoverScanResult {
        app_name: trimmed.to_string(),
        publisher: publisher.map(|s| s.to_string()),
        files,
        registry_keys,
        total_deletable_bytes,
    }
}

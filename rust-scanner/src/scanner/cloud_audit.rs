//! Cloud-sync footprint auditor (`#107`).
//! Never opens file contents (`0` file opens on `RECALL_ON_*` / `OFFLINE` placeholders).

use super::fs_meta::{
    should_skip_cloud_placeholder, win32_long_path, FILE_ATTRIBUTE_REPARSE_POINT,
};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MAX_WALK_FILES: usize = 50_000;
const MAX_CANDIDATES_PER_PROVIDER: usize = 100;
const MIN_DEHYDRATE_BYTES: u64 = 10 * 1024 * 1024;
const FILE_ATTRIBUTE_PINNED: u32 = 0x0008_0000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudCandidate {
    pub path: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudProviderFootprint {
    pub name: String,
    pub root: String,
    pub pinned_local_bytes: u64,
    pub hydrated_cache_bytes: u64,
    pub online_only_logical_bytes: u64,
    pub file_count: usize,
    pub dehydratable_candidates: Vec<CloudCandidate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudFootprintReport {
    pub providers: Vec<CloudProviderFootprint>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudDehydrateResult {
    pub dry_run: bool,
    pub command_preview: String,
    pub affected_count: usize,
    pub estimated_reclaim_bytes: u64,
}

/// Discovers local cloud-sync roots from environment variables.
pub fn discover_cloud_roots() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let push_if_dir = |out: &mut Vec<(String, PathBuf)>, name: &str, p: PathBuf| {
        if p.is_dir() && !out.iter().any(|(_, existing)| existing == &p) {
            out.push((name.to_string(), p));
        }
    };
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Ok(v) = env::var(var) {
            if !v.trim().is_empty() {
                push_if_dir(&mut out, "OneDrive", PathBuf::from(v));
            }
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        let base = PathBuf::from(profile);
        push_if_dir(&mut out, "OneDrive", base.join("OneDrive"));
        push_if_dir(&mut out, "Google Drive", base.join("Google Drive"));
        push_if_dir(&mut out, "Dropbox", base.join("Dropbox"));
        push_if_dir(&mut out, "iCloud", base.join("iCloudDrive"));
    }
    out
}

/// Scans a single provider root using metadata only (zero `File::open` calls).
pub fn audit_cloud_root(name: &str, root: &Path) -> CloudProviderFootprint {
    let mut pinned_local_bytes = 0u64;
    let mut hydrated_cache_bytes = 0u64;
    let mut online_only_logical_bytes = 0u64;
    let mut file_count = 0usize;
    let mut candidates = Vec::new();

    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(win32_long_path(&dir)) else {
            continue;
        };
        for entry in rd.flatten() {
            if file_count >= MAX_WALK_FILES {
                break;
            }
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(win32_long_path(&p)) else {
                continue;
            };
            let attrs = meta.file_attributes();
            if meta.is_dir() {
                if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
                    stack.push(p);
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            file_count += 1;
            let sz = meta.len();
            if should_skip_cloud_placeholder(attrs) {
                online_only_logical_bytes = online_only_logical_bytes.saturating_add(sz);
            } else if (attrs & FILE_ATTRIBUTE_PINNED) != 0 {
                pinned_local_bytes = pinned_local_bytes.saturating_add(sz);
                if sz >= MIN_DEHYDRATE_BYTES {
                    candidates.push(CloudCandidate {
                        path: p.to_string_lossy().to_string(),
                        size_bytes: sz,
                    });
                }
            } else {
                hydrated_cache_bytes = hydrated_cache_bytes.saturating_add(sz);
                if sz >= MIN_DEHYDRATE_BYTES {
                    candidates.push(CloudCandidate {
                        path: p.to_string_lossy().to_string(),
                        size_bytes: sz,
                    });
                }
            }
        }
    }

    candidates.sort_by_key(|c| std::cmp::Reverse(c.size_bytes));
    candidates.truncate(MAX_CANDIDATES_PER_PROVIDER);

    CloudProviderFootprint {
        name: name.to_string(),
        root: root.to_string_lossy().to_string(),
        pinned_local_bytes,
        hydrated_cache_bytes,
        online_only_logical_bytes,
        file_count,
        dehydratable_candidates: candidates,
    }
}

pub fn scan_cloud_footprint() -> CloudFootprintReport {
    let providers = discover_cloud_roots()
        .into_iter()
        .map(|(name, root)| audit_cloud_root(&name, &root))
        .collect();
    CloudFootprintReport { providers }
}

fn has_parent_dir(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

fn is_under_root(path: &Path, root: &Path) -> bool {
    if has_parent_dir(path) || has_parent_dir(root) {
        return false;
    }
    let p = crate::safety::normalize_path_lower(&path.to_string_lossy());
    let r = crate::safety::normalize_path_lower(&root.to_string_lossy());
    let r = r.trim_end_matches('\\');
    !r.is_empty() && p.starts_with(r) && p.as_bytes().get(r.len()) == Some(&b'\\')
}

/// Validates and previews (or runs when `dry_run=false && confirmed=true`) OneDrive dehydration.
pub fn dehydrate_onedrive_paths(
    paths: &[String],
    dry_run: bool,
    confirmed: bool,
    allowed_roots: &[PathBuf],
) -> Result<CloudDehydrateResult, String> {
    if !dry_run && !confirmed {
        return Err("Dehydration requires explicit confirmation (confirmed=true).".into());
    }
    if allowed_roots.is_empty() {
        return Err("No OneDrive root configured on this machine.".into());
    }
    let canon_roots: Vec<PathBuf> = allowed_roots
        .iter()
        .filter_map(|r| fs::canonicalize(win32_long_path(r)).ok())
        .collect();
    let mut valid_paths: Vec<PathBuf> = Vec::new();
    let mut est_bytes = 0u64;
    for raw in paths.iter().take(200) {
        let trimmed = raw.trim();
        let p = PathBuf::from(trimmed);
        if has_parent_dir(&p) || !allowed_roots.iter().any(|r| is_under_root(&p, r)) {
            return Err(format!("Path is outside OneDrive root: {}", raw));
        }
        let meta = fs::symlink_metadata(win32_long_path(&p))
            .map_err(|_| format!("File not found: {}", raw))?;
        if (meta.file_attributes() & super::fs_meta::FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!("Reparse points cannot be dehydrated: {}", raw));
        }
        if !meta.is_file() {
            return Err(format!("Only regular files can be dehydrated: {}", raw));
        }
        let parent = p
            .parent()
            .ok_or_else(|| format!("Invalid path parent: {}", raw))?;
        let canon_parent = fs::canonicalize(win32_long_path(parent))
            .map_err(|_| format!("Parent directory inaccessible: {}", raw))?;
        if !canon_roots.iter().any(|cr| {
            let cp = crate::safety::normalize_path_lower(&canon_parent.to_string_lossy());
            let cr_s = crate::safety::normalize_path_lower(&cr.to_string_lossy());
            let cr_t = cr_s.trim_end_matches('\\');
            !cr_t.is_empty()
                && (cp == cr_t
                    || (cp.starts_with(cr_t) && cp.as_bytes().get(cr_t.len()) == Some(&b'\\')))
        }) {
            return Err(format!("Canonical path escapes OneDrive root: {}", raw));
        }
        if !should_skip_cloud_placeholder(meta.file_attributes()) {
            est_bytes = est_bytes.saturating_add(meta.len());
            valid_paths.push(p);
        }
    }

    let preview = if valid_paths.is_empty() {
        "attrib.exe +U -P <no hydrated files>".to_string()
    } else {
        format!("attrib.exe +U -P \"{}\"", valid_paths[0].display())
    };

    if !dry_run && confirmed {
        let attrib = crate::platform::resolve_system32_exe("attrib.exe");
        for p in &valid_paths {
            let mut cmd = std::process::Command::new(&attrib);
            cmd.args(["+U", "-P"]).arg(p.as_os_str());
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            let status = cmd
                .status()
                .map_err(|e| format!("Failed to invoke attrib.exe: {}", e))?;
            if !status.success() {
                return Err(format!(
                    "attrib.exe failed for '{}' (exit {:?})",
                    p.display(),
                    status.code()
                ));
            }
        }
    }

    Ok(CloudDehydrateResult {
        dry_run,
        command_preview: preview,
        affected_count: valid_paths.len(),
        estimated_reclaim_bytes: est_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_audit_counts_metadata_and_rejects_outside_onedrive_root() {
        let dir = std::env::temp_dir().join(format!("atlas_cloud_audit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("local.bin");
        fs::write(&file, vec![0u8; 4096]).unwrap();

        let report = audit_cloud_root("OneDrive", &dir);
        assert_eq!(report.file_count, 1);
        assert_eq!(report.hydrated_cache_bytes, 4096);
        assert_eq!(report.online_only_logical_bytes, 0);

        // Must reject path outside OneDrive root.
        let outside = std::env::temp_dir().join("outside_onedrive.bin");
        assert!(dehydrate_onedrive_paths(
            &[outside.to_string_lossy().to_string()],
            true,
            false,
            std::slice::from_ref(&dir),
        )
        .is_err());

        // Must reject ParentDir (..) traversal escaping OneDrive root.
        let escaped = format!(r"{}\..\outside_onedrive.bin", dir.display());
        assert!(
            dehydrate_onedrive_paths(&[escaped], true, false, std::slice::from_ref(&dir),).is_err()
        );

        // Dry run succeeds for path inside root without requiring confirmation.
        let res = dehydrate_onedrive_paths(
            &[file.to_string_lossy().to_string()],
            true,
            false,
            std::slice::from_ref(&dir),
        )
        .unwrap();
        assert!(res.dry_run);
        assert_eq!(res.affected_count, 1);
        assert!(res.command_preview.starts_with("attrib.exe +U -P"));

        // Non-dry-run without confirmed=true is blocked.
        assert!(dehydrate_onedrive_paths(
            &[file.to_string_lossy().to_string()],
            false,
            false,
            std::slice::from_ref(&dir),
        )
        .is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}

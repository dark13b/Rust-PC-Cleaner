//! Specialized developer & AI environment cleaners:
//! - Issue #39: WSL2 (`ext4.vhdx`) & Docker Desktop (`docker_data.vhdx`) bloat detector + guided shrink advisor
//! - Issue #41: Game-engine caches (Unreal VaultCache/DDC, dormant Unity Library/Bee, Godot `.godot/imported`)
//! - Issue #46: Python/CUDA venv footprint & dormancy auditor + ComfyUI Desktop multi-install auditor

#[path = "phase4_dev.rs"]
pub mod phase4_dev;

use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, dir_stats_bounded, metadata_age_and_last_used,
    now_unix_secs, system_time_to_unix_secs, unix_secs_to_rfc3339, CleanerItem, CleanerOptions,
    CleanerScanReport,
};
use crate::project_guard::{check_path_guard, ProjectGuardConfig};
use std::env;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE,
};

const MAX_DEV_WALK_ENTRIES: usize = 50_000;
pub const DEFAULT_DORMANT_PROJECT_DAYS: u64 = 14;

// ============================================================================
// Issue #39: WSL2 & Docker Desktop VHDX Bloat Detector + Guided Shrink Advisor
// ============================================================================

/// Infers a human-readable distro or runtime label from a `.vhdx` path.
fn infer_vhdx_runtime_and_distro(path: &Path) -> (&'static str, String) {
    let lower = path.to_string_lossy().to_lowercase();
    if lower.contains("docker") {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "docker_data.vhdx".to_string());
        return ("docker_desktop", format!("Docker Desktop ({})", name));
    }

    // Standard WSL2 path: ...\Packages\<DistroPackageName>\LocalState\ext4.vhdx
    let components: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    for (idx, comp) in components.iter().enumerate() {
        if comp.eq_ignore_ascii_case("LocalState") && idx > 0 {
            let pkg = &components[idx - 1];
            let distro = pkg
                .split('_')
                .next()
                .unwrap_or(pkg)
                .trim_start_matches("CanonicalGroupLimited.");
            return ("wsl2", format!("WSL2: {}", distro));
        }
    }

    let parent_name = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "WSL2".to_string());
    ("wsl2", format!("WSL2: {}", parent_name))
}

/// Builds exact, copyable, read-only shrink commands with pre-flight warnings.
pub fn build_vhdx_shrink_guidance(path: &Path, runtime: &str, distro_label: &str) -> String {
    let path_str = path.to_string_lossy();
    if runtime == "docker_desktop" {
        format!(
            "PRE-FLIGHT: Quit Docker Desktop completely first, then run:\n\
             1) wsl --shutdown\n\
             2) Optimize-VHD -Path \"{p}\" -Mode Full   (requires Hyper-V cmdlet, Admin PowerShell)\n\
             -- OR via diskpart (no Hyper-V required): --\n\
             diskpart -> select vdisk file=\"{p}\" -> attach vdisk readonly -> compact vdisk -> detach vdisk",
            p = path_str
        )
    } else {
        let distro_arg = distro_label
            .strip_prefix("WSL2: ")
            .unwrap_or("<DistroName>");
        format!(
            "PRE-FLIGHT: Close all WSL terminals and running containers first, then run:\n\
             1) wsl --shutdown\n\
             2) wsl --manage {d} --set-sparse true\n\
             3) Optimize-VHD -Path \"{p}\" -Mode Full   (Admin PowerShell)\n\
             -- OR via diskpart: --\n\
             diskpart -> select vdisk file=\"{p}\" -> attach vdisk readonly -> compact vdisk -> detach vdisk",
            d = distro_arg,
            p = path_str
        )
    }
}

/// Default locations for WSL2 (`ext4.vhdx`) and Docker Desktop (`docker_data.vhdx`).
pub fn default_vhdx_search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(local) = env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        for rel in [r"Docker\wsl", r"wsl", r"Packages"] {
            let p = base.join(rel);
            if p.is_dir() {
                roots.push(p);
            }
        }
    }
    roots
}

/// Scans `roots` for WSL2 and Docker Desktop `.vhdx` files (read-only advisor; NEVER cleanable).
pub fn scan_wsl_docker_vhdx_with_roots(roots: &[PathBuf]) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let mut scanned_roots = Vec::new();
    let mut info_items = Vec::new();
    let mut next_id = 1usize;

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        scanned_roots.push(root.to_string_lossy().to_string());
        let mut stack: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
        let mut seen = 0usize;

        while let Some((dir, depth)) = stack.pop() {
            if depth > 4 || seen > MAX_DEV_WALK_ENTRIES {
                continue;
            }
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                seen += 1;
                if seen > MAX_DEV_WALK_ENTRIES {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                    continue;
                }
                if meta.is_dir() {
                    // In %LOCALAPPDATA%\Packages, only descend into LocalState to stay fast.
                    let fname = entry.file_name().to_string_lossy().to_lowercase();
                    let in_packages = dir
                        .file_name()
                        .map(|n| n.to_string_lossy().eq_ignore_ascii_case("packages"))
                        .unwrap_or(false);
                    if in_packages {
                        let ls = p.join("LocalState");
                        if ls.is_dir() {
                            stack.push((ls, depth + 2));
                        }
                    } else if fname != "windowsapps" {
                        stack.push((p, depth + 1));
                    }
                    continue;
                }

                let fname_lower = entry.file_name().to_string_lossy().to_lowercase();
                if fname_lower == "ext4.vhdx"
                    || fname_lower == "docker_data.vhdx"
                    || fname_lower.ends_with(".vhdx")
                {
                    let (runtime, label) = infer_vhdx_runtime_and_distro(&p);
                    let sz = meta.len();
                    let is_sparse = (meta.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE.0) != 0;
                    let (_mt, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
                    let bloat_hint = if !is_sparse && sz >= 1_073_741_824 {
                        "non-sparse VHDX >= 1 GB; likely has reclaimable slack space"
                    } else if !is_sparse {
                        "non-sparse VHDX; enabling sparse mode prevents future bloat"
                    } else {
                        "sparse VHDX; compact with Optimize-VHD or diskpart if still oversized"
                    };

                    info_items.push(CleanerItem {
                        id: format!("VHDX-{}", next_id),
                        cleaner: "wsl_vhdx".to_string(),
                        subcategory: runtime.to_string(),
                        label: label.clone(),
                        path: p.to_string_lossy().to_string(),
                        size_bytes: sz,
                        size_mb: bytes_to_mb(sz),
                        age_days,
                        last_used,
                        risk: "advanced".to_string(),
                        preselected: false,
                        action_kind: "info".to_string(),
                        command_preview: Some(build_vhdx_shrink_guidance(&p, runtime, &label)),
                        requires_admin: true,
                        info_only: true,
                        reason: format!(
                            "Allocated host size {:.2} MB ({}) — read-only shrink advisor",
                            bytes_to_mb(sz),
                            bloat_hint
                        ),
                        blocked_reason: Some(
                            "Virtual disk (.vhdx) is strictly blocked from deletion — use guided shrink commands"
                                .to_string(),
                        ),
                        model_name: None,
                        is_dir: false,
                    });
                    next_id += 1;
                }
            }
        }
    }

    info_items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));

    CleanerScanReport {
        cleaner: "wsl_vhdx".to_string(),
        min_age_days: 0,
        scanned_roots,
        total_cleanable_bytes: 0,
        total_cleanable_mb: 0.0,
        item_count: 0,
        info_items,
        items: Vec::new(),
        notes: vec![
            "WSL2 and Docker Desktop .vhdx virtual disks are NEVER deleted or modified directly by ATLAS."
                .to_string(),
            "Always run `wsl --shutdown` and quit Docker Desktop before compacting a .vhdx file."
                .to_string(),
        ],
    }
}

pub fn scan_wsl_docker_vhdx(opts: &CleanerOptions) -> CleanerScanReport {
    let roots = if opts.scan_roots.is_empty() {
        default_vhdx_search_roots()
    } else {
        opts.scan_roots.clone()
    };
    scan_wsl_docker_vhdx_with_roots(&roots)
}

// ============================================================================
// Issue #41: Game-Engine Cache Cleaner (Unreal VaultCache/DDC, Unity, Godot)
// ============================================================================

/// Scans global Unreal Engine caches (`DerivedDataCache`, `VaultCache`) and project roots
/// for dormant Unreal, Unity (`Library`/`Bee`), and Godot (`.godot/imported`) caches.
///
/// Unconditionally protects `.uproject`, `Content/`, `Assets/`, `ProjectSettings/`, `project.godot`,
/// and enforces >= `min_age_days` (default 14) inactivity + `project_guard` git cleanliness checks.
pub fn scan_game_engine_caches_with_roots(
    project_roots: &[PathBuf],
    global_unreal_dirs: &[PathBuf],
    min_age_days: u64,
) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let guard_cfg = ProjectGuardConfig {
        min_project_age_days: min_age_days,
    };
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    // 1. Global Unreal caches (VaultCache / Common DerivedDataCache)
    for gdir in global_unreal_dirs {
        if !gdir.is_dir() {
            continue;
        }
        scanned_roots.push(gdir.to_string_lossy().to_string());
        let (sz, newest_mt, fc) = dir_stats_bounded(gdir, MAX_DEV_WALK_ENTRIES);
        if sz == 0 && fc == 0 {
            continue;
        }
        let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
        if age_days.unwrap_or(0) < min_age_days {
            continue;
        }
        let subcat = if gdir
            .file_name()
            .map(|n| n.to_string_lossy().eq_ignore_ascii_case("vaultcache"))
            .unwrap_or(false)
        {
            "unreal_vault_cache"
        } else {
            "unreal_ddc_global"
        };
        items.push(CleanerItem {
            id: format!("GAME-UE-{}", next_id),
            cleaner: "game_engines".to_string(),
            subcategory: subcat.to_string(),
            label: format!(
                "Unreal {} ({} files)",
                gdir.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Cache".to_string()),
                fc
            ),
            path: gdir.to_string_lossy().to_string(),
            size_bytes: sz,
            size_mb: bytes_to_mb(sz),
            age_days,
            last_used: newest_mt.and_then(unix_secs_to_rfc3339),
            risk: "moderate".to_string(),
            preselected: false,
            action_kind: "recycle_dir".to_string(),
            command_preview: None,
            requires_admin: false,
            info_only: false,
            reason: "Global Unreal Engine regenerable cache (re-downloaded/rebuilt on demand)"
                .to_string(),
            blocked_reason: None,
            model_name: None,
            is_dir: true,
        });
        next_id += 1;
    }

    // 2. Per-project caches in `project_roots`
    for root in project_roots {
        if !root.is_dir() {
            continue;
        }
        scanned_roots.push(root.to_string_lossy().to_string());
        let mut stack: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
        let mut seen = 0usize;

        while let Some((dir, depth)) = stack.pop() {
            if depth > 5 || seen > MAX_DEV_WALK_ENTRIES {
                continue;
            }
            seen += 1;

            // Detect engine project markers in `dir`
            let mut has_uproject = false;
            if let Ok(rd) = fs::read_dir(&dir) {
                for e in rd.flatten() {
                    if e.path()
                        .extension()
                        .map(|x| x.eq_ignore_ascii_case("uproject"))
                        .unwrap_or(false)
                    {
                        has_uproject = true;
                        break;
                    }
                }
            }
            let is_unity = dir.join("Assets").is_dir() && dir.join("ProjectSettings").is_dir();
            let is_godot = dir.join("project.godot").is_file();

            if has_uproject || is_unity || is_godot {
                let candidates: Vec<(&str, &str, PathBuf)> = if has_uproject {
                    vec![
                        ("GAME-UE", "unreal_ddc", dir.join("DerivedDataCache")),
                        ("GAME-UE", "unreal_intermediate", dir.join("Intermediate")),
                    ]
                } else if is_unity {
                    vec![
                        ("GAME-UNI", "unity_library", dir.join("Library")),
                        ("GAME-UNI", "unity_bee", dir.join("Bee")),
                    ]
                } else {
                    vec![(
                        "GAME-GDT",
                        "godot_imported",
                        dir.join(".godot").join("imported"),
                    )]
                };

                let project_age = newest_source_age_days(&dir, now_secs);
                let proj_name = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "project".to_string());

                for (prefix, subcat, cache_dir) in candidates {
                    if !cache_dir.is_dir() {
                        continue;
                    }
                    let Ok(cmeta) = fs::symlink_metadata(&cache_dir) else {
                        continue;
                    };
                    if (cmeta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                        continue;
                    }
                    let (sz, newest_mt, fc) = dir_stats_bounded(&cache_dir, MAX_DEV_WALK_ENTRIES);
                    if sz == 0 && fc == 0 {
                        continue;
                    }
                    let effective_age = project_age
                        .or_else(|| newest_mt.map(|m| age_days_from_unix_secs(m, now_secs)))
                        .unwrap_or(0);
                    if effective_age < min_age_days {
                        continue;
                    }

                    // Enforce project & git cleanliness guard
                    let blocked = check_path_guard(&cache_dir, &guard_cfg)
                        .err()
                        .map(|r| r.message_en);

                    items.push(CleanerItem {
                        id: format!("{}-{}", prefix, next_id),
                        cleaner: "game_engines".to_string(),
                        subcategory: subcat.to_string(),
                        label: format!(
                            "{} / {}",
                            proj_name,
                            cache_dir
                                .strip_prefix(&dir)
                                .unwrap_or(&cache_dir)
                                .to_string_lossy()
                        ),
                        path: cache_dir.to_string_lossy().to_string(),
                        size_bytes: sz,
                        size_mb: bytes_to_mb(sz),
                        age_days: Some(effective_age),
                        last_used: newest_mt.and_then(unix_secs_to_rfc3339),
                        risk: "moderate".to_string(),
                        preselected: false,
                        action_kind: "recycle_dir".to_string(),
                        command_preview: None,
                        requires_admin: false,
                        info_only: false,
                        reason: format!(
                            "Dormant game-engine cache ({}d inactive; source assets protected)",
                            effective_age
                        ),
                        blocked_reason: blocked,
                        model_name: None,
                        is_dir: true,
                    });
                    next_id += 1;
                }
                // Don't recurse inside detected game project folders
                continue;
            }

            if let Ok(rd) = fs::read_dir(&dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if let Ok(meta) = fs::symlink_metadata(&p) {
                        if meta.is_dir()
                            && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0
                        {
                            let name = entry.file_name().to_string_lossy().to_lowercase();
                            if !matches!(
                                name.as_str(),
                                ".git" | "node_modules" | "target" | ".venv"
                            ) {
                                stack.push((p, depth + 1));
                            }
                        }
                    }
                }
            }
        }
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items
        .iter()
        .filter(|i| i.blocked_reason.is_none())
        .map(|i| i.size_bytes)
        .sum();

    CleanerScanReport {
        cleaner: "game_engines".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            "Source assets (.uproject, Content/, Assets/, ProjectSettings/, project.godot) are unconditionally protected."
                .to_string(),
        ],
    }
}

/// Computes the age in days of the newest non-cache source file in a project directory.
fn newest_source_age_days(project_dir: &Path, now_secs: u64) -> Option<u64> {
    let mut stack = vec![project_dir.to_path_buf()];
    let mut newest_mt: Option<u64> = None;
    let mut seen = 0usize;

    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen > 10_000 {
                break;
            }
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if meta.is_dir() {
                if !matches!(
                    name.as_str(),
                    ".git"
                        | "library"
                        | "bee"
                        | "temp"
                        | "obj"
                        | "deriveddatacache"
                        | "intermediate"
                        | ".godot"
                        | ".venv"
                        | "venv"
                        | "__pycache__"
                        | "node_modules"
                ) {
                    stack.push(p);
                }
            } else if let Some(mt) = meta.modified().ok().and_then(system_time_to_unix_secs) {
                newest_mt = Some(newest_mt.map_or(mt, |prev| prev.max(mt)));
            }
        }
    }

    newest_mt.map(|mt| age_days_from_unix_secs(mt, now_secs))
}

pub fn scan_game_engine_caches(opts: &CleanerOptions) -> CleanerScanReport {
    let min_age = opts.min_age_days.unwrap_or(DEFAULT_DORMANT_PROJECT_DAYS);
    let mut global_dirs = Vec::new();
    if let Ok(local) = env::var("LOCALAPPDATA") {
        let ddc = PathBuf::from(local)
            .join("UnrealEngine")
            .join("Common")
            .join("DerivedDataCache");
        if ddc.is_dir() {
            global_dirs.push(ddc);
        }
    }
    scan_game_engine_caches_with_roots(&opts.scan_roots, &global_dirs, min_age)
}

// ============================================================================
// Issue #46: Python/CUDA Venv & ComfyUI Desktop Multi-Install Bloat Auditor
// ============================================================================

const HEAVY_AI_PACKAGES: &[&str] = &[
    "torch",
    "nvidia",
    "triton",
    "cupy",
    "tensorflow",
    "xformers",
    "onnxruntime",
    "cuda",
];

fn find_site_packages(venv_dir: &Path) -> Option<PathBuf> {
    let win_sp = venv_dir.join("Lib").join("site-packages");
    if win_sp.is_dir() {
        return Some(win_sp);
    }
    let unix_lib = venv_dir.join("lib");
    if let Ok(rd) = fs::read_dir(&unix_lib) {
        for entry in rd.flatten() {
            let sp = entry.path().join("site-packages");
            if sp.is_dir() {
                return Some(sp);
            }
        }
    }
    None
}

fn measure_pytorch_cuda_bytes(site_packages: &Path) -> (u64, Vec<String>) {
    let mut bytes = 0u64;
    let mut detected = Vec::new();
    let Ok(rd) = fs::read_dir(site_packages) else {
        return (0, detected);
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if HEAVY_AI_PACKAGES
            .iter()
            .any(|pkg| name == *pkg || name.starts_with(&format!("{}_", pkg)))
        {
            let (sz, _, _) = if p.is_dir() {
                dir_stats_bounded(&p, MAX_DEV_WALK_ENTRIES)
            } else {
                (
                    fs::symlink_metadata(&p).map(|m| m.len()).unwrap_or(0),
                    None,
                    1,
                )
            };
            bytes = bytes.saturating_add(sz);
            if !detected.contains(&name) {
                detected.push(name);
            }
        }
    }
    (bytes, detected)
}

/// Audits Python/CUDA virtual environments in `project_roots` and superseded ComfyUI Desktop
/// installs in `comfyui_installs_roots`.
///
/// Unconditionally protects `ComfyUI-Shared\models`, `custom_nodes`, and user workflows.
pub fn scan_python_cuda_and_comfyui_with_roots(
    project_roots: &[PathBuf],
    comfyui_installs_roots: &[PathBuf],
    min_age_days: u64,
) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    // 1. Python / CUDA virtual environments
    for root in project_roots {
        if !root.is_dir() {
            continue;
        }
        scanned_roots.push(root.to_string_lossy().to_string());
        let mut stack: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
        let mut seen = 0usize;

        while let Some((dir, depth)) = stack.pop() {
            if depth > 5 || seen > MAX_DEV_WALK_ENTRIES {
                continue;
            }
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                seen += 1;
                if seen > MAX_DEV_WALK_ENTRIES {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
                {
                    continue;
                }
                let fname = entry.file_name().to_string_lossy().to_lowercase();
                // Never flag base Conda/Miniconda/Anaconda installations as disposable venvs (SYS-12)
                let is_base_conda = p.join("condabin").is_dir()
                    || p.join("Scripts").join("conda.exe").is_file()
                    || p.join("bin").join("conda").is_file();
                if !is_base_conda
                    && (matches!(fname.as_str(), ".venv" | "venv" | "env")
                        || p.join("pyvenv.cfg").is_file()
                        || p.join("conda-meta").is_dir())
                {
                    if let Some(sp) = find_site_packages(&p) {
                        let (total_sz, newest_mt, fc) = dir_stats_bounded(&p, MAX_DEV_WALK_ENTRIES);
                        if total_sz == 0 && fc == 0 {
                            continue;
                        }
                        let (ai_bytes, ai_pkgs) = measure_pytorch_cuda_bytes(&sp);
                        let parent_age = newest_source_age_days(&dir, now_secs)
                            .or_else(|| newest_mt.map(|m| age_days_from_unix_secs(m, now_secs)))
                            .unwrap_or(0);
                        if parent_age < min_age_days {
                            continue;
                        }
                        let proj_name = dir
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "python-project".to_string());
                        let cuda_note = if ai_bytes > 0 {
                            format!(
                                "PyTorch/CUDA footprint: {:.2} MB ({})",
                                bytes_to_mb(ai_bytes),
                                ai_pkgs.join(", ")
                            )
                        } else {
                            "Standard Python virtual environment".to_string()
                        };
                        items.push(CleanerItem {
                            id: format!("PY-VENV-{}", next_id),
                            cleaner: "python_venv".to_string(),
                            subcategory: if ai_bytes > 0 {
                                "python_cuda_venv".to_string()
                            } else {
                                "python_venv".to_string()
                            },
                            label: format!("{}/{}", proj_name, fname),
                            path: p.to_string_lossy().to_string(),
                            size_bytes: total_sz,
                            size_mb: bytes_to_mb(total_sz),
                            age_days: Some(parent_age),
                            last_used: newest_mt.and_then(unix_secs_to_rfc3339),
                            risk: "moderate".to_string(),
                            preselected: false,
                            action_kind: "recycle_dir".to_string(),
                            command_preview: None,
                            requires_admin: false,
                            info_only: false,
                            reason: format!(
                                "Dormant venv (parent project {}d inactive); {}",
                                parent_age, cuda_note
                            ),
                            blocked_reason: None,
                            model_name: None,
                            is_dir: true,
                        });
                        next_id += 1;
                    }
                    continue;
                }

                if !matches!(fname.as_str(), ".git" | "node_modules" | "target") {
                    stack.push((p, depth + 1));
                }
            }
        }
    }

    // 2. ComfyUI Desktop multi-install bloat (keep newest version; NEVER touch ComfyUI-Shared/models/workflows)
    for install_root in comfyui_installs_roots {
        if !install_root.is_dir() {
            continue;
        }
        scanned_roots.push(install_root.to_string_lossy().to_string());
        let Ok(rd) = fs::read_dir(install_root) else {
            continue;
        };
        let mut versions: Vec<(PathBuf, u64, u64, String)> = Vec::new();
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_lowercase();
            // Unconditionally protect shared models, custom_nodes, user outputs/inputs, and workflows (SYS-12)
            if lower.contains("shared")
                || matches!(
                    lower.as_str(),
                    "models"
                        | "custom_nodes"
                        | "user"
                        | "workflows"
                        | "output"
                        | "outputs"
                        | "input"
                        | "inputs"
                        | "temp"
                        | "logs"
                )
            {
                continue;
            }
            // Require the folder to actually look like a ComfyUI application install
            // (contains an `.exe` / `resources` dir or matches a versioned folder name)
            let looks_like_app_install = fs::read_dir(&p)
                .ok()
                .map(|sub| {
                    sub.flatten().any(|e| {
                        let sn = e.file_name().to_string_lossy().to_ascii_lowercase();
                        sn.ends_with(".exe") || sn == "resources" || sn == "comfyui"
                    })
                })
                .unwrap_or(false)
                || lower.starts_with("app-")
                || (lower.starts_with('v')
                    && lower.as_bytes().get(1).is_some_and(|b| b.is_ascii_digit()));
            if !looks_like_app_install {
                continue;
            }
            let (sz, newest_mt, _) = dir_stats_bounded(&p, MAX_DEV_WALK_ENTRIES);
            versions.push((p, newest_mt.unwrap_or(0), sz, name));
        }

        // Keep newest install unconditionally
        versions.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.3.cmp(&a.3)));
        for (p, mt, sz, name) in versions.into_iter().skip(1) {
            let age_days = age_days_from_unix_secs(mt, now_secs);
            items.push(CleanerItem {
                id: format!("COMFY-INST-{}", next_id),
                cleaner: "python_venv".to_string(),
                subcategory: "comfyui_old_install".to_string(),
                label: format!("Superseded ComfyUI install: {}", name),
                path: p.to_string_lossy().to_string(),
                size_bytes: sz,
                size_mb: bytes_to_mb(sz),
                age_days: Some(age_days),
                last_used: unix_secs_to_rfc3339(mt),
                risk: "advanced".to_string(),
                preselected: false,
                action_kind: "recycle_dir".to_string(),
                command_preview: None,
                requires_admin: false,
                info_only: false,
                reason: "Older ComfyUI Desktop install (newest install, ComfyUI-Shared\\models, custom_nodes, and workflows protected)"
                    .to_string(),
                blocked_reason: None,
                model_name: None,
                is_dir: true,
            });
            next_id += 1;
        }
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();

    CleanerScanReport {
        cleaner: "python_venv".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            "ComfyUI-Shared\\models, custom_nodes, and user workflows are unconditionally protected."
                .to_string(),
        ],
    }
}

pub fn scan_python_cuda_and_comfyui(opts: &CleanerOptions) -> CleanerScanReport {
    let min_age = opts.min_age_days.unwrap_or(DEFAULT_DORMANT_PROJECT_DAYS);
    let mut comfy_roots = Vec::new();
    if let Ok(local) = env::var("LOCALAPPDATA") {
        let p = PathBuf::from(local).join("ComfyUI-Installs");
        if p.is_dir() {
            comfy_roots.push(p);
        }
    }
    scan_python_cuda_and_comfyui_with_roots(&opts.scan_roots, &comfy_roots, min_age)
}

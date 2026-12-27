use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, decode_child_output, dir_stats_bounded,
    metadata_age_and_last_used, now_unix_secs, unix_secs_to_rfc3339, CleanerItem, CleanerOptions,
    CleanerScanReport,
};
use crate::mft;
use crate::platform::resolve_system32_exe;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, OpenOptions};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub const DEFAULT_WINDOWS_CLEANER_MIN_AGE_DAYS: u64 = 7;
pub const DISM_COMMAND_PREVIEW: &str = "DISM.exe /Online /Cleanup-Image /StartComponentCleanup";
const CREATE_NO_WINDOW: u32 = 0x08000000;
const MAX_WIN_WALK_ENTRIES: usize = 50_000;
const DISM_TIMEOUT: Duration = Duration::from_secs(1800);
const PNPUTIL_TIMEOUT: Duration = Duration::from_secs(30);

/// Targets that ATLAS explicitly refuses to clean (documented in "Honest limits").
pub const EXPLICITLY_NOT_CLEANED: &[&str] = &[
    "Windows Registry (registry cleaners are unsafe and yield no measurable benefit)",
    "Windows Prefetch (C:\\Windows\\Prefetch improves app launch speed)",
    "Browser passwords, cookies, and active login sessions",
    "RAM boosters / memory flushers (Windows manages standby RAM automatically)",
];

/// Configurable paths for deterministic temp-dir testing (never touches real OS paths in tests).
#[derive(Clone, Debug, Default)]
pub struct WindowsCleanerRoots {
    pub wu_download_cache: Option<PathBuf>,
    pub delivery_optimization_caches: Vec<PathBuf>,
    pub crash_dump_dirs: Vec<(PathBuf, bool)>, // (path, requires_admin)
    pub wer_dirs: Vec<(PathBuf, bool)>,        // (path, requires_admin)
    pub user_temp_dirs: Vec<PathBuf>,          // user %TEMP% / %TMP% / %LOCALAPPDATA%\Temp (A08)
    pub hiberfil_path: Option<PathBuf>,
    pub pagefile_path: Option<PathBuf>,
    pub include_dism: bool,
}

fn is_safe_user_temp_root(dir: &Path) -> Option<PathBuf> {
    if !dir.is_absolute() {
        return None;
    }
    let meta = fs::symlink_metadata(dir).ok()?;
    if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        return None;
    }
    let canon = fs::canonicalize(dir).ok()?;
    let canon_meta = fs::symlink_metadata(&canon).ok()?;
    if !canon_meta.is_dir() || (canon_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
    {
        return None;
    }
    // Reject drive roots, Windows/Program Files/ProgramData, user profile root, and broad
    // Known Folders (Desktop/Documents/Downloads/Pictures/Videos/Music/OneDrive/AppData root).
    let canon_str = canon.to_string_lossy();
    let stripped = canon_str.strip_prefix(r"\\?\").unwrap_or(&canon_str);
    if crate::safety::check_path_syntactic(stripped).is_some() {
        return None;
    }
    Some(canon)
}

impl WindowsCleanerRoots {
    pub fn from_env() -> Self {
        let sys_root = env::var("SystemRoot")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let sys_drive = env::var("SystemDrive")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "C:".to_string());
        let sys_drive_root = PathBuf::from(format!("{}\\", sys_drive.trim_end_matches('\\')));
        let program_data = env::var("ProgramData")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        let local_app_data = env::var("LOCALAPPDATA")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from);

        let wu_download_cache = Some(sys_root.join("SoftwareDistribution").join("Download"));

        let delivery_optimization_caches = vec![
            sys_root
                .join("ServiceProfiles")
                .join("NetworkService")
                .join("AppData")
                .join("Local")
                .join("Microsoft")
                .join("Windows")
                .join("DeliveryOptimization")
                .join("Cache"),
            program_data
                .join("Microsoft")
                .join("Windows")
                .join("DeliveryOptimization")
                .join("Cache"),
        ];

        let mut crash_dump_dirs = Vec::new();
        if let Some(ref local) = local_app_data {
            crash_dump_dirs.push((local.join("CrashDumps"), false));
        }
        crash_dump_dirs.push((sys_root.join("Minidump"), true));

        let mut wer_dirs = Vec::new();
        if let Some(ref local) = local_app_data {
            wer_dirs.push((
                local
                    .join("Microsoft")
                    .join("Windows")
                    .join("WER")
                    .join("ReportArchive"),
                false,
            ));
            wer_dirs.push((
                local
                    .join("Microsoft")
                    .join("Windows")
                    .join("WER")
                    .join("ReportQueue"),
                false,
            ));
        }
        wer_dirs.push((
            program_data
                .join("Microsoft")
                .join("Windows")
                .join("WER")
                .join("ReportArchive"),
            true,
        ));
        wer_dirs.push((
            program_data
                .join("Microsoft")
                .join("Windows")
                .join("WER")
                .join("ReportQueue"),
            true,
        ));

        let mut user_temp_dirs = Vec::new();
        let mut seen_temp = HashSet::new();
        let mut push_temp = |p: PathBuf| {
            let Some(canon) = is_safe_user_temp_root(&p) else {
                return;
            };
            let norm = crate::safety::normalize_path_lower(&canon.to_string_lossy());
            if !norm.is_empty() && seen_temp.insert(norm) {
                user_temp_dirs.push(canon);
            }
        };
        for var in ["TEMP", "TMP"] {
            if let Ok(val) = env::var(var) {
                if !val.trim().is_empty() {
                    push_temp(PathBuf::from(val));
                }
            }
        }
        if let Some(ref local) = local_app_data {
            push_temp(local.join("Temp"));
        }

        Self {
            wu_download_cache,
            delivery_optimization_caches,
            crash_dump_dirs,
            wer_dirs,
            user_temp_dirs,
            hiberfil_path: Some(sys_drive_root.join("hiberfil.sys")),
            pagefile_path: Some(sys_drive_root.join("pagefile.sys")),
            include_dism: true,
        }
    }
}

fn is_windows_file_locked(path: &Path) -> bool {
    match OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(path)
    {
        Ok(_) => false,
        Err(e) => matches!(e.raw_os_error(), Some(32) | Some(33) | Some(5)),
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_dir_files_for_windows(
    dir: &Path,
    subcategory: &str,
    id_prefix: &str,
    requires_admin: bool,
    risk: &str,
    min_age_days: u64,
    now_secs: u64,
    reason_prefix: &str,
    items: &mut Vec<CleanerItem>,
    next_id: &mut usize,
    locked_skipped: &mut usize,
) {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let Ok((entries, _partial_err)) = crate::scanner::fs_meta::read_dir_fast(dir) else {
        return;
    };
    let locked_counter = AtomicUsize::new(0);
    let system_blocked_info = requires_admin;

    let scanned: Vec<Option<CleanerItem>> = entries
        .par_iter()
        .map(|entry| {
            if (entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                return None;
            }
            let p = dir.join(&entry.file_name);
            let fname = entry.file_name.to_string_lossy().to_string();
            if entry.is_dir() {
                let (sz, newest_mt, file_count) = dir_stats_bounded(&p, MAX_WIN_WALK_ENTRIES);
                if file_count == 0 && sz == 0 {
                    return None;
                }
                let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
                if age_days.unwrap_or(0) < min_age_days {
                    return None;
                }
                Some(CleanerItem {
                    id: String::new(),
                    cleaner: "windows".to_string(),
                    subcategory: subcategory.to_string(),
                    label: fname,
                    path: p.to_string_lossy().to_string(),
                    size_bytes: sz,
                    size_mb: bytes_to_mb(sz),
                    age_days,
                    last_used: newest_mt.and_then(unix_secs_to_rfc3339),
                    risk: risk.to_string(),
                    preselected: risk == "safe" && !requires_admin,
                    action_kind: if system_blocked_info {
                        "info".to_string()
                    } else {
                        "recycle_dir".to_string()
                    },
                    command_preview: if system_blocked_info {
                        Some("cleanmgr.exe /sagerun:1".to_string())
                    } else {
                        None
                    },
                    requires_admin,
                    info_only: system_blocked_info,
                    reason: format!("{} (older than {} days)", reason_prefix, min_age_days),
                    blocked_reason: if system_blocked_info {
                        Some("System-protected OS directory: clean via Windows Disk Cleanup / Storage Sense".to_string())
                    } else {
                        None
                    },
                    model_name: None,
                    is_dir: true,
                })
            } else {
                let mtime = (entry.mtime_unix > 0).then_some(entry.mtime_unix);
                let age_days = mtime.map(|m| age_days_from_unix_secs(m, now_secs));
                if age_days.unwrap_or(0) < min_age_days {
                    return None;
                }
                if !system_blocked_info && is_windows_file_locked(&p) {
                    locked_counter.fetch_add(1, Ordering::Relaxed);
                    return None;
                }
                let last_used = mtime.and_then(unix_secs_to_rfc3339);
                let sz = entry.size;
                Some(CleanerItem {
                    id: String::new(),
                    cleaner: "windows".to_string(),
                    subcategory: subcategory.to_string(),
                    label: fname,
                    path: p.to_string_lossy().to_string(),
                    size_bytes: sz,
                    size_mb: bytes_to_mb(sz),
                    age_days,
                    last_used,
                    risk: risk.to_string(),
                    preselected: risk == "safe" && !requires_admin,
                    action_kind: if system_blocked_info {
                        "info".to_string()
                    } else {
                        "recycle_file".to_string()
                    },
                    command_preview: if system_blocked_info {
                        Some("cleanmgr.exe /sagerun:1".to_string())
                    } else {
                        None
                    },
                    requires_admin,
                    info_only: system_blocked_info,
                    reason: format!("{} (older than {} days)", reason_prefix, min_age_days),
                    blocked_reason: if system_blocked_info {
                        Some("System-protected OS directory: clean via Windows Disk Cleanup / Storage Sense".to_string())
                    } else {
                        None
                    },
                    model_name: None,
                    is_dir: false,
                })
            }
        })
        .collect();

    *locked_skipped += locked_counter.load(Ordering::Relaxed);
    for mut item in scanned.into_iter().flatten() {
        item.id = format!("{}-{}", id_prefix, *next_id);
        *next_id += 1;
        items.push(item);
    }
}

/// Scans Windows cleaners using explicit `WindowsCleanerRoots`.
pub fn scan_windows_cleaners_with_roots(
    roots: &WindowsCleanerRoots,
    min_age_days: u64,
) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut info_items = Vec::new();
    let mut next_id = 1usize;
    let mut locked_skipped = 0usize;

    // 1. Windows Update download cache (admin, moderate, never preselected)
    if let Some(ref wu_dir) = roots.wu_download_cache {
        if wu_dir.is_dir() {
            scanned_roots.push(wu_dir.to_string_lossy().to_string());
            let (sz, newest_mt, file_count) = dir_stats_bounded(wu_dir, MAX_WIN_WALK_ENTRIES);
            let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
            if (sz > 0 || file_count > 0) && age_days.unwrap_or(0) >= min_age_days {
                items.push(CleanerItem {
                    id: format!("WIN-WU-{}", next_id),
                    cleaner: "windows".to_string(),
                    subcategory: "windows_update_cache".to_string(),
                    label: "Windows Update Download Cache".to_string(),
                    path: wu_dir.to_string_lossy().to_string(),
                    size_bytes: sz,
                    size_mb: bytes_to_mb(sz),
                    age_days,
                    last_used: newest_mt.and_then(unix_secs_to_rfc3339),
                    risk: "moderate".to_string(),
                    preselected: false,
                    action_kind: "info".to_string(),
                    command_preview: Some(
                        "net stop wuauserv && clean %SystemRoot%\\SoftwareDistribution\\Download && net start wuauserv"
                            .to_string(),
                    ),
                    requires_admin: true,
                    info_only: true,
                    reason: format!(
                        "Windows Update download cache ({} files, {:.2} MB); requires administrator approval",
                        file_count,
                        bytes_to_mb(sz)
                    ),
                    blocked_reason: if mft::is_elevated() {
                        None
                    } else {
                        Some("Requires Administrator privileges".to_string())
                    },
                    model_name: None,
                    is_dir: true,
                });
                next_id += 1;
            }
        }
    }

    // 2. DISM /Online /Cleanup-Image /StartComponentCleanup (admin, explicit opt-in, command preview first)
    if roots.include_dism {
        let elevated = mft::is_elevated();
        items.push(CleanerItem {
            id: format!("WIN-DISM-{}", next_id),
            cleaner: "windows".to_string(),
            subcategory: "dism_component_cleanup".to_string(),
            label: "DISM WinSxS Component Store Cleanup".to_string(),
            path: r"C:\Windows\WinSxS".to_string(),
            size_bytes: 0,
            size_mb: 0.0,
            age_days: None,
            last_used: None,
            risk: "advanced".to_string(),
            preselected: false,
            action_kind: "info".to_string(),
            command_preview: Some(DISM_COMMAND_PREVIEW.to_string()),
            requires_admin: true,
            info_only: true,
            reason: "Reclaims superseded Windows component updates via official DISM servicing (admin, explicit opt-in)".to_string(),
            blocked_reason: if elevated {
                None
            } else {
                Some("Requires Administrator privileges to run DISM".to_string())
            },
            model_name: None,
            is_dir: true,
        });
        next_id += 1;
    }

    // 3. Delivery Optimization cache
    for do_dir in &roots.delivery_optimization_caches {
        if do_dir.is_dir() {
            scanned_roots.push(do_dir.to_string_lossy().to_string());
            let (sz, newest_mt, file_count) = dir_stats_bounded(do_dir, MAX_WIN_WALK_ENTRIES);
            let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
            if (sz > 0 || file_count > 0) && age_days.unwrap_or(0) >= min_age_days {
                items.push(CleanerItem {
                    id: format!("WIN-DO-{}", next_id),
                    cleaner: "windows".to_string(),
                    subcategory: "delivery_optimization".to_string(),
                    label: "Delivery Optimization Cache".to_string(),
                    path: do_dir.to_string_lossy().to_string(),
                    size_bytes: sz,
                    size_mb: bytes_to_mb(sz),
                    age_days,
                    last_used: newest_mt.and_then(unix_secs_to_rfc3339),
                    risk: "moderate".to_string(),
                    preselected: false,
                    action_kind: "info".to_string(),
                    command_preview: Some("Delete-DeliveryOptimizationCache -Force".to_string()),
                    requires_admin: true,
                    info_only: true,
                    reason: format!(
                        "Windows Delivery Optimization peer cache ({} files)",
                        file_count
                    ),
                    blocked_reason: if mft::is_elevated() {
                        None
                    } else {
                        Some("Requires Administrator privileges".to_string())
                    },
                    model_name: None,
                    is_dir: true,
                });
                next_id += 1;
            }
        }
    }

    // 4. Old crash dumps, WER reports, and user Temp files (A08)
    for (dump_dir, requires_admin) in &roots.crash_dump_dirs {
        if dump_dir.is_dir() {
            scanned_roots.push(dump_dir.to_string_lossy().to_string());
            scan_dir_files_for_windows(
                dump_dir,
                "crash_dumps",
                "WIN-DMP",
                *requires_admin,
                "safe",
                min_age_days,
                now_secs,
                "Old Windows crash dump",
                &mut items,
                &mut next_id,
                &mut locked_skipped,
            );
        }
    }

    for (wer_dir, requires_admin) in &roots.wer_dirs {
        if wer_dir.is_dir() {
            scanned_roots.push(wer_dir.to_string_lossy().to_string());
            scan_dir_files_for_windows(
                wer_dir,
                "wer_reports",
                "WIN-WER",
                *requires_admin,
                "safe",
                min_age_days,
                now_secs,
                "Old Windows Error Reporting (WER) archive",
                &mut items,
                &mut next_id,
                &mut locked_skipped,
            );
        }
    }

    for temp_dir in &roots.user_temp_dirs {
        let Some(safe_temp) = is_safe_user_temp_root(temp_dir) else {
            continue;
        };
        scanned_roots.push(safe_temp.to_string_lossy().to_string());
        scan_dir_files_for_windows(
            &safe_temp,
            "user_temp",
            "WIN-TMP",
            false,
            "safe",
            min_age_days,
            now_secs,
            "User Temp file/folder",
            &mut items,
            &mut next_id,
            &mut locked_skipped,
        );
    }

    // 5. Info-only system files: hiberfil.sys & pagefile.sys (NEVER cleanable)
    for (opt_path, subcat, label, desc) in [
        (
            &roots.hiberfil_path,
            "hiberfil_info",
            "hiberfil.sys (Hibernation file)",
            "Windows hibernation image — reported for storage visibility only (never cleaned by ATLAS)",
        ),
        (
            &roots.pagefile_path,
            "pagefile_info",
            "pagefile.sys (Virtual memory pagefile)",
            "Windows virtual memory pagefile — reported for storage visibility only (never cleaned by ATLAS)",
        ),
    ] {
        if let Some(ref p) = opt_path {
            if let Ok(meta) = fs::symlink_metadata(p) {
                let sz = meta.len();
                let (_mtime, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
                info_items.push(CleanerItem {
                    id: format!("WIN-INFO-{}", next_id),
                    cleaner: "windows".to_string(),
                    subcategory: subcat.to_string(),
                    label: label.to_string(),
                    path: p.to_string_lossy().to_string(),
                    size_bytes: sz,
                    size_mb: bytes_to_mb(sz),
                    age_days,
                    last_used,
                    risk: "advanced".to_string(),
                    preselected: false,
                    action_kind: "info".to_string(),
                    command_preview: None,
                    requires_admin: false,
                    info_only: true,
                    reason: desc.to_string(),
                    blocked_reason: Some("Info only: Windows system file is never cleaned".to_string()),
                    model_name: None,
                    is_dir: false,
                });
                next_id += 1;
            }
        }
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items
        .iter()
        .filter(|i| !i.info_only)
        .map(|i| i.size_bytes)
        .sum();

    let mut notes: Vec<String> = vec![
        "hiberfil.sys and pagefile.sys are reported as info-only and are NEVER cleanable."
            .to_string(),
    ];
    if locked_skipped > 0 {
        notes.push(format!(
            "Skipped {} locked/in-use Windows Temp/dump file(s) safely.",
            locked_skipped
        ));
    }
    for ex in EXPLICITLY_NOT_CLEANED {
        notes.push(format!("Explicitly NOT cleaned: {}", ex));
    }

    CleanerScanReport {
        cleaner: "windows".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items,
        items,
        notes,
    }
}

/// Top-level Windows cleaners scan.
pub fn scan_windows_cleaners(opts: &CleanerOptions) -> CleanerScanReport {
    let min_age_days = opts
        .min_age_days
        .unwrap_or(DEFAULT_WINDOWS_CLEANER_MIN_AGE_DAYS);
    let roots = WindowsCleanerRoots::from_env();
    scan_windows_cleaners_with_roots(&roots, min_age_days)
}

/// Executes `DISM.exe /Online /Cleanup-Image /StartComponentCleanup`.
/// Refuses immediately if not elevated (fail-closed).
pub fn execute_dism_cleanup() -> Result<String, String> {
    if !mft::is_elevated() {
        return Err(
            "Blocked: DISM StartComponentCleanup requires Administrator privileges".to_string(),
        );
    }

    let mut cmd = Command::new(resolve_system32_exe("DISM.exe"));
    cmd.args(["/Online", "/Cleanup-Image", "/StartComponentCleanup"])
        .creation_flags(CREATE_NO_WINDOW);
    let output = crate::project_guard::run_command_with_timeout(&mut cmd, DISM_TIMEOUT)
        .ok_or_else(|| "DISM.exe timed out or failed to launch".to_string())?;

    if output.status.success() {
        Ok("DISM /Online /Cleanup-Image /StartComponentCleanup completed successfully".to_string())
    } else {
        let code = output.status.code().unwrap_or(-1);
        let stderr = decode_child_output(&output.stderr).trim().to_string();
        let stdout = decode_child_output(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        Err(format!(
            "DISM exited with code {}: {}",
            code,
            detail.lines().take(3).collect::<Vec<_>>().join(" | ")
        ))
    }
}

// ============================================================================
// Issue #49: DriverStore Old GPU/Hardware Driver Auditor & Safe pnputil Cleaner
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverPackage {
    pub published_name: String,
    pub original_name: String,
    pub provider: String,
    pub class_name: String,
    pub class_guid: String,
    pub driver_date: String,
    pub driver_version: String,
    pub version_tuple: (u64, u64, u64, u64),
    pub date_ymd: (u32, u32, u32),
}

/// Strictly validates that `name` is an OEM driver package identifier (`oem<digits>.inf`).
pub fn is_valid_oem_inf(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    let Some(rest) = lower
        .strip_prefix("oem")
        .and_then(|s| s.strip_suffix(".inf"))
    else {
        return false;
    };
    !rest.is_empty() && rest.len() <= 6 && rest.bytes().all(|b| b.is_ascii_digit())
}

fn parse_version_tuple(s: &str) -> Option<(u64, u64, u64, u64)> {
    let parts: Vec<&str> = s.trim().split('.').collect();
    if parts.len() < 2 || parts.len() > 4 {
        return None;
    }
    let mut nums = [0u64; 4];
    for (i, p) in parts.iter().enumerate() {
        nums[i] = p.parse::<u64>().ok()?;
    }
    Some((nums[0], nums[1], nums[2], nums[3]))
}

fn parse_locale_date(s: &str) -> Option<(u32, u32, u32)> {
    let trimmed = s.trim();
    // ISO YYYY-MM-DD or YYYY/MM/DD or YYYY.MM.DD
    for sep in ['-', '/', '.'] {
        let parts: Vec<&str> = trimmed.split(sep).collect();
        if parts.len() != 3 {
            continue;
        }
        let Ok(a) = parts[0].parse::<u32>() else {
            continue;
        };
        let Ok(b) = parts[1].parse::<u32>() else {
            continue;
        };
        let Ok(c) = parts[2].parse::<u32>() else {
            continue;
        };
        if a >= 1990 && (1..=12).contains(&b) && (1..=31).contains(&c) {
            return Some((a, b, c));
        }
        if c >= 1990 {
            if sep == '.' {
                // European DD.MM.YYYY
                if (1..=31).contains(&a) && (1..=12).contains(&b) {
                    return Some((c, b, a));
                }
            } else if (1..=12).contains(&a) && (1..=31).contains(&b) {
                // US MM/DD/YYYY
                return Some((c, a, b));
            } else if (1..=31).contains(&a) && (1..=12).contains(&b) {
                // UK/other DD/MM/YYYY
                return Some((c, b, a));
            }
        }
    }
    None
}

fn oem_inf_number(published_name: &str) -> u64 {
    published_name
        .trim()
        .to_ascii_lowercase()
        .strip_prefix("oem")
        .and_then(|s| s.strip_suffix(".inf"))
        .and_then(|d| d.parse::<u64>().ok())
        .unwrap_or(0)
}

/// Locale-resilient parser for `pnputil /enum-drivers` output.
///
/// Works across English, German, French, Arabic, Chinese, and Japanese Windows locales by
/// matching structural tokens (`oemXX.inf`, `.inf`, `{GUID}`, `MM/DD/YYYY A.B.C.D`) plus
/// field positions rather than hardcoded English labels.
pub fn parse_pnputil_enum_drivers(output: &str) -> Vec<DriverPackage> {
    let mut packages = Vec::new();
    let mut current_values: Vec<String> = Vec::new();

    let flush = |vals: &mut Vec<String>, out: &mut Vec<DriverPackage>| {
        if vals.is_empty() {
            return;
        }
        let mut published = String::new();
        let mut original = String::new();
        let mut provider = String::new();
        let mut class_name = String::new();
        let mut class_guid = String::new();
        let mut driver_date = String::new();
        let mut driver_version = String::new();
        let mut version_tuple = (0, 0, 0, 0);
        let mut date_ymd = (0, 0, 0);

        for (idx, v) in vals.iter().enumerate() {
            let trimmed = v.trim();
            if published.is_empty() && is_valid_oem_inf(trimmed) {
                published = trimmed.to_lowercase();
            } else if original.is_empty() && trimmed.to_lowercase().ends_with(".inf") {
                original = trimmed.to_lowercase();
            } else if class_guid.is_empty() && trimmed.starts_with('{') && trimmed.ends_with('}') {
                class_guid = trimmed.to_lowercase();
            } else if driver_version.is_empty() {
                let tokens: Vec<&str> = trimmed.split_whitespace().collect();
                // Parse locale date token FIRST so European `DD.MM.YYYY` dates (e.g. `15.01.2025`)
                // are never mistaken for a 3-part dotted driver version (SYS-08).
                let date_tok = tokens
                    .iter()
                    .enumerate()
                    .find_map(|(i, t)| parse_locale_date(t).map(|d| (i, *t, d)));
                let date_idx = date_tok.map(|(i, _, _)| i);
                let ver_tok = tokens
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| Some(*i) != date_idx)
                    .find_map(|(_, t)| parse_version_tuple(t).map(|vt| (*t, vt)));
                if let Some((ver_str, vt)) = ver_tok {
                    driver_version = ver_str.to_string();
                    version_tuple = vt;
                    if let Some((_, dt_str, dt)) = date_tok {
                        driver_date = dt_str.to_string();
                        date_ymd = dt;
                    }
                    continue;
                }
                if idx == 2 && provider.is_empty() {
                    provider = trimmed.to_string();
                } else if idx == 3 && class_name.is_empty() {
                    class_name = trimmed.to_string();
                }
            }
        }

        if !published.is_empty() && !original.is_empty() {
            out.push(DriverPackage {
                published_name: published,
                original_name: original,
                provider,
                class_name,
                class_guid,
                driver_date,
                driver_version,
                version_tuple,
                date_ymd,
            });
        }
        vals.clear();
    };

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut current_values, &mut packages);
            continue;
        }
        if let Some((_, rhs)) = trimmed.split_once(':') {
            let val = rhs.trim();
            if !val.is_empty() {
                // Start a new block if we encounter a new `oemXX.inf` even without a blank line
                if is_valid_oem_inf(val) && !current_values.is_empty() {
                    flush(&mut current_values, &mut packages);
                }
                current_values.push(val.to_string());
            }
        }
    }
    flush(&mut current_values, &mut packages);

    packages
}

/// Extracts all currently active/bound `oemXX.inf` names from `pnputil /enum-devices /connected`.
pub fn parse_pnputil_active_drivers(output: &str) -> HashSet<String> {
    let mut active = HashSet::new();
    for line in output.lines() {
        for token in line.split(|c: char| c.is_whitespace() || c == ':' || c == ',' || c == ';') {
            if is_valid_oem_inf(token) {
                active.insert(token.to_lowercase());
            }
        }
    }
    active
}

/// Audits `pnputil` outputs to identify superseded, non-active DriverStore packages.
/// Never flags currently active/bound drivers or the newest version in each driver family.
pub fn audit_driver_store_from_outputs(
    enum_drivers_out: &str,
    active_devices_out: &str,
    file_repo_dir: Option<&Path>,
) -> CleanerScanReport {
    let packages = parse_pnputil_enum_drivers(enum_drivers_out);
    let active_oems = parse_pnputil_active_drivers(active_devices_out);
    let elevated = mft::is_elevated();

    let mut groups: HashMap<(String, String, String), Vec<DriverPackage>> = HashMap::new();
    for pkg in packages {
        let key = (
            if !pkg.class_guid.is_empty() {
                pkg.class_guid.clone()
            } else {
                pkg.class_name.to_lowercase()
            },
            pkg.original_name.clone(),
            pkg.provider.to_lowercase(),
        );
        groups.entry(key).or_default().push(pkg);
    }

    let mut items = Vec::new();
    let mut next_id = 1usize;

    for (_key, mut group) in groups {
        if group.len() < 2 {
            continue;
        }
        // Sort newest version first (numeric OEM tie-break, not lexicographical — SYS-08)
        group.sort_by(|a, b| {
            b.version_tuple
                .cmp(&a.version_tuple)
                .then_with(|| b.date_ymd.cmp(&a.date_ymd))
                .then_with(|| {
                    oem_inf_number(&b.published_name).cmp(&oem_inf_number(&a.published_name))
                })
        });

        let newest_ver = group[0].driver_version.clone();
        // Skip index 0 (newest) AND never flag any active/currently bound driver
        for pkg in group.into_iter().skip(1) {
            if active_oems.contains(&pkg.published_name) {
                continue;
            }
            let est_bytes = file_repo_dir
                .map(|repo| estimate_driver_repo_size(repo, &pkg.original_name))
                .unwrap_or(0);
            let cmd = format!("pnputil /delete-driver {}", pkg.published_name);
            items.push(CleanerItem {
                id: format!("WIN-DRV-{}", next_id),
                cleaner: "driver_store".to_string(),
                subcategory: "superseded_driver".to_string(),
                label: format!(
                    "{} ({} v{})",
                    pkg.published_name,
                    if pkg.provider.is_empty() {
                        &pkg.original_name
                    } else {
                        &pkg.provider
                    },
                    pkg.driver_version
                ),
                path: pkg.published_name.clone(),
                size_bytes: est_bytes,
                size_mb: bytes_to_mb(est_bytes),
                age_days: None,
                last_used: if pkg.driver_date.is_empty() {
                    None
                } else {
                    Some(pkg.driver_date.clone())
                },
                risk: "advanced".to_string(),
                preselected: false,
                action_kind: "info".to_string(),
                command_preview: Some(cmd),
                requires_admin: true,
                info_only: true,
                reason: format!(
                    "Superseded inactive driver package '{}' (v{}; newer v{} installed; never deletes DriverStore files directly)",
                    pkg.original_name, pkg.driver_version, newest_ver
                ),
                blocked_reason: if elevated {
                    None
                } else {
                    Some("Requires Administrator privileges to run pnputil /delete-driver".to_string())
                },
                model_name: None,
                is_dir: false,
            });
            next_id += 1;
        }
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items
        .iter()
        .filter(|i| !i.info_only)
        .map(|i| i.size_bytes)
        .sum();

    CleanerScanReport {
        cleaner: "driver_store".to_string(),
        min_age_days: 0,
        scanned_roots: file_repo_dir
            .map(|p| vec![p.to_string_lossy().to_string()])
            .unwrap_or_else(|| vec![r"C:\Windows\System32\DriverStore\FileRepository".to_string()]),
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            "Currently active/bound drivers are strictly excluded and never flagged.".to_string(),
            "Driver removal executes official `pnputil /delete-driver oemXX.inf` (never deletes files directly inside DriverStore)."
                .to_string(),
        ],
    }
}

fn estimate_driver_repo_size(repo_dir: &Path, original_inf: &str) -> u64 {
    let prefix = format!("{}_", original_inf.to_lowercase());
    let Ok(rd) = fs::read_dir(repo_dir) else {
        return 0;
    };
    let mut best = 0u64;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.starts_with(&prefix) && entry.path().is_dir() {
            let (sz, _, _) = dir_stats_bounded(&entry.path(), 5_000);
            if sz > best {
                best = sz;
            }
        }
    }
    best
}

fn run_pnputil(args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(resolve_system32_exe("pnputil.exe"));
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    let out = crate::project_guard::run_command_with_timeout(&mut cmd, PNPUTIL_TIMEOUT)
        .ok_or_else(|| "pnputil.exe timed out or failed to launch".to_string())?;
    if !out.status.success() {
        let code = out.status.code().unwrap_or(-1);
        let stderr = decode_child_output(&out.stderr).trim().to_string();
        return Err(format!(
            "pnputil {:?} exited with {}: {}",
            args, code, stderr
        ));
    }
    let stdout = decode_child_output(&out.stdout);
    if stdout.trim().is_empty() {
        return Err(format!("pnputil {:?} returned empty output", args));
    }
    Ok(stdout)
}

/// Runs `pnputil /enum-drivers` and `pnputil /enum-devices` (all installed devices, connected
/// and disconnected) to audit superseded drivers. Fails closed if either query fails (SYS-08).
pub fn scan_driver_store(_opts: &CleanerOptions) -> CleanerScanReport {
    let sys_root = env::var("SystemRoot")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let repo = sys_root
        .join("System32")
        .join("DriverStore")
        .join("FileRepository");

    let (drivers_out, devices_out) = match (
        run_pnputil(&["/enum-drivers"]),
        run_pnputil(&["/enum-devices"]),
    ) {
        (Ok(d), Ok(dev)) => (d, dev),
        (Err(e), _) | (_, Err(e)) => {
            return CleanerScanReport {
                cleaner: "driver_store".to_string(),
                min_age_days: 0,
                scanned_roots: vec![repo.to_string_lossy().to_string()],
                total_cleanable_bytes: 0,
                total_cleanable_mb: 0.0,
                item_count: 0,
                info_items: Vec::new(),
                items: Vec::new(),
                notes: vec![format!(
                    "DriverStore audit aborted (fail-closed) because pnputil enumeration failed: {}",
                    e
                )],
            };
        }
    };

    audit_driver_store_from_outputs(
        &drivers_out,
        &devices_out,
        if repo.is_dir() { Some(&repo) } else { None },
    )
}

/// Safely executes `pnputil.exe /delete-driver <oemXX.inf>` after strict input validation,
/// elevation check, and live re-verification that the driver is not bound to any device (SYS-08).
pub fn execute_pnputil_delete_driver(oem_inf: &str) -> Result<String, String> {
    let clean = oem_inf.trim().to_lowercase();
    if !is_valid_oem_inf(&clean) {
        return Err(format!(
            "Blocked: '{}' is not a valid OEM driver package name (expected oem<digits>.inf)",
            oem_inf
        ));
    }
    if !mft::is_elevated() {
        return Err(
            "Blocked: pnputil /delete-driver requires Administrator privileges".to_string(),
        );
    }
    // Fail-closed live active-device re-check before deleting any driver package
    let devices_out = run_pnputil(&["/enum-devices"]).map_err(|e| {
        format!(
            "Blocked (fail-closed): unable to verify active drivers before deleting '{}': {}",
            clean, e
        )
    })?;
    let active_oems = parse_pnputil_active_drivers(&devices_out);
    if active_oems.contains(&clean) {
        return Err(format!(
            "Blocked: driver package '{}' is currently bound to a Windows device and cannot be deleted",
            clean
        ));
    }

    let mut cmd = Command::new(resolve_system32_exe("pnputil.exe"));
    cmd.args(["/delete-driver", &clean])
        .creation_flags(CREATE_NO_WINDOW);
    let output = crate::project_guard::run_command_with_timeout(&mut cmd, PNPUTIL_TIMEOUT)
        .ok_or_else(|| "pnputil.exe timed out or failed to launch".to_string())?;

    if output.status.success() {
        Ok(format!(
            "pnputil /delete-driver {} completed successfully",
            clean
        ))
    } else {
        let code = output.status.code().unwrap_or(-1);
        let stderr = decode_child_output(&output.stderr).trim().to_string();
        let stdout = decode_child_output(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        Err(format!(
            "pnputil exited with code {}: {}",
            code,
            detail.lines().take(3).collect::<Vec<_>>().join(" | ")
        ))
    }
}

// ============================================================================
// #130: Read-only C:\Windows\Installer orphan audit (UserData LocalPackage)
// ============================================================================

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct InstallerOrphanEntry {
    pub path: String,
    pub size_bytes: u64,
    pub modified: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct InstallerAuditReport {
    pub installer_dir: String,
    pub read_only: bool,
    pub referenced_count: usize,
    pub referenced_bytes: u64,
    pub orphaned_count: usize,
    pub orphaned_bytes: u64,
    pub orphans: Vec<InstallerOrphanEntry>,
}

/// Cross-references files in `installer_dir` against `referenced_packages` (case-insensitive filenames).
pub fn audit_installer_dir(
    installer_dir: &Path,
    referenced_packages: &HashSet<String>,
) -> InstallerAuditReport {
    let mut referenced_count = 0usize;
    let mut referenced_bytes = 0u64;
    let mut orphans = Vec::new();
    let mut orphaned_bytes = 0u64;

    if let Ok(rd) = fs::read_dir(installer_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let ext = p
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if !matches!(ext.as_str(), "msi" | "msp") {
                continue;
            }
            let sz = meta.len();
            let fname_l = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let full_l = p.to_string_lossy().to_ascii_lowercase();
            if referenced_packages.contains(&fname_l) || referenced_packages.contains(&full_l) {
                referenced_count += 1;
                referenced_bytes = referenced_bytes.saturating_add(sz);
            } else {
                orphaned_bytes = orphaned_bytes.saturating_add(sz);
                let (_mt, _age, modified) = metadata_age_and_last_used(&meta, now_unix_secs());
                orphans.push(InstallerOrphanEntry {
                    path: p.to_string_lossy().to_string(),
                    size_bytes: sz,
                    modified: modified.unwrap_or_default(),
                });
            }
        }
    }
    orphans.sort_by_key(|o| std::cmp::Reverse(o.size_bytes));
    InstallerAuditReport {
        installer_dir: installer_dir.to_string_lossy().to_string(),
        read_only: true,
        referenced_count,
        referenced_bytes,
        orphaned_count: orphans.len(),
        orphaned_bytes,
        orphans,
    }
}

pub fn collect_windows_installer_references() -> HashSet<String> {
    use crate::platform::registry::{RegKey, HKEY_LOCAL_MACHINE};
    let mut refs = HashSet::new();
    let root_path = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData";
    let Ok(userdata) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(root_path) else {
        return refs;
    };
    for sid in userdata.enum_keys().flatten() {
        if let Ok(prods) = userdata.open_subkey(&format!(r"{sid}\Products")) {
            for prod in prods.enum_keys().flatten() {
                if let Ok(ip) = prods.open_subkey(&format!(r"{prod}\InstallProperties")) {
                    if let Ok(lp) = ip.get_value::<String>("LocalPackage") {
                        let lp_l = lp.trim().to_ascii_lowercase();
                        if !lp_l.is_empty() {
                            if let Some(name) = Path::new(&lp_l).file_name() {
                                refs.insert(name.to_string_lossy().to_string());
                            }
                            refs.insert(lp_l);
                        }
                    }
                }
            }
        }
        if let Ok(patches) = userdata.open_subkey(&format!(r"{sid}\Patches")) {
            for patch in patches.enum_keys().flatten() {
                if let Ok(pk) = patches.open_subkey(&patch) {
                    if let Ok(lp) = pk.get_value::<String>("LocalPackage") {
                        let lp_l = lp.trim().to_ascii_lowercase();
                        if !lp_l.is_empty() {
                            if let Some(name) = Path::new(&lp_l).file_name() {
                                refs.insert(name.to_string_lossy().to_string());
                            }
                            refs.insert(lp_l);
                        }
                    }
                }
            }
        }
    }
    refs
}

pub fn audit_windows_installer_orphans() -> InstallerAuditReport {
    let sys_root = env::var("SystemRoot")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| r"C:\Windows".to_string());
    let dir = PathBuf::from(sys_root).join("Installer");
    let refs = collect_windows_installer_references();
    audit_installer_dir(&dir, &refs)
}

// ============================================================================
// #137: WinSxS / Component Store & system file footprint analyzer
// ============================================================================

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ComponentStoreReport {
    pub elevated: bool,
    pub hiberfil_bytes: u64,
    pub pagefile_bytes: u64,
    pub swapfile_bytes: u64,
    pub winsxs_actual_bytes: Option<u64>,
    pub winsxs_reclaimable_bytes: Option<u64>,
    pub cleanup_recommended: Option<bool>,
    pub dism_note: String,
    pub guided_commands: Vec<String>,
}

fn parse_dism_size_bytes(line: &str) -> Option<u64> {
    let (_, rhs) = line.split_once(':')?;
    let mut parts = rhs.split_whitespace();
    let num: f64 = parts.next()?.replace(',', "").parse().ok()?;
    let unit = parts.next().unwrap_or("B").to_ascii_uppercase();
    let mul = match unit.as_str() {
        "B" | "BYTES" => 1.0,
        "KB" => 1024.0,
        "MB" => 1024.0 * 1024.0,
        "GB" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((num * mul).round() as u64)
}

/// Parses `DISM /Online /Cleanup-Image /AnalyzeComponentStore /English` output.
pub fn parse_dism_component_store(output: &str) -> (Option<u64>, Option<u64>, Option<bool>) {
    let mut actual = None;
    let mut reclaimable = None;
    let mut recommended = None;
    for line in output.lines() {
        let low = line.to_ascii_lowercase();
        if low.contains("actual size of component store") {
            actual = parse_dism_size_bytes(line);
        } else if low.contains("back ups and disabled features")
            || low.contains("backups and disabled features")
        {
            reclaimable = parse_dism_size_bytes(line);
        } else if low.contains("component store cleanup recommended") {
            recommended = Some(low.contains("yes"));
        }
    }
    (actual, reclaimable, recommended)
}

pub fn analyze_component_store(run_dism: bool) -> ComponentStoreReport {
    let elevated = mft::is_elevated();
    let sys_drive = env::var("SystemDrive")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "C:".to_string());
    let root = PathBuf::from(format!("{}\\", sys_drive.trim_end_matches('\\')));
    let file_len = |name: &str| {
        fs::symlink_metadata(root.join(name))
            .map(|m| m.len())
            .unwrap_or(0)
    };

    let (mut actual, mut reclaimable, mut rec) = (None, None, None);
    let dism_note = if !run_dism {
        "DISM analysis skipped (pass run_dism=true when elevated).".to_string()
    } else if !elevated {
        "DISM /AnalyzeComponentStore requires Administrator privileges.".to_string()
    } else {
        let mut cmd = Command::new(resolve_system32_exe("DISM.exe"));
        cmd.args([
            "/Online",
            "/Cleanup-Image",
            "/AnalyzeComponentStore",
            "/English",
        ])
        .creation_flags(CREATE_NO_WINDOW);
        match crate::project_guard::run_command_with_timeout(&mut cmd, Duration::from_secs(120)) {
            Some(out) if out.status.success() => {
                let text = decode_child_output(&out.stdout);
                let parsed = parse_dism_component_store(&text);
                actual = parsed.0;
                reclaimable = parsed.1;
                rec = parsed.2;
                "DISM component store analysis completed.".to_string()
            }
            Some(out) => format!("DISM exited with code {:?}.", out.status.code()),
            None => "DISM analysis timed out or unavailable.".to_string(),
        }
    };

    ComponentStoreReport {
        elevated,
        hiberfil_bytes: file_len("hiberfil.sys"),
        pagefile_bytes: file_len("pagefile.sys"),
        swapfile_bytes: file_len("swapfile.sys"),
        winsxs_actual_bytes: actual,
        winsxs_reclaimable_bytes: reclaimable,
        cleanup_recommended: rec,
        dism_note,
        guided_commands: vec![
            "Dism.exe /Online /Cleanup-Image /StartComponentCleanup".to_string(),
            "powercfg.exe /hibernate off".to_string(),
        ],
    }
}

#[cfg(test)]
mod phase3_win_tests {
    use super::*;

    #[test]
    fn installer_orphan_crossref_and_dism_parser() {
        let dir = std::env::temp_dir().join(format!("atlas_inst_audit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("referenced.msi"), vec![0u8; 1024]).unwrap();
        fs::write(dir.join("orphan.msi"), vec![0u8; 2048]).unwrap();

        let mut refs = HashSet::new();
        refs.insert("referenced.msi".to_string());
        let rep = audit_installer_dir(&dir, &refs);
        assert!(rep.read_only);
        assert_eq!(rep.referenced_count, 1);
        assert_eq!(rep.referenced_bytes, 1024);
        assert_eq!(rep.orphaned_count, 1);
        assert_eq!(rep.orphaned_bytes, 2048);
        assert!(rep.orphans[0].path.ends_with("orphan.msi"));

        let dism = "\
Actual Size of Component Store : 8.50 GB
Back ups and Disabled Features : 2.00 GB
Component Store Cleanup Recommended : Yes
";
        let (a, r, rec) = parse_dism_component_store(dism);
        assert_eq!(a, Some((8.5 * 1024.0 * 1024.0 * 1024.0) as u64));
        assert_eq!(r, Some(2 * 1024 * 1024 * 1024));
        assert_eq!(rec, Some(true));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_temp_discovery_emits_recycle_items_and_enforces_min_age() {
        let dir = std::env::temp_dir().join(format!(
            "atlas_a08_usertemp_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("stale_temp.tmp");
        fs::write(&f, vec![0x42u8; 2048]).unwrap();

        let roots = WindowsCleanerRoots {
            user_temp_dirs: vec![dir.clone()],
            include_dism: false,
            ..Default::default()
        };
        let rep0 = scan_windows_cleaners_with_roots(&roots, 0);
        assert_eq!(rep0.items.len(), 1);
        assert_eq!(rep0.items[0].subcategory, "user_temp");
        assert_eq!(rep0.items[0].action_kind, "recycle_file");
        assert!(rep0.items[0].preselected);
        assert_eq!(rep0.total_cleanable_bytes, 2048);

        // Brand-new file must be filtered out when min_age_days > 0.
        let rep7 = scan_windows_cleaners_with_roots(&roots, 7);
        assert!(rep7.items.is_empty());

        // A08: Relative paths and protected/broad system roots must be rejected.
        let unsafe_roots = WindowsCleanerRoots {
            user_temp_dirs: vec![
                PathBuf::from("relative\\temp"),
                PathBuf::from(r"C:\Windows"),
            ],
            include_dism: false,
            ..Default::default()
        };
        let rep_unsafe = scan_windows_cleaners_with_roots(&unsafe_roots, 0);
        assert!(rep_unsafe.items.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}

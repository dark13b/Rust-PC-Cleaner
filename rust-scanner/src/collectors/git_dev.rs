use super::{round_dp, run_cmd_quiet};
use crate::paths::{atomic_write_json, ensure_data_dirs};
use crate::platform::registry::{RegKey, HKEY_CURRENT_USER};
use crate::scanner::fs_meta::read_dir_fast;
use crate::scanner::{fmt_gb, fmt_mb, get_fixed_drives, FILE_ATTRIBUTE_REPARSE_POINT};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
pub(super) fn filter_safe_merged_branches(
    raw_merged_out: &str,
    current_branch: &str,
) -> Vec<String> {
    raw_merged_out
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('*')
                || trimmed.starts_with('+')
                || trimmed.starts_with('(')
            {
                return None;
            }
            let lower = trimmed.to_lowercase();
            if matches!(lower.as_str(), "main" | "master" | "head") || trimmed == current_branch {
                return None;
            }
            Some(trimmed.to_string())
        })
        .collect()
}

pub(super) fn detect_docker_and_wsl_vhdx(local_app_data: &Path) -> (Vec<Value>, Vec<Value>) {
    let mut seen: HashSet<String> = HashSet::new();
    let mut docker_vhdx: Vec<Value> = Vec::new();
    let mut wsl_vhdx: Vec<Value> = Vec::new();

    let mut push_disk = |target: &mut Vec<Value>, label: String, path: PathBuf| {
        if !path.is_file() {
            return;
        }
        let key = path.to_string_lossy().to_lowercase();
        if !seen.insert(key) {
            return;
        }
        let sz = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        target.push(json!({
            "name": label,
            "path": path.to_string_lossy().to_string(),
            "size_bytes": sz,
            "size_mb": fmt_mb(sz),
            "size_gb": fmt_gb(sz),
        }));
    };

    // Known Docker Desktop WSL2 virtual disk locations
    let docker_candidates = [
        (
            "Docker Desktop (docker_data.vhdx)",
            local_app_data
                .join("Docker")
                .join("wsl")
                .join("disk")
                .join("docker_data.vhdx"),
        ),
        (
            "Docker Desktop Data (ext4.vhdx)",
            local_app_data
                .join("Docker")
                .join("wsl")
                .join("data")
                .join("ext4.vhdx"),
        ),
        (
            "Docker Desktop Main (ext4.vhdx)",
            local_app_data
                .join("Docker")
                .join("wsl")
                .join("main")
                .join("ext4.vhdx"),
        ),
    ];
    for (label, p) in docker_candidates {
        push_disk(&mut docker_vhdx, label.to_string(), p);
    }

    // WSL2 distros under %LOCALAPPDATA%\Packages\*\LocalState\ext4.vhdx
    let packages_dir = local_app_data.join("Packages");
    if let Ok(rd) = fs::read_dir(&packages_dir) {
        for entry in rd.flatten() {
            let candidate = entry.path().join("LocalState").join("ext4.vhdx");
            if candidate.is_file() {
                let pkg_name = entry.file_name().to_string_lossy().to_string();
                let short = pkg_name.split('_').next().unwrap_or(&pkg_name).to_string();
                push_disk(&mut wsl_vhdx, format!("WSL2 ({})", short), candidate);
            }
        }
    }

    // Newer WSL2 distros under %LOCALAPPDATA%\wsl\*\ext4.vhdx
    let wsl_root = local_app_data.join("wsl");
    if let Ok(rd) = fs::read_dir(&wsl_root) {
        for entry in rd.flatten() {
            let candidate = entry.path().join("ext4.vhdx");
            if candidate.is_file() {
                let name = entry.file_name().to_string_lossy().to_string();
                push_disk(&mut wsl_vhdx, format!("WSL2 ({})", name), candidate);
            }
        }
    }

    // Registered WSL2 distros via HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss
    if let Ok(lxss) = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Lxss")
    {
        for sub_name in lxss.enum_keys().flatten() {
            if let Ok(dkey) = lxss.open_subkey(&sub_name) {
                let distro_name: String = dkey
                    .get_value("DistributionName")
                    .unwrap_or_else(|_| sub_name.clone());
                let base_path: String = dkey.get_value("BasePath").unwrap_or_default();
                let clean_base = base_path.trim_start_matches(r"\\?\");
                if !clean_base.is_empty() {
                    let candidate = PathBuf::from(clean_base).join("ext4.vhdx");
                    if candidate.is_file() {
                        if distro_name.to_lowercase().contains("docker") {
                            push_disk(
                                &mut docker_vhdx,
                                format!("Docker WSL ({})", distro_name),
                                candidate,
                            );
                        } else {
                            push_disk(&mut wsl_vhdx, format!("WSL2 ({})", distro_name), candidate);
                        }
                    }
                }
            }
        }
    }

    docker_vhdx.sort_by(|a, b| b["size_bytes"].as_u64().cmp(&a["size_bytes"].as_u64()));
    wsl_vhdx.sort_by(|a, b| b["size_bytes"].as_u64().cmp(&a["size_bytes"].as_u64()));
    (docker_vhdx, wsl_vhdx)
}

fn dir_size_bytes_capped(path: &Path, max_files: usize) -> u64 {
    let mut total = 0u64;
    let mut count = 0usize;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if count >= max_files {
            break;
        }
        let Ok((entries, _partial)) = read_dir_fast(&dir) else {
            continue;
        };
        for entry in entries {
            if count >= max_files {
                break;
            }
            if (entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                continue;
            }
            if entry.is_dir() {
                stack.push(dir.join(&entry.file_name));
            } else {
                total = total.saturating_add(entry.size);
                count += 1;
            }
        }
    }
    total
}

fn run_git_in(repo: &Path, args: &[&str]) -> Option<String> {
    let out = crate::project_guard::run_git_output(repo, args)?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

fn discover_git_repos_bounded(
    cancel: Option<&std::sync::atomic::AtomicBool>,
    deadline: std::time::Instant,
) -> (Vec<PathBuf>, bool) {
    use std::sync::atomic::Ordering;
    let mut found: Vec<PathBuf> = Vec::new();
    let mut truncated = false;
    let skip_dirs: HashSet<&str> = [
        "windows",
        "program files",
        "program files (x86)",
        "programdata",
        "$recycle.bin",
        "system volume information",
        "node_modules",
        "target",
        ".cargo",
        ".nuget",
        "appdata",
        "__pycache__",
        ".venv",
        "venv",
        "dist",
        "build",
    ]
    .into_iter()
    .collect();

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(profile) = env::var("USERPROFILE") {
        roots.push(PathBuf::from(profile));
    }
    for (root, _, _, _) in get_fixed_drives() {
        if !root.eq_ignore_ascii_case("C:\\") {
            roots.push(PathBuf::from(root));
        }
    }

    let mut stack: Vec<(PathBuf, usize)> = roots.into_iter().map(|r| (r, 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            truncated = true;
            break;
        }
        if std::time::Instant::now() >= deadline {
            truncated = true;
            break;
        }
        if depth > 4 || found.len() >= 150 {
            if found.len() >= 150 {
                truncated = true;
            }
            continue;
        }
        let Ok((entries, _partial)) = read_dir_fast(&dir) else {
            continue;
        };
        for entry in entries {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire))
                || std::time::Instant::now() >= deadline
            {
                truncated = true;
                break;
            }
            if (entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                continue;
            }
            let name = entry.file_name.to_string_lossy();
            if name.eq_ignore_ascii_case(".git") {
                if entry.is_dir() {
                    found.push(dir.clone());
                }
                continue;
            }
            if entry.is_dir() && !name.starts_with('.') {
                let lower = name.to_lowercase();
                if !skip_dirs.contains(lower.as_str()) {
                    stack.push((dir.join(&entry.file_name), depth + 1));
                }
            }
        }
    }
    (found, truncated)
}

/// Issue #120: read-only Git object/LFS footprint for one repo. `count_objects` is the stdout of
/// `git count-objects -v`. Only sizes are measured and `git ...` maintenance commands are
/// *recommended*; nothing under `.git/` is ever deleted or modified by ATLAS.
pub(super) fn git_maintenance_entry(repo: &Path, count_objects: Option<&str>) -> Option<Value> {
    let git_dir = repo.join(".git");
    if !git_dir.is_dir() {
        return None; // worktree/submodule `.git` file: the owning repo reports it
    }
    let bytes = |p: PathBuf| crate::cleaners::dir_stats_bounded(&p, 200_000).0;
    let (pack_bytes, lfs_bytes) = (
        bytes(git_dir.join("objects").join("pack")),
        bytes(git_dir.join("lfs").join("objects")),
    );
    let stat = |key: &str| {
        count_objects
            .and_then(|s| {
                s.lines().find_map(|l| {
                    l.strip_prefix(key)?
                        .strip_prefix(':')?
                        .trim()
                        .parse::<u64>()
                        .ok()
                })
            })
            .unwrap_or(0)
    };
    let loose_objects = stat("count");
    let mut cmds: Vec<&str> = Vec::new();
    if loose_objects >= 1000 || stat("garbage") > 0 {
        cmds.push("git gc");
    }
    if pack_bytes >= 500 * 1024 * 1024 {
        cmds.push("git repack -a -d --depth=250 --window=250");
    }
    if lfs_bytes > 0 {
        cmds.push("git lfs prune");
    }
    Some(json!({
        "repo_path": repo.to_string_lossy(),
        "git_dir_bytes": bytes(git_dir),
        "pack_bytes": pack_bytes,
        "loose_objects": loose_objects,
        "lfs_bytes": lfs_bytes,
        "recommended_cmds": cmds,
    }))
}

/// Native Rust Git repositories, worktrees, AI workspaces, and dev package cache collector.
/// Gracefully skips git commands if `git.exe` is not installed.
pub fn collect_git_and_dev(data_dir: &Path, on_log: &impl Fn(String)) -> Result<(), String> {
    collect_git_and_dev_cancelable(data_dir, None, on_log)
}

/// Cancellable, parallel, deadline-bounded Git & dev environment collector (B07, A32, B17).
pub fn collect_git_and_dev_cancelable(
    data_dir: &Path,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    on_log: &impl Fn(String),
) -> Result<(), String> {
    // Run on a dedicated 4-thread I/O pool so concurrent 20-thread `walk_dir` storage scans
    // never starve Git repo discovery/status subprocesses behind 750k directory tasks.
    if let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(4).build() {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::scope(|s| {
            let worker = s.spawn(move || {
                let emit = |msg: String| {
                    let _ = tx.send(msg);
                };
                pool.install(|| collect_git_and_dev_inner(data_dir, cancel, &emit))
            });
            while let Ok(line) = rx.recv() {
                on_log(line);
            }
            worker
                .join()
                .unwrap_or_else(|_| Err("Git collector worker panicked".to_string()))
        })
    } else {
        collect_git_and_dev_inner(data_dir, cancel, on_log)
    }
}

fn collect_git_and_dev_inner(
    data_dir: &Path,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    on_log: &impl Fn(String),
) -> Result<(), String> {
    use rayon::prelude::*;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    const GIT_AUDIT_DEADLINE: Duration = Duration::from_secs(45);
    let is_cancelled = || cancel.is_some_and(|c| c.load(Ordering::Acquire));
    if is_cancelled() {
        return Err("Git collector cancelled by user".to_string());
    }

    let _ = ensure_data_dirs(data_dir);
    let now = Utc::now().to_rfc3339();
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let audit_started = Instant::now();
    let audit_deadline = audit_started + GIT_AUDIT_DEADLINE;

    let git_available = run_cmd_quiet("git", &["--version"]).is_some();
    let mut repos: Vec<Value> = Vec::new();
    let mut all_worktrees: Vec<Value> = Vec::new();
    let mut remote_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut git_maintenance: Vec<Value> = Vec::new();
    let mut discovery_truncated = false;
    let skipped_repos = std::sync::atomic::AtomicUsize::new(0);

    if git_available {
        on_log("[RUST] Discovering Git repositories & worktrees...".to_string());
        let t_disc = Instant::now();
        let (repo_paths, disc_trunc) = discover_git_repos_bounded(cancel, audit_deadline);
        let disc_s = t_disc.elapsed().as_secs_f64();
        let repo_cnt = repo_paths.len();
        discovery_truncated = disc_trunc;

        struct RepoAuditOut {
            repo_json: Value,
            worktrees: Vec<Value>,
            primary_remote_pair: Option<(String, String)>,
            maintenance: Option<Value>,
        }

        let audited: Vec<RepoAuditOut> = repo_paths
            .into_par_iter()
            .filter_map(|rpath| {
                if is_cancelled() || Instant::now() >= audit_deadline {
                    skipped_repos.fetch_add(1, Ordering::Relaxed);
                    return None;
                }
                let rstr = rpath.to_string_lossy().to_string();
                let name = rpath
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| rstr.clone());
                let maintenance = git_maintenance_entry(
                    &rpath,
                    run_git_in(&rpath, &["count-objects", "-v"]).as_deref(),
                );
                let total_mb = fmt_mb(dir_size_bytes_capped(&rpath, 8000));
                let git_dir_mb = fmt_mb(dir_size_bytes_capped(&rpath.join(".git"), 4000));

                let branch = run_git_in(&rpath, &["rev-parse", "--abbrev-ref", "HEAD"])
                    .unwrap_or_else(|| "HEAD".to_string());
                let detached = branch == "HEAD";

                let mut remotes: serde_json::Map<String, Value> = serde_json::Map::new();
                let mut primary_remote: Option<String> = None;
                if let Some(rem_out) = run_git_in(&rpath, &["remote", "-v"]) {
                    for ln in rem_out.lines() {
                        let parts: Vec<&str> = ln.split_whitespace().collect();
                        if parts.len() >= 2 && !remotes.contains_key(parts[0]) {
                            if primary_remote.is_none() {
                                primary_remote = Some(parts[1].to_string());
                            }
                            remotes.insert(parts[0].to_string(), json!(parts[1]));
                        }
                    }
                }
                let primary_remote_pair = primary_remote.as_ref().map(|prem| {
                    (
                        prem.to_lowercase().trim_end_matches(".git").to_string(),
                        rstr.clone(),
                    )
                });

                // A32: Require a successful `git status --porcelain` before declaring clean.
                // `run_git_output` automatically prepends `--no-optional-locks --literal-pathspecs`.
                let mut uncommitted = 0u64;
                let mut untracked = 0u64;
                let status_verified = match run_git_in(&rpath, &["status", "--porcelain"]) {
                        Some(st_out) => {
                            for ln in st_out.lines() {
                                if ln.starts_with("??") {
                                    untracked += 1;
                                } else if !ln.trim().is_empty() {
                                    uncommitted += 1;
                                }
                            }
                            true
                        }
                        None => false,
                    };

                // Combine timestamp + subject into a single `git log -1` call (B07).
                let (last_commit_iso, days_since_commit, last_commit_msg) =
                    match run_git_in(&rpath, &["log", "-1", "--format=%ct%n%s"]) {
                        Some(out) => {
                            let mut lines = out.lines();
                            let ts_opt = lines.next().and_then(|s| s.trim().parse::<u64>().ok());
                            let msg = lines.next().unwrap_or_default().to_string();
                            match ts_opt {
                                Some(ts) => {
                                    let iso = DateTime::<Utc>::from_timestamp(ts as i64, 0)
                                        .map(|d| d.to_rfc3339())
                                        .unwrap_or_default();
                                    let days = now_ts.saturating_sub(ts) / 86400;
                                    (Some(iso), Some(days), msg)
                                }
                                None => (None, None, msg),
                            }
                        }
                        None => (None, None, String::new()),
                    };

                let stash_count = run_git_in(&rpath, &["stash", "list"])
                    .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
                    .unwrap_or(0);

                let local_branches: Vec<String> =
                    run_git_in(&rpath, &["branch", "--format=%(refname:short)"])
                        .map(|s| {
                            s.lines()
                                .map(|l| l.trim().to_string())
                                .filter(|l| !l.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();

                let merged_branches: Vec<String> = run_git_in(&rpath, &["branch", "--merged"])
                    .map(|s| filter_safe_merged_branches(&s, &branch))
                    .unwrap_or_default();
                let is_clean_working_tree = status_verified && uncommitted == 0 && untracked == 0;
                let safe_prunable_merged_branches: Vec<String> = if is_clean_working_tree {
                    merged_branches.clone()
                } else {
                    Vec::new()
                };
                let merged_set: HashSet<&str> =
                    merged_branches.iter().map(|s| s.as_str()).collect();

                // Worktrees
                let mut repo_wts: Vec<Value> = Vec::new();
                if let Some(wt_out) = run_git_in(&rpath, &["worktree", "list", "--porcelain"]) {
                    for (idx, blk) in wt_out.split("\n\n").enumerate() {
                        if is_cancelled() || audit_started.elapsed() >= GIT_AUDIT_DEADLINE {
                            break;
                        }
                        let mut wt_path = String::new();
                        let mut head = String::new();
                        let mut wt_branch = String::new();
                        let mut wt_detached = false;
                        let mut locked = false;
                        let mut prunable = false;

                        for ln in blk.lines() {
                            if let Some(rest) = ln.strip_prefix("worktree ") {
                                wt_path = rest.trim().to_string();
                            } else if let Some(rest) = ln.strip_prefix("HEAD ") {
                                head = rest.trim().chars().take(10).collect();
                            } else if let Some(rest) = ln.strip_prefix("branch ") {
                                wt_branch = rest.trim().replace("refs/heads/", "");
                            } else if ln.trim() == "detached" {
                                wt_detached = true;
                            } else if ln.starts_with("locked") {
                                locked = true;
                            } else if ln.starts_with("prunable") {
                                prunable = true;
                            }
                        }
                        if wt_path.is_empty() {
                            continue;
                        }
                        let is_primary = idx == 0;
                        let meta_res = fs::symlink_metadata(&wt_path);
                        let exists = meta_res.is_ok();
                        let path_missing = meta_res
                            .as_ref()
                            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
                        let (mut wt_size_mb, mut wt_dirty, mut wt_untracked) =
                            (total_mb, uncommitted, untracked);
                        let mut wt_status_verified = status_verified;
                        let mut status = "Active";
                        let mut rec = "Retain (Primary worktree)";
                        let mut is_merged = false;

                        if !is_primary {
                            wt_dirty = 0;
                            wt_untracked = 0;
                            if path_missing || prunable {
                                wt_size_mb = 0.0;
                                wt_status_verified = false;
                                status = "Missing / Orphaned";
                                rec = "Candidate for metadata prune (requires approval)";
                            } else if !exists {
                                wt_size_mb = 0.0;
                                wt_status_verified = false;
                                status = "Unverified (Path Inaccessible)";
                                rec = "Inspect manually — worktree path could not be queried";
                            } else {
                                let wp = Path::new(&wt_path);
                                wt_size_mb = fmt_mb(dir_size_bytes_capped(wp, 5000));
                                wt_status_verified =
                                    match run_git_in(wp, &["status", "--porcelain"]) {
                                        Some(wst) => {
                                            for sl in wst.lines() {
                                                if sl.starts_with("??") {
                                                    wt_untracked += 1;
                                                } else if !sl.trim().is_empty() {
                                                    wt_dirty += 1;
                                                }
                                            }
                                            true
                                        }
                                        None => false,
                                    };
                                is_merged = !wt_branch.is_empty()
                                    && merged_set.contains(wt_branch.as_str());
                                if !wt_status_verified {
                                    status = "Unverified (Git Status Failed)";
                                    rec = "Inspect manually — git status check failed; refusing to mark clean";
                                } else if wt_dirty > 0 || wt_untracked > 0 {
                                    status = "Dirty (Uncommitted Work)";
                                    rec = "PROTECT — Contains uncommitted/untracked changes; inspect before touching";
                                } else if locked {
                                    status = "Locked";
                                    rec = "Investigate — Worktree is explicitly locked";
                                } else if is_merged {
                                    status = "Completed (Merged)";
                                    rec = "Safe removal candidate (branch already merged, clean working tree) — requires approval";
                                } else {
                                    status = "Active";
                                    rec = "Retain — Active secondary worktree";
                                }
                            }
                        }

                        repo_wts.push(json!({
                            "repo_name": name,
                            "repo_root": rstr,
                            "path": wt_path,
                            "head": head,
                            "branch": wt_branch,
                            "detached": wt_detached,
                            "locked": locked,
                            "prunable": prunable,
                            "is_primary": is_primary,
                            "exists": exists,
                            "size_mb": wt_size_mb,
                            "dirty_changes": wt_dirty,
                            "untracked_files": wt_untracked,
                            "status_verified": wt_status_verified,
                            "is_merged": is_merged,
                            "status": status,
                            "recommendation": rec,
                        }));
                    }
                }

                let activity = if !status_verified {
                    "Unverified (Git Status Failed)"
                } else if uncommitted > 0 || untracked > 0 {
                    "Active (Uncommitted/Unpushed Work)"
                } else if days_since_commit.map(|d| d <= 30).unwrap_or(false) {
                    "Active"
                } else if days_since_commit.map(|d| d <= 180).unwrap_or(false) {
                    "Moderate"
                } else if days_since_commit.map(|d| d > 180).unwrap_or(false) {
                    "Inactive / Archive Candidate"
                } else {
                    "Empty / Unknown"
                };

                let wt_cnt = repo_wts.len();
                let repo_json = json!({
                    "name": name,
                    "path": rstr,
                    "total_mb": total_mb,
                    "git_dir_mb": git_dir_mb,
                    "remotes": remotes,
                    "primary_remote": primary_remote,
                    "current_branch": branch,
                    "detached_head": detached,
                    "last_commit_date": last_commit_iso,
                    "last_commit_message": last_commit_msg,
                    "days_since_commit": days_since_commit,
                    "status_verified": status_verified,
                    "uncommitted_changes": uncommitted,
                    "untracked_files": untracked,
                    "unpushed_commits": Value::Null,
                    "local_branches_count": local_branches.len(),
                    "local_branches": local_branches.into_iter().take(30).collect::<Vec<_>>(),
                    "merged_branches_count": merged_branches.len(),
                    "merged_branches": merged_branches.into_iter().take(20).collect::<Vec<_>>(),
                    "is_clean_working_tree": is_clean_working_tree,
                    "safe_prunable_merged_branches_count": safe_prunable_merged_branches.len(),
                    "safe_prunable_merged_branches": safe_prunable_merged_branches
                        .into_iter()
                        .take(20)
                        .collect::<Vec<_>>(),
                    "stale_branches_count": 0,
                    "stale_branches": [],
                    "gone_upstream_count": 0,
                    "stash_count": stash_count,
                    "tag_count": 0,
                    "submodules_count": 0,
                    "has_lfs": false,
                    "worktrees_count": wt_cnt,
                    "activity_status": activity,
                });

                Some(RepoAuditOut {
                    repo_json,
                    worktrees: repo_wts,
                    primary_remote_pair,
                    maintenance,
                })
            })
            .collect();

        if is_cancelled() {
            return Err("Git collector cancelled by user".to_string());
        }
        if crate::scanner::perf_trace_enabled() {
            on_log(format!(
                "[PERF] git_dev_repos: discover={:.3}s (repos={}) total_git_phase={:.3}s",
                disc_s,
                repo_cnt,
                audit_started.elapsed().as_secs_f64()
            ));
        }

        for item in audited {
            if let Some(m) = item.maintenance {
                git_maintenance.push(m);
            }
            if let Some((k, p)) = item.primary_remote_pair {
                remote_map.entry(k).or_default().push(p);
            }
            all_worktrees.extend(item.worktrees);
            repos.push(item.repo_json);
        }
    } else {
        on_log(
            "[RUST] git.exe not found in PATH â€” skipping Git repository inspection gracefully."
                .to_string(),
        );
    }

    repos.sort_by(|a, b| {
        b["total_mb"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["total_mb"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let duplicate_clones: Vec<Value> = remote_map
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .map(|(remote, paths)| json!({"remote": remote, "count": paths.len(), "paths": paths}))
        .collect();

    let total_repo_gb = round_dp(
        repos
            .iter()
            .map(|r| r["total_mb"].as_f64().unwrap_or(0.0))
            .sum::<f64>()
            / 1024.0,
        3,
    );
    let dirty_repos = repos
        .iter()
        .filter(|r| {
            r["uncommitted_changes"].as_u64().unwrap_or(0) > 0
                || r["untracked_files"].as_u64().unwrap_or(0) > 0
        })
        .count();
    let total_merged: u64 = repos
        .iter()
        .map(|r| r["merged_branches_count"].as_u64().unwrap_or(0))
        .sum();
    let total_safe_prunable_merged: u64 = repos
        .iter()
        .map(|r| {
            r["safe_prunable_merged_branches_count"]
                .as_u64()
                .unwrap_or(0)
        })
        .sum();
    let total_stashes: u64 = repos
        .iter()
        .map(|r| r["stash_count"].as_u64().unwrap_or(0))
        .sum();
    let inactive_repos = repos
        .iter()
        .filter(|r| {
            r["activity_status"]
                .as_str()
                .unwrap_or("")
                .contains("Inactive")
        })
        .count();

    let incomplete_count = skipped_repos.load(Ordering::Relaxed);
    let truncated = discovery_truncated || incomplete_count > 0;

    let git_out = json!({
        "generated_at": now,
        "summary": {
            "total_repositories": repos.len(),
            "total_storage_gb": total_repo_gb,
            "dirty_repositories": dirty_repos,
            "unpushed_repositories": 0,
            "total_stale_branches": 0,
            "total_merged_branches": total_merged,
            "total_safe_prunable_merged_branches": total_safe_prunable_merged,
            "total_gone_upstream_branches": 0,
            "total_stashes": total_stashes,
            "duplicate_clones_count": duplicate_clones.len(),
            "inactive_repos_count": inactive_repos,
            "truncated": truncated,
            "incomplete_count": incomplete_count,
        },
        "repositories": repos,
        "duplicate_clones": duplicate_clones,
        "git_maintenance": git_maintenance,
    });
    atomic_write_json(&data_dir.join("git_repos.json"), &git_out)
        .map_err(|e| format!("Failed to write git_repos.json: {}", e))?;

    let secondary_wts: Vec<&Value> = all_worktrees
        .iter()
        .filter(|w| !w["is_primary"].as_bool().unwrap_or(true))
        .collect();
    let inactive_wts = secondary_wts
        .iter()
        .filter(|w| {
            matches!(
                w["status"].as_str().unwrap_or(""),
                "Inactive / Abandoned" | "Completed (Merged)" | "Missing / Orphaned"
            )
        })
        .count();
    let dirty_sec_wts = secondary_wts
        .iter()
        .filter(|w| {
            w["dirty_changes"].as_u64().unwrap_or(0) > 0
                || w["untracked_files"].as_u64().unwrap_or(0) > 0
        })
        .count();
    let sec_mb = round_dp(
        secondary_wts
            .iter()
            .map(|w| w["size_mb"].as_f64().unwrap_or(0.0))
            .sum(),
        2,
    );

    let wt_out = json!({
        "generated_at": now,
        "summary": {
            "total_worktrees": all_worktrees.len(),
            "secondary_worktrees": secondary_wts.len(),
            "inactive_or_completed_worktrees": inactive_wts,
            "dirty_secondary_worktrees": dirty_sec_wts,
            "secondary_storage_mb": sec_mb,
        },
        "worktrees": all_worktrees,
    });
    atomic_write_json(&data_dir.join("worktrees.json"), &wt_out)
        .map_err(|e| format!("Failed to write worktrees.json: {}", e))?;

    // AI workspaces
    let home = PathBuf::from(env::var("USERPROFILE").unwrap_or_else(|_| ".".to_string()));
    let ai_targets = [
        (
            "Antigravity Scratch Projects",
            home.join(".gemini").join("antigravity").join("scratch"),
            "Scratch / Prototypes",
        ),
        (
            "Antigravity Brain & Artifacts",
            home.join(".gemini").join("antigravity").join("brain"),
            "AI Sessions & Artifacts",
        ),
        (
            "Gemini Config & Skills",
            home.join(".gemini"),
            "Gemini / Antigravity Root",
        ),
        (
            "Shared Agent Skills",
            home.join(".agents"),
            "AI Agent Skills",
        ),
        ("Claude Code Home", home.join(".claude"), "Claude Code"),
        ("Codex Home", home.join(".codex"), "OpenAI Codex"),
        ("Cursor Config", home.join(".cursor"), "Cursor IDE"),
        (
            "VS Code Extensions & Config",
            home.join(".vscode"),
            "VS Code",
        ),
        (
            "VS Code AppData Cache",
            home.join("AppData").join("Roaming").join("Code"),
            "VS Code AppData",
        ),
        (
            "Cursor AppData",
            home.join("AppData").join("Roaming").join("Cursor"),
            "Cursor AppData",
        ),
        (
            "Antigravity AppData",
            home.join("AppData").join("Roaming").join("Antigravity"),
            "Antigravity AppData",
        ),
    ];
    let existing_ai_targets: Vec<(&str, PathBuf, &str)> = ai_targets
        .into_iter()
        .filter(|(_, path, _)| path.exists())
        .collect();
    let ai_measured: Vec<(Value, u64)> = existing_ai_targets
        .into_par_iter()
        .filter_map(|(label, path, kind)| {
            if is_cancelled() {
                return None;
            }
            let sz = dir_size_bytes_capped(&path, 20000);
            let items_count = read_dir_fast(&path)
                .map(|(entries, _)| entries.len())
                .unwrap_or(0);
            let counted = if kind != "Gemini / Antigravity Root" {
                sz
            } else {
                0
            };
            Some((
                json!({
                    "name": label,
                    "kind": kind,
                    "path": path.to_string_lossy().to_string(),
                    "size_bytes": sz,
                    "size_mb": fmt_mb(sz),
                    "size_gb": fmt_gb(sz),
                    "items_count": items_count,
                }),
                counted,
            ))
        })
        .collect();
    if is_cancelled() {
        return Err("Git collector cancelled by user".to_string());
    }
    let mut workspaces: Vec<Value> = Vec::with_capacity(ai_measured.len());
    let mut total_ai_bytes = 0u64;
    for (val, counted) in ai_measured {
        total_ai_bytes += counted;
        workspaces.push(val);
    }

    let scratch_root = home.join(".gemini").join("antigravity").join("scratch");
    let scratch_dirs: Vec<(String, PathBuf, u64)> = read_dir_fast(&scratch_root)
        .map(|(entries, _)| {
            entries
                .into_iter()
                .filter(|e| e.is_dir() && (e.attributes & FILE_ATTRIBUTE_REPARSE_POINT) == 0)
                .map(|e| {
                    let nm = e.file_name.to_string_lossy().to_string();
                    let p = scratch_root.join(&e.file_name);
                    (nm, p, e.mtime_unix)
                })
                .collect()
        })
        .unwrap_or_default();
    let mut scratch_projects: Vec<Value> = scratch_dirs
        .into_par_iter()
        .filter_map(|(nm, p, mt_raw)| {
            if is_cancelled() {
                return None;
            }
            let sz = dir_size_bytes_capped(&p, 10000);
            let mt = if mt_raw > 0 { mt_raw } else { now_ts };
            let age_d = now_ts.saturating_sub(mt) / 86400;
            let iso = DateTime::<Utc>::from_timestamp(mt as i64, 0)
                .map(|d| d.to_rfc3339())
                .unwrap_or_default();
            let st = if age_d <= 14 {
                "Active"
            } else if age_d <= 60 {
                "Review Required"
            } else {
                "Abandoned Candidate"
            };
            Some(json!({
                "name": nm,
                "path": p.to_string_lossy().to_string(),
                "size_mb": fmt_mb(sz),
                "age_days": age_d,
                "last_modified": iso,
                "is_git_repo": p.join(".git").exists(),
                "status": st,
            }))
        })
        .collect();
    if is_cancelled() {
        return Err("Git collector cancelled by user".to_string());
    }
    scratch_projects.sort_by(|a, b| {
        b["size_mb"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["size_mb"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let ai_out = json!({
        "generated_at": now,
        "workspaces": workspaces,
        "scratch_projects": scratch_projects,
        "total_ai_workspace_gb": fmt_gb(total_ai_bytes),
    });
    atomic_write_json(&data_dir.join("ai_workspaces.json"), &ai_out)
        .map_err(|e| format!("Failed to write ai_workspaces.json: {}", e))?;

    // Dev package & AI model caches
    let cache_specs = [
        (
            "npm cache",
            home.join("AppData").join("Local").join("npm-cache"),
            "Reproducible",
        ),
        (
            "pnpm store",
            home.join("AppData")
                .join("Local")
                .join("pnpm")
                .join("store"),
            "Reproducible",
        ),
        (
            "Yarn cache",
            home.join("AppData")
                .join("Local")
                .join("Yarn")
                .join("Cache"),
            "Reproducible",
        ),
        (
            "pip cache",
            home.join("AppData").join("Local").join("pip").join("cache"),
            "Reproducible",
        ),
        (
            "uv cache",
            home.join("AppData").join("Local").join("uv").join("cache"),
            "Reproducible",
        ),
        (
            "Bun cache",
            home.join(".bun").join("install").join("cache"),
            "Reproducible",
        ),
        (
            "Cargo registry cache",
            home.join(".cargo").join("registry"),
            "Reproducible",
        ),
        (
            "NuGet packages cache",
            home.join(".nuget").join("packages"),
            "Reproducible",
        ),
        (
            "Gradle cache",
            home.join(".gradle").join("caches"),
            "Reproducible",
        ),
        (
            "HuggingFace Hub cache",
            home.join(".cache").join("huggingface"),
            "Reproducible (Large AI Models)",
        ),
        (
            "Ollama models",
            home.join(".ollama").join("models"),
            "Reproducible (Large AI Models)",
        ),
        (
            "PyTorch cache",
            home.join(".cache").join("torch"),
            "Reproducible",
        ),
        (
            "Playwright browsers",
            home.join("AppData").join("Local").join("ms-playwright"),
            "Reproducible",
        ),
    ];
    let existing_caches: Vec<(&str, PathBuf, &str)> = cache_specs
        .into_iter()
        .filter(|(_, path, _)| path.exists())
        .collect();
    let ((cache_measured, docker_cli_present), wsl_cli_present) = rayon::join(
        || {
            rayon::join(
                || {
                    existing_caches
                        .into_par_iter()
                        .filter_map(|(name, path, repro)| {
                            if is_cancelled() {
                                return None;
                            }
                            let sz = dir_size_bytes_capped(&path, 25000);
                            Some((
                                json!({
                                    "name": name,
                                    "path": path.to_string_lossy().to_string(),
                                    "size_bytes": sz,
                                    "size_mb": fmt_mb(sz),
                                    "size_gb": fmt_gb(sz),
                                    "reproducibility": repro,
                                }),
                                sz,
                            ))
                        })
                        .collect::<Vec<_>>()
                },
                || !is_cancelled() && run_cmd_quiet("docker", &["--version"]).is_some(),
            )
        },
        || {
            if is_cancelled() {
                false
            } else {
                let wsl_exe = crate::platform::resolve_system32_exe("wsl.exe");
                run_cmd_quiet(&wsl_exe, &["--version"]).is_some()
            }
        },
    );
    if is_cancelled() {
        return Err("Git collector cancelled by user".to_string());
    }
    let mut caches: Vec<Value> = Vec::with_capacity(cache_measured.len());
    let mut total_cache_bytes = 0u64;
    for (val, sz) in cache_measured {
        total_cache_bytes += sz;
        caches.push(val);
    }
    caches.sort_by(|a, b| b["size_bytes"].as_u64().cmp(&a["size_bytes"].as_u64()));

    let local_app_data = env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home.join("AppData").join("Local"));
    let (docker_vhdx, wsl_vhdx) = detect_docker_and_wsl_vhdx(&local_app_data);
    let docker_vhdx_bytes: u64 = docker_vhdx
        .iter()
        .filter_map(|v| v["size_bytes"].as_u64())
        .sum();
    let wsl_vhdx_bytes: u64 = wsl_vhdx
        .iter()
        .filter_map(|v| v["size_bytes"].as_u64())
        .sum();
    let mut all_vhdx: Vec<Value> = Vec::with_capacity(docker_vhdx.len() + wsl_vhdx.len());
    all_vhdx.extend(docker_vhdx.iter().cloned());
    all_vhdx.extend(wsl_vhdx.iter().cloned());
    all_vhdx.sort_by(|a, b| b["size_bytes"].as_u64().cmp(&a["size_bytes"].as_u64()));

    let dev_out = json!({
        "generated_at": now,
        "package_and_model_caches": caches,
        "total_reproducible_caches_gb": fmt_gb(total_cache_bytes),
        "docker": {
            "available": docker_cli_present || !docker_vhdx.is_empty(),
            "running": false,
            "summary": [],
            "vhdx_files": docker_vhdx,
            "total_vhdx_gb": fmt_gb(docker_vhdx_bytes),
            "note": "Read-only VHDX disk size inspection (Docker/WSL2 virtual disks)",
        },
        "wsl": {
            "available": wsl_cli_present || !wsl_vhdx.is_empty(),
            "distros": wsl_vhdx,
            "total_vhdx_gb": fmt_gb(wsl_vhdx_bytes),
        },
        "virtual_disks": {
            "total_count": all_vhdx.len(),
            "total_gb": fmt_gb(docker_vhdx_bytes + wsl_vhdx_bytes),
            "disks": all_vhdx,
        },
    });
    atomic_write_json(&data_dir.join("dev_dependencies.json"), &dev_out)
        .map_err(|e| format!("Failed to write dev_dependencies.json: {}", e))?;

    on_log(format!(
        "[RUST] Git & Dev audit complete: {} repos, {} secondary worktrees, {:.2} GB dev caches.",
        repos.len(),
        secondary_wts.len(),
        fmt_gb(total_cache_bytes)
    ));
    Ok(())
}

#[cfg(test)]
mod p4_git_maintenance_tests {
    use super::*;

    fn files(p: &Path) -> Vec<PathBuf> {
        let mut v = Vec::new();
        let mut st = vec![p.to_path_buf()];
        while let Some(d) = st.pop() {
            for e in fs::read_dir(d).unwrap().flatten() {
                v.push(e.path());
                if e.path().is_dir() {
                    st.push(e.path());
                }
            }
        }
        v.sort();
        v
    }

    #[test]
    fn issue_120_sizes_packs_and_lfs_without_touching_git_dir() {
        let repo = std::env::temp_dir().join(format!("atlas_p4git_{}", std::process::id()));
        let _ = fs::remove_dir_all(&repo);
        let git = repo.join(".git");
        fs::create_dir_all(git.join("objects").join("pack")).unwrap();
        fs::create_dir_all(git.join("lfs").join("objects").join("aa").join("bb")).unwrap();
        fs::write(
            git.join("objects").join("pack").join("p.pack"),
            vec![1u8; 1000],
        )
        .unwrap();
        fs::write(
            git.join("lfs")
                .join("objects")
                .join("aa")
                .join("bb")
                .join("blob"),
            vec![2u8; 500],
        )
        .unwrap();
        fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let before = files(&repo);

        let out = "count: 2500\nsize: 10\nin-pack: 3\npacks: 1\nsize-pack: 1\nprune-packable: 0\ngarbage: 0\nsize-garbage: 0\n";
        let v = git_maintenance_entry(&repo, Some(out)).unwrap();
        assert_eq!(v["pack_bytes"], 1000);
        assert_eq!(v["lfs_bytes"], 500);
        assert_eq!(v["loose_objects"], 2500);
        assert_eq!(v["git_dir_bytes"], 1000 + 500 + 21);
        assert_eq!(v["recommended_cmds"], json!(["git gc", "git lfs prune"]));
        assert_eq!(files(&repo), before, "zero .git/ deletion or creation");
        assert_eq!(
            fs::read(git.join("objects").join("pack").join("p.pack"))
                .unwrap()
                .len(),
            1000
        );

        // git missing/failed => still sized, no commands guessed from absent data.
        let v = git_maintenance_entry(&repo, None).unwrap();
        assert_eq!(v["loose_objects"], 0);
        assert_eq!(v["recommended_cmds"], json!(["git lfs prune"]));

        // `.git` as a file (linked worktree) is skipped.
        let wt = repo.join("wt");
        fs::create_dir_all(&wt).unwrap();
        fs::write(wt.join(".git"), "gitdir: ../.git/worktrees/wt").unwrap();
        assert!(git_maintenance_entry(&wt, None).is_none());
        let _ = fs::remove_dir_all(&repo);
    }
}

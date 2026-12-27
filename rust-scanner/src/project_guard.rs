//! WS4 — Project- and git-aware guard.
//!
//! Enforces two safety invariants before any path is recycled or a git worktree is removed:
//!
//! 1. **Git work-tree protection**:
//!    - `.git` metadata itself (or anything inside `.git/`) is always blocked.
//!    - For any path inside a git work tree:
//!      - Untracked non-ignored files are blocked (`git_untracked_file`).
//!      - Subtrees with uncommitted changes (`git status --porcelain`) are blocked
//!        (`git_uncommitted_changes`).
//!      - Repos with unpushed commits (`git rev-list --count @{u}..HEAD` > 0, or no upstream
//!        configured while commits exist) are blocked (`git_unpushed_commits`).
//!    - **Exact semantics for gitignored build-artifact directories** (e.g. `node_modules`,
//!      `target`, `.next`, `dist`, `build`, `.venv`, `__pycache__`, Gradle/Unity/Unreal
//!      intermediates):
//!      - If the target is a build-artifact directory (or inside one) AND git reports it as
//!        ignored (`git check-ignore -q`), it is NOT falsely blocked as an untracked file and
//!        is NOT blocked solely for lacking a remote upstream.
//!      - However, if tracked files inside that directory have uncommitted changes
//!        (`git status --porcelain -- <rel>` is non-empty), it IS still blocked.
//!      - Otherwise, it is governed by Rule 2 (project source age guard): it is allowed only
//!        when the project's newest source file mtime is older than `min_project_age_days`.
//!
//! 2. **Build-artifact project age guard**:
//!    - Build-artifact directories (`node_modules`, `target`, `.next`, `dist`, `build`,
//!      `.venv`, `__pycache__`, Gradle `.gradle`/`build`, Unity `Library`/`Temp`/`Obj`,
//!      Unreal `Intermediate`/`DerivedDataCache`/`Binaries`/`Saved`) may only be cleaned
//!      when the owning project's newest source file mtime is older than `N` days
//!      (default: 14, configurable via `<data_dir>/settings.json` or `ProjectGuardConfig`).
//!
//! 3. **Safe git worktree removal**:
//!    - Validates that `repo` and `wt_path` are absolute paths, do not start with `-`,
//!      and that `wt_path` is a secondary worktree reported by `git worktree list --porcelain`
//!      for `repo`.
//!    - Executes `git worktree remove` strictly WITHOUT `--force`.

use crate::paths::resolve_data_dir_path;
use crate::safety::{
    canonicalize_with_winapi, check_path_syntactic, normalize_path_lower, BlockReason,
};
use std::fs;
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Default minimum age (in days) of a project's newest source file before build artifacts
/// can be cleaned.
pub const DEFAULT_MIN_PROJECT_AGE_DAYS: u64 = 14;

/// Fail-closed cap on entries visited when scanning a project's source tree for newest mtime.
pub const MAX_PROJECT_SCAN_ENTRIES: usize = 50_000;

/// Fail-closed timeout when scanning a project's source tree for newest mtime.
pub const MAX_PROJECT_SCAN_DURATION: Duration = Duration::from_secs(5);

/// Bounded timeout for spawned `git` subprocesses to prevent hangs on huge repos or prompts.
pub const GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(8);

/// Unambiguous build-artifact directory names (matched case-insensitively on Windows).
/// Note: `.gradle` is intentionally NOT unconditional here because `%USERPROFILE%\.gradle`
/// is the global Gradle cache home rather than a project build directory; `.gradle` is
/// matched only when a sibling Gradle project file (`build.gradle*` / `settings.gradle*`) exists.
const PRIMARY_BUILD_ARTIFACT_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".next",
    "dist",
    "build",
    ".venv",
    "__pycache__",
    "intermediate",
    "deriveddatacache",
];

/// Unity intermediate directory names (only treated as build artifacts when sibling
/// `Assets/` and `ProjectSettings/` directories exist in the project root).
const UNITY_INTERMEDIATE_DIRS: &[&str] = &["library", "temp", "obj"];

/// Unreal Engine intermediate directory names (only treated as build artifacts when a
/// sibling `*.uproject` file exists in the project root; `Intermediate` and
/// `DerivedDataCache` are also covered by `PRIMARY_BUILD_ARTIFACT_DIRS`).
const UNREAL_INTERMEDIATE_DIRS: &[&str] =
    &["intermediate", "deriveddatacache", "binaries", "saved"];

/// Configuration for the project- and git-aware guard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectGuardConfig {
    pub min_project_age_days: u64,
}

impl Default for ProjectGuardConfig {
    fn default() -> Self {
        Self {
            min_project_age_days: DEFAULT_MIN_PROJECT_AGE_DAYS,
        }
    }
}

impl ProjectGuardConfig {
    /// Loads `min_project_age_days` from `<data_dir>/settings.json` if present,
    /// falling back to `DEFAULT_MIN_PROJECT_AGE_DAYS` (14).
    pub fn from_settings(data_dir: Option<&Path>) -> Self {
        let dir = data_dir
            .map(Path::to_path_buf)
            .unwrap_or_else(|| resolve_data_dir_path(false));
        let days = crate::settings::load_settings(&dir).min_project_age_days;
        Self {
            min_project_age_days: days,
        }
    }
}

/// Bilingual (English + Arabic) human-readable block reason produced by WS4 guards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardBlockReason {
    pub code: &'static str,
    pub message_en: String,
    pub message_ar: String,
    pub offending_path: Option<PathBuf>,
}

impl GuardBlockReason {
    pub fn new(
        code: &'static str,
        message_en: impl Into<String>,
        message_ar: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message_en: message_en.into(),
            message_ar: message_ar.into(),
            offending_path: None,
        }
    }

    pub fn with_offending_path(mut self, path: PathBuf) -> Self {
        self.offending_path = Some(path);
        self
    }

    /// Converts into `safety::BlockReason` carrying both English and Arabic human-readable text.
    pub fn to_block_reason(&self) -> BlockReason {
        let br = BlockReason::new(
            self.code,
            format!("{} | {}", self.message_en, self.message_ar),
        );
        match &self.offending_path {
            Some(p) => br.with_offending_path(p.to_string_lossy().to_string()),
            None => br,
        }
    }
}

/// Identified build-artifact context for a target path.
#[derive(Clone, Debug)]
pub struct BuildArtifactContext {
    pub project_root: PathBuf,
    pub artifact_dir: PathBuf,
    pub artifact_name: String,
}

/// Convenience hook invoked by `safety::check_deletable_with_context`.
pub fn check_path_for_safety(
    canonical_path: &Path,
    data_dir: Option<&Path>,
    min_project_age_days_override: Option<u64>,
) -> Result<(), BlockReason> {
    let config = match min_project_age_days_override {
        Some(days) => ProjectGuardConfig {
            min_project_age_days: days,
        },
        None => ProjectGuardConfig::from_settings(data_dir),
    };
    check_path_guard(canonical_path, &config).map_err(|r| r.to_block_reason())
}

/// Primary WS4 guard entry point. Checks both git work-tree rules and build-artifact project age.
pub fn check_path_guard(
    canonical_path: &Path,
    config: &ProjectGuardConfig,
) -> Result<(), GuardBlockReason> {
    // 1. Always protect `.git` metadata itself, anything inside `.git/`, or a Git repo root itself.
    if is_or_inside_git_dir(canonical_path)
        || (canonical_path.is_dir() && canonical_path.join(".git").exists())
    {
        let off = if canonical_path.is_dir() && canonical_path.join(".git").exists() {
            canonical_path.join(".git")
        } else {
            canonical_path.to_path_buf()
        };
        return Err(GuardBlockReason::new(
            "git_metadata_protected",
            "Git repository metadata (.git) is protected and cannot be recycled",
            "بيانات مستودع Git (.git) محمية ولا يمكن نقلها إلى سلة المحذوفات",
        )
        .with_offending_path(off));
    }

    // 2. Check whether this path is (or is inside) a build-artifact directory.
    let artifact_ctx = find_build_artifact_context(canonical_path);

    // 3. Check git work-tree rules if inside a git repository.
    if let Some(git_root_hint) = find_nearest_git_root_hint(canonical_path) {
        check_git_worktree(canonical_path, &git_root_hint, artifact_ctx.as_ref())?;
    }

    // 4. Enforce build-artifact project age guard (applies both inside and outside git repos).
    if let Some(ref ctx) = artifact_ctx {
        check_project_age(
            &ctx.project_root,
            &ctx.artifact_name,
            config.min_project_age_days,
        )?;
    }

    Ok(())
}

/// Returns true if any component of `path` is `.git` (case-insensitive).
fn is_or_inside_git_dir(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(name) => name.to_string_lossy().eq_ignore_ascii_case(".git"),
        _ => false,
    })
}

/// Walks ancestors of `path` looking for a directory containing a `.git` entry (dir or file).
fn find_nearest_git_root_hint(path: &Path) -> Option<PathBuf> {
    let mut cur = if path.is_dir() {
        Some(path)
    } else {
        path.parent()
    };
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

const COMMAND_LIMIT: u64 = 4 * 1024 * 1024;
fn bounded_command_output(reader: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(COMMAND_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= COMMAND_LIMIT).then_some(bytes)
}

#[test]
fn command_output_rejects_overflow_instead_of_truncating() {
    assert_eq!(bounded_command_output(&b"ok"[..]).unwrap(), b"ok");
    assert!(bounded_command_output(std::io::repeat(1)).is_none());
}

/// Runs a prepared `Command` with a strict timeout, draining stdout/stderr concurrently
/// to avoid pipe-buffer deadlocks. If the process exceeds `timeout`, it is killed and
/// `None` is returned (fail-closed).
pub(crate) fn run_command_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
) -> Option<std::process::Output> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

    // Untrusted or large worktrees must not grow either captured stream
    // without bound. An overflow or read failure invalidates the whole result.
    let stdout_pipe = child.stdout.take()?;
    let stderr_pipe = child.stderr.take()?;
    let stdout_thread = std::thread::spawn(move || bounded_command_output(stdout_pipe));
    let stderr_thread = std::thread::spawn(move || bounded_command_output(stderr_pipe));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };

    while !stdout_thread.is_finished() || !stderr_thread.is_finished() {
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let stdout = stdout_thread.join().ok()??;
    let stderr = stderr_thread.join().ok()??;
    Some(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

pub(crate) fn run_git_output(repo_dir: &Path, args: &[&str]) -> Option<std::process::Output> {
    let mut cmd = Command::new("git");
    // `--literal-pathspecs` prevents `[id]` / `[...slug]` (Next.js/SvelteKit/Astro routes) from
    // being interpreted as glob character classes in `git status`. `git check-ignore` explicitly
    // rejects `--literal-pathspecs` (exit 128) and already matches paths literally.
    if args.first().copied() == Some("status") {
        cmd.arg("--no-optional-locks").arg("--literal-pathspecs");
    }
    // Disable fsmonitor/ssh hooks on untrusted repos.
    cmd.arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-c")
        .arg("core.sshCommand=false")
        .arg("-C")
        .arg(repo_dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .creation_flags(CREATE_NO_WINDOW);
    run_command_with_timeout(&mut cmd, GIT_COMMAND_TIMEOUT)
}

/// Resolves the canonical git work-tree root for `probe_dir` via `git rev-parse --show-toplevel`.
fn resolve_git_toplevel(probe_dir: &Path) -> Option<PathBuf> {
    let out = run_git_output(probe_dir, &["rev-parse", "--show-toplevel"])?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if raw.is_empty() {
        return None;
    }
    let candidate = PathBuf::from(&raw);
    canonicalize_with_winapi(&candidate)
        .ok()
        .or(Some(candidate))
}

/// Computes a git-friendly forward-slash relative path from `repo_root` to `target`.
/// Returns `"."` when `target` is the repo root itself.
fn git_relative_path(repo_root: &Path, target: &Path) -> Option<String> {
    let root_norm = normalize_path_lower(&repo_root.to_string_lossy());
    let target_norm = normalize_path_lower(&target.to_string_lossy());
    if target_norm == root_norm {
        return Some(".".to_string());
    }
    let prefix = format!("{}\\", root_norm);
    if !target_norm.starts_with(&prefix) {
        return None;
    }
    // Preserve original casing from `target` after stripping the matching prefix length in segments.
    let root_comp_count = repo_root.components().count();
    let rel_comps: Vec<String> = target
        .components()
        .skip(root_comp_count)
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    if rel_comps.is_empty() {
        Some(".".to_string())
    } else {
        Some(rel_comps.join("/"))
    }
}

/// Returns true if `git check-ignore -q -- <rel_path>` exits with 0.
fn is_git_ignored(repo_root: &Path, rel_path: &str) -> bool {
    if rel_path == "." {
        return false;
    }
    run_git_output(repo_root, &["check-ignore", "-q", "--", rel_path])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Enforces WS4 Rule 1 for a path inside a git work tree.
fn check_git_worktree(
    canonical_path: &Path,
    git_root_hint: &Path,
    artifact_ctx: Option<&BuildArtifactContext>,
) -> Result<(), GuardBlockReason> {
    let probe_dir = if canonical_path.is_dir() {
        canonical_path
    } else {
        canonical_path.parent().unwrap_or(git_root_hint)
    };

    let repo_root = resolve_git_toplevel(probe_dir).ok_or_else(|| {
        GuardBlockReason::new(
            "git_status_unavailable",
            "Path is inside a Git repository, but Git status could not be verified (fail-closed)",
            "المسار داخل مستودع Git، ولكن تعذر التحقق من حالة Git (إيقاف آمن)",
        )
    })?;

    let rel_path = git_relative_path(&repo_root, canonical_path).unwrap_or_else(|| ".".to_string());

    // Check if target is a gitignored build-artifact directory (or inside one).
    let is_ignored_build_artifact = artifact_ctx.is_some() && is_git_ignored(&repo_root, &rel_path);

    if is_ignored_build_artifact {
        // Still block if any tracked file inside this build-artifact dir has uncommitted changes.
        let status_out = run_git_output(
            &repo_root,
            &[
                "status",
                "--porcelain",
                "--untracked-files=no",
                "--",
                &rel_path,
            ],
        )
        .ok_or_else(|| {
            GuardBlockReason::new(
                "git_status_unavailable",
                "Could not verify Git status for build-artifact subtree (fail-closed)",
                "تعذر التحقق من حالة Git لمجلد البناء (إيقاف آمن)",
            )
        })?;
        if !status_out.status.success() {
            return Err(GuardBlockReason::new(
                "git_status_unavailable",
                "Git status check failed for build-artifact subtree (fail-closed)",
                "فشل فحص حالة Git لمجلد البناء (إيقاف آمن)",
            ));
        }
        let stdout = String::from_utf8_lossy(&status_out.stdout);
        if !stdout.trim().is_empty() {
            return Err(GuardBlockReason::new(
                "git_uncommitted_changes",
                "Git working tree has uncommitted tracked changes inside this directory — commit or stash before cleaning",
                "شجرة عمل Git تحتوي على تغييرات غير مُسجَّلة داخل هذا المجلد — احفظها أو قم بعمل commit قبل التنظيف",
            ));
        }
        // Gitignored build artifact with no dirty tracked files: defer to Rule 2 (project age guard).
        return Ok(());
    }

    // 1. Check `git status --porcelain --untracked-files=all --ignored=matching -- <rel_path>`
    let status_out = run_git_output(
        &repo_root,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignored=matching",
            "--",
            &rel_path,
        ],
    )
    .ok_or_else(|| {
        GuardBlockReason::new(
            "git_status_unavailable",
            "Could not run `git status` to verify working tree safety (fail-closed)",
            "تعذر تشغيل `git status` للتحقق من أمان شجرة العمل (إيقاف آمن)",
        )
    })?;

    if !status_out.status.success() {
        return Err(GuardBlockReason::new(
            "git_status_unavailable",
            "Git status check failed for this repository (fail-closed)",
            "فشل فحص حالة Git لهذا المستودع (إيقاف آمن)",
        ));
    }

    let status_text = String::from_utf8_lossy(&status_out.stdout);
    let mut has_uncommitted = false;
    let mut has_untracked = false;
    let mut has_ignored = false;
    let mut first_uncommitted: Option<PathBuf> = None;
    let mut first_untracked: Option<PathBuf> = None;
    let mut first_ignored: Option<PathBuf> = None;
    for line in status_text.lines() {
        if line.len() < 3 {
            continue;
        }
        let resolved_rel = parse_porcelain_rel_path(line).map(|rel| repo_root.join(rel));
        if line.starts_with("!! ") {
            has_ignored = true;
            if first_ignored.is_none() {
                first_ignored = resolved_rel;
            }
        } else if line.starts_with("?? ") {
            has_untracked = true;
            if first_untracked.is_none() {
                first_untracked = resolved_rel;
            }
        } else {
            has_uncommitted = true;
            if first_uncommitted.is_none() {
                first_uncommitted = resolved_rel;
            }
        }
    }

    if has_uncommitted {
        let off = first_uncommitted.unwrap_or_else(|| canonical_path.to_path_buf());
        return Err(GuardBlockReason::new(
            "git_uncommitted_changes",
            "Git working tree has uncommitted changes in this path — commit or stash before cleaning",
            "شجرة عمل Git تحتوي على تغييرات غير مُسجَّلة في هذا المسار — احفظها أو قم بعمل commit قبل التنظيف",
        )
        .with_offending_path(off));
    }

    if has_untracked {
        let off = first_untracked.unwrap_or_else(|| canonical_path.to_path_buf());
        let (en, ar) = if canonical_path.is_dir() {
            (
                "Directory contains untracked, non-ignored files in a Git repository — commit, ignore, or move them first",
                "المجلد يحتوي على ملفات غير متتبعة وغير مستثناة في مستودع Git — قم بحفظها أو استثنائها أولاً",
            )
        } else {
            (
                "File is untracked and not ignored in a Git repository — commit, ignore, or move it first",
                "الملف غير متتبع وغير مستثنى في مستودع Git — قم بحفظه أو استثنائه أولاً",
            )
        };
        return Err(GuardBlockReason::new("git_untracked_file", en, ar).with_offending_path(off));
    }

    if has_ignored {
        let off = first_ignored.unwrap_or_else(|| canonical_path.to_path_buf());
        return Err(GuardBlockReason::new(
            "git_ignored_user_file",
            "Path contains gitignored non-build-artifact file(s) (e.g. .env, secrets, local DB) in a Git repository — back up or move them before cleaning",
            "المسار يحتوي على ملفات مستثناة في Git ليست من ملفات البناء (مثل .env أو قواعد بيانات محلية) — انسخها أو انقلها قبل التنظيف",
        )
        .with_offending_path(off));
    }

    // 2. Check unpushed commits (`git rev-list --count @{u}..HEAD` > 0, or no upstream while commits exist)
    check_git_unpushed_commits(&repo_root)?;

    Ok(())
}

fn parse_porcelain_rel_path(line: &str) -> Option<&str> {
    let raw = line.get(3..).unwrap_or("").trim();
    let rel = raw
        .rsplit_once(" -> ")
        .map(|(_, d)| d)
        .unwrap_or(raw)
        .trim()
        .trim_matches('"');
    if rel.is_empty() {
        None
    } else {
        Some(rel)
    }
}

fn check_git_unpushed_commits(repo_root: &Path) -> Result<(), GuardBlockReason> {
    let upstream_out = run_git_output(repo_root, &["rev-list", "--count", "@{u}..HEAD"])
        .ok_or_else(|| {
            GuardBlockReason::new(
                "git_status_unavailable",
                "Could not verify unpushed Git commits (fail-closed)",
                "تعذر التحقق من الالتزامات غير المدفوعة في Git (إيقاف آمن)",
            )
        })?;

    if upstream_out.status.success() {
        let count_str = String::from_utf8_lossy(&upstream_out.stdout)
            .trim()
            .to_string();
        let count: u64 = count_str.parse().unwrap_or(1);
        if count > 0 {
            return Err(GuardBlockReason::new(
                "git_unpushed_commits",
                format!(
                    "Git repository has {} unpushed commit(s) ahead of upstream — push before cleaning",
                    count
                ),
                format!(
                    "مستودع Git يحتوي على {} التزام(ات) غير مدفوعة إلى الفرع البعيد — ادفع التغييرات قبل التنظيف",
                    count
                ),
            ));
        }
        return Ok(());
    }

    // No upstream configured: check if any commits exist on HEAD.
    let head_out =
        run_git_output(repo_root, &["rev-list", "--count", "HEAD"]).ok_or_else(|| {
            GuardBlockReason::new(
                "git_status_unavailable",
                "Could not verify local Git commit history (fail-closed)",
                "تعذر التحقق من سجل التزامات Git المحلية (إيقاف آمن)",
            )
        })?;

    if head_out.status.success() {
        let count_str = String::from_utf8_lossy(&head_out.stdout).trim().to_string();
        let count: u64 = count_str.parse().unwrap_or(1);
        if count > 0 {
            return Err(GuardBlockReason::new(
                "git_unpushed_commits",
                format!(
                    "Git repository has {} local commit(s) with no upstream remote configured — push or set upstream before cleaning",
                    count
                ),
                format!(
                    "مستودع Git يحتوي على {} التزام(ات) محلية بدون فرع بعيد (upstream) — ادفع التغييرات قبل التنظيف",
                    count
                ),
            ));
        }
        return Ok(());
    }

    // Fail closed if `git rev-list --count HEAD` failed (e.g. corrupt refs, dubious ownership,
    // permission error) UNLESS we can affirmatively prove this is an empty unborn repository
    // with zero commits across all refs.
    let all_out =
        run_git_output(repo_root, &["rev-list", "--all", "--count"]).ok_or_else(|| {
            GuardBlockReason::new(
                "git_status_unavailable",
                "Could not verify local Git commit history (fail-closed)",
                "تعذر التحقق من سجل التزامات Git المحلية (إيقاف آمن)",
            )
        })?;
    if !all_out.status.success() {
        return Err(GuardBlockReason::new(
            "git_status_unavailable",
            "Git commit history check failed (fail-closed)",
            "فشل فحص سجل التزامات Git (إيقاف آمن)",
        ));
    }
    let total_commits: u64 = String::from_utf8_lossy(&all_out.stdout)
        .trim()
        .parse()
        .unwrap_or(1);
    if total_commits > 0 {
        return Err(GuardBlockReason::new(
            "git_unpushed_commits",
            format!(
                "Git repository has {} local commit(s) with no verifiable upstream (fail-closed)",
                total_commits
            ),
            format!(
                "مستودع Git يحتوي على {} التزام(ات) محلية بدون فرع بعيد موثق (إيقاف آمن)",
                total_commits
            ),
        ));
    }

    Ok(())
}

/// Checks if `dir` is a Unity project root (contains both `Assets/` and `ProjectSettings/`).
fn is_unity_project_root(dir: &Path) -> bool {
    dir.join("Assets").is_dir() && dir.join("ProjectSettings").is_dir()
}

/// Checks if `dir` is an Unreal Engine project root (contains a `*.uproject` file).
fn is_unreal_project_root(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    for entry in rd.flatten().take(256) {
        if let Some(ext) = entry.path().extension() {
            if ext.to_string_lossy().eq_ignore_ascii_case("uproject") {
                return true;
            }
        }
    }
    false
}

/// Checks if `dir` is a Gradle project root (contains `build.gradle`, `build.gradle.kts`,
/// `settings.gradle`, or `settings.gradle.kts`). Prevents `%USERPROFILE%\.gradle\caches`
/// from being misclassified as a project build dir whose `project_root` is `%USERPROFILE%`.
fn is_gradle_project_root(dir: &Path) -> bool {
    const GRADLE_MARKERS: &[&str] = &[
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
    ];
    GRADLE_MARKERS
        .iter()
        .any(|marker| dir.join(marker).is_file())
}

/// Returns true if `dir` is a recognized build-artifact directory given its parent project root.
pub fn is_build_artifact_dir(dir: &Path) -> bool {
    let Some(name_os) = dir.file_name() else {
        return false;
    };
    let name = name_os.to_string_lossy().to_lowercase();
    if PRIMARY_BUILD_ARTIFACT_DIRS.contains(&name.as_str()) {
        return true;
    }
    let Some(parent) = dir.parent() else {
        return false;
    };
    if name == ".gradle" && is_gradle_project_root(parent) {
        return true;
    }
    if UNITY_INTERMEDIATE_DIRS.contains(&name.as_str()) && is_unity_project_root(parent) {
        return true;
    }
    if UNREAL_INTERMEDIATE_DIRS.contains(&name.as_str()) && is_unreal_project_root(parent) {
        return true;
    }
    false
}

/// Finds the nearest build-artifact directory containing (or equal to) `canonical_path`.
pub fn find_build_artifact_context(canonical_path: &Path) -> Option<BuildArtifactContext> {
    let mut cur = Some(canonical_path);
    let mut depth = 0usize;
    while let Some(p) = cur {
        if depth > 16 {
            break;
        }
        if is_build_artifact_dir(p) {
            if let Some(project_root) = p.parent() {
                let artifact_name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "build artifact".to_string());
                return Some(BuildArtifactContext {
                    project_root: project_root.to_path_buf(),
                    artifact_dir: p.to_path_buf(),
                    artifact_name,
                });
            }
        }
        cur = p.parent();
        depth += 1;
    }
    None
}

/// Checks that the newest source file mtime in `project_root` (excluding VCS metadata and
/// build-artifact directories) is older than `min_age_days`.
pub fn check_project_age(
    project_root: &Path,
    artifact_name: &str,
    min_age_days: u64,
) -> Result<(), GuardBlockReason> {
    if min_age_days == 0 {
        return Ok(());
    }

    let now = SystemTime::now();
    let min_age = Duration::from_secs(min_age_days.saturating_mul(86_400));
    let cutoff = now.checked_sub(min_age).unwrap_or(UNIX_EPOCH);

    let start = Instant::now();
    let mut stack = vec![project_root.to_path_buf()];
    let mut entries_seen = 0usize;

    while let Some(cur) = stack.pop() {
        if start.elapsed() > MAX_PROJECT_SCAN_DURATION {
            return Err(GuardBlockReason::new(
                "project_age_scan_timeout",
                format!(
                    "Timed out verifying project source age for '{}' (fail-closed)",
                    artifact_name
                ),
                format!(
                    "انتهت مهلة التحقق من عمر ملفات المصدر للمشروع '{}' (إيقاف آمن)",
                    artifact_name
                ),
            ));
        }

        let rd = match fs::read_dir(&cur) {
            Ok(rd) => rd,
            Err(_) if cur == project_root => {
                return Err(GuardBlockReason::new(
                    "project_age_scan_unreadable",
                    format!(
                        "Cannot read project root to verify source age for '{}' (fail-closed)",
                        artifact_name
                    ),
                    format!(
                        "تعذر قراءة مجلد المشروع للتحقق من عمر '{}' (إيقاف آمن)",
                        artifact_name
                    ),
                ));
            }
            Err(_) => continue,
        };

        for entry_res in rd {
            entries_seen += 1;
            if entries_seen > MAX_PROJECT_SCAN_ENTRIES {
                return Err(GuardBlockReason::new(
                    "project_age_scan_cap",
                    format!(
                        "Project source tree too large to verify age for '{}' (fail-closed)",
                        artifact_name
                    ),
                    format!(
                        "شجرة ملفات المشروع كبيرة جدًا للتحقق من عمر '{}' (إيقاف آمن)",
                        artifact_name
                    ),
                ));
            }
            if entries_seen.is_multiple_of(2048) && start.elapsed() > MAX_PROJECT_SCAN_DURATION {
                return Err(GuardBlockReason::new(
                    "project_age_scan_timeout",
                    format!(
                        "Timed out verifying project source age for '{}' (fail-closed)",
                        artifact_name
                    ),
                    format!(
                        "انتهت مهلة التحقق من عمر ملفات المصدر للمشروع '{}' (إيقاف آمن)",
                        artifact_name
                    ),
                ));
            }

            let Ok(entry) = entry_res else {
                continue;
            };
            let child = entry.path();
            let Ok(meta) = fs::symlink_metadata(&child) else {
                continue;
            };

            // Do not follow reparse points / junctions during age scan.
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                continue;
            }

            if meta.is_dir() {
                let name_lower = entry.file_name().to_string_lossy().to_lowercase();
                if matches!(name_lower.as_str(), ".git" | ".hg" | ".svn") {
                    continue;
                }
                if is_build_artifact_dir(&child) {
                    continue;
                }
                stack.push(child);
            } else if meta.is_file() {
                if let Ok(mtime) = meta.modified() {
                    if mtime > cutoff {
                        let age_days = now
                            .duration_since(mtime)
                            .map(|d| d.as_secs() / 86_400)
                            .unwrap_or(0);
                        return Err(GuardBlockReason::new(
                            "project_too_fresh",
                            format!(
                                "Build artifact '{}' belongs to an active project (newest source file modified {} day(s) ago; must be older than {} days)",
                                artifact_name, age_days, min_age_days
                            ),
                            format!(
                                "مجلد البناء '{}' ينتمي لمشروع نشط (آخر تعديل لملف مصدر قبل {} يوم؛ يجب أن يكون أقدم من {} يومًا)",
                                artifact_name, age_days, min_age_days
                            ),
                        )
                        .with_offending_path(child));
                    }
                }
            }
        }
    }

    Ok(())
}

/// Lists all worktrees reported by `git -C <repo> worktree list --porcelain` in order.
/// The first entry is always the primary worktree; subsequent entries are secondary worktrees.
pub fn list_porcelain_worktrees(repo: &Path) -> Result<Vec<PathBuf>, GuardBlockReason> {
    let out = run_git_output(repo, &["worktree", "list", "--porcelain"]).ok_or_else(|| {
        GuardBlockReason::new(
            "git_worktree_list_failed",
            "Failed to run `git worktree list --porcelain` for repository",
            "فشل تشغيل `git worktree list --porcelain` للمستودع",
        )
    })?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(GuardBlockReason::new(
            "git_worktree_list_failed",
            format!("`git worktree list --porcelain` failed: {}", stderr),
            format!("فشل أمر `git worktree list --porcelain`: {}", stderr),
        ));
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut worktrees = Vec::new();
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("worktree ") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                worktrees.push(PathBuf::from(trimmed));
            }
        }
    }
    Ok(worktrees)
}

fn canonical_or_normalized_lower(path: &Path) -> String {
    let resolved = canonicalize_with_winapi(path).unwrap_or_else(|_| path.to_path_buf());
    normalize_path_lower(&resolved.to_string_lossy())
}

/// Validates that `wt_path` is a safe, absolute, non-flag-prefixed secondary worktree path
/// explicitly reported by `git -C <repo> worktree list --porcelain`.
pub fn validate_worktree_removal(repo: &str, wt_path: &str) -> Result<PathBuf, GuardBlockReason> {
    validate_worktree_removal_with_data_dir(repo, wt_path, None)
}

pub fn validate_worktree_removal_with_data_dir(
    repo: &str,
    wt_path: &str,
    data_dir: Option<&Path>,
) -> Result<PathBuf, GuardBlockReason> {
    let repo_t = repo.trim();
    let wt_t = wt_path.trim();

    if repo_t.is_empty() || repo_t.starts_with('-') {
        return Err(GuardBlockReason::new(
            "invalid_worktree_repo",
            "Invalid repository path for worktree removal (empty or flag-like argument blocked)",
            "مسار المستودع غير صالح لإزالة شجرة العمل (تم حظر المسار الفارغ أو الذي يبدأ بشرطة)",
        ));
    }

    if wt_t.is_empty() || wt_t.starts_with('-') {
        return Err(GuardBlockReason::new(
            "invalid_worktree_path",
            "Invalid worktree path (empty or `-`-prefixed argument blocked)",
            "مسار شجرة العمل غير صالح (تم حظر المسار الفارغ أو الذي يبدأ بشرطة `-`)",
        ));
    }

    let repo_path = Path::new(repo_t);
    let target_path = Path::new(wt_t);

    if !repo_path.is_absolute() {
        return Err(GuardBlockReason::new(
            "invalid_worktree_repo",
            "Repository path for worktree removal must be an absolute path",
            "يجب أن يكون مسار المستودع مسارًا مطلقًا لإزالة شجرة العمل",
        ));
    }

    if !target_path.is_absolute() {
        return Err(GuardBlockReason::new(
            "invalid_worktree_path",
            "Worktree path must be an absolute path",
            "يجب أن يكون مسار شجرة العمل مسارًا مطلقًا",
        ));
    }

    if let Some(reason) = check_path_syntactic(wt_t) {
        return Err(GuardBlockReason::new(
            "protected_worktree_path",
            format!("Blocked protected worktree path: {}", reason.message),
            format!("تم حظر مسار شجرة عمل محمي: {}", reason.message),
        ));
    }

    let listed = list_porcelain_worktrees(repo_path)?;
    if listed.is_empty() {
        return Err(GuardBlockReason::new(
            "worktree_not_listed",
            "Repository reported no Git worktrees",
            "لم يُبلغ المستودع عن أي أشجار عمل في Git",
        ));
    }

    let target_norm = canonical_or_normalized_lower(target_path);

    // First entry is the primary worktree; never allow removing it.
    let primary_norm = canonical_or_normalized_lower(&listed[0]);
    if target_norm == primary_norm {
        return Err(GuardBlockReason::new(
            "primary_worktree_protected",
            "Cannot remove the primary Git worktree",
            "لا يمكن إزالة شجرة العمل الرئيسية في Git",
        ));
    }

    // Target must match one of the secondary worktrees reported by `git worktree list --porcelain`.
    let matched_wt = listed
        .iter()
        .skip(1)
        .find(|wt| canonical_or_normalized_lower(wt) == target_norm)
        .cloned()
        .ok_or_else(|| {
            GuardBlockReason::new(
                "worktree_not_listed",
                "Worktree path is not reported by `git worktree list --porcelain` for this repository",
                "مسار شجرة العمل غير مدرج في مخرجات `git worktree list --porcelain` لهذا المستودع",
            )
        })?;

    // Reject if worktree root itself is a reparse point / junction.
    let wt_meta = fs::symlink_metadata(&matched_wt).map_err(|e| {
        GuardBlockReason::new(
            "worktree_inaccessible",
            format!("Cannot inspect secondary worktree: {}", e),
            format!("تعذر فحص شجرة العمل الثانوية: {}", e),
        )
    })?;
    if (wt_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        return Err(GuardBlockReason::new(
            "reparse_point",
            "Worktree path is a reparse point / junction and is blocked for safety",
            "مسار شجرة العمل عبارة عن وصلة نظام (reparse point) وتم حظره للأمان",
        ));
    }

    // Walk worktree tree to block protected assets (.rvt/.psd/.vhdx/.jks/.aider*), user exclusions,
    // embedded junctions, and nested `.git` submodules before `git worktree remove` permanently deletes it.
    let ctx = crate::safety::SafetyContext::for_data_dir(data_dir);
    if let Err(reason) = crate::safety::verify_worktree_tree_safe(&matched_wt, &ctx) {
        return Err(GuardBlockReason::new(
            reason.code,
            format!(
                "Worktree contains protected or excluded content (permanent removal blocked): {}",
                reason.message
            ),
            format!(
                "شجرة العمل تحتوي على محتوى محمي أو مستثنى (تم حظر الإزالة الدائمة): {}",
                reason.message
            ),
        ));
    }

    // Check for gitignored non-build-artifact files (e.g. .env, local DBs, secrets) that
    // `git worktree remove` would permanently destroy without sending to Recycle Bin.
    let ignored_out = run_git_output(
        &matched_wt,
        &[
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--ignored=matching",
        ],
    )
    .ok_or_else(|| {
        GuardBlockReason::new(
            "git_status_unavailable",
            "Could not verify gitignored files in worktree (fail-closed)",
            "تعذر التحقق من الملفات المستثناة داخل شجرة العمل (إيقاف آمن)",
        )
    })?;
    if !ignored_out.status.success() {
        return Err(GuardBlockReason::new(
            "git_status_unavailable",
            "Failed to inspect gitignored files in worktree (fail-closed)",
            "فشل فحص الملفات المستثناة داخل شجرة العمل (إيقاف آمن)",
        ));
    }
    for line in String::from_utf8_lossy(&ignored_out.stdout).lines() {
        if let Some(rel) = line.strip_prefix("!! ") {
            let rel_clean = rel.trim().trim_matches('"').trim_end_matches('/');
            let full = matched_wt.join(rel_clean.replace('/', "\\"));
            if find_build_artifact_context(&full).is_none() {
                return Err(GuardBlockReason::new(
                    "worktree_has_ignored_files",
                    format!(
                        "Worktree contains gitignored user file '{}' that `git worktree remove` would permanently delete — move or back it up first",
                        rel_clean
                    ),
                    format!(
                        "شجرة العمل تحتوي على ملف مستثنى '{}' سيحذفه Git نهائيًا — انقله أو انسخه أولاً",
                        rel_clean
                    ),
                ));
            }
        }
    }

    // Protect detached-HEAD worktrees whose HEAD commit is not reachable from any branch/remote ref.
    let sym =
        run_git_output(&matched_wt, &["symbolic-ref", "--quiet", "HEAD"]).ok_or_else(|| {
            GuardBlockReason::new(
                "git_status_unavailable",
                "Could not verify worktree HEAD state (fail-closed)",
                "تعذر التحقق من حالة HEAD في شجرة العمل (إيقاف آمن)",
            )
        })?;
    if !sym.status.success() {
        let refs_out = run_git_output(
            &matched_wt,
            &[
                "for-each-ref",
                "--contains=HEAD",
                "refs/heads",
                "refs/remotes",
            ],
        )
        .ok_or_else(|| {
            GuardBlockReason::new(
                "git_status_unavailable",
                "Could not verify reachability of detached HEAD commits (fail-closed)",
                "تعذر التحقق من وصول التزامات HEAD المنفصلة (إيقاف آمن)",
            )
        })?;
        if !refs_out.status.success() || String::from_utf8_lossy(&refs_out.stdout).trim().is_empty()
        {
            return Err(GuardBlockReason::new(
                "worktree_detached_unreferenced_commits",
                "Detached-HEAD worktree has commits not reachable from any branch or remote — create a branch before removing",
                "شجرة العمل في وضع detached HEAD وتحتوي على التزامات غير مرتبطة بأي فرع — أنشئ فرعًا قبل الإزالة",
            ));
        }
    }

    Ok(matched_wt)
}

/// Safely removes a secondary Git worktree via `git worktree remove` strictly WITHOUT `--force`,
/// after validating against `git worktree list --porcelain`.
pub fn remove_worktree_safely(repo: &str, wt_path: &str) -> Result<(), GuardBlockReason> {
    remove_worktree_safely_with_data_dir(repo, wt_path, None)
}

pub fn remove_worktree_safely_with_data_dir(
    repo: &str,
    wt_path: &str,
    data_dir: Option<&Path>,
) -> Result<(), GuardBlockReason> {
    let validated_wt = validate_worktree_removal_with_data_dir(repo, wt_path, data_dir)?;
    let validated_str = validated_wt.to_string_lossy().to_string();

    // Strictly NO `--force` / `-f` flag!
    let out = run_git_output(
        Path::new(repo.trim()),
        &["worktree", "remove", "--", &validated_str],
    )
    .ok_or_else(|| {
        GuardBlockReason::new(
            "git_worktree_remove_failed",
            "Failed or timed out executing `git worktree remove`",
            "فشل أو انتهت مهلة تنفيذ `git worktree remove`",
        )
    })?;

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(GuardBlockReason::new(
            "git_worktree_remove_failed",
            format!("`git worktree remove` refused or failed: {}", stderr),
            format!("رفض أو فشل أمر `git worktree remove`: {}", stderr),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::{check_deletable, check_deletable_with_context, SafetyContext};
    use std::env;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::OnceLock;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
    static PUSHED_REPO_TEMPLATE: OnceLock<PathBuf> = OnceLock::new();

    fn make_temp_dir(tag: &str) -> PathBuf {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "atlas_ws4_test_{}_{}_{}",
            tag,
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn copy_dir_recursive(src: &Path, dst: &Path) {
        fs::create_dir_all(dst).unwrap();
        for entry in fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let ty = entry.file_type().unwrap();
            let dst_path = dst.join(entry.file_name());
            if ty.is_dir() {
                copy_dir_recursive(&entry.path(), &dst_path);
            } else {
                fs::copy(entry.path(), &dst_path).unwrap();
            }
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} in {} failed:\nstdout: {}\nstderr: {}",
            args,
            dir.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Initializes ONE shared template repo with a relative bare remote (`../origin.git`)
    /// so every test can clone it via fast filesystem copy instead of spawning 8 git processes.
    fn shared_pushed_repo_template() -> &'static PathBuf {
        PUSHED_REPO_TEMPLATE.get_or_init(|| {
            let base = env::temp_dir().join(format!("atlas_ws4_template_{}", std::process::id()));
            let _ = fs::remove_dir_all(&base);
            let bare = base.join("origin.git");
            let repo = base.join("repo");
            fs::create_dir_all(&bare).unwrap();
            fs::create_dir_all(&repo).unwrap();

            git(&bare, &["init", "--bare"]);
            git(&repo, &["init", "-b", "main"]);
            git(&repo, &["remote", "add", "origin", "../origin.git"]);

            fs::create_dir_all(repo.join("src")).unwrap();
            fs::write(repo.join("src").join("lib.rs"), "pub fn hi() {}\n").unwrap();
            git(&repo, &["add", "."]);
            git(
                &repo,
                &[
                    "-c",
                    "user.email=test@atlas.local",
                    "-c",
                    "user.name=ATLAS Test",
                    "commit",
                    "-m",
                    "initial commit",
                ],
            );
            git(&repo, &["push", "-u", "origin", "main"]);
            base
        })
    }

    /// Clones the shared template pushed repo into an isolated per-test temp directory.
    fn init_pushed_repo(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let tpl = shared_pushed_repo_template();
        let base = make_temp_dir(tag);
        copy_dir_recursive(tpl, &base);
        let bare = base.join("origin.git");
        let repo = base.join("repo");
        (base, bare, repo)
    }

    /// Sets a file's last-write time to `days_ago` days in the past using `std::fs::File::set_modified`.
    fn set_mtime_days_ago(path: &Path, days_ago: u64) {
        let target_time = SystemTime::now()
            .checked_sub(Duration::from_secs(days_ago * 86_400))
            .unwrap();
        let f = fs::OpenOptions::new().write(true).open(path).unwrap();
        f.set_modified(target_time).unwrap();
    }

    fn assert_has_en_and_ar(msg: &str) {
        assert!(
            msg.chars().any(|c| c.is_ascii_alphabetic()),
            "Expected English text in block reason: {}",
            msg
        );
        assert!(
            msg.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)),
            "Expected Arabic text in block reason: {}",
            msg
        );
    }

    #[test]
    fn blocks_dirty_subtree_with_en_and_ar_reason() {
        let (base, _bare, repo) = init_pushed_repo("dirty_subtree");
        let tracked = repo.join("src").join("lib.rs");

        // Clean & pushed tracked file is allowed
        assert!(
            check_deletable(&tracked).is_ok(),
            "Clean pushed tracked file should be allowed"
        );

        // Modify file -> uncommitted change -> blocked with EN + AR reason
        fs::write(&tracked, "pub fn hi() { println!(\"dirty\"); }\n").unwrap();

        let err_file = check_deletable(&tracked).expect_err("Dirty file must be blocked");
        assert_eq!(err_file.code, "git_uncommitted_changes");
        assert_has_en_and_ar(&err_file.message);

        let err_dir =
            check_deletable(&repo.join("src")).expect_err("Dirty subtree must be blocked");
        assert_eq!(err_dir.code, "git_uncommitted_changes");
        assert_has_en_and_ar(&err_dir.message);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn blocks_unpushed_commits_and_no_upstream_repos() {
        // Case 1: repo with upstream and 1 unpushed commit
        let (base, _bare, repo) = init_pushed_repo("unpushed_commits");
        let tracked = repo.join("src").join("lib.rs");
        fs::write(&tracked, "pub fn hi() { let _ = 1; }\n").unwrap();
        git(
            &repo,
            &[
                "-c",
                "user.email=test@atlas.local",
                "-c",
                "user.name=ATLAS Test",
                "commit",
                "-am",
                "local unpushed commit",
            ],
        );

        let err = check_deletable(&tracked).expect_err("Unpushed commits must block recycling");
        assert_eq!(err.code, "git_unpushed_commits");
        assert_has_en_and_ar(&err.message);

        // Push -> now allowed
        git(&repo, &["push"]);
        assert!(check_deletable(&tracked).is_ok());

        // Case 2: local-only repo with commits and NO upstream remote (strip remote/tracking config)
        let _ = fs::remove_dir_all(repo.join(".git").join("refs").join("remotes"));
        fs::write(
            repo.join(".git").join("config"),
            "[core]\n\trepositoryformatversion = 0\n\tfilemode = false\n\tbare = false\n",
        )
        .unwrap();

        let err2 = check_deletable(&tracked)
            .expect_err("Repo with commits and no upstream must block recycling");
        assert_eq!(err2.code, "git_unpushed_commits");
        assert_has_en_and_ar(&err2.message);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn blocks_untracked_non_ignored_file() {
        let (base, _bare, repo) = init_pushed_repo("untracked_file");
        let untracked = repo.join("scratch_notes.txt");
        fs::write(&untracked, "important draft").unwrap();

        let err =
            check_deletable(&untracked).expect_err("Untracked non-ignored file must be blocked");
        assert_eq!(err.code, "git_untracked_file");
        assert_has_en_and_ar(&err.message);

        // Also deleting a parent directory containing an untracked file must be blocked
        let sub = repo.join("docs");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("draft.md"), "wip").unwrap();
        let err_dir =
            check_deletable(&sub).expect_err("Dir containing untracked file must be blocked");
        assert_eq!(err_dir.code, "git_untracked_file");
        assert_has_en_and_ar(&err_dir.message);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn blocks_fresh_project_build_artifacts_and_allows_stale_projects() {
        // Test 1: Git repo with gitignored `target` and `node_modules`
        let (base, _bare, repo) = init_pushed_repo("build_artifact_git");
        let src_file = repo.join("src").join("lib.rs");
        fs::write(repo.join(".gitignore"), "target/\nnode_modules/\n").unwrap();

        let target_dir = repo.join("target");
        let nm_dir = repo.join("node_modules");
        fs::create_dir_all(target_dir.join("debug")).unwrap();
        fs::write(target_dir.join("debug").join("app.bin"), b"binary").unwrap();
        fs::create_dir_all(nm_dir.join("pkg")).unwrap();
        fs::write(nm_dir.join("pkg").join("index.js"), b"module.exports={}").unwrap();

        // Fresh project (< 14 days): both `target` and `node_modules` MUST be blocked by age guard
        let err_target =
            check_deletable(&target_dir).expect_err("Fresh project target/ must be blocked");
        assert_eq!(err_target.code, "project_too_fresh");
        assert_has_en_and_ar(&err_target.message);

        let err_nm =
            check_deletable(&nm_dir).expect_err("Fresh project node_modules/ must be blocked");
        assert_eq!(err_nm.code, "project_too_fresh");
        assert_has_en_and_ar(&err_nm.message);

        // Age all source files (.gitignore and src/lib.rs) to 20 days ago (> 14 days)
        set_mtime_days_ago(&repo.join(".gitignore"), 20);
        set_mtime_days_ago(&src_file, 20);

        // Stale project (> 14 days): gitignored `target` and `node_modules` are now ALLOWED
        assert!(
            check_deletable(&target_dir).is_ok(),
            "Stale project (> 14 days) gitignored target/ should be allowed"
        );
        assert!(
            check_deletable(&nm_dir).is_ok(),
            "Stale project (> 14 days) gitignored node_modules/ should be allowed"
        );

        // Configurable threshold: if min_project_age_days is raised to 30, 20-day project is blocked again
        let ctx_30 = SafetyContext {
            min_project_age_days_override: Some(30),
            ..Default::default()
        };
        let err_30 = check_deletable_with_context(&target_dir, &ctx_30)
            .expect_err("20-day project must be blocked when threshold is 30 days");
        assert_eq!(err_30.code, "project_too_fresh");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn non_git_unity_and_unreal_build_artifacts_respect_project_age() {
        let root = make_temp_dir("unity_unreal_age");

        // Unity project
        let unity = root.join("MyUnityGame");
        fs::create_dir_all(unity.join("Assets")).unwrap();
        fs::create_dir_all(unity.join("ProjectSettings")).unwrap();
        fs::create_dir_all(unity.join("Library")).unwrap();
        let script = unity.join("Assets").join("Player.cs");
        fs::write(&script, "class Player {}").unwrap();
        fs::write(unity.join("Library").join("cache.dat"), b"cache").unwrap();

        let err_u = check_deletable(&unity.join("Library"))
            .expect_err("Fresh Unity Library/ must be blocked");
        assert_eq!(err_u.code, "project_too_fresh");

        set_mtime_days_ago(&script, 21);
        assert!(
            check_deletable(&unity.join("Library")).is_ok(),
            "Stale Unity Library/ should be allowed"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn worktree_removal_validates_porcelain_list_rejects_flags_and_never_forces() {
        let (base, _bare, repo) = init_pushed_repo("wt_remove");
        let wt_clean = base.join("wt-clean");
        let wt_dirty = base.join("wt-dirty");

        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feat/clean",
                &wt_clean.to_string_lossy(),
            ],
        );
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feat/dirty",
                &wt_dirty.to_string_lossy(),
            ],
        );

        let repo_str = repo.to_string_lossy().to_string();

        // 1. Reject `-`-prefixed args (flag injection)
        for bad in ["--force", "-f", "-v", "--delete"] {
            let err = validate_worktree_removal(&repo_str, bad)
                .expect_err("Flag-prefixed worktree arg must be rejected");
            assert_eq!(err.code, "invalid_worktree_path");
            assert_has_en_and_ar(&err.to_block_reason().message);
        }

        // 2. Reject relative paths
        let err_rel = validate_worktree_removal(&repo_str, "wt-clean")
            .expect_err("Relative worktree path must be rejected");
        assert_eq!(err_rel.code, "invalid_worktree_path");

        // 3. Reject arbitrary path not reported by `git worktree list --porcelain`
        let bogus = base.join("not-a-worktree");
        fs::create_dir_all(&bogus).unwrap();
        let err_unlisted = validate_worktree_removal(&repo_str, &bogus.to_string_lossy())
            .expect_err("Unlisted path must be rejected");
        assert_eq!(err_unlisted.code, "worktree_not_listed");
        assert_has_en_and_ar(&err_unlisted.to_block_reason().message);

        // 4. Reject primary worktree itself
        let err_primary = validate_worktree_removal(&repo_str, &repo_str)
            .expect_err("Primary worktree must be rejected");
        assert_eq!(err_primary.code, "primary_worktree_protected");

        // 5. Dirty secondary worktree: passes porcelain validation, but `remove_worktree_safely`
        //    MUST fail because `--force` is NEVER passed!
        fs::write(
            wt_dirty.join("src").join("lib.rs"),
            "dirty worktree change\n",
        )
        .unwrap();
        let err_dirty = remove_worktree_safely(&repo_str, &wt_dirty.to_string_lossy())
            .expect_err("Dirty worktree MUST NOT be force-removed");
        assert_eq!(err_dirty.code, "git_worktree_remove_failed");
        assert!(
            wt_dirty.exists(),
            "Dirty worktree directory must remain intact on disk"
        );

        // 6. Clean secondary worktree: validated and removed cleanly without `--force`
        remove_worktree_safely(&repo_str, &wt_clean.to_string_lossy())
            .expect("Clean secondary worktree should be removed safely");
        assert!(
            !wt_clean.exists(),
            "Clean secondary worktree should have been removed"
        );

        // Cleanup remaining dirty worktree so temp dir can be deleted
        let _ = Command::new("git")
            .args([
                "-C",
                &repo_str,
                "worktree",
                "remove",
                "--force",
                &wt_dirty.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn settings_json_configures_min_project_age_days_and_protects_git_dir() {
        let base = make_temp_dir("settings_and_gitdir");
        let data_dir = base.join("data");
        let proj = base.join("py_app");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(proj.join(".venv")).unwrap();
        let src = proj.join("app.py");
        fs::write(&src, "print('hi')\n").unwrap();
        fs::write(proj.join(".venv").join("pyvenv.cfg"), "home = /usr\n").unwrap();

        // Set source age to 10 days (blocked by default 14 days)
        set_mtime_days_ago(&src, 10);
        let err_default = check_deletable(&proj.join(".venv"))
            .expect_err("10-day project .venv must be blocked with default 14-day threshold");
        assert_eq!(err_default.code, "project_too_fresh");

        // Configure settings.json with build_artifact_min_age_days = 7 -> now allowed
        fs::write(
            data_dir.join("settings.json"),
            r#"{"build_artifact_min_age_days": 7}"#,
        )
        .unwrap();
        let ctx = SafetyContext {
            data_dir: Some(data_dir.clone()),
            ..Default::default()
        };
        assert!(
            check_deletable_with_context(&proj.join(".venv"), &ctx).is_ok(),
            "10-day project .venv should be allowed when settings.json sets threshold to 7 days"
        );

        // .git directory itself is strictly protected
        fs::create_dir_all(proj.join(".git")).unwrap();
        fs::write(proj.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let err_git_dir =
            check_deletable(&proj.join(".git")).expect_err(".git directory must always be blocked");
        assert_eq!(err_git_dir.code, "git_metadata_protected");
        assert_has_en_and_ar(&err_git_dir.message);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn execute_plan_items_enforces_worktree_validation_without_force() {
        use crate::action::{execute_plan_items, PlannedItem};

        let (base, _bare, repo) = init_pushed_repo("action_wt_exec");
        let repo_str = repo.to_string_lossy().to_string();
        let bogus = base.join("bogus-dir");
        fs::create_dir_all(&bogus).unwrap();

        let res = execute_plan_items(vec![
            PlannedItem {
                id: "WT-FLAG".to_string(),
                kind: "git_worktree_remove".to_string(),
                label: "flag".to_string(),
                target: format!("{}||--force", repo_str),
                size_mb: 0.0,
                reason: "test".to_string(),
                exists_live: true,
                blocked_reason: None,
                block_code: None,
                offending_path: None,
                remediation_hint: None,
                risk: "moderate".to_string(),
                category: "git".to_string(),
                excluded_by_rule: false,
                snapshot_size_bytes: None,
                snapshot_mtime_secs: None,
                duplicate_proof: None,
            },
            PlannedItem {
                id: "WT-UNLISTED".to_string(),
                kind: "git_worktree_remove".to_string(),
                label: "unlisted".to_string(),
                target: format!("{}||{}", repo_str, bogus.to_string_lossy()),
                size_mb: 0.0,
                reason: "test".to_string(),
                exists_live: true,
                blocked_reason: None,
                block_code: None,
                offending_path: None,
                remediation_hint: None,
                risk: "moderate".to_string(),
                category: "git".to_string(),
                excluded_by_rule: false,
                snapshot_size_bytes: None,
                snapshot_mtime_secs: None,
                duplicate_proof: None,
            },
        ]);

        assert_eq!(res["succeeded"].as_u64(), Some(0));
        assert_eq!(res["failed"].as_u64(), Some(2));
        assert!(bogus.exists(), "Unlisted dir must never be touched");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn command_timeout_kills_hanging_process_and_fails_closed() {
        // Re-enter only this test in a child. No network or shell is required.
        const CHILD: &str = "ATLAS_TEST_TIMEOUT_CHILD";
        if std::env::var_os(CHILD).is_some() {
            std::thread::sleep(Duration::from_secs(10));
            return;
        }
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "project_guard::tests::command_timeout_kills_hanging_process_and_fails_closed",
        ])
        .env(CHILD, "1")
        .creation_flags(CREATE_NO_WINDOW);
        let start = Instant::now();
        let out = run_command_with_timeout(&mut cmd, Duration::from_millis(150));
        assert!(
            out.is_none(),
            "Timed-out subprocess must return None (fail-closed)"
        );
        assert!(
            start.elapsed() >= Duration::from_millis(150),
            "child failed to start"
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "Timed-out subprocess must be killed promptly"
        );
    }

    #[test]
    fn non_zero_git_exit_fails_closed_for_corrupted_git_dir() {
        // A directory with a broken `.git` file causes git commands to exit non-zero.
        // Guard must fail-closed (`git_status_unavailable`) and refuse deletion.
        let base = make_temp_dir("corrupt_git_fail_closed");
        fs::write(base.join(".git"), "gitdir: /nonexistent/broken/path\n").unwrap();
        let target = base.join("important.txt");
        fs::write(&target, "data").unwrap();

        let status = run_git_output(&base, &["status", "--porcelain"]).expect("git must start");
        assert!(!status.status.success());
        // Check Git directly so a missing shell Recycle Bin cannot mask this assertion.
        let err = check_path_for_safety(&target, Some(&base), Some(14))
            .expect_err("Broken .git must fail closed");
        assert_eq!(err.code, "git_status_unavailable");
        assert_has_en_and_ar(&err.message);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn literal_pathspecs_protect_bracket_routes_and_gitignored_env_files() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let (base, _bare, repo) = init_pushed_repo("bracket_and_env");

        // 1. Next.js / SvelteKit style `[id]` folder with uncommitted untracked code
        let route_dir = repo.join("src").join("app").join("[id]");
        fs::create_dir_all(&route_dir).unwrap();
        let page = route_dir.join("page.tsx");
        fs::write(&page, "export default function Page() { return null; }\n").unwrap();

        let err_dir = check_path_for_safety(&route_dir, Some(&base), Some(14))
            .expect_err("Uncommitted/untracked files inside `[id]` folder MUST be blocked");
        assert_eq!(err_dir.code, "git_untracked_file");

        let err_page = check_path_for_safety(&page, Some(&base), Some(14))
            .expect_err("Untracked file inside `[id]` folder MUST be blocked");
        assert_eq!(err_page.code, "git_untracked_file");

        // 2. Gitignored non-build-artifact `.env` file in a clean pushed repo MUST be blocked
        fs::write(repo.join(".gitignore"), ".env\n").unwrap();
        git(&repo, &["add", ".gitignore"]);
        git(
            &repo,
            &[
                "-c",
                "user.email=test@atlas.local",
                "-c",
                "user.name=ATLAS Test",
                "commit",
                "-m",
                "ignore env",
            ],
        );
        git(&repo, &["push"]);

        let env_file = repo.join(".env");
        fs::write(&env_file, "SECRET_KEY=supersecret\n").unwrap();
        let err_env = check_path_for_safety(&env_file, Some(&base), Some(14))
            .expect_err("Gitignored non-build-artifact `.env` MUST be blocked");
        assert_eq!(err_env.code, "git_ignored_user_file");

        // 3. Repo root itself must be blocked even when clean and pushed
        let err_root = check_path_for_safety(&repo, Some(&base), Some(14))
            .expect_err("Git repo root itself must be blocked");
        assert_eq!(err_root.code, "git_metadata_protected");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn corrupt_head_fails_closed_instead_of_allowing_deletion() {
        let (base, _bare, repo) = init_pushed_repo("corrupt_head");
        let tracked = repo.join("src").join("lib.rs");
        // Remove remotes and corrupt HEAD ref so `git rev-list --count HEAD` fails non-zero
        let _ = fs::remove_dir_all(repo.join(".git").join("refs").join("remotes"));
        fs::write(
            repo.join(".git").join("HEAD"),
            "ref: refs/heads/missing_branch\n",
        )
        .unwrap();

        let err = check_git_unpushed_commits(&repo)
            .expect_err("Repo with local commits and broken/unborn HEAD must fail closed");
        assert!(
            matches!(err.code, "git_unpushed_commits" | "git_status_unavailable"),
            "unexpected code: {}",
            err.code
        );
        assert!(tracked.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn worktree_validation_blocks_gitignored_env_files() {
        let (base, _bare, repo) = init_pushed_repo("wt_ignored_env");
        fs::write(repo.join(".gitignore"), ".env\n").unwrap();
        git(&repo, &["add", ".gitignore"]);
        git(
            &repo,
            &[
                "-c",
                "user.email=test@atlas.local",
                "-c",
                "user.name=ATLAS Test",
                "commit",
                "-m",
                "add gitignore",
            ],
        );
        git(&repo, &["push"]);

        let wt = base.join("wt-env");
        git(
            &repo,
            &["worktree", "add", "-b", "feat/env", &wt.to_string_lossy()],
        );
        fs::write(wt.join(".env"), "API_TOKEN=keepme\n").unwrap();

        let err = validate_worktree_removal(&repo.to_string_lossy(), &wt.to_string_lossy())
            .expect_err("Worktree containing gitignored .env MUST be blocked");
        assert_eq!(err.code, "worktree_has_ignored_files");

        let _ = Command::new("git")
            .args([
                "-C",
                &repo.to_string_lossy(),
                "worktree",
                "remove",
                "--force",
                &wt.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn user_home_gradle_cache_is_not_treated_as_project_build_artifact() {
        let base = std::env::temp_dir().join(format!(
            "atlas_gradle_guard_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let fake_home = base.join("fake_home");
        let global_gradle_caches = fake_home.join(".gradle").join("caches");
        fs::create_dir_all(&global_gradle_caches).unwrap();
        // Simulate a fresh file in fake_home (like Desktop / Documents / NTUSER.DAT)
        fs::write(fake_home.join("fresh_doc.txt"), b"recent user activity").unwrap();
        fs::write(global_gradle_caches.join("artifact.bin"), b"cached jar").unwrap();

        assert!(
            !is_build_artifact_dir(&fake_home.join(".gradle")),
            "Global ~/.gradle without sibling Gradle project file must NOT be treated as a build artifact dir"
        );
        assert!(
            find_build_artifact_context(&global_gradle_caches).is_none(),
            "~/.gradle/caches must NOT resolve project_root = %USERPROFILE%"
        );
        assert!(
            check_path_guard(&global_gradle_caches, &ProjectGuardConfig::default()).is_ok(),
            "~/.gradle/caches must not be blocked by project_too_fresh on %USERPROFILE%"
        );

        // Contrast: a real Gradle project containing build.gradle.kts MUST still be guarded!
        let real_proj = base.join("my_gradle_app");
        let proj_gradle = real_proj.join(".gradle");
        fs::create_dir_all(&proj_gradle).unwrap();
        fs::write(real_proj.join("build.gradle.kts"), b"plugins { java }").unwrap();
        assert!(
            is_build_artifact_dir(&proj_gradle),
            "Project .gradle with sibling build.gradle.kts MUST be treated as build artifact dir"
        );
        let ctx = find_build_artifact_context(&proj_gradle)
            .expect("project .gradle must produce BuildArtifactContext");
        assert_eq!(ctx.project_root, real_proj);
        let err = check_path_guard(&proj_gradle, &ProjectGuardConfig::default())
            .expect_err("fresh Gradle project .gradle must be blocked by project_too_fresh");
        assert_eq!(err.code, "project_too_fresh");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn porcelain_path_parser_handles_renames_empty_paths_and_utf8() {
        assert_eq!(
            parse_porcelain_rel_path("R  old.rs -> new.rs"),
            Some("new.rs")
        );
        assert_eq!(
            parse_porcelain_rel_path(r#"R  "old name.rs" -> "new name.rs""#),
            Some("new name.rs")
        );
        assert_eq!(
            parse_porcelain_rel_path("M  src/lib.rs"),
            Some("src/lib.rs")
        );
        // 3-byte status-only line yields None so caller falls back fail-closed to canonical_path.
        assert_eq!(parse_porcelain_rel_path("M  "), None);
        // Multi-byte UTF-8 crossing byte index 3 must NOT panic.
        assert_eq!(parse_porcelain_rel_path("é"), None);
        assert_eq!(parse_porcelain_rel_path("M é"), None);
    }
}

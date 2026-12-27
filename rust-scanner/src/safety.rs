use crate::paths::resolve_data_dir_path;
use crate::platform::registry::{RegKey, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetFileInformationByHandle,
    GetFinalPathNameByHandleW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GETFINALPATHNAMEBYHANDLE_FLAGS,
    OPEN_EXISTING, VOLUME_NAME_DOS,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_SkyDrive, FOLDERID_Videos, SHGetKnownFolderPath, SHQueryRecycleBinW,
    KF_FLAG_DONT_VERIFY, SHQUERYRBINFO,
};

const DRIVE_FIXED: u32 = 3;
pub const MAX_DIR_WALK_ENTRIES: usize = 200_000;
pub const MAX_DIR_WALK_DURATION: Duration = Duration::from_secs(10);

pub const PROTECTED_PRO_EXTS: &[&str] = &[
    ".dwg",
    ".dxf",
    ".rvt",
    ".rfa",
    ".rte",
    ".ifc",
    ".edb",
    ".f2k",
    ".db1",
    ".rtd",
    ".s2k",
    ".e2k",
    ".nwd",
    ".skp",
    ".3dm",
    ".pln",
    ".blend",
    ".uproject",
    ".psd",
    ".psb",
    ".ai",
    ".indd",
    ".prproj",
    ".aep",
    ".drp",
    ".fig",
    ".max",
    ".c4d",
    ".hip",
    ".hiplc",
    ".hipnc",
    ".ipynb",
    ".sqlite",
    ".sqlite3",
    ".db",
    ".mdf",
    ".ldf",
    ".als",
    ".flp",
    ".rpp",
    ".cpr",
    ".song",
    ".ptx",
    ".logicx",
    ".cr2",
    ".cr3",
    ".nef",
    ".arw",
    ".dng",
    ".raf",
    ".orf",
    ".rw2",
    ".lrcat",
    ".3mf",
    ".stl",
    ".step",
    ".stp",
    ".iges",
    ".sldprt",
    ".sldasm",
    ".f3d",
];

pub const PROTECTED_VIRTUAL_DISK_EXTS: &[&str] = &[".vhdx", ".vhd", ".avhdx", ".vmdk", ".vdi"];
pub const PROTECTED_KEYSTORE_EXTS: &[&str] = &[".jks", ".keystore"];

const AI_AGENT_ROOT_DIRS: &[&str] = &[
    ".claude",
    ".codex",
    ".gemini",
    ".cursor",
    ".continue",
    ".ollama",
];

const AI_AGENT_ALLOWED_SUBDIRS: &[&str] = &["cache", "logs", "temp"];

#[derive(Clone, Debug)]
pub struct CanonicalTarget {
    pub original_path: PathBuf,
    pub canonical_path: PathBuf,
    pub normalized_lower: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub mtime_secs: Option<u64>,
    pub volume_root: String,
    pub(crate) volume_serial: u32,
    pub(crate) file_index: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockReason {
    pub code: &'static str,
    pub message: String,
    pub offending_path: Option<String>,
    pub remediation_hint: Option<String>,
}

impl BlockReason {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            offending_path: None,
            remediation_hint: None,
        }
    }

    pub fn with_offending_path(mut self, path: impl Into<String>) -> Self {
        let p = path.into();
        if !p.trim().is_empty() {
            self.offending_path = Some(p);
        }
        self
    }

    pub fn with_remediation_hint(mut self, hint: impl Into<String>) -> Self {
        let h = hint.into();
        if !h.trim().is_empty() {
            self.remediation_hint = Some(h);
        }
        self
    }

    pub fn resolved_remediation_hint(&self) -> String {
        self.remediation_hint
            .clone()
            .unwrap_or_else(|| default_remediation_hint(self.code).to_string())
    }
}

/// Returns a clear, actionable remediation hint for any canonical safety `block_code`.
pub fn default_remediation_hint(code: &str) -> &'static str {
    match code {
        "git_metadata_protected" => "ATLAS never recycles folders containing .git/.hg/.svn repositories. Clean build artifacts inside the project instead, or archive the repository manually.",
        "git_dirty_worktree" | "git_uncommitted_changes" => "Commit, stash, or revert uncommitted Git changes before cleaning this path.",
        "git_untracked_source" | "git_untracked_file" => "Commit, .gitignore, or move untracked files out of the Git repository before cleaning.",
        "git_ignored_user_file" => "Back up or move gitignored non-artifact files (such as .env or local databases) before cleaning this folder.",
        "git_unpushed_commits" => "Push local commits to your remote branch before cleaning this repository path.",
        "git_status_failed" | "git_status_unavailable" => "Ensure git is installed and the repository is healthy, then retry the preview.",
        "project_too_recent" | "project_too_fresh" => "Wait until the project's source files are older than the minimum project age threshold in Settings, or adjust that threshold carefully.",
        "protected_descendant" => "Move or exclude the protected descendant file before recycling its parent folder.",
        "protected_pro_extension" => "ATLAS protects creative, CAD, and BIM master files. Move or archive them manually if you intentionally want to remove them.",
        "revit_master_protected" => "ATLAS protects Revit model files and unbacked-up backups. Verify a valid sibling master file exists before managing backups.",
        "virtual_disk_protected" => "Virtual disk images (.vhdx/.vhd) are protected from accidental cleanup. Manage them through Hyper-V, WSL, or Docker.",
        "keystore_protected" => "Signing keystores (.jks/.keystore) are protected because losing them can permanently break app signing.",
        "ai_agent_protected" => "AI agent configuration and memory folders are protected. Only safe cache/logs/temp subdirectories can be recycled.",
        "browser_profile_protected" => "Browser cookies, passwords, history, bookmarks, extensions, and site storage are strictly protected. Only browser cache folders can be cleaned.",
        "messaging_session_protected" => "Messaging login keys, Telegram tdata roots, and chat databases are strictly protected. Only media cache subfolders can be cleaned.",
        "user_excluded" => "This path matches one of your custom exclusion rules in Settings. Remove or narrow that rule if you want to clean it.",
        "embedded_reparse_point" => "A symlink or NTFS junction lives inside this folder. Unlink or inspect it manually so cleanup cannot cross boundaries.",
        "reparse_point" => "Symlinks, NTFS junctions, and cloud placeholders are never followed or deleted automatically for safety.",
        "protected_system_path" => "Windows OS and Program Files directories are permanently protected by ATLAS.",
        "known_folder_root" => "Top-level user libraries (Documents, Desktop, Downloads, Pictures, etc.) cannot be recycled as a whole folder. Select individual items inside instead.",
        "drive_root" => "Drive roots can never be recycled.",
        "atlas_data_dir" => "ATLAS protects its own data directory, settings, and recovery journal.",
        "non_fixed_drive" => "Only local fixed drives with a supported Recycle Bin can be cleaned safely.",
        "exceeds_recycle_bin_quota" => "Item is larger than the Recycle Bin maximum quota on this drive. Increase Recycle Bin size in Windows or clean smaller batches.",
        "recycle_bin_disabled" => "The Windows Recycle Bin is disabled for this drive. Enable it in Recycle Bin Properties for safe recoverable cleanup.",
        "recycle_bin_would_evict" => "Recycling this item would evict existing items in the Recycle Bin. Empty or free Recycle Bin space first.",
        "recycle_bin_unavailable" => "ATLAS could not verify Recycle Bin capacity on this volume (fail-closed).",
        "dir_walk_cap_exceeded" => "This folder has too many entries to verify safely in one pass. Inspect and recycle smaller subfolders instead.",
        "dir_walk_timeout" => "Safety verification timed out on this folder. Recycle smaller subfolders instead.",
        "invalid_safety_policy" => "Your settings.json file is unreadable or invalid. Repair or reset Settings before running cleanup actions.",
        _ => "ATLAS blocked this item as a safety precaution. Inspect the target path and remove any protected items before retrying.",
    }
}

/// Evaluates `check_deletable_with_context` read-only and returns the structured `#152` explanation payload.
pub fn explain_path_protection(path: &Path, data_dir: Option<&Path>) -> serde_json::Value {
    let ctx = SafetyContext::for_data_dir(data_dir);
    let path_str = path.to_string_lossy().to_string();
    match check_deletable_with_context(path, &ctx) {
        Ok(_) => serde_json::json!({
            "path": path_str,
            "blocked": false,
            "block_code": serde_json::Value::Null,
            "blocked_reason": serde_json::Value::Null,
            "offending_path": serde_json::Value::Null,
            "remediation_hint": serde_json::Value::Null,
        }),
        Err(reason) => serde_json::json!({
            "path": path_str,
            "blocked": true,
            "block_code": reason.code,
            "blocked_reason": reason.message,
            "offending_path": reason.offending_path,
            "remediation_hint": reason.resolved_remediation_hint(),
        }),
    }
}

impl fmt::Display for BlockReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for BlockReason {}

pub type CustomSafetyCheck = Box<dyn Fn(&Path) -> Result<(), BlockReason> + Send + Sync>;

/// Extensible context for `check_deletable_with_context`.
/// Designed so WS4 (`project_guard.rs`) and WS5 (`settings.json` exclusions) can
/// hook in cleanly during Phase B without restructuring `safety.rs`.
pub struct SafetyContext {
    pub data_dir: Option<PathBuf>,
    /// Optional override directory for loading `settings.json` user exclusions without
    /// altering the protected ATLAS `data_dir` root.
    pub settings_dir: Option<PathBuf>,
    pub policy: Option<Result<crate::settings::SafetyPolicy, String>>,
    pub user_home_override: Option<PathBuf>,
    pub extra_exact_protected: Vec<PathBuf>,
    pub extra_recursive_protected: Vec<PathBuf>,
    pub max_walk_entries: usize,
    pub max_walk_duration: Duration,
    /// Optional override for WS4 build-artifact minimum project age in days (defaults to settings.json / 14).
    pub min_project_age_days_override: Option<u64>,
    /// Extension hook for WS4 (`project_guard.rs`) / WS5 (`settings.json` user exclusions).
    pub custom_check: Option<CustomSafetyCheck>,
}

impl SafetyContext {
    pub fn for_data_dir(data_dir: Option<&Path>) -> Self {
        let root = data_dir
            .map(Path::to_path_buf)
            .unwrap_or_else(|| resolve_data_dir_path(false));
        Self {
            data_dir: Some(root.clone()),
            policy: Some(crate::settings::SafetyPolicy::load(&root)),
            ..Self::default()
        }
    }
}

impl Default for SafetyContext {
    fn default() -> Self {
        Self {
            data_dir: None,
            settings_dir: None,
            policy: None,
            user_home_override: None,
            extra_exact_protected: Vec::new(),
            extra_recursive_protected: Vec::new(),
            max_walk_entries: MAX_DIR_WALK_ENTRIES,
            max_walk_duration: MAX_DIR_WALK_DURATION,
            min_project_age_days_override: None,
            custom_check: None,
        }
    }
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Converts a Windows path to an extended-length (`\\?\` or `\\?\UNC\`) `PathBuf` when its
/// UTF-16 length reaches or exceeds 248 code units (below the legacy `MAX_PATH` 260 limit,
/// matching Win32's 248-character directory path ceiling).
///
/// Paths already prefixed with `\\?\` or `\\.\`, relative paths, or paths containing `..`
/// traversal segments are returned unmodified so callers' policy/traversal checks remain intact.
pub fn to_win32_path(path: &Path) -> PathBuf {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    const BACKSLASH: u16 = b'\\' as u16;
    const SLASH: u16 = b'/' as u16;
    const QUESTION: u16 = b'?' as u16;
    const DOT: u16 = b'.' as u16;
    const COLON: u16 = b':' as u16;

    let raw: Vec<u16> = path.as_os_str().encode_wide().collect();
    if raw.len() < 248 {
        return path.to_path_buf();
    }

    // Already prefixed with \\?\ or \\.\
    if raw.len() >= 4
        && raw[0] == BACKSLASH
        && raw[1] == BACKSLASH
        && (raw[2] == QUESTION || raw[2] == DOT)
        && raw[3] == BACKSLASH
    {
        return path.to_path_buf();
    }

    let unified: Vec<u16> = raw
        .into_iter()
        .map(|u| if u == SLASH { BACKSLASH } else { u })
        .collect();

    // Never prepend \\?\ when traversal segments exist; let safety traversal checks reject them.
    if unified
        .split(|&u| u == BACKSLASH)
        .any(|seg| seg == [DOT, DOT])
    {
        return path.to_path_buf();
    }

    // UNC path: \\server\share\... -> \\?\UNC\server\share\...
    if unified.len() >= 3 && unified[0] == BACKSLASH && unified[1] == BACKSLASH {
        let rest_start = unified
            .iter()
            .position(|&u| u != BACKSLASH)
            .unwrap_or(unified.len());
        if rest_start >= unified.len() {
            return path.to_path_buf();
        }
        let mut out: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
        let mut first = true;
        for seg in unified[rest_start..].split(|&u| u == BACKSLASH) {
            if seg.is_empty() || seg == [DOT] {
                continue;
            }
            if !first {
                out.push(BACKSLASH);
            }
            first = false;
            out.extend_from_slice(seg);
        }
        return if first {
            path.to_path_buf()
        } else {
            PathBuf::from(OsString::from_wide(&out))
        };
    }

    // Drive-letter absolute path: C:\... -> \\?\C:\...
    if unified.len() >= 3
        && unified[0] < 128
        && (unified[0] as u8).is_ascii_alphabetic()
        && unified[1] == COLON
        && unified[2] == BACKSLASH
    {
        let mut out: Vec<u16> = r"\\?\".encode_utf16().collect();
        out.push(unified[0]);
        out.push(COLON);
        out.push(BACKSLASH);
        let mut first = true;
        for seg in unified[3..].split(|&u| u == BACKSLASH) {
            if seg.is_empty() || seg == [DOT] {
                continue;
            }
            if !first {
                out.push(BACKSLASH);
            }
            first = false;
            out.extend_from_slice(seg);
        }
        return PathBuf::from(OsString::from_wide(&out));
    }

    path.to_path_buf()
}

/// Encodes `path` as a null-terminated UTF-16 buffer for Win32 wide APIs, automatically applying
/// `to_win32_path` (`\\?\` / `\\?\UNC\`) when length `>= 248`.
pub fn to_win32_wide_null(path: &Path) -> Vec<u16> {
    let win_path = to_win32_path(path);
    to_wide_null(win_path.as_os_str())
}

/// Normalizes a Windows path string for case-insensitive comparison:
/// - converts `/` to `\`
/// - strips `\\?\` or `\\.\` prefix
/// - collapses duplicate `\` and `.`
/// - trims trailing `\`
/// - lowercases
pub fn normalize_path_lower(p: &str) -> String {
    let trimmed = p.trim();
    let unified = trimmed.replace('/', "\\");
    let stripped = unified
        .strip_prefix("\\\\?\\UNC\\")
        .map(|rest| format!("\\\\{}", rest))
        .unwrap_or_else(|| {
            unified
                .strip_prefix("\\\\?\\")
                .or_else(|| unified.strip_prefix("\\\\.\\"))
                .unwrap_or(&unified)
                .to_string()
        });

    if stripped.starts_with("\\\\") {
        // UNC path
        let rest = stripped.trim_start_matches('\\');
        let parts: Vec<&str> = rest
            .split('\\')
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        return format!("\\\\{}", parts.join("\\")).to_lowercase();
    }

    let mut parts: Vec<&str> = Vec::new();
    for seg in stripped.split('\\') {
        match seg {
            "" | "." => continue,
            ".." => {
                if parts.len() > 1 || (parts.len() == 1 && !parts[0].ends_with(':')) {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    parts.join("\\").to_lowercase()
}

pub fn has_path_traversal(p: &str) -> bool {
    p.replace('/', "\\").split('\\').any(|seg| seg == "..")
}

/// Returns true if `norm` is a Windows drive root such as `"c:"` or `"d:"`.
fn is_drive_root_norm(norm: &str) -> bool {
    let bytes = norm.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Extracts `"C:\\"` style volume root from a normalized lowercase path (e.g. `"c:\\foo\\bar"` -> `Some("C:\\")`).
pub fn extract_volume_root(norm: &str) -> Option<String> {
    let bytes = norm.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_uppercase();
        Some(format!("{}:\\", drive))
    } else {
        None
    }
}

fn known_folder_path(folder_id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let pwstr = SHGetKnownFolderPath(folder_id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const _));
        s.filter(|v| !v.trim().is_empty()).map(PathBuf::from)
    }
}

struct ProtectedRoots {
    /// Paths blocked recursively (the path itself AND all descendants).
    recursive: Vec<String>,
    /// Paths blocked only as folders themselves (exact match; children allowed).
    exact_folders: HashSet<String>,
    /// User home path aliases (raw normalized + canonicalized) for AI-agent data checks.
    user_homes: Vec<String>,
    /// True when no synthetic `user_home_override` is active (enables all-user profile protection).
    protect_all_user_profiles: bool,
}

fn canonicalize_best_effort_norm(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = PathBuf::from(trimmed);
    let abs = if p.is_absolute() {
        p
    } else {
        env::current_dir().ok()?.join(p)
    };
    let canon = canonicalize_with_winapi(&abs).ok().unwrap_or(abs);
    let norm = normalize_path_lower(&canon.to_string_lossy());
    (!norm.is_empty()).then_some(norm)
}

const PROTECTED_ROOTS_CACHE_TTL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ProtectedRootsCacheKey {
    data_dir: Option<PathBuf>,
    settings_dir: Option<PathBuf>,
    user_home_override: Option<PathBuf>,
    extra_exact_protected: Vec<PathBuf>,
    extra_recursive_protected: Vec<PathBuf>,
    env_fingerprint: Vec<Option<String>>,
}

type ProtectedRootsCacheMap = HashMap<ProtectedRootsCacheKey, (Instant, Arc<ProtectedRoots>)>;

static PROTECTED_ROOTS_CACHE: OnceLock<Mutex<ProtectedRootsCacheMap>> = OnceLock::new();

/// Clears the cached protected-root metadata (e.g. after environment or settings changes, B04).
pub fn invalidate_protected_roots_cache() {
    if let Some(cache) = PROTECTED_ROOTS_CACHE.get() {
        if let Ok(mut g) = cache.lock() {
            g.clear();
        }
    }
}

fn protected_roots_cache_key(ctx: &SafetyContext) -> ProtectedRootsCacheKey {
    let env_fingerprint = [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "LOCALAPPDATA",
        "APPDATA",
        "OneDrive",
        "OneDriveConsumer",
        "OneDriveCommercial",
        "ATLAS_DATA_DIR",
        "ATLAS_PORTABLE",
    ]
    .iter()
    .map(|k| env::var(k).ok())
    .collect();
    ProtectedRootsCacheKey {
        data_dir: ctx.data_dir.clone(),
        settings_dir: ctx.settings_dir.clone(),
        user_home_override: ctx.user_home_override.clone(),
        extra_exact_protected: ctx.extra_exact_protected.clone(),
        extra_recursive_protected: ctx.extra_recursive_protected.clone(),
        env_fingerprint,
    }
}

fn collect_protected_roots(ctx: &SafetyContext) -> Arc<ProtectedRoots> {
    let key = protected_roots_cache_key(ctx);
    let cache = PROTECTED_ROOTS_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some((created_at, roots)) = guard.get(&key) {
            if created_at.elapsed() < PROTECTED_ROOTS_CACHE_TTL {
                return Arc::clone(roots);
            }
        }
    }
    let computed = Arc::new(collect_protected_roots_uncached(ctx));
    if let Ok(mut guard) = cache.lock() {
        if guard.len() > 64 {
            guard.retain(|_, (ts, _)| ts.elapsed() < PROTECTED_ROOTS_CACHE_TTL);
        }
        guard.insert(key, (Instant::now(), Arc::clone(&computed)));
    }
    computed
}

fn collect_protected_roots_uncached(ctx: &SafetyContext) -> ProtectedRoots {
    let mut recursive: Vec<String> = Vec::new();
    let mut exact_folders: HashSet<String> = HashSet::new();

    let mut add_recursive = |raw: &str| {
        let n = normalize_path_lower(raw);
        if !n.is_empty() && !recursive.contains(&n) {
            recursive.push(n);
        }
        if let Some(canon_n) = canonicalize_best_effort_norm(raw) {
            if !recursive.contains(&canon_n) {
                recursive.push(canon_n);
            }
        }
    };
    let mut add_exact = |raw: &str| {
        let n = normalize_path_lower(raw);
        if !n.is_empty() {
            exact_folders.insert(n);
        }
        if let Some(canon_n) = canonicalize_best_effort_norm(raw) {
            exact_folders.insert(canon_n);
        }
    };

    // Dynamic system roots from environment variables
    for var in [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ] {
        if let Ok(val) = env::var(var) {
            if !val.trim().is_empty() {
                add_recursive(&val);
            }
        }
    }
    // Always include standard C:\ defaults as fallback even if an env var is unset
    add_recursive(r"C:\Windows");
    add_recursive(r"C:\Program Files");
    add_recursive(r"C:\Program Files (x86)");
    add_recursive(r"C:\ProgramData");

    // ATLAS data dirs (never clean ATLAS's own state)
    add_recursive(&resolve_data_dir_path(false).to_string_lossy());
    add_recursive(&resolve_data_dir_path(true).to_string_lossy());
    if let Some(ref dd) = ctx.data_dir {
        add_recursive(&dd.to_string_lossy());
    }
    if let Some(ref sd) = ctx.settings_dir {
        add_recursive(&sd.to_string_lossy());
    }
    for extra in &ctx.extra_recursive_protected {
        add_recursive(&extra.to_string_lossy());
    }

    // Profile root, AppData roots, Known Folders (protected as folders themselves)
    let user_home_path = ctx.user_home_override.clone().or_else(|| {
        env::var("USERPROFILE")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
    });

    let mut user_homes: Vec<String> = Vec::new();
    if let Some(ref home) = user_home_path {
        let home_str = home.to_string_lossy();
        let raw_norm = normalize_path_lower(&home_str);
        if !raw_norm.is_empty() {
            user_homes.push(raw_norm);
        }
        if let Some(canon_norm) = canonicalize_best_effort_norm(&home_str) {
            if !user_homes.contains(&canon_norm) {
                user_homes.push(canon_norm);
            }
        }

        add_exact(&home_str);
        for sub in [
            "Desktop",
            "Documents",
            "Downloads",
            "Pictures",
            "Videos",
            "Music",
            "OneDrive",
            "AppData",
        ] {
            add_exact(&home.join(sub).to_string_lossy());
        }
    }

    // Also query Windows Known Folders API dynamically (handles redirected Documents/Desktop/OneDrive)
    if ctx.user_home_override.is_none() {
        for fid in [
            &FOLDERID_Desktop,
            &FOLDERID_Documents,
            &FOLDERID_Downloads,
            &FOLDERID_Pictures,
            &FOLDERID_Videos,
            &FOLDERID_Music,
            &FOLDERID_SkyDrive,
        ] {
            if let Some(kf) = known_folder_path(fid) {
                add_exact(&kf.to_string_lossy());
            }
        }
        for var in [
            "LOCALAPPDATA",
            "APPDATA",
            "OneDrive",
            "OneDriveConsumer",
            "OneDriveCommercial",
        ] {
            if let Ok(val) = env::var(var) {
                if !val.trim().is_empty() {
                    add_exact(&val);
                }
            }
        }
    }

    for extra in &ctx.extra_exact_protected {
        add_exact(&extra.to_string_lossy());
    }

    ProtectedRoots {
        recursive,
        exact_folders,
        user_homes,
        protect_all_user_profiles: ctx.user_home_override.is_none(),
    }
}

/// Checks if a normalized lowercase path hits any drive-level system or boot folder/file
/// (`<drive>:\recovery`, `<drive>:\system volume information`, `<drive>:\$recycle.bin`,
/// `<drive>:\boot`, `<drive>:\efi`, `bootmgr`, `pagefile.sys`, `hiberfil.sys`, etc.).
fn is_drive_system_dir(norm: &str) -> bool {
    let parts: Vec<&str> = norm.split('\\').collect();
    if parts.len() >= 2 && is_drive_root_norm(parts[0]) {
        let base = parts[1].split(':').next().unwrap_or(parts[1]);
        return matches!(
            base,
            "recovery"
                | "system volume information"
                | "$recycle.bin"
                | "boot"
                | "efi"
                | "bootmgr"
                | "bootnxt"
                | "ntldr"
                | "pagefile.sys"
                | "hiberfil.sys"
                | "swapfile.sys"
                | "dumpstack.log.tmp"
                | "$windows.~bt"
                | "$sysreset"
                | "msocache"
        );
    }
    false
}

/// Checks if a normalized lowercase path is `<drive>:\users`, `<drive>:\users\public`,
/// or any `<drive>:\users\<profile>` root folder itself.
fn is_users_or_profile_root_folder(norm: &str) -> bool {
    let parts: Vec<&str> = norm.split('\\').collect();
    if parts.len() >= 2 && is_drive_root_norm(parts[0]) && parts[1] == "users" {
        // `<drive>:\users` (len 2) or `<drive>:\users\<name>` including Public (len 3)
        return parts.len() == 2 || parts.len() == 3;
    }
    false
}

/// Protects Known Folders and AppData roots under ANY user profile (`<drive>:\users\<name>\...`)
/// so elevated runs cannot delete another Windows user's Desktop/Documents/AppData roots.
fn is_any_profile_known_folder(norm: &str) -> bool {
    let parts: Vec<&str> = norm.split('\\').collect();
    if parts.len() == 4 && is_drive_root_norm(parts[0]) && parts[1] == "users" {
        return matches!(
            parts[3],
            "desktop"
                | "documents"
                | "downloads"
                | "pictures"
                | "videos"
                | "music"
                | "onedrive"
                | "appdata"
        );
    }
    if parts.len() == 5
        && is_drive_root_norm(parts[0])
        && parts[1] == "users"
        && parts[3] == "appdata"
    {
        return matches!(parts[4], "local" | "roaming" | "locallow");
    }
    false
}

fn check_ai_agent_rel_parts(rel_parts: &[&str]) -> Option<BlockReason> {
    let first = *rel_parts.first()?;

    if !AI_AGENT_ROOT_DIRS.contains(&first) {
        return None;
    }

    // The AI root folder itself (e.g. ~/.claude, ~/.ollama) is never cleanable
    if rel_parts.len() == 1 {
        return Some(BlockReason::new(
            "protected_ai_agent_data",
            format!("Protected AI-agent root '{}' cannot be cleaned", first),
        ));
    }

    // Any folder named `memory` under these roots is strictly protected
    if rel_parts[1..].contains(&"memory") {
        return Some(BlockReason::new(
            "protected_ai_agent_memory",
            format!(
                "Protected AI-agent memory folder under '{}' cannot be cleaned",
                first
            ),
        ));
    }

    let sub = rel_parts[1];

    // Special case: ~/.ollama/models stays cleanable as `advanced`
    if first == ".ollama" && sub == "models" {
        return None;
    }

    // Only explicit `cache`, `logs`, `temp` subfolders may be cleanable (`moderate`)
    if AI_AGENT_ALLOWED_SUBDIRS.contains(&sub) {
        return None;
    }

    Some(BlockReason::new(
        "protected_ai_agent_data",
        format!(
            "Protected AI-agent data under '{}' cannot be cleaned (only explicit cache/logs/temp subfolders are cleanable)",
            first
        ),
    ))
}

/// WS12 item 1: Protects AI-agent user data as never-cleanable:
/// - `~/.claude/` (projects, memory, settings, skills)
/// - `~/.codex/`
/// - `~/.gemini/`
/// - `~/.cursor/` user data
/// - `~/.continue/`
/// - `.aider*` history (anywhere)
/// - `~/.ollama/` config (models stay cleanable as `advanced`)
/// - any folder named `memory` under these roots
///
/// Only explicit `cache`, `logs`, `temp` subfolders under those roots may be cleanable (`moderate`).
pub fn check_ai_agent_protection(norm: &str, user_home_norm: Option<&str>) -> Option<BlockReason> {
    let homes: Vec<String> = user_home_norm
        .map(|h| vec![h.to_string()])
        .unwrap_or_default();
    check_ai_agent_protection_roots(norm, &homes, false)
}

fn check_ai_agent_protection_roots(
    norm: &str,
    user_homes: &[String],
    protect_all_user_profiles: bool,
) -> Option<BlockReason> {
    let parts: Vec<&str> = norm.split('\\').collect();

    // Protect `.aider*` history files/dirs anywhere (home or project repos)
    if parts.iter().any(|seg| seg.starts_with(".aider")) {
        return Some(BlockReason::new(
            "protected_ai_agent_data",
            "Protected AI-agent history (.aider*) cannot be cleaned",
        ));
    }

    for home in user_homes {
        let home_prefix = format!("{}\\", home);
        if let Some(rel) = norm.strip_prefix(&home_prefix) {
            let rel_parts: Vec<&str> = rel.split('\\').filter(|s| !s.is_empty()).collect();
            if let Some(reason) = check_ai_agent_rel_parts(&rel_parts) {
                return Some(reason);
            }
        }
    }

    // When elevated or scanning multi-user PCs, protect AI-agent roots under every `<drive>:\users\<profile>\`
    if protect_all_user_profiles
        && parts.len() >= 4
        && is_drive_root_norm(parts[0])
        && parts[1] == "users"
    {
        if let Some(reason) = check_ai_agent_rel_parts(&parts[3..]) {
            return Some(reason);
        }
    }

    None
}

/// Parses a lowercase Revit backup filename matching `<model>.NNNN.(rvt|rfa)` (`\.\d{4}\.(rvt|rfa)$`).
/// Returns `Some((model_stem, backup_number, ext))` only when a non-empty stem precedes `.NNNN`.
/// Master files like `tower.rvt` or `family.rfa` return `None`.
pub fn parse_revit_backup_filename(file_name_lower: &str) -> Option<(&str, u32, &str)> {
    let (stem_with_num, ext) = if let Some(s) = file_name_lower.strip_suffix(".rvt") {
        (s, "rvt")
    } else {
        let s = file_name_lower.strip_suffix(".rfa")?;
        (s, "rfa")
    };
    let (model_stem, num_str) = stem_with_num.rsplit_once('.')?;
    if model_stem.is_empty() || num_str.len() != 4 || !num_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let num = num_str.parse::<u32>().ok()?;
    Some((model_stem, num, ext))
}

/// Returns true for Blender backup filenames `.blend1` .. `.blend32` (never master `.blend`).
pub fn is_blender_backup_filename(file_name_lower: &str) -> bool {
    let Some((stem, ext)) = file_name_lower.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() {
        return false;
    }
    let Some(num_str) = ext.strip_prefix("blend") else {
        return false;
    };
    if num_str.is_empty() || !num_str.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    matches!(num_str.parse::<u8>(), Ok(n) if (1..=32).contains(&n) && num_str == n.to_string())
}

/// Returns true for AutoCAD backup/lock filenames `.bak`, `.sv$`, `.dwl`, `.dwl2` (never master `.dwg`).
pub fn is_autocad_backup_filename(file_name_lower: &str) -> bool {
    let Some((stem, ext)) = file_name_lower.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty() && matches!(ext, "bak" | "sv$" | "dwl" | "dwl2")
}

/// WS8 item 1: Returns true ONLY for the exact pro-app backup patterns exempted from
/// `PROTECTED_PRO_EXTS`:
/// - Revit backups `*.NNNN.rvt` / `*.NNNN.rfa`
/// - Blender backups `.blend1` .. `.blend32`
/// - AutoCAD backups/locks `.bak`, `.sv$`, `.dwl`, `.dwl2`
///
/// Master files (`.rvt`, `.rfa`, `.dwg`, `.blend`, `.psd`, etc.) remain strictly protected.
pub fn is_exempt_pro_app_backup(norm_lower: &str) -> bool {
    let fname = norm_lower.rsplit('\\').next().unwrap_or(norm_lower);
    parse_revit_backup_filename(fname).is_some()
        || is_blender_backup_filename(fname)
        || is_autocad_backup_filename(fname)
}

/// Checks whether a regular, non-reparse sibling master Revit file (`<model_stem>.<ext>`)
/// exists alongside `backup_path` so master files named e.g. `Tower.2025.rvt` are never falsely exempted.
fn has_sibling_revit_master(backup_path: &Path, model_stem: &str, ext: &str) -> bool {
    let Some(parent) = backup_path.parent() else {
        return false;
    };
    let master = parent.join(format!("{}.{}", model_stem, ext));
    let Ok(meta) = fs::symlink_metadata(to_win32_path(&master)) else {
        return false;
    };
    !meta.is_dir() && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0
}

fn check_protected_extension(norm: &str, live_path: Option<&Path>) -> Option<BlockReason> {
    // Strip any NTFS alternate data stream suffix (`:stream`) and trailing dots/spaces before checking extension
    let raw_fname = norm.rsplit('\\').next().unwrap_or(norm);
    let base_fname = raw_fname
        .split(':')
        .next()
        .unwrap_or(raw_fname)
        .trim_end_matches(['.', ' ']);

    // Revit backups (`*.NNNN.rvt` / `*.NNNN.rfa`) are ONLY exempted when a real sibling master
    // `<model_stem>.(rvt|rfa)` exists on disk (prevents deleting master models named `Tower.2025.rvt`).
    if let Some((model_stem, _, ext)) = parse_revit_backup_filename(base_fname) {
        if live_path.is_some_and(|p| has_sibling_revit_master(p, model_stem, ext)) {
            return None;
        }
    } else if is_blender_backup_filename(base_fname) || is_autocad_backup_filename(base_fname) {
        return None;
    }

    if let Some(ext) = Path::new(base_fname).extension() {
        let e = format!(".{}", ext.to_string_lossy().to_lowercase());
        if PROTECTED_VIRTUAL_DISK_EXTS.contains(&e.as_str()) {
            return Some(BlockReason::new(
                "protected_virtual_disk",
                "Protected Virtual Disk (.vhdx/.vhd) cannot be deleted — use guided shrink advisor",
            ));
        }
        if PROTECTED_KEYSTORE_EXTS.contains(&e.as_str()) {
            return Some(BlockReason::new(
                "protected_signing_keystore",
                "Protected Signing Keystore (.jks/.keystore) cannot be deleted",
            ));
        }
        if PROTECTED_PRO_EXTS.contains(&e.as_str()) {
            return Some(BlockReason::new(
                "protected_pro_asset",
                "Protected Engineering/Creative Source Asset",
            ));
        }
    }
    None
}

/// Protects browser credentials/cookies/history/bookmarks/extensions/site storage (`#125`)
/// and messaging session keys/chat databases (`#129`) across all paths.
pub fn check_browser_and_messaging_protection(norm: &str) -> Option<BlockReason> {
    let parts: Vec<&str> = norm.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    let fname = *parts.last()?;
    let base_fname = fname
        .split(':')
        .next()
        .unwrap_or(fname)
        .trim_end_matches(['.', ' ']);

    // `#125`: Mozilla Firefox / Zen profile databases (never junk cache)
    let mozilla_base = base_fname
        .strip_suffix("-wal")
        .or_else(|| base_fname.strip_suffix("-shm"))
        .or_else(|| base_fname.strip_suffix("-journal"))
        .unwrap_or(base_fname);
    if matches!(
        mozilla_base,
        "places.sqlite" | "cookies.sqlite" | "logins.json" | "key4.db"
    ) {
        return Some(BlockReason::new(
            "browser_profile_protected",
            format!(
                "Protected browser profile database '{}' cannot be cleaned",
                base_fname
            ),
        ));
    }

    // `#125`: Chromium User Data — fail-closed allowlist (ONLY profile-level Cache\Cache_Data, Code Cache, GPUCache)
    if let Some(ud_idx) = parts.iter().position(|&s| s == "user data") {
        let rel = &parts[ud_idx + 1..];
        let is_valid_profile_dir = rel.first().is_some_and(|&p| {
            !matches!(
                p.split(':')
                    .next()
                    .unwrap_or(p)
                    .trim_end_matches(['.', ' ']),
                "local state"
                    | "first run"
                    | "crashpad"
                    | "extensions"
                    | "shadercache"
                    | "grshadercache"
                    | "widevinecdm"
            )
        });
        let is_chromium_cache = is_valid_profile_dir
            && rel.len() >= 2
            && (matches!(rel[1], "code cache" | "gpucache")
                || (rel.len() >= 3 && rel[1] == "cache" && rel[2] == "cache_data"));
        if !is_chromium_cache {
            return Some(BlockReason::new(
                "browser_profile_protected",
                "Protected Chromium profile, credential, cookie, history, session, extension, or site-storage data cannot be cleaned (only Cache\\Cache_Data, Code Cache, and GPUCache are cleanable)",
            ));
        }
    }

    // `#125`: Mozilla Firefox / Zen / forks — fail-closed allowlist (ONLY <profile>\cache2)
    if let Some(prof_idx) = parts.iter().position(|&s| s == "profiles") {
        if prof_idx > 0
            && matches!(
                parts[prof_idx - 1],
                "firefox" | "zen" | "librewolf" | "waterfox" | "floorp" | "thunderbird"
            )
        {
            let rel = &parts[prof_idx + 1..];
            let is_mozilla_cache = rel.len() >= 2 && rel[1] == "cache2";
            if !is_mozilla_cache {
                return Some(BlockReason::new(
                    "browser_profile_protected",
                    "Protected browser profile, database, session, preference, or site-storage data cannot be cleaned (only cache2 is cleanable)",
                ));
            }
        }
    }

    // `#129`: Telegram `tdata` — allow ONLY `tdata\user_data\media_cache` and `tdata\user_data\cache`
    if let Some(td_idx) = parts.iter().position(|&s| s == "tdata") {
        let rel = &parts[td_idx + 1..];
        let is_allowed_media_cache =
            rel.len() >= 2 && rel[0] == "user_data" && matches!(rel[1], "media_cache" | "cache");
        if !is_allowed_media_cache {
            return Some(BlockReason::new(
                "messaging_session_protected",
                "Protected Telegram tdata session, key, or settings path cannot be cleaned (only user_data\\media_cache and user_data\\cache are cleanable)",
            ));
        }
    }

    // `#129`: Messaging chat SQLite DBs (WhatsApp msgstore/ChatStorage/databases)
    if base_fname.starts_with("msgstore") && base_fname.contains(".db")
        || base_fname.starts_with("chatstorage.sqlite")
        || (parts.iter().any(|&s| s.contains("whatsapp")) && parts.contains(&"databases"))
    {
        return Some(BlockReason::new(
            "messaging_session_protected",
            format!(
                "Protected messaging chat database '{}' cannot be cleaned",
                base_fname
            ),
        ));
    }

    None
}

fn check_static_rules(
    norm: &str,
    roots: &ProtectedRoots,
    live_path: Option<&Path>,
) -> Option<BlockReason> {
    if norm.is_empty() {
        return Some(BlockReason::new("empty_path", "Empty Path"));
    }

    if is_drive_root_norm(norm) {
        return Some(BlockReason::new(
            "protected_drive_root",
            "Protected Drive Root cannot be deleted",
        ));
    }

    if is_drive_system_dir(norm) {
        return Some(BlockReason::new(
            "protected_system_path",
            "Protected Windows System Path",
        ));
    }

    for r in &roots.recursive {
        if norm == r || norm.starts_with(&format!("{}\\", r)) {
            return Some(BlockReason::new(
                "protected_system_path",
                "Protected Windows System Path",
            ));
        }
    }

    if is_users_or_profile_root_folder(norm) {
        return Some(BlockReason::new(
            "protected_profile_root",
            "Protected Users / Profile Root folder cannot be deleted",
        ));
    }

    if roots.exact_folders.contains(norm)
        || (roots.protect_all_user_profiles && is_any_profile_known_folder(norm))
    {
        return Some(BlockReason::new(
            "protected_known_folder",
            "Protected System / Known Folder root cannot be deleted",
        ));
    }

    if let Some(reason) =
        check_ai_agent_protection_roots(norm, &roots.user_homes, roots.protect_all_user_profiles)
    {
        return Some(reason);
    }

    if let Some(reason) = check_browser_and_messaging_protection(norm) {
        return Some(reason);
    }

    if let Some(reason) = check_protected_extension(norm, live_path) {
        return Some(reason);
    }

    None
}

struct OpenedTargetInfo {
    canonical_path: PathBuf,
    is_dir: bool,
    size_bytes: u64,
    mtime_secs: Option<u64>,
    volume_serial: u32,
    file_index: u64,
}

/// Opens `path` once with `FILE_FLAG_OPEN_REPARSE_POINT`, rejects reparse points on the
/// live handle (eliminating the symlink_metadata -> CreateFileW TOCTOU gap), extracts
/// consistent `is_dir`/`size`/`mtime`/`(volume_serial, file_index)` from that handle, and
/// resolves its canonical DOS path via `GetFinalPathNameByHandleW`.
fn open_and_canonicalize_non_reparse(path: &Path) -> Result<OpenedTargetInfo, BlockReason> {
    let wide = to_win32_wide_null(path);
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(|e| {
        BlockReason::new(
            "not_found_or_inaccessible",
            format!("Path does not exist or cannot be accessed: {}", e),
        )
    })?;

    if handle == INVALID_HANDLE_VALUE {
        return Err(BlockReason::new(
            "not_found_or_inaccessible",
            "Path does not exist or cannot be accessed",
        ));
    }

    let result = (|| -> Result<OpenedTargetInfo, BlockReason> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(|e| {
            BlockReason::new(
                "canonicalize_failed",
                format!("GetFileInformationByHandle failed: {}", e),
            )
        })?;

        if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
            return Err(BlockReason::new(
                "reparse_point",
                "Reparse point / junction / symlink is blocked for safety",
            ));
        }

        let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0);
        let needed = unsafe { GetFinalPathNameByHandleW(handle, &mut [], flags) };
        if needed == 0 {
            return Err(BlockReason::new(
                "canonicalize_failed",
                "GetFinalPathNameByHandleW failed to determine canonical path length",
            ));
        }
        let mut buf = vec![0u16; (needed as usize) + 1];
        let written = unsafe { GetFinalPathNameByHandleW(handle, &mut buf, flags) };
        if written == 0 || (written as usize) >= buf.len() {
            return Err(BlockReason::new(
                "canonicalize_failed",
                "GetFinalPathNameByHandleW failed to resolve canonical path",
            ));
        }

        let raw = String::from_utf16_lossy(&buf[..written as usize]);
        let cleaned = if let Some(rest) = raw.strip_prefix("\\\\?\\UNC\\") {
            format!("\\\\{}", rest)
        } else if let Some(rest) = raw.strip_prefix("\\\\?\\") {
            rest.to_string()
        } else {
            raw
        };

        let is_dir = (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
        let size_bytes = ((info.nFileSizeHigh as u64) << 32) | (info.nFileSizeLow as u64);
        let ticks = ((info.ftLastWriteTime.dwHighDateTime as u64) << 32)
            | (info.ftLastWriteTime.dwLowDateTime as u64);
        let mtime_secs = (ticks / 10_000_000).checked_sub(11_644_473_600);
        let file_index = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);

        Ok(OpenedTargetInfo {
            canonical_path: PathBuf::from(cleaned),
            is_dir,
            size_bytes,
            mtime_secs,
            volume_serial: info.dwVolumeSerialNumber,
            file_index,
        })
    })();

    unsafe {
        let _ = CloseHandle(handle);
    }
    result
}

/// Resolves the true volume mount point (e.g. `C:\` or `C:\Mounts\USB\`) via `GetVolumePathNameW`
/// so NTFS volume mount points are checked against the mounted volume, not the host drive letter.
pub fn resolve_volume_mount_point(path: &Path) -> Result<String, BlockReason> {
    let wide = to_win32_wide_null(path);
    let mut buf = vec![0u16; wide.len().max(512)];
    let ok = unsafe { GetVolumePathNameW(PCWSTR(wide.as_ptr()), &mut buf) };
    if ok.is_err() {
        return Err(BlockReason::new(
            "non_fixed_drive",
            "Cannot determine volume mount point for path (fail-closed)",
        ));
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let raw_root = String::from_utf16_lossy(&buf[..len]);
    if raw_root.is_empty() || raw_root.starts_with(r"\\?\UNC\") {
        return Err(BlockReason::new(
            "non_fixed_drive",
            "UNC or non-local path is blocked — item would be permanently deleted",
        ));
    }
    let mut root = raw_root
        .strip_prefix(r"\\?\")
        .unwrap_or(&raw_root)
        .to_string();
    if root.is_empty() || root.starts_with("\\\\") || root.starts_with("Volume{") {
        return Err(BlockReason::new(
            "non_fixed_drive",
            "UNC or non-local path is blocked — item would be permanently deleted",
        ));
    }
    if !root.ends_with('\\') {
        root.push('\\');
    }
    Ok(root)
}

/// Resolves a path to its canonical DOS path using `GetFinalPathNameByHandleW`.
/// Resolves `..`, 8.3 short names, and ancestor junctions.
pub fn canonicalize_with_winapi(path: &Path) -> Result<PathBuf, BlockReason> {
    let wide = to_win32_wide_null(path);
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .map_err(|e| {
        BlockReason::new(
            "canonicalize_open_failed",
            format!("Cannot open path to canonicalize: {}", e),
        )
    })?;

    if handle == INVALID_HANDLE_VALUE {
        return Err(BlockReason::new(
            "canonicalize_open_failed",
            "Cannot open path handle for canonicalization",
        ));
    }

    let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0);
    let needed = unsafe { GetFinalPathNameByHandleW(handle, &mut [], flags) };
    if needed == 0 {
        unsafe {
            let _ = CloseHandle(handle);
        }
        return Err(BlockReason::new(
            "canonicalize_failed",
            "GetFinalPathNameByHandleW failed to determine canonical path length",
        ));
    }

    let mut buf = vec![0u16; (needed as usize) + 1];
    let written = unsafe { GetFinalPathNameByHandleW(handle, &mut buf, flags) };
    unsafe {
        let _ = CloseHandle(handle);
    }
    if written == 0 || (written as usize) >= buf.len() {
        return Err(BlockReason::new(
            "canonicalize_failed",
            "GetFinalPathNameByHandleW failed to resolve canonical path",
        ));
    }

    let raw = String::from_utf16_lossy(&buf[..written as usize]);
    let cleaned = if let Some(rest) = raw.strip_prefix("\\\\?\\UNC\\") {
        format!("\\\\{}", rest)
    } else if let Some(rest) = raw.strip_prefix("\\\\?\\") {
        rest.to_string()
    } else {
        raw
    };

    Ok(PathBuf::from(cleaned))
}

pub(crate) fn check_drive_is_fixed(volume_root: &str) -> Result<(), BlockReason> {
    let wide = to_wide_null(OsStr::new(volume_root));
    let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
    if dtype != DRIVE_FIXED {
        return Err(BlockReason::new(
            "non_fixed_drive",
            format!(
                "Volume '{}' is not a fixed local drive (type={}) — item would be permanently deleted",
                volume_root, dtype
            ),
        ));
    }
    Ok(())
}

fn get_volume_guid_name(volume_root: &str) -> Option<String> {
    let wide = to_wide_null(OsStr::new(volume_root));
    let mut buf = [0u16; 128];
    let ok = unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(wide.as_ptr()), &mut buf) };
    if ok.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]);
    // Extract "{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}" from "\\?\Volume{...}\"
    let start = s.find('{')?;
    let end = s.find('}')?;
    if end > start {
        Some(s[start..=end].to_string())
    } else {
        None
    }
}

// Policy-only tests can supply capacity without a shell or a real Recycle Bin.
// Never enable this fixture in a test that performs a filesystem operation via the executor.
#[cfg(test)]
pub(crate) mod bin_fixture {
    use std::cell::Cell;
    use std::marker::PhantomData;
    use std::rc::Rc;

    thread_local! {
        pub(super) static CAPACITY: Cell<Option<u64>> = const { Cell::new(None) };
    }
    #[must_use]
    pub(crate) struct Scope(Option<u64>, PhantomData<Rc<()>>);
    pub(crate) fn capacity(bytes: u64) -> Scope {
        Scope(CAPACITY.replace(Some(bytes)), PhantomData)
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            CAPACITY.set(self.0);
        }
    }

    #[test]
    fn unavailable_bin_blocks_the_candidate_before_any_effect() {
        let root = std::env::temp_dir().join(crate::journal::new_item_id());
        std::fs::create_dir(&root).expect("fresh temporary directory");
        let file = root.join("sample.tmp");
        std::fs::write(&file, b"unchanged").unwrap();
        let ctx = super::SafetyContext::for_data_dir(Some(&root.join("settings")));
        {
            let _scope = capacity(0);
            let reason = super::check_deletable_with_context(&file, &ctx)
                .expect_err("unavailable bin must reject the file");
            assert_eq!(reason.code, "recycle_bin_unavailable");
            assert_eq!(std::fs::read(&file).unwrap(), b"unchanged");
        }
        assert_eq!(CAPACITY.get(), None);
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn capacity_is_scoped_and_rejects_oversize_items() {
        assert_eq!(CAPACITY.get(), None);
        {
            let _scope = capacity(128);
            assert!(super::check_recycle_bin_capacity("fixture", 128).is_ok());
            assert!(super::check_recycle_bin_capacity("fixture", 129).is_err());
            assert_eq!(std::thread::spawn(|| CAPACITY.get()).join().unwrap(), None);
        }
        assert_eq!(CAPACITY.get(), None);
    }
}

fn require_bin_available(volume_root: &str, available: bool) -> Result<(), BlockReason> {
    if !available {
        return Err(BlockReason::new(
            "recycle_bin_unavailable",
            format!(
                "Recycle Bin unavailable on volume '{}' (SHQueryRecycleBinW failed) — item would be permanently deleted",
                volume_root
            ),
        ));
    }
    Ok(())
}

/// Checks Windows Recycle Bin availability and capacity for `volume_root`.
/// Fails closed if the Recycle Bin is disabled or `item_size_bytes` exceeds the bin's max capacity.
pub fn check_recycle_bin_capacity(
    volume_root: &str,
    item_size_bytes: u64,
) -> Result<(), BlockReason> {
    #[cfg(test)]
    if let Some(bytes) = bin_fixture::CAPACITY.get() {
        require_bin_available(volume_root, bytes > 0)?;
        return if item_size_bytes <= bytes {
            Ok(())
        } else {
            Err(BlockReason::new(
                "recycle_bin_capacity",
                "Synthetic bin is full",
            ))
        };
    }
    // 1. Check Group Policy NoRecycleFiles (HKCU / HKLM)
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let root = RegKey::predef(hive);
        if let Ok(key) =
            root.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer")
        {
            if let Ok(no_recycle) = key.get_value::<u32>("NoRecycleFiles") {
                if no_recycle != 0 {
                    return Err(BlockReason::new(
                        "recycle_bin_disabled",
                        "Recycle Bin is disabled by Windows policy — item would be permanently deleted",
                    ));
                }
            }
        }
    }

    // 2. Query Recycle Bin via SHQueryRecycleBinW
    let wide = to_wide_null(OsStr::new(volume_root));
    let mut rb_info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    let hr = unsafe { SHQueryRecycleBinW(PCWSTR(wide.as_ptr()), &mut rb_info) };
    require_bin_available(volume_root, hr.is_ok())?;

    // 3. Check per-volume BitBucket registry settings (NukeOnDelete & MaxCapacity).
    // If MaxCapacity is not explicitly configured in the registry (fresh Windows default),
    // compute Windows' default quota conservatively via GetDiskFreeSpaceExW rather than failing open.
    let mut max_bytes_opt: Option<u64> = None;
    if let Some(vol_guid) = get_volume_guid_name(volume_root) {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let subkey_path = format!(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{}",
            vol_guid
        );
        if let Ok(key) = hkcu.open_subkey(&subkey_path) {
            if let Ok(nuke) = key.get_value::<u32>("NukeOnDelete") {
                if nuke != 0 {
                    return Err(BlockReason::new(
                        "recycle_bin_disabled",
                        format!(
                            "Recycle Bin is disabled on volume '{}' (NukeOnDelete=1) — item would be permanently deleted",
                            volume_root
                        ),
                    ));
                }
            }
            if let Ok(max_mb) = key.get_value::<u32>("MaxCapacity") {
                max_bytes_opt = Some((max_mb as u64).saturating_mul(1_048_576));
            }
        }
    }

    let max_bytes = match max_bytes_opt {
        Some(v) => v,
        None => {
            let mut free_avail = 0u64;
            let mut total = 0u64;
            let mut total_free = 0u64;
            let ok = unsafe {
                GetDiskFreeSpaceExW(
                    PCWSTR(wide.as_ptr()),
                    Some(&mut free_avail),
                    Some(&mut total),
                    Some(&mut total_free),
                )
            };
            if ok.is_err() || total == 0 {
                return Err(BlockReason::new(
                    "recycle_bin_unavailable",
                    format!(
                        "Cannot determine Recycle Bin capacity on volume '{}' (fail-closed)",
                        volume_root
                    ),
                ));
            }
            // Windows default Recycle Bin cap: 10% of first 40 GiB + 5% of remainder.
            const FORTY_GIB: u64 = 40 * 1_073_741_824;
            (total.min(FORTY_GIB) / 10).saturating_add(total.saturating_sub(FORTY_GIB) / 20)
        }
    };

    if max_bytes == 0 || item_size_bytes > max_bytes {
        return Err(BlockReason::new(
            "exceeds_recycle_bin_quota",
            format!(
                "Item size ({} bytes) exceeds Recycle Bin maximum capacity ({} MB) on '{}' — item would be permanently deleted",
                item_size_bytes,
                max_bytes / 1_048_576,
                volume_root
            ),
        ));
    }

    let current_rb_bytes = rb_info.i64Size.max(0) as u64;
    if item_size_bytes >= 64 * 1_048_576
        && current_rb_bytes.saturating_add(item_size_bytes) > max_bytes
    {
        return Err(BlockReason::new(
            "recycle_bin_would_evict",
            format!(
                "Recycling {} MB would exceed remaining Recycle Bin quota on '{}' ({} MB used / {} MB max) and permanently evict earlier items",
                item_size_bytes / 1_048_576,
                volume_root,
                current_rb_bytes / 1_048_576,
                max_bytes / 1_048_576
            ),
        ));
    }

    Ok(())
}

/// Recursively walks a directory to ensure no protected files, VCS metadata (`.git`/`.hg`/`.svn`),
/// embedded reparse points, fresh project build artifacts, or user-excluded paths are inside.
/// Fail-closed: blocks if entry count exceeds `max_entries`, elapsed time exceeds `max_duration`,
/// or a subdirectory cannot be read.
fn verify_directory_tree_safe(
    dir: &Path,
    roots: &ProtectedRoots,
    user_exclusions: &[String],
    max_entries: usize,
    max_duration: Duration,
    min_project_age_days: Option<u64>,
    allow_root_git_file: bool,
) -> Result<u64, BlockReason> {
    let start = Instant::now();
    let mut stack = vec![dir.to_path_buf()];
    let mut entries_seen: usize = 0;
    let mut total_bytes: u64 = 0;

    while let Some(cur) = stack.pop() {
        if start.elapsed() > max_duration {
            return Err(BlockReason::new(
                "dir_walk_timeout",
                format!(
                    "Directory safety verification timed out after {}s (fail-closed)",
                    max_duration.as_secs()
                ),
            ));
        }

        let rd = fs::read_dir(to_win32_path(&cur)).map_err(|e| {
            BlockReason::new(
                "dir_unreadable",
                format!(
                    "Cannot verify directory contents of '{}' (fail-closed): {}",
                    cur.display(),
                    e
                ),
            )
        })?;

        for entry_res in rd {
            entries_seen += 1;
            if entries_seen > max_entries {
                return Err(BlockReason::new(
                    "dir_walk_cap_exceeded",
                    format!(
                        "Directory exceeds safety inspection limit of {} entries (fail-closed)",
                        max_entries
                    ),
                ));
            }
            if entries_seen.is_multiple_of(4096) && start.elapsed() > max_duration {
                return Err(BlockReason::new(
                    "dir_walk_timeout",
                    format!(
                        "Directory safety verification timed out after {}s (fail-closed)",
                        max_duration.as_secs()
                    ),
                ));
            }

            let entry = entry_res.map_err(|e| {
                BlockReason::new(
                    "dir_entry_unreadable",
                    format!("Cannot read directory entry (fail-closed): {}", e),
                )
            })?;
            let child_path = cur.join(entry.file_name());
            let child_norm = normalize_path_lower(&child_path.to_string_lossy());
            let fname_lower = entry.file_name().to_string_lossy().to_lowercase();

            let meta = fs::symlink_metadata(to_win32_path(&child_path)).map_err(|e| {
                BlockReason::new(
                    "dir_entry_metadata_failed",
                    format!(
                        "Cannot inspect '{}' (fail-closed): {}",
                        child_path.display(),
                        e
                    ),
                )
            })?;

            // Block VCS metadata (`.git`, `.hg`, `.svn`) inside any directory being deleted so
            // deleting a repo root or a parent workspace folder cannot bypass project/git guards.
            if matches!(fname_lower.as_str(), ".git" | ".hg" | ".svn") {
                let is_allowed_worktree_link =
                    allow_root_git_file && fname_lower == ".git" && cur == dir && meta.is_file();
                if !is_allowed_worktree_link {
                    return Err(BlockReason::new(
                        "git_metadata_protected",
                        format!(
                            "Directory contains protected VCS repository metadata '{}': blocked for safety",
                            child_path.display()
                        ),
                    )
                    .with_offending_path(child_path.to_string_lossy().to_string()));
                }
            }

            // Check protected rules on every descendant
            if let Some(reason) = check_static_rules(&child_norm, roots, Some(&child_path)) {
                return Err(BlockReason::new(
                    "protected_descendant",
                    format!(
                        "Directory contains protected item '{}': {}",
                        child_path.display(),
                        reason.message
                    ),
                )
                .with_offending_path(child_path.to_string_lossy().to_string())
                .with_remediation_hint(default_remediation_hint(reason.code)));
            }
            if let Err(reason) =
                crate::settings::check_exclusions_list(&child_norm, user_exclusions)
            {
                return Err(BlockReason::new(
                    "user_excluded",
                    format!(
                        "Directory contains user-excluded item '{}': {}",
                        child_path.display(),
                        reason.message
                    ),
                )
                .with_offending_path(child_path.to_string_lossy().to_string()));
            }

            // Do not descend into reparse points inside a directory (fail closed on embedded junctions too)
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                return Err(BlockReason::new(
                    "embedded_reparse_point",
                    format!(
                        "Directory contains a reparse point / junction '{}': blocked for safety",
                        child_path.display()
                    ),
                )
                .with_offending_path(child_path.to_string_lossy().to_string()));
            }

            if meta.is_dir() {
                if let Some(min_age) = min_project_age_days {
                    if crate::project_guard::is_build_artifact_dir(&child_path) {
                        if let Some(project_root) = child_path.parent() {
                            let artifact_name = entry.file_name().to_string_lossy().to_string();
                            crate::project_guard::check_project_age(
                                project_root,
                                &artifact_name,
                                min_age,
                            )
                            .map_err(|r| r.to_block_reason())?;
                        }
                    }
                }
                stack.push(child_path);
            } else {
                total_bytes = total_bytes.saturating_add(meta.len());
            }
        }
    }

    Ok(total_bytes)
}

/// Verifies a secondary Git worktree directory tree contains no protected assets, user
/// exclusions, embedded reparse points, or nested `.git` submodules before `git worktree remove`.
pub(crate) fn verify_worktree_tree_safe(
    worktree_dir: &Path,
    ctx: &SafetyContext,
) -> Result<u64, BlockReason> {
    let roots = collect_protected_roots(ctx);
    let settings_dir = ctx
        .settings_dir
        .clone()
        .or_else(|| ctx.data_dir.clone())
        .unwrap_or_else(|| resolve_data_dir_path(false));
    let loaded;
    let policy = match &ctx.policy {
        Some(policy) => policy,
        None => {
            loaded = crate::settings::SafetyPolicy::load(&settings_dir);
            &loaded
        }
    }
    .as_ref()
    .map_err(|err| BlockReason::new("invalid_safety_policy", err.clone()))?;
    verify_directory_tree_safe(
        worktree_dir,
        &roots,
        &policy.settings.exclusions,
        ctx.max_walk_entries,
        ctx.max_walk_duration,
        None,
        true,
    )
}

/// Primary safety gate used by EVERY destructive path in ATLAS.
/// Fails closed on any ambiguity, protected path, reparse point, non-fixed drive,
/// oversized directory, or disabled/insufficient Recycle Bin.
pub fn check_deletable(path: &Path) -> Result<CanonicalTarget, BlockReason> {
    check_deletable_with_context(path, &SafetyContext::default())
}

/// Same as `check_deletable` with configurable `SafetyContext` (for WS4/WS5 hooks and testing).
pub fn check_deletable_with_context(
    path: &Path,
    ctx: &SafetyContext,
) -> Result<CanonicalTarget, BlockReason> {
    check_deletable_inner(path, ctx, true)
}

/// Runs ALL safety checks (protected roots, Known Folders, junctions/reparse points, VCS/Git/CAD/AI
/// guards, project age, user exclusions, and fixed-volume checks) EXCEPT `check_recycle_bin_capacity`.
///
/// Reserved exclusively for Danger Mode permanent deletion so a full or disabled Recycle Bin does
/// not block an explicitly authorized permanent deletion. Ordinary cleanup MUST always use
/// `check_deletable_with_context`.
pub fn check_deletable_for_permanent_delete(
    path: &Path,
    ctx: &SafetyContext,
) -> Result<CanonicalTarget, BlockReason> {
    check_deletable_inner(path, ctx, false)
}

fn check_deletable_inner(
    path: &Path,
    ctx: &SafetyContext,
    require_recycle_bin: bool,
) -> Result<CanonicalTarget, BlockReason> {
    let raw_str = path.to_string_lossy();
    let trimmed = raw_str.trim();
    if trimmed.is_empty() {
        return Err(BlockReason::new("empty_path", "Empty Path"));
    }

    let roots = collect_protected_roots(ctx);
    let settings_dir = ctx
        .settings_dir
        .clone()
        .or_else(|| ctx.data_dir.clone())
        .unwrap_or_else(|| resolve_data_dir_path(false));
    let loaded;
    let policy = match &ctx.policy {
        Some(policy) => policy,
        None => {
            loaded = crate::settings::SafetyPolicy::load(&settings_dir);
            &loaded
        }
    }
    .as_ref()
    .map_err(|err| BlockReason::new("invalid_safety_policy", err.clone()))?;
    let user_exclusions = &policy.settings.exclusions;

    // 1. Pre-check syntactic path rules before touching the filesystem
    //    (blocks drive roots like D:\ even if unmounted, and protected system paths with ..)
    let pre_norm = normalize_path_lower(trimmed);
    if let Some(reason) = check_static_rules(&pre_norm, &roots, Some(path)) {
        return Err(reason);
    }
    if has_path_traversal(trimmed) {
        return Err(BlockReason::new("path_traversal", "Path Traversal Blocked"));
    }
    crate::settings::check_exclusions_list(&pre_norm, user_exclusions)?;

    // 2-3. Atomically open with FILE_FLAG_OPEN_REPARSE_POINT, reject reparse points on the
    //      live handle, capture consistent metadata/identity, and canonicalize via Win32 handle.
    let opened = open_and_canonicalize_non_reparse(path)?;
    let canonical_path = opened.canonical_path;
    let canonical_norm = normalize_path_lower(&canonical_path.to_string_lossy());

    // 4. Re-check all protected roots, known folders, AI-agent rules, pro extensions, and user exclusions on canonical path
    if let Some(reason) = check_static_rules(&canonical_norm, &roots, Some(&canonical_path)) {
        let off = reason
            .offending_path
            .clone()
            .unwrap_or_else(|| canonical_path.to_string_lossy().to_string());
        return Err(reason.with_offending_path(off));
    }
    if let Err(reason) = crate::settings::check_exclusions_list(&canonical_norm, user_exclusions) {
        return Err(reason.with_offending_path(canonical_path.to_string_lossy().to_string()));
    }

    // 5. True mount-point volume check (GetVolumePathNameW catches volumes mounted in NTFS folders)
    let volume_root = resolve_volume_mount_point(&canonical_path)?;
    check_drive_is_fixed(&volume_root)?;

    let min_project_age = ctx
        .min_project_age_days_override
        .unwrap_or(policy.settings.min_project_age_days);

    // 6. Inspect size & if directory, walk recursively with fail-closed caps + VCS/artifact guards
    let is_dir = opened.is_dir;
    let size_bytes = if is_dir {
        verify_directory_tree_safe(
            &canonical_path,
            &roots,
            user_exclusions,
            ctx.max_walk_entries,
            ctx.max_walk_duration,
            Some(min_project_age),
            false,
        )?
    } else {
        opened.size_bytes
    };

    // 7. Recycle Bin check (policy, SHQueryRecycleBinW, and volume max capacity)
    if require_recycle_bin {
        check_recycle_bin_capacity(&volume_root, size_bytes)?;
    }

    // 8. WS4 project- and git-aware guard (dirty/unpushed/untracked git trees & build-artifact age)
    crate::project_guard::check_path_for_safety(
        &canonical_path,
        Some(&settings_dir),
        Some(min_project_age),
    )?;

    // 9. Optional Phase B extension hook (WS5 settings exclusions / custom tests)
    if let Some(ref hook) = ctx.custom_check {
        hook(&canonical_path)?;
    }

    Ok(CanonicalTarget {
        original_path: path.to_path_buf(),
        canonical_path,
        normalized_lower: canonical_norm,
        is_dir,
        size_bytes,
        mtime_secs: opened.mtime_secs,
        volume_root,
        volume_serial: opened.volume_serial,
        file_index: opened.file_index,
    })
}

/// Fast syntactic-only protection check (does NOT open files or check Recycle Bin).
/// Useful for non-filesystem checks (e.g., validating a git repo path string) or quick pre-filtering.
/// Every actual destructive operation MUST still call `check_deletable`.
pub fn check_path_syntactic(path_str: &str) -> Option<BlockReason> {
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        return Some(BlockReason::new("empty_path", "Empty Path"));
    }
    let roots = collect_protected_roots(&SafetyContext::default());
    let norm = normalize_path_lower(trimmed);
    if let Some(reason) = check_static_rules(&norm, &roots, None) {
        return Some(reason);
    }
    if has_path_traversal(trimmed) {
        return Some(BlockReason::new("path_traversal", "Path Traversal Blocked"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("atlas_safety_test_{}_{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn blocks_drive_roots_profile_root_and_known_folders() {
        for raw in [r"C:\", r"D:\", r"c:", r"C:\Users", r"C:\Users\Public"] {
            let err = check_deletable(Path::new(raw))
                .expect_err(&format!("Expected '{}' to be blocked", raw));
            assert!(
                matches!(
                    err.code,
                    "protected_drive_root" | "protected_profile_root" | "protected_known_folder"
                ),
                "Unexpected block code for '{}': {:?}",
                raw,
                err
            );
        }

        if let Ok(profile) = env::var("USERPROFILE") {
            let err = check_deletable(Path::new(&profile))
                .expect_err("Expected %USERPROFILE% to be blocked");
            assert!(matches!(
                err.code,
                "protected_profile_root" | "protected_known_folder"
            ));

            let docs = PathBuf::from(&profile).join("Documents");
            let err_docs = check_deletable(&docs)
                .expect_err("Expected %USERPROFILE%\\Documents folder itself to be blocked");
            assert_eq!(err_docs.code, "protected_known_folder");
        }
    }

    #[test]
    fn allows_file_inside_simulated_known_folder_while_blocking_folder_itself() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let fake_home = make_temp_dir("known_folder");
        let fake_docs = fake_home.join("Documents");
        fs::create_dir_all(&fake_docs).unwrap();
        let child_file = fake_docs.join("report.tmp");
        fs::write(&child_file, b"hello").unwrap();

        let ctx = SafetyContext {
            user_home_override: Some(fake_home.clone()),
            ..Default::default()
        };

        // Folder itself is blocked
        let err = check_deletable_with_context(&fake_docs, &ctx)
            .expect_err("Known folder Documents itself must be blocked");
        assert_eq!(err.code, "protected_known_folder");

        // File inside Documents is allowed
        let ok = check_deletable_with_context(&child_file, &ctx)
            .expect("Regular file inside Documents should be allowed");
        assert!(!ok.is_dir);
        assert_eq!(ok.size_bytes, 5);

        let _ = fs::remove_dir_all(&fake_home);
    }

    #[test]
    fn blocks_folder_containing_rvt_file() {
        let root = make_temp_dir("rvt_folder");
        let nested = root.join("sub").join("deep");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("tower.rvt"), b"revit model").unwrap();
        fs::write(root.join("notes.tmp"), b"temp").unwrap();

        let err = check_deletable(&root).expect_err("Folder containing .rvt must be blocked");
        assert_eq!(err.code, "protected_descendant");
        assert!(err.message.to_lowercase().contains(".rvt"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn blocks_junction_reparse_point() {
        let root = make_temp_dir("junction");
        let target = root.join("real_target");
        let link = root.join("my_junction");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("a.txt"), b"data").unwrap();

        // Create NTFS directory junction via cmd /c mklink /J (works without admin!)
        let status = Command::new("cmd")
            .args([
                "/c",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .status()
            .expect("spawn mklink");
        assert!(status.success(), "mklink /J failed");

        let err = check_deletable(&link).expect_err("Junction must be blocked");
        assert_eq!(err.code, "reparse_point");

        // Also deleting a parent containing a junction must be blocked
        let err_parent = check_deletable(&root).expect_err("Parent of junction must be blocked");
        assert_eq!(err_parent.code, "embedded_reparse_point");

        // Clean up junction safely via RemoveDirectoryW (does not delete target)
        let _ = fs::remove_dir(&link);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn protects_ai_agent_data_and_allows_explicit_cache_logs_temp() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let fake_home = make_temp_dir("ai_agent");

        // Create protected AI-agent paths
        let protected_paths = [
            fake_home
                .join(".claude")
                .join("projects")
                .join("p1")
                .join("memory")
                .join("notes.md"),
            fake_home.join(".claude").join("settings.json"),
            fake_home
                .join(".claude")
                .join("skills")
                .join("my-skill")
                .join("SKILL.md"),
            fake_home.join(".codex").join("config.toml"),
            fake_home.join(".gemini").join("settings.json"),
            fake_home.join(".cursor").join("User").join("settings.json"),
            fake_home.join(".continue").join("config.json"),
            fake_home.join(".aider.chat.history.md"),
            fake_home.join("work").join(".aider.input.history"),
            fake_home.join(".ollama").join("id_ed25519"),
            fake_home
                .join(".claude")
                .join("cache")
                .join("memory")
                .join("sneaky.txt"),
        ];

        for p in &protected_paths {
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(p, b"secret").unwrap();
        }

        // Create cleanable explicit cache/logs/temp and ollama models
        let allowed_paths = [
            fake_home.join(".claude").join("cache").join("tmp.bin"),
            fake_home.join(".claude").join("logs").join("session.log"),
            fake_home.join(".claude").join("temp").join("scratch.tmp"),
            fake_home.join(".codex").join("logs").join("run.log"),
            fake_home.join(".gemini").join("cache").join("index.tmp"),
            fake_home.join(".cursor").join("logs").join("app.log"),
            fake_home.join(".continue").join("cache").join("c.tmp"),
            fake_home
                .join(".ollama")
                .join("models")
                .join("blobs")
                .join("sha256-123"),
        ];

        for p in &allowed_paths {
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(p, b"cache").unwrap();
        }

        let ctx = SafetyContext {
            user_home_override: Some(fake_home.clone()),
            ..Default::default()
        };

        for p in &protected_paths {
            let res = check_deletable_with_context(p, &ctx);
            assert!(
                res.is_err(),
                "Expected AI-agent path to be BLOCKED: {}",
                p.display()
            );
        }

        // AI-agent root directories themselves must be blocked
        for root_name in AI_AGENT_ROOT_DIRS {
            let root_p = fake_home.join(root_name);
            let res = check_deletable_with_context(&root_p, &ctx);
            assert!(
                res.is_err(),
                "Expected AI-agent root to be BLOCKED: {}",
                root_p.display()
            );
        }

        for p in &allowed_paths {
            let res = check_deletable_with_context(p, &ctx);
            assert!(
                res.is_ok(),
                "Expected explicit cache/logs/temp/ollama-models path to be ALLOWED: {} (err: {:?})",
                p.display(),
                res.err()
            );
        }

        let _ = fs::remove_dir_all(&fake_home);
    }

    #[test]
    fn dir_walk_fails_closed_when_entry_cap_exceeded() {
        let root = make_temp_dir("walk_cap");
        for i in 0..10 {
            fs::write(root.join(format!("f{}.tmp", i)), b"x").unwrap();
        }

        let ctx = SafetyContext {
            max_walk_entries: 5,
            ..Default::default()
        };

        let err = check_deletable_with_context(&root, &ctx)
            .expect_err("Must fail closed when walk cap exceeded");
        assert_eq!(err.code, "dir_walk_cap_exceeded");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn user_exclusions_from_settings_are_enforced() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let data_dir = make_temp_dir("exclusions_data");
        let work_dir = make_temp_dir("exclusions_work");
        let kept_file = work_dir.join("keep_me.bak");
        let normal_file = work_dir.join("disposable.tmp");
        let kept_sub = work_dir.join("protected_sub");
        fs::create_dir_all(&kept_sub).unwrap();
        let nested_file = kept_sub.join("notes.txt");

        fs::write(&kept_file, b"important").unwrap();
        fs::write(&normal_file, b"temp").unwrap();
        fs::write(&nested_file, b"nested").unwrap();

        let settings = crate::settings::AtlasSettings {
            exclusions: vec!["*.bak".to_string(), kept_sub.to_string_lossy().to_string()],
            ..Default::default()
        };
        crate::settings::save_settings(&data_dir, &settings).unwrap();

        let ctx = SafetyContext {
            data_dir: Some(data_dir.clone()),
            ..Default::default()
        };

        let err_glob = check_deletable_with_context(&kept_file, &ctx)
            .expect_err("Glob-excluded file must be blocked");
        assert_eq!(err_glob.code, "user_excluded");

        let err_nested = check_deletable_with_context(&nested_file, &ctx)
            .expect_err("Prefix-excluded file must be blocked");
        assert_eq!(err_nested.code, "user_excluded");

        let err_parent = check_deletable_with_context(&work_dir, &ctx)
            .expect_err("Parent dir containing excluded file must be blocked");
        assert_eq!(err_parent.code, "user_excluded");

        assert!(
            check_deletable_with_context(&normal_file, &ctx).is_ok(),
            "Non-excluded temp file should be allowed"
        );

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&work_dir);
    }

    #[test]
    fn blocks_boot_system_roots_and_other_user_known_folders() {
        for raw in [
            r"C:\Boot",
            r"C:\Boot\BCD",
            r"C:\EFI",
            r"C:\bootmgr",
            r"C:\BOOTNXT",
            r"C:\pagefile.sys",
            r"C:\hiberfil.sys",
            r"D:\EFI\Microsoft\Boot\bootmgfw.efi",
        ] {
            let err = check_path_syntactic(raw)
                .unwrap_or_else(|| panic!("Expected boot/system path '{}' to be blocked", raw));
            assert_eq!(err.code, "protected_system_path", "path={raw}");
        }

        for raw in [
            r"C:\Users\OtherUser\Documents",
            r"C:\Users\OtherUser\Desktop",
            r"C:\Users\OtherUser\AppData",
            r"C:\Users\OtherUser\AppData\Local",
        ] {
            let err = check_path_syntactic(raw).unwrap_or_else(|| {
                panic!("Expected other-user known folder '{}' to be blocked", raw)
            });
            assert_eq!(err.code, "protected_known_folder", "path={raw}");
        }

        let ai_other = check_path_syntactic(r"C:\Users\OtherUser\.claude\settings.json")
            .expect("Other user AI-agent data must be blocked");
        assert_eq!(ai_other.code, "protected_ai_agent_data");
    }

    #[test]
    fn revit_four_digit_filename_without_sibling_master_remains_protected() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = make_temp_dir("revit_master_vs_backup");
        let standalone_master = root.join("Tower.2025.rvt");
        fs::write(&standalone_master, b"master bim model").unwrap();

        let err = check_deletable(&standalone_master)
            .expect_err("Standalone Tower.2025.rvt without Tower.rvt master MUST be blocked");
        assert_eq!(err.code, "protected_pro_asset");

        // Now add a real sibling master `Tower.rvt` -> `Tower.0001.rvt` is a genuine backup and allowed.
        let master = root.join("Tower.rvt");
        let backup = root.join("Tower.0001.rvt");
        fs::write(&master, b"primary master").unwrap();
        fs::write(&backup, b"backup copy").unwrap();

        assert!(
            check_deletable(&master).is_err(),
            "Master Tower.rvt must remain strictly protected"
        );
        assert!(
            check_deletable(&backup).is_ok(),
            "Genuine backup Tower.0001.rvt with sibling Tower.rvt should be allowed"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn blocks_parent_folder_containing_descendant_git_repo() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = make_temp_dir("descendant_git");
        let nested_repo = root.join("client_a").join("my_app");
        fs::create_dir_all(nested_repo.join(".git")).unwrap();
        fs::write(
            nested_repo.join(".git").join("HEAD"),
            "ref: refs/heads/main\n",
        )
        .unwrap();
        fs::write(nested_repo.join("main.rs"), "fn main() {}\n").unwrap();

        let err = check_deletable(&root)
            .expect_err("Deleting parent folder containing descendant .git MUST be blocked");
        assert_eq!(err.code, "git_metadata_protected");

        let err_repo = check_deletable(&nested_repo)
            .expect_err("Deleting git repo root itself MUST be blocked");
        assert_eq!(err_repo.code, "git_metadata_protected");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn junctioned_known_folder_and_home_canonicalize_protected_roots() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = make_temp_dir("junction_protected_root");
        let real_docs = root.join("real_docs_target");
        let fake_home = root.join("home");
        fs::create_dir_all(&real_docs).unwrap();
        fs::create_dir_all(&fake_home).unwrap();
        let link_docs = fake_home.join("Documents");

        let status = Command::new("cmd")
            .args([
                "/c",
                "mklink",
                "/J",
                &link_docs.to_string_lossy(),
                &real_docs.to_string_lossy(),
            ])
            .status()
            .expect("spawn mklink");
        assert!(status.success(), "mklink /J failed");

        let ctx = SafetyContext {
            user_home_override: Some(fake_home.clone()),
            ..Default::default()
        };

        // Targeting the canonical destination `real_docs` directly must STILL be blocked as a Known Folder!
        let err = check_deletable_with_context(&real_docs, &ctx)
            .expect_err("Canonical target of junctioned Documents folder must be protected");
        assert_eq!(err.code, "protected_known_folder");

        let _ = fs::remove_dir(&link_docs);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn to_win32_path_applies_extended_prefix_above_248_without_breaking_short_or_traversal() {
        let short = PathBuf::from(r"C:\Temp\short.txt");
        assert_eq!(to_win32_path(&short), short);

        let long_seg = "a".repeat(60);
        let long_drive = PathBuf::from(format!(r"C:\Temp\{s}\{s}\{s}\{s}\leaf.tmp", s = long_seg));
        assert!(long_drive.to_string_lossy().len() >= 248);
        let prefixed = to_win32_path(&long_drive);
        assert!(
            prefixed.to_string_lossy().starts_with(r"\\?\C:\Temp\"),
            "got: {}",
            prefixed.display()
        );
        // Idempotent when already prefixed
        assert_eq!(to_win32_path(&prefixed), prefixed);

        // Forward slashes normalized to backslashes under \\?\
        let long_fwd = PathBuf::from(format!("C:/Temp/{s}/{s}/{s}/{s}/leaf.tmp", s = long_seg));
        let prefixed_fwd = to_win32_path(&long_fwd);
        assert_eq!(prefixed_fwd, prefixed);

        // UNC path -> \\?\UNC\
        let long_unc = PathBuf::from(format!(
            r"\\fileserver\share\{s}\{s}\{s}\{s}\leaf.tmp",
            s = long_seg
        ));
        let prefixed_unc = to_win32_path(&long_unc);
        assert!(
            prefixed_unc
                .to_string_lossy()
                .starts_with(r"\\?\UNC\fileserver\share\"),
            "got: {}",
            prefixed_unc.display()
        );

        // Traversal segments are NOT wrapped in \\?\ so traversal guards catch them
        let long_trav = PathBuf::from(format!(
            r"C:\Temp\{s}\{s}\{s}\{s}\..\secret.tmp",
            s = long_seg
        ));
        assert_eq!(to_win32_path(&long_trav), long_trav);
    }

    #[test]
    fn long_path_over_260_chars_passes_safety_and_blocks_protected_descendants() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = make_temp_dir("long_path_safety");
        let seg = "nested_segment_0123456789_abcdefghij_0123456789";
        let deep_dir = root.join(seg).join(seg).join(seg).join(seg).join(seg);
        assert!(
            deep_dir.to_string_lossy().len() > 260,
            "expected >260 chars, got {}",
            deep_dir.to_string_lossy().len()
        );
        fs::create_dir_all(to_win32_path(&deep_dir)).expect("create deep dir");

        let safe_file = deep_dir.join("ephemeral_cache.tmp");
        fs::write(to_win32_path(&safe_file), b"long path payload").expect("write deep file");

        let ctx = SafetyContext::for_data_dir(Some(&root.join("data")));
        let target = check_deletable_with_context(&safe_file, &ctx)
            .expect("safe >260-char file must pass safety checks");
        assert!(!target.canonical_path.to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(target.size_bytes, 17);

        // Adding a protected .rvt inside the >260-char dir must block the parent dir
        let protected_file = deep_dir.join("master_model.rvt");
        fs::write(to_win32_path(&protected_file), b"revit").expect("write deep rvt");
        let err = check_deletable_with_context(&root, &ctx)
            .expect_err("deep >260-char .rvt must block ancestor directory");
        assert_eq!(err.code, "protected_descendant");

        let _ = fs::remove_file(to_win32_path(&safe_file));
        let _ = fs::remove_file(to_win32_path(&protected_file));
        let _ = fs::remove_dir_all(to_win32_path(&root));
    }

    #[test]
    fn permanent_delete_check_bypasses_recycle_bin_quota_but_enforces_all_other_guards() {
        let root = make_temp_dir("perm_quota_bypass");
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let file = root.join("large_cache.tmp");
        let protected = root.join("source.rvt");
        fs::write(&file, b"payload").unwrap();
        fs::write(&protected, b"revit").unwrap();

        let ctx = SafetyContext::for_data_dir(Some(&data_dir));
        let _zero_bin = crate::safety::bin_fixture::capacity(0);

        // Ordinary recycle check MUST fail when Recycle Bin is unavailable
        let err = check_deletable_with_context(&file, &ctx)
            .expect_err("ordinary delete must fail when bin is unavailable");
        assert_eq!(err.code, "recycle_bin_unavailable");

        // Permanent delete check MUST succeed despite unavailable Recycle Bin
        let ok = check_deletable_for_permanent_delete(&file, &ctx)
            .expect("permanent delete should bypass Recycle Bin quota");
        assert_eq!(ok.size_bytes, 7);

        // Protected assets MUST still be blocked under permanent delete
        let prot_err = check_deletable_for_permanent_delete(&protected, &ctx)
            .expect_err("protected .rvt must still be blocked in permanent delete");
        assert_eq!(prot_err.code, "protected_pro_asset");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn explain_path_protection_reports_offending_child_and_hint() {
        let root = make_temp_dir("explain_protection");
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).unwrap();

        let proj_rvt = root.join("proj_rvt");
        fs::create_dir_all(&proj_rvt).unwrap();
        let rvt_file = proj_rvt.join("model.rvt");
        fs::write(&rvt_file, b"revit").unwrap();

        let expl_rvt = explain_path_protection(&proj_rvt, Some(&data_dir));
        assert_eq!(expl_rvt["blocked"], serde_json::json!(true));
        assert_eq!(
            expl_rvt["block_code"],
            serde_json::json!("protected_descendant")
        );
        assert!(expl_rvt["offending_path"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .ends_with("model.rvt"));
        assert!(!expl_rvt["remediation_hint"].as_str().unwrap().is_empty());

        let proj_git = root.join("proj_git");
        let git_dir = proj_git.join(".git");
        fs::create_dir_all(&git_dir).unwrap();
        let expl_git = explain_path_protection(&proj_git, Some(&data_dir));
        assert_eq!(expl_git["blocked"], serde_json::json!(true));
        assert_eq!(
            expl_git["block_code"],
            serde_json::json!("git_metadata_protected")
        );
        assert!(expl_git["offending_path"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .ends_with(".git"));

        let excl_dir = root.join("proj_excl");
        fs::create_dir_all(&excl_dir).unwrap();
        let excl_file = excl_dir.join("keep.secret");
        fs::write(&excl_file, b"secret").unwrap();
        let settings = crate::settings::AtlasSettings {
            exclusions: vec!["*.secret".to_string()],
            ..Default::default()
        };
        crate::settings::save_settings(&data_dir, &settings).unwrap();
        let expl_ex = explain_path_protection(&excl_dir, Some(&data_dir));
        assert_eq!(expl_ex["blocked"], serde_json::json!(true));
        assert_eq!(expl_ex["block_code"], serde_json::json!("user_excluded"));
        assert!(expl_ex["offending_path"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .ends_with("keep.secret"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn phase4_protects_browser_profiles_telegram_tdata_and_pro_master_exts() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = make_temp_dir("phase4_safety_blocks");
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let ctx = SafetyContext::for_data_dir(Some(&data_dir));

        // `#125` Chromium profile protected vs cache-only allowlist
        let chrome_profile = root
            .join("Google")
            .join("Chrome")
            .join("User Data")
            .join("Default");
        for blocked_rel in [
            "Cookies",
            r"Network\Cookies",
            "Login Data",
            "History",
            "Bookmarks",
            r"Extensions\ext1\manifest.json",
            r"Local Storage\leveldb\000003.log",
            r"Session Storage\000003.log",
            r"IndexedDB\https_example.com_0.indexeddb.leveldb\LOCK",
        ] {
            let p = chrome_profile.join(blocked_rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"secret").unwrap();
            let err = check_deletable_with_context(&p, &ctx)
                .expect_err(&format!("Chrome path must be blocked: {blocked_rel}"));
            assert_eq!(err.code, "browser_profile_protected", "path={blocked_rel}");
        }
        // Fail-closed Chromium profile roots, Local State DPAPI key, Preferences, Sessions
        for extra_blocked in [
            root.join(r"Google\Chrome\User Data"),
            root.join(r"Google\Chrome\User Data\Default"),
            root.join(r"Google\Chrome\User Data\Local State"),
            root.join(r"Google\Chrome\User Data\Default\Preferences"),
            root.join(r"Google\Chrome\User Data\Default\Secure Preferences"),
            root.join(r"Google\Chrome\User Data\Default\Sessions\Tabs_1"),
        ] {
            if extra_blocked
                .file_name()
                .is_some_and(|n| n != "User Data" && n != "Default")
            {
                fs::create_dir_all(extra_blocked.parent().unwrap()).unwrap();
                fs::write(&extra_blocked, b"secret").unwrap();
            } else {
                fs::create_dir_all(&extra_blocked).unwrap();
            }
            let err = check_deletable_with_context(&extra_blocked, &ctx)
                .expect_err(&format!("Chrome path must be blocked: {extra_blocked:?}"));
            assert_eq!(err.code, "browser_profile_protected");
        }
        // Nested Cache\Cache_Data under a protected Chromium folder must still be blocked
        let nested_bypass =
            root.join(r"Google\Chrome\User Data\Profile 2\Cookies\Cache\Cache_Data\bypass.bin");
        fs::create_dir_all(nested_bypass.parent().unwrap()).unwrap();
        fs::write(&nested_bypass, b"secret").unwrap();
        let bypass_err = check_deletable_with_context(&nested_bypass, &ctx)
            .expect_err("Nested Cache_Data under Cookies must be blocked");
        assert_eq!(bypass_err.code, "browser_profile_protected");
        for allowed_rel in [
            r"Cache\Cache_Data\f_0001",
            r"Code Cache\js\entry",
            r"GPUCache\data_0",
        ] {
            let p = chrome_profile.join(allowed_rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"cache").unwrap();
            assert!(
                check_deletable_with_context(&p, &ctx).is_ok(),
                "Chrome cache path should be allowed: {allowed_rel}"
            );
        }

        // `#125` Firefox / Zen protected DBs vs cache2\entries
        let ff_profile = root
            .join("Mozilla")
            .join("Firefox")
            .join("Profiles")
            .join("abcd.default");
        for blocked_rel in [
            "places.sqlite",
            "cookies.sqlite",
            "logins.json",
            "key4.db",
            "prefs.js",
            "sessionstore.jsonlz4",
            "cert9.db",
            r"storage\default\https+++example.com\idb\idb.sqlite",
        ] {
            let p = ff_profile.join(blocked_rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"db").unwrap();
            let err = check_deletable_with_context(&p, &ctx)
                .expect_err(&format!("Firefox file must be blocked: {blocked_rel}"));
            assert_eq!(err.code, "browser_profile_protected");
        }
        let ff_root_err = check_deletable_with_context(&ff_profile, &ctx)
            .expect_err("Firefox profile root must be blocked");
        assert_eq!(ff_root_err.code, "browser_profile_protected");
        let ff_cache = ff_profile.join("cache2").join("entries").join("entry1");
        fs::create_dir_all(ff_cache.parent().unwrap()).unwrap();
        fs::write(&ff_cache, b"cache").unwrap();
        assert!(check_deletable_with_context(&ff_cache, &ctx).is_ok());

        // `#129` Telegram tdata & chat DBs
        let tdata = root.join("Telegram Desktop").join("tdata");
        for blocked_rel in [
            "key_datas",
            "D877F783D5D3EF8Cs",
            "settings1",
            "usertag",
            r"user_data\settings",
        ] {
            let p = tdata.join(blocked_rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"tg").unwrap();
            let err = check_deletable_with_context(&p, &ctx)
                .expect_err(&format!("Telegram path must be blocked: {blocked_rel}"));
            assert_eq!(err.code, "messaging_session_protected");
        }
        let tdata_root_err = check_deletable_with_context(&tdata, &ctx)
            .expect_err("Telegram tdata root must be blocked");
        assert_eq!(tdata_root_err.code, "messaging_session_protected");
        for allowed_rel in [
            r"user_data\media_cache\0\thumb.bin",
            r"user_data\cache\0\item.bin",
        ] {
            let p = tdata.join(allowed_rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"media").unwrap();
            assert!(check_deletable_with_context(&p, &ctx).is_ok());
        }
        for chat_db in [
            r"WhatsApp\Databases\msgstore.db.crypt14",
            r"WhatsApp\ChatStorage.sqlite",
        ] {
            let p = root.join(chat_db);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"db").unwrap();
            let err = check_deletable_with_context(&p, &ctx)
                .expect_err(&format!("Chat DB must be blocked: {chat_db}"));
            assert_eq!(err.code, "messaging_session_protected");
        }

        // `#126/#127/#128/#132` Pro master extensions
        let masters = root.join("masters");
        fs::create_dir_all(&masters).unwrap();
        for ext in [
            "als", "flp", "rpp", "aep", "prproj", "drp", "cr3", "nef", "dng", "lrcat", "3mf",
            "stl", "step", "sldprt",
        ] {
            let p = masters.join(format!("project.{ext}"));
            fs::write(&p, b"master").unwrap();
            let err = check_deletable_with_context(&p, &ctx)
                .expect_err(&format!("Master .{ext} must be blocked"));
            assert_eq!(err.code, "protected_pro_asset");
        }

        let _ = fs::remove_dir_all(&root);
    }
}

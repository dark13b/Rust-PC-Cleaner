//! Phase 4 developer-environment audits (#113, #115..#119, #121, #122).
//!
//! Everything here is read-only: it measures and reports, never deletes or writes. Actionable
//! caches are surfaced as `CleanerItem`s (via `packages::scan_package_caches`) so they still go
//! through the normal plan -> `safety::check_deletable` -> Recycle Bin path. Roots are never
//! taken from HTTP input; reparse points and cloud placeholders are skipped everywhere.

use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, decode_child_output, dir_stats_bounded, now_unix_secs,
    unix_secs_to_rfc3339, CleanerItem,
};
use crate::project_guard::{check_path_guard, run_command_with_timeout, ProjectGuardConfig};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT,
};

const MAX_WALK: usize = 50_000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUNTIME_TIMEOUT: Duration = Duration::from_secs(5);
const DORMANT_DAYS: u64 = 14;
const SQLITE_RECLAIM_MIN: u64 = 50 * 1024 * 1024;
/// Reparse point | offline | recall-on-open | recall-on-data-access (cloud placeholders).
const SKIP_ATTRS: u32 = 0x400 | 0x1000 | 0x4_0000 | 0x40_0000;

fn skip(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & SKIP_ATTRS != 0
}

fn real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !skip(&m))
}

fn child_dirs(p: &Path) -> Vec<PathBuf> {
    fs::read_dir(p)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|c| real_dir(c))
        .collect()
}

fn dir_name_lower(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn dir_size(p: &Path) -> (u64, Option<u64>) {
    let (s, m, _) = dir_stats_bounded(p, MAX_WALK);
    (s, m)
}

fn age(newest: Option<u64>, now: u64) -> u64 {
    newest.map_or(0, |m| age_days_from_unix_secs(m, now))
}

fn parse_ver(s: &str) -> Vec<u64> {
    s.split(|c: char| !c.is_ascii_digit())
        .filter_map(|p| p.parse().ok())
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Roots (never from HTTP input)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct DevRoots {
    pub home: PathBuf,
    pub local: PathBuf,
    pub roaming: PathBuf,
    pub program_data: PathBuf,
    pub program_files: PathBuf,
    pub system_drive: PathBuf,
    pub cargo_home: PathBuf,
    pub rustup_home: PathBuf,
    pub gradle_home: PathBuf,
    pub android_sdk: PathBuf,
    pub avd_home: PathBuf,
    pub rustup_toolchain_env: Option<String>,
    pub project_roots: Vec<PathBuf>,
}

impl DevRoots {
    /// Derives every location from `home` (used by tests with a temp dir).
    pub fn with_home(home: &Path) -> Self {
        let local = home.join("AppData").join("Local");
        let project_roots = [
            "source",
            "repos",
            "projects",
            "dev",
            "code",
            "src",
            "work",
            "workspace",
            "GitHub",
            "Documents",
        ]
        .iter()
        .map(|d| home.join(d))
        .filter(|p| p.is_dir())
        .collect();
        Self {
            home: home.to_path_buf(),
            roaming: home.join("AppData").join("Roaming"),
            program_data: home.join("ProgramData"),
            program_files: home.join("ProgramFiles"),
            system_drive: home.join("SystemDrive"),
            cargo_home: home.join(".cargo"),
            rustup_home: home.join(".rustup"),
            gradle_home: home.join(".gradle"),
            android_sdk: local.join("Android").join("Sdk"),
            avd_home: home.join(".android").join("avd"),
            local,
            rustup_toolchain_env: None,
            project_roots,
        }
    }

    pub fn from_env() -> Self {
        let env_path = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let home = env_path("USERPROFILE").unwrap_or_else(|| PathBuf::from("."));
        let mut r = Self::with_home(&home);
        for (key, slot) in [
            ("LOCALAPPDATA", &mut r.local),
            ("APPDATA", &mut r.roaming),
            ("ProgramData", &mut r.program_data),
            ("ProgramFiles", &mut r.program_files),
            ("CARGO_HOME", &mut r.cargo_home),
            ("RUSTUP_HOME", &mut r.rustup_home),
            ("GRADLE_USER_HOME", &mut r.gradle_home),
            ("ANDROID_AVD_HOME", &mut r.avd_home),
        ] {
            if let Some(p) = env_path(key) {
                *slot = p;
            }
        }
        r.android_sdk = env_path("ANDROID_HOME")
            .or_else(|| env_path("ANDROID_SDK_ROOT"))
            .unwrap_or_else(|| r.local.join("Android").join("Sdk"));
        r.system_drive = env_path("SystemDrive")
            .map(|p| PathBuf::from(format!("{}\\", p.to_string_lossy().trim_end_matches('\\'))))
            .unwrap_or_else(|| PathBuf::from("C:\\"));
        r.rustup_toolchain_env = std::env::var("RUSTUP_TOOLCHAIN")
            .ok()
            .filter(|v| !v.is_empty());
        r
    }
}

// ---------------------------------------------------------------------------------------------
// #113 Docker / Podman storage (read-only `system df`)
// ---------------------------------------------------------------------------------------------

/// Parses Docker-style human sizes (`"2.6GB"`, `"1.2kB (45%)"`) into bytes.
fn parse_human_size(s: &str) -> u64 {
    let t = s.split_whitespace().next().unwrap_or("");
    let (num, unit) = t.split_at(t.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(t.len()));
    let mul = match unit.to_ascii_lowercase().as_str() {
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        "kib" => 1024.0,
        "mib" => 1048576.0,
        "gib" => 1073741824.0,
        _ => 1.0,
    };
    (num.parse::<f64>().unwrap_or(0.0) * mul) as u64
}

fn df_rows(stdout: &str) -> Vec<Value> {
    match serde_json::from_str::<Value>(stdout.trim()) {
        Ok(Value::Array(a)) => a,
        Ok(o @ Value::Object(_)) => vec![o],
        _ => stdout
            .lines()
            .filter_map(|l| serde_json::from_str(l.trim()).ok())
            .collect(),
    }
}

/// Builds one `runtimes[]` entry from `system df` stdout (`None` = CLI missing, daemon stopped,
/// or timed out). Never errors.
pub fn runtime_entry(runtime: &str, df_stdout: Option<&str>) -> Value {
    let rows = df_stdout.map(df_rows).unwrap_or_default();
    let mut v = json!({
        "runtime": runtime,
        "daemon_running": !rows.is_empty(),
        "status_note": if df_stdout.is_none() {
            format!("{runtime} CLI not found, daemon not running, or timed out")
        } else if rows.is_empty() {
            format!("{runtime} returned no parsable storage rows")
        } else {
            format!("{runtime} storage read via `{runtime} system df` (read-only)")
        },
        "safe_prune_commands": if runtime == "docker" {
            vec!["docker image prune", "docker container prune", "docker builder prune"]
        } else {
            vec!["podman image prune", "podman container prune"]
        },
        "volume_warning": format!(
            "Volumes may hold database/user data. ATLAS never suggests `{runtime} volume prune`; review `{runtime} volume ls` first."
        ),
    });
    for k in ["images", "containers", "build_cache", "volumes"] {
        v[format!("{k}_total_bytes")] = json!(0u64);
        v[format!("{k}_reclaimable_bytes")] = json!(0u64);
    }
    for row in &rows {
        let ty = row["Type"].as_str().unwrap_or("").to_ascii_lowercase();
        let key = match () {
            _ if ty.contains("image") => "images",
            _ if ty.contains("container") => "containers",
            _ if ty.contains("volume") => "volumes",
            _ if ty.contains("build") => "build_cache",
            _ => continue,
        };
        let bytes = |raw: &str, human: &str| {
            row[raw]
                .as_u64()
                .unwrap_or_else(|| row[human].as_str().map_or(0, parse_human_size))
        };
        v[format!("{key}_total_bytes")] = json!(bytes("RawSize", "Size"));
        v[format!("{key}_reclaimable_bytes")] = json!(bytes("RawReclaimable", "Reclaimable"));
    }
    v
}

fn probe_runtime(prog: &str, args: &[&str]) -> Option<String> {
    let exe = crate::cleaners::packages::resolve_tool_on_path(prog)?;
    let mut cmd = Command::new(exe);
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    let out = run_command_with_timeout(&mut cmd, RUNTIME_TIMEOUT)?;
    out.status
        .success()
        .then(|| decode_child_output(&out.stdout))
}

pub fn container_runtimes_report() -> Value {
    let docker = probe_runtime("docker", &["system", "df", "--format", "{{json .}}"]);
    let podman = probe_runtime("podman", &["system", "df", "--format", "json"]);
    json!({ "runtimes": [
        runtime_entry("docker", docker.as_deref()),
        runtime_entry("podman", podman.as_deref()),
    ]})
}

// ---------------------------------------------------------------------------------------------
// Shared bounded walkers
// ---------------------------------------------------------------------------------------------

/// Visits `roots` depth-first (never crossing reparse points / placeholders). `visit` returns
/// whether to descend into the directory it was given.
fn walk_dirs(roots: &[PathBuf], max_depth: usize, mut visit: impl FnMut(&Path) -> bool) {
    for root in roots {
        let mut stack = vec![(root.clone(), 0usize)];
        let mut seen = 0usize;
        if !real_dir(root) {
            continue;
        }
        while let Some((dir, depth)) = stack.pop() {
            seen += 1;
            if seen > MAX_WALK {
                break;
            }
            if !visit(&dir) || depth >= max_depth {
                continue;
            }
            stack.extend(child_dirs(&dir).into_iter().map(|c| (c, depth + 1)));
        }
    }
}

#[derive(Default)]
struct ProjectTree {
    node_modules: Vec<PathBuf>,
    cargo_targets: Vec<PathBuf>,
    ipynb_checkpoints: Vec<PathBuf>,
}

fn scan_project_tree(roots: &[PathBuf]) -> ProjectTree {
    let mut t = ProjectTree::default();
    walk_dirs(roots, 5, |d| match dir_name_lower(d).as_str() {
        "node_modules" => {
            t.node_modules.push(d.to_path_buf());
            false
        }
        ".ipynb_checkpoints" => {
            t.ipynb_checkpoints.push(d.to_path_buf());
            false
        }
        "target" => {
            // A `target` is only a Rust build dir when a sibling Cargo.toml exists.
            if d.parent().is_some_and(|p| p.join("Cargo.toml").is_file()) {
                t.cargo_targets.push(d.to_path_buf());
            }
            false
        }
        ".git" | ".venv" | "venv" | "__pycache__" | "site-packages" | "appdata" => false,
        _ => true,
    });
    t
}

/// `(volume_serial, file_index, link_count)` via a zero-access handle (no data read, no recall).
fn file_identity(path: &Path) -> Option<(u32, u64, u32)> {
    let f = fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(7)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle() as isize), &mut info) }.ok()?;
    Some((
        info.dwVolumeSerialNumber,
        ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        info.nNumberOfLinks,
    ))
}

// ---------------------------------------------------------------------------------------------
// Cache-directory findings shared by #115 / #116 / #121 / #122 (audit rows + CleanerItems)
// ---------------------------------------------------------------------------------------------

struct Found {
    group: &'static str,
    kind: &'static str,
    label: String,
    path: PathBuf,
    size: u64,
    age_days: u64,
    risk: &'static str,
    cmd: Option<&'static str>,
    /// Emit a `CleanerItem`? (`false` for rows already covered by `packages` specs or advisory.)
    actionable: bool,
}

struct FoundSpec {
    group: &'static str,
    kind: &'static str,
    risk: &'static str,
    cmd: Option<&'static str>,
    actionable: bool,
}

fn push_found(out: &mut Vec<Found>, now: u64, s: &FoundSpec, label: &str, path: PathBuf) {
    if !real_dir(&path) {
        return;
    }
    let (size, newest) = dir_size(&path);
    if size > 0 {
        out.push(Found {
            group: s.group,
            kind: s.kind,
            label: label.to_string(),
            path,
            size,
            age_days: age(newest, now),
            risk: s.risk,
            cmd: s.cmd,
            actionable: s.actionable,
        });
    }
}

/// Everything except the highest version per `group_of` key (unparseable names are kept).
fn stale_versions(items: Vec<PathBuf>, group_of: impl Fn(&[u64]) -> u64) -> Vec<PathBuf> {
    let parsed: Vec<_> = items
        .into_iter()
        .map(|p| {
            let v = parse_ver(&dir_name_lower(&p));
            (p, v)
        })
        .filter(|(_, v)| !v.is_empty())
        .collect();
    let mut best: HashMap<u64, Vec<u64>> = HashMap::new();
    for (_, v) in &parsed {
        let e = best.entry(group_of(v)).or_default();
        if v > e {
            *e = v.clone();
        }
    }
    parsed
        .into_iter()
        .filter(|(_, v)| *v != best[&group_of(v)])
        .map(|(p, _)| p)
        .collect()
}

fn collect_found(r: &DevRoots, now: u64) -> Vec<Found> {
    let mut out = Vec::new();
    let spec = |group, kind, risk, cmd, actionable| FoundSpec {
        group,
        kind,
        risk,
        cmd,
        actionable,
    };

    // #115 stale Gradle wrapper distributions (newest per major kept) and NDKs (newest kept).
    let gradle = spec("mobile", "gradle_dist", "moderate", None, true);
    let dists = child_dirs(&r.gradle_home.join("wrapper").join("dists"));
    for p in stale_versions(dists, |v| v[0]) {
        let label = format!("Gradle {}", dir_name_lower(&p));
        push_found(&mut out, now, &gradle, &label, p);
    }
    let ndk = spec("mobile", "ndk", "moderate", None, true);
    for p in stale_versions(child_dirs(&r.android_sdk.join("ndk")), |_| 0) {
        let label = format!("Android NDK {}", dir_name_lower(&p));
        push_found(&mut out, now, &ndk, &label, p);
    }

    // #116 sccache.
    let sccache = spec("rust", "sccache", "safe", None, true);
    for p in [
        r.local.join("Mozilla").join("sccache").join("cache"),
        r.home.join(".cache").join("sccache"),
    ] {
        push_found(&mut out, now, &sccache, "sccache", p);
    }

    // #121 IDE caches: strict allowlist of cache-like subfolders. `User\` (settings.json,
    // keybindings.json, snippets), `~/.cursor`, `~/.claude`, `~/.gemini` are never visited.
    for (ide, dir) in [
        ("VS Code", "Code"),
        ("VS Code Insiders", "Code - Insiders"),
        ("VSCodium", "VSCodium"),
        ("Cursor", "Cursor"),
        ("Windsurf", "Windsurf"),
    ] {
        for (sub, risk) in [
            ("CachedExtensionVSIXs", "safe"),
            ("logs", "safe"),
            ("CachedData", "safe"),
            ("Code Cache", "safe"),
            ("GPUCache", "safe"),
            ("Crashpad", "moderate"),
        ] {
            let s = spec("ide", sub, risk, None, true);
            push_found(&mut out, now, &s, ide, r.roaming.join(dir).join(sub));
        }
    }
    let mut by_product: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for p in child_dirs(&r.local.join("JetBrains")) {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if let Some(i) = name.find(|c: char| c.is_ascii_digit()) {
            by_product.entry(name[..i].to_string()).or_default().push(p);
        }
    }
    for (product, dirs) in by_product {
        for old in stale_versions(dirs, |_| 0) {
            for sub in ["caches", "log"] {
                let s = spec("ide", sub, "moderate", None, true);
                push_found(&mut out, now, &s, &product, old.join(sub));
            }
        }
    }
    let vs = spec("ide", "ComponentModelCache", "safe", None, true);
    for p in child_dirs(&r.local.join("Microsoft").join("VisualStudio")) {
        push_found(
            &mut out,
            now,
            &vs,
            "Visual Studio",
            p.join("ComponentModelCache"),
        );
    }

    // #122 Python / ML caches. Never `~/.config/wandb` (API key) and never `.ipynb` notebooks.
    let ml = |tool: &'static str, risk, cmd, actionable| spec("ml", tool, risk, cmd, actionable);
    for (tool, s, p) in [
        (
            "uv",
            ml("uv", "safe", Some("uv cache prune"), false),
            r.local.join("uv").join("cache"),
        ),
        (
            "wandb",
            ml("wandb", "safe", None, true),
            r.home.join(".cache").join("wandb"),
        ),
        (
            "tensorboard",
            ml("tensorboard", "safe", None, true),
            r.home.join(".tensorboard-info"),
        ),
        (
            "matplotlib",
            ml("matplotlib", "safe", None, true),
            r.home.join(".cache").join("matplotlib"),
        ),
        // `.matplotlib` may hold a user-authored matplotlibrc: advisory only.
        (
            "matplotlib",
            ml("matplotlib", "moderate", None, false),
            r.home.join(".matplotlib"),
        ),
        (
            "numba",
            ml("numba", "safe", None, true),
            r.home.join(".cache").join("numba"),
        ),
    ] {
        push_found(&mut out, now, &s, tool, p);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// #115 Mobile SDK
// ---------------------------------------------------------------------------------------------

fn audit_mobile_sdk(r: &DevRoots, found: &[Found]) -> Value {
    let mut items = Vec::new();
    let mut avd_bytes = 0u64;
    let mut sys_img_bytes = 0u64;
    let mut ios_bytes = 0u64;
    // AVDs, Android system images, and iOS device backups are read-only: removal goes through avdmanager / sdkmanager / iTunes.
    let backups = [
        r.roaming
            .join("Apple Computer")
            .join("MobileSync")
            .join("Backup"),
        r.home.join("Apple").join("MobileSync").join("Backup"),
    ];
    let read_only = child_dirs(&r.avd_home)
        .into_iter()
        .filter(|p| dir_name_lower(p).ends_with(".avd"))
        .map(|p| ("avd", p))
        .chain(
            child_dirs(&r.android_sdk.join("system-images"))
                .into_iter()
                .map(|p| ("system_image", p)),
        )
        .chain(
            backups
                .iter()
                .flat_map(|b| child_dirs(b))
                .map(|p| ("ios_backup", p)),
        );
    for (kind, p) in read_only {
        let (size, _) = dir_size(&p);
        match kind {
            "avd" => avd_bytes += size,
            "system_image" => sys_img_bytes += size,
            _ => ios_bytes += size,
        }
        items.push(json!({
            "kind": kind,
            "label": p.file_name().unwrap().to_string_lossy(),
            "path": p.to_string_lossy(),
            "size_bytes": size,
            "read_only": true,
            "risk": "advanced",
        }));
    }
    let (mut gradle_bytes, mut ndk_bytes) = (0u64, 0u64);
    for f in found.iter().filter(|f| f.group == "mobile") {
        if f.kind == "ndk" {
            ndk_bytes += f.size;
        } else {
            gradle_bytes += f.size;
        }
        items.push(json!({
            "kind": f.kind, "label": f.label, "path": f.path.to_string_lossy(),
            "size_bytes": f.size, "read_only": false, "risk": f.risk,
            "age_days": f.age_days,
        }));
    }
    json!({
        "avd_bytes": avd_bytes,
        "system_images_bytes": sys_img_bytes,
        "stale_gradle_dists_bytes": gradle_bytes,
        "stale_ndk_bytes": ndk_bytes,
        "ios_backups_bytes": ios_bytes,
        "items": items,
    })
}

// ---------------------------------------------------------------------------------------------
// #116 Rust ecosystem
// ---------------------------------------------------------------------------------------------

fn parse_default_toolchain(settings: &str) -> Option<String> {
    settings.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == "default_toolchain").then(|| v.trim().trim_matches('"').to_string())
    })
}

/// Dormant (>= 14d) `target/` dirs of Cargo projects that pass the git/project-age guard.
fn dormant_rust_targets(tree: &ProjectTree, now: u64) -> Vec<(PathBuf, u64, u64)> {
    let cfg = ProjectGuardConfig {
        min_project_age_days: DORMANT_DAYS,
    };
    let mut v: Vec<_> = tree
        .cargo_targets
        .iter()
        .filter_map(|t| {
            let (size, newest) = dir_size(t);
            let a = age(newest, now);
            (size > 0 && a >= DORMANT_DAYS && check_path_guard(t, &cfg).is_ok())
                .then(|| (t.clone(), size, a))
        })
        .collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.1));
    v
}

fn audit_rust(r: &DevRoots, found: &[Found], tree: &ProjectTree, now: u64) -> Value {
    let settings = fs::read_to_string(r.rustup_home.join("settings.toml")).unwrap_or_default();
    let active = r
        .rustup_toolchain_env
        .clone()
        .or_else(|| parse_default_toolchain(&settings));
    let toolchains: Vec<Value> = child_dirs(&r.rustup_home.join("toolchains"))
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            let is_default = active
                .as_deref()
                .is_some_and(|a| name == a || name.starts_with(&format!("{a}-")));
            json!({
                "name": name,
                "path": p.to_string_lossy(),
                "size_bytes": dir_size(&p).0,
                "is_default": is_default,
                // Fail closed: with no known default, no toolchain gets an uninstall hint.
                "uninstall_cmd": (!is_default && active.is_some())
                    .then(|| format!("rustup toolchain uninstall {name}")),
            })
        })
        .collect();
    let sccache: u64 = found
        .iter()
        .filter(|f| f.kind == "sccache")
        .map(|f| f.size)
        .sum();
    json!({
        "active_toolchain": active,
        "toolchains": toolchains,
        "sccache_bytes": sccache,
        "cargo_registry_src_bytes": dir_size(&r.cargo_home.join("registry").join("src")).0,
        "dormant_targets": dormant_rust_targets(tree, now).into_iter().map(|(p, s, a)| json!({
            "path": p.to_string_lossy(), "size_bytes": s, "age_days": a,
        })).collect::<Vec<_>>(),
    })
}

// ---------------------------------------------------------------------------------------------
// #117 Node ecosystem (hardlink-aware)
// ---------------------------------------------------------------------------------------------

struct NodeStats {
    own: u64,
    globally_new: u64,
    newest: Option<u64>,
    savings: u64,
}

/// Measures a `node_modules` tree counting each `(volume, file_index)` once so pnpm hardlinks
/// are not double counted (within the tree and, via `global`, across trees).
/// shortcut: savings estimate matches `(file name, size)` across trees, not content hashes;
/// upgrade to hashing if exact figures are ever required.
fn measure_node_modules(
    root: &Path,
    global: &mut HashSet<(u32, u64)>,
    sigs: &mut HashMap<(String, u64), u32>,
    count_savings: bool,
) -> NodeStats {
    let mut st = NodeStats {
        own: 0,
        globally_new: 0,
        newest: None,
        savings: 0,
    };
    let (mut own_seen, mut stack, mut seen) = (HashSet::new(), vec![root.to_path_buf()], 0usize);
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            seen += 1;
            if seen > MAX_WALK {
                return st;
            }
            let p = e.path();
            let Ok(m) = fs::symlink_metadata(&p) else {
                continue;
            };
            if skip(&m) {
                continue;
            }
            if m.is_dir() {
                stack.push(p);
                continue;
            }
            let len = m.len();
            st.newest = st.newest.max(
                m.modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs()),
            );
            let mut globally_new = true;
            if let Some((vol, idx, _)) = file_identity(&p) {
                if !own_seen.insert((vol, idx)) {
                    continue;
                }
                globally_new = global.insert((vol, idx));
            }
            st.own += len;
            if globally_new {
                st.globally_new += len;
                let sig = sigs
                    .entry((e.file_name().to_string_lossy().to_string(), len))
                    .or_default();
                if *sig > 0 && count_savings {
                    st.savings += len;
                }
                *sig += 1;
            }
        }
    }
    st
}

fn audit_node(tree: &ProjectTree, now: u64) -> Value {
    let (mut global, mut sigs) = (HashSet::new(), HashMap::new());
    let (mut total, mut savings) = (0u64, 0u64);
    let mut top = Vec::new();
    for nm in &tree.node_modules {
        let pnpm = nm.join(".pnpm").is_dir();
        let st = measure_node_modules(nm, &mut global, &mut sigs, !pnpm);
        total += st.globally_new;
        savings += st.savings;
        top.push((st.own, nm, age(st.newest, now), pnpm));
    }
    top.sort_by_key(|t| std::cmp::Reverse(t.0));
    let stores: Vec<Value> = crate::cleaners::packages::default_package_cache_specs()
        .into_iter()
        .filter_map(|s| {
            let prune = match s.key {
                "npm" => "npm cache clean --force",
                "pnpm" => "pnpm store prune",
                "yarn" => "yarn cache clean",
                "bun" => "bun pm cache rm",
                _ => return None,
            };
            let p = s.candidate_dirs.into_iter().find(|p| real_dir(p))?;
            Some(json!({
                "manager": s.key, "path": p.to_string_lossy(),
                "size_bytes": dir_size(&p).0, "prune_cmd": prune,
            }))
        })
        .collect();
    json!({
        "total_node_modules_bytes": total,
        "estimated_pnpm_savings_bytes": savings,
        "stores": stores,
        "top_node_modules": top.into_iter().take(20).map(|(size, p, a, pnpm)| json!({
            "path": p.to_string_lossy(), "size_bytes": size, "age_days": a,
            "uses_pnpm_links": pnpm,
        })).collect::<Vec<_>>(),
    })
}

// ---------------------------------------------------------------------------------------------
// #118 Virtual disks (strictly read-only)
// ---------------------------------------------------------------------------------------------

fn text_mentions(blob: &[u8], needle_lower: &str) -> bool {
    let utf16: Vec<u16> = blob
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    String::from_utf8_lossy(blob)
        .to_ascii_lowercase()
        .contains(needle_lower)
        || String::from_utf16_lossy(&utf16)
            .to_ascii_lowercase()
            .contains(needle_lower)
}

fn audit_virtual_disks(r: &DevRoots) -> Vec<Value> {
    let mut roots = vec![
        r.local.join("Docker").join("wsl"),
        r.local.join("wsl"),
        r.program_data
            .join("Microsoft")
            .join("Windows")
            .join("Hyper-V"),
        r.system_drive
            .join("Users")
            .join("Public")
            .join("Documents")
            .join("Hyper-V"),
        r.home.join("VirtualBox VMs"),
        r.home.join(".VirtualBox"),
        r.home.join("Documents").join("Virtual Machines"),
    ];
    roots.extend(
        child_dirs(&r.local.join("Packages"))
            .into_iter()
            .map(|p| p.join("LocalState")),
    );

    let (mut disks, mut configs) = (Vec::new(), Vec::new());
    walk_dirs(&roots, 4, |dir| {
        let in_hyperv = dir
            .to_string_lossy()
            .to_ascii_lowercase()
            .contains("hyper-v");
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            let Ok(m) = fs::symlink_metadata(&p) else {
                continue;
            };
            if !m.is_file() || skip(&m) {
                continue;
            }
            let ext = p
                .extension()
                .map(|x| x.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            match ext.as_str() {
                "vhdx" | "avhdx" | "vhd" | "vmdk" | "vdi" => disks.push((p, ext, m.len())),
                "vbox" | "vmx" | "vmcx" => configs.push(p),
                "xml" if in_hyperv || dir_name_lower(&p) == "virtualbox.xml" => configs.push(p),
                _ => {}
            }
        }
        true
    });
    let blobs: Vec<Vec<u8>> = configs
        .iter()
        .take(500)
        .filter_map(|p| fs::File::open(p).ok())
        .filter_map(|f| {
            let mut b = Vec::new();
            f.take(4 << 20).read_to_end(&mut b).ok().map(|_| b)
        })
        .collect();

    let mut seen = HashSet::new();
    let mut out: Vec<Value> = disks
        .into_iter()
        .filter(|(p, _, _)| seen.insert(p.clone()))
        .map(|(p, ext, size)| {
            let lower = p.to_string_lossy().to_ascii_lowercase();
            let provider = match () {
                _ if lower.contains("docker") => "docker_desktop",
                _ if lower.contains("\\wsl\\") || lower.contains("localstate") => "wsl2",
                _ if ext == "vdi" || lower.contains("virtualbox") => "virtualbox",
                _ if ext == "vmdk" => "vmware",
                _ => "hyper_v",
            };
            let name = dir_name_lower(&p);
            let attached = matches!(provider, "docker_desktop" | "wsl2")
                || blobs.iter().any(|b| text_mentions(b, &name));
            json!({
                "path": p.to_string_lossy(), "format": ext, "provider": provider,
                "size_bytes": size, "attached": attached, "read_only": true,
            })
        })
        .collect();
    out.sort_by_key(|v| std::cmp::Reverse(v["size_bytes"].as_u64()));
    out
}

// ---------------------------------------------------------------------------------------------
// #119 Databases (header-only reads, zero writes)
// ---------------------------------------------------------------------------------------------

/// Reads only the first 100 bytes: magic, BE `u16` page size @16 (`1` => 65536), BE `u32`
/// freelist page count @36. Returns reclaimable freelist bytes.
pub fn sqlite_freelist_bytes(path: &Path) -> Option<u64> {
    let m = fs::symlink_metadata(path).ok()?;
    if !m.is_file() || skip(&m) {
        return None;
    }
    let mut h = [0u8; 100];
    fs::OpenOptions::new()
        .read(true)
        .share_mode(7)
        .open(path)
        .ok()?
        .read_exact(&mut h)
        .ok()?;
    if &h[..16] != b"SQLite format 3\0" {
        return None;
    }
    let page = match u16::from_be_bytes([h[16], h[17]]) {
        1 => 65_536,
        p => p as u64,
    };
    Some(page * u32::from_be_bytes([h[36], h[37], h[38], h[39]]) as u64)
}

fn audit_databases(r: &DevRoots) -> Vec<Value> {
    let mut out = Vec::new();
    let skip_names = [
        "cache",
        "cache_data",
        "code cache",
        "gpucache",
        "node_modules",
        "temp",
        "crashpad",
        "packages",
    ];
    walk_dirs(&[r.local.clone(), r.roaming.clone()], 4, |dir| {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            let ext = p
                .extension()
                .map(|x| x.to_string_lossy().to_ascii_lowercase());
            if !matches!(ext.as_deref(), Some("sqlite" | "sqlite3" | "db")) {
                continue;
            }
            if let Some(free) = sqlite_freelist_bytes(&p).filter(|f| *f >= SQLITE_RECLAIM_MIN) {
                out.push(json!({
                    "path": p.to_string_lossy(), "engine": "sqlite",
                    "size_bytes": fs::metadata(&p).map_or(0, |m| m.len()),
                    "reclaimable_freelist_bytes": free,
                    "advice": "Close the owning app, then run `sqlite3 <db> \"VACUUM;\"` (ATLAS never writes to databases).",
                }));
            }
        }
        !skip_names.contains(&dir_name_lower(dir).as_str())
    });
    // Server engines: report WAL/journal footprint only; they must be managed by the engine.
    let mut engine_dirs: Vec<(&str, PathBuf, &str)> = Vec::new();
    for v in child_dirs(&r.program_files.join("PostgreSQL")) {
        engine_dirs.push(("postgres_wal", v.join("data").join("pg_wal"),
            "Managed by PostgreSQL: tune `max_wal_size` and run CHECKPOINT. Never delete WAL files manually."));
    }
    for v in child_dirs(&r.program_files.join("MongoDB").join("Server")) {
        engine_dirs.push((
            "mongodb",
            v.join("data").join("journal"),
            "Managed by mongod. Never delete journal files manually.",
        ));
    }
    engine_dirs.push((
        "mongodb",
        r.system_drive.join("data").join("db").join("journal"),
        "Managed by mongod. Never delete journal files manually.",
    ));
    for (engine, p, advice) in engine_dirs {
        if real_dir(&p) {
            out.push(json!({
                "path": p.to_string_lossy(), "engine": engine, "size_bytes": dir_size(&p).0,
                "reclaimable_freelist_bytes": 0, "advice": advice,
            }));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Aggregate audit + CleanerItems
// ---------------------------------------------------------------------------------------------

pub fn build_dev_audit(r: &DevRoots, git_maintenance: Value) -> Value {
    let now = now_unix_secs();
    let found = collect_found(r, now);
    let tree = scan_project_tree(&r.project_roots);
    let rows = |group: &str, key: &str| -> Vec<Value> {
        found
            .iter()
            .filter(|f| f.group == group)
            .map(|f| match group {
                "ide" => json!({"ide": f.label, "subcategory": f.kind, "path": f.path.to_string_lossy(), "size_bytes": f.size, "risk": f.risk}),
                _ => json!({key: f.label, "path": f.path.to_string_lossy(), "size_bytes": f.size, "risk": f.risk, "command_preview": f.cmd}),
            })
            .collect()
    };
    let mut python_ml = rows("ml", "tool");
    python_ml.extend(tree.ipynb_checkpoints.iter().filter_map(|p| {
        let (size, newest) = dir_size(p);
        let a = age(newest, now);
        // Notebook checkpoints are advisory: `.ipynb` is a protected extension, so ATLAS
        // never recycles them. Only old checkpoints in clean projects are listed.
        (size > 0 && a >= 30 && check_path_guard(p, &ProjectGuardConfig::default()).is_ok()).then(
            || {
                json!({"tool": "ipynb_checkpoints", "path": p.to_string_lossy(), "size_bytes": size,
                   "risk": "moderate", "command_preview": Value::Null})
            },
        )
    }));
    json!({
        "mobile_sdk": audit_mobile_sdk(r, &found),
        "rust_ecosystem": audit_rust(r, &found, &tree, now),
        "node_ecosystem": audit_node(&tree, now),
        "virtual_disks": audit_virtual_disks(r),
        "databases": audit_databases(r),
        "git_maintenance": git_maintenance,
        "ide_bloat": rows("ide", ""),
        "python_ml": python_ml,
    })
}

/// Actionable Phase 4 caches as Recycle-Bin `CleanerItem`s (never preselected; the executor
/// still re-runs `safety::check_deletable` on every path).
pub fn phase4_cleaner_items(r: &DevRoots, min_age_days: u64) -> Vec<CleanerItem> {
    let now = now_unix_secs();
    let mk = |id: String,
              sub: &str,
              label: String,
              path: &Path,
              size: u64,
              a: u64,
              risk: &str,
              why: String| CleanerItem {
        id,
        cleaner: "packages".to_string(),
        subcategory: sub.to_string(),
        label,
        path: path.to_string_lossy().to_string(),
        size_bytes: size,
        size_mb: bytes_to_mb(size),
        age_days: Some(a),
        last_used: now.checked_sub(a * 86_400).and_then(unix_secs_to_rfc3339),
        risk: risk.to_string(),
        preselected: false,
        action_kind: "recycle_dir".to_string(),
        command_preview: None,
        requires_admin: false,
        info_only: false,
        reason: why,
        blocked_reason: None,
        model_name: None,
        is_dir: true,
    };
    let mut items: Vec<CleanerItem> = collect_found(r, now)
        .into_iter()
        .filter(|f| f.actionable && f.age_days >= min_age_days)
        .enumerate()
        .map(|(i, f)| {
            let why = format!(
                "{} ({}) — regenerable cache, reversible via Recycle Bin",
                f.label, f.kind
            );
            mk(
                format!("P4-{}-{}", f.group.to_uppercase(), i + 1),
                f.kind,
                format!("{} {}", f.label, f.kind),
                &f.path,
                f.size,
                f.age_days,
                f.risk,
                why,
            )
        })
        .collect();
    let tree = scan_project_tree(&r.project_roots);
    for (i, (p, size, a)) in dormant_rust_targets(&tree, now).into_iter().enumerate() {
        if a >= min_age_days {
            let why = format!(
                "Dormant Rust build dir ({a}d inactive, clean project); rebuilt by `cargo build`"
            );
            items.push(mk(
                format!("P4-RUST-TARGET-{}", i + 1),
                "rust_target",
                format!(
                    "Rust target/ ({})",
                    p.parent().map(dir_name_lower).unwrap_or_default()
                ),
                &p,
                size,
                a,
                "moderate",
                why,
            ));
        }
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("atlas_p4dev_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn write(p: &Path, bytes: usize, age_days: u64) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![7u8; bytes]).unwrap();
        let f = fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(age_days * 86_400 + 60))
            .unwrap();
    }

    #[test]
    fn issue_113_docker_ndjson_podman_array_and_stopped_daemon() {
        let docker = concat!(
            r#"{"Active":"1","Reclaimable":"1.5GB (60%)","Size":"2.5GB","TotalCount":"4","Type":"Images"}"#,
            "\n",
            r#"{"Active":"0","Reclaimable":"0B","Size":"0B","TotalCount":"0","Type":"Containers"}"#,
            "\n",
            r#"{"Active":"1","Reclaimable":"10kB","Size":"2MB","TotalCount":"1","Type":"Local Volumes"}"#,
            "\n",
            r#"{"Active":"0","Reclaimable":"3.2MB (100%)","Size":"3.2MB","TotalCount":"9","Type":"Build Cache"}"#,
        );
        let e = runtime_entry("docker", Some(docker));
        assert_eq!(e["daemon_running"], true);
        assert_eq!(e["images_total_bytes"], 2_500_000_000u64);
        assert_eq!(e["images_reclaimable_bytes"], 1_500_000_000u64);
        assert_eq!(e["volumes_total_bytes"], 2_000_000u64);
        assert_eq!(e["build_cache_reclaimable_bytes"], 3_200_000u64);
        assert!(e["safe_prune_commands"]
            .to_string()
            .contains("builder prune"));
        assert!(!e["safe_prune_commands"]
            .to_string()
            .contains("volume prune"));

        let podman = r#"[{"Type":"Images","Total":3,"RawSize":1000,"RawReclaimable":400}]"#;
        let p = runtime_entry("podman", Some(podman));
        assert_eq!(p["images_total_bytes"], 1000);
        assert_eq!(p["images_reclaimable_bytes"], 400);

        // Missing CLI / stopped daemon / timeout => graceful report, never an error.
        let stopped = runtime_entry("docker", None);
        assert_eq!(stopped["daemon_running"], false);
        assert!(stopped["status_note"]
            .as_str()
            .unwrap()
            .contains("not running"));
        assert_eq!(stopped["images_total_bytes"], 0);
        assert_eq!(
            runtime_entry("docker", Some("garbage"))["daemon_running"],
            false
        );
    }

    #[test]
    fn issue_115_keeps_newest_gradle_per_major_and_ios_backups_read_only() {
        let base = tmp("mobile");
        let r = DevRoots::with_home(&base);
        for d in [
            "gradle-8.4-bin",
            "gradle-8.5-bin",
            "gradle-7.5-bin",
            "gradle-7.6-bin",
        ] {
            write(
                &r.gradle_home
                    .join("wrapper")
                    .join("dists")
                    .join(d)
                    .join("h")
                    .join("f.bin"),
                10,
                40,
            );
        }
        for d in ["25.1.8937393", "26.1.10909125"] {
            write(&r.android_sdk.join("ndk").join(d).join("f.bin"), 10, 40);
        }
        write(
            &r.roaming
                .join("Apple Computer")
                .join("MobileSync")
                .join("Backup")
                .join("UDID1")
                .join("Manifest.db"),
            50,
            40,
        );
        write(&r.avd_home.join("Pixel.avd").join("userdata.img"), 20, 40);

        let found = collect_found(&r, now_unix_secs());
        let m = audit_mobile_sdk(&r, &found);
        let labels: Vec<_> = m["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["label"].as_str().unwrap().to_string())
            .collect();
        assert!(
            labels.contains(&"Gradle gradle-8.4-bin".to_string()),
            "{labels:?}"
        );
        assert!(labels.contains(&"Gradle gradle-7.5-bin".to_string()));
        assert!(
            !labels
                .iter()
                .any(|l| l.contains("8.5") || l.contains("7.6")),
            "newest per major kept"
        );
        assert!(labels.contains(&"Android NDK 25.1.8937393".to_string()));
        assert!(!labels.iter().any(|l| l.contains("26.1")));
        assert_eq!(m["stale_gradle_dists_bytes"], 20);
        assert_eq!(m["ios_backups_bytes"], 50);
        assert_eq!(m["avd_bytes"], 20);
        let ios = m["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["kind"] == "ios_backup")
            .unwrap();
        assert_eq!(ios["read_only"], true);
        assert_eq!(ios["risk"], "advanced");

        let items = phase4_cleaner_items(&r, 14);
        assert!(items.iter().all(|i| !i.preselected && !i.info_only));
        assert!(items
            .iter()
            .all(|i| !i.path.contains("MobileSync") && !i.path.contains(".avd")));
        assert_eq!(items.len(), 3, "2 stale gradle + 1 stale ndk");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn issue_116_default_toolchain_never_flagged_and_active_projects_protected() {
        let base = tmp("rust");
        let r = DevRoots::with_home(&base);
        fs::create_dir_all(&r.rustup_home).unwrap();
        fs::write(
            r.rustup_home.join("settings.toml"),
            "version = \"12\"\ndefault_toolchain = \"stable-x86_64-pc-windows-msvc\"\n",
        )
        .unwrap();
        write(
            &r.rustup_home
                .join("toolchains")
                .join("stable-x86_64-pc-windows-msvc")
                .join("bin")
                .join("rustc.exe"),
            10,
            90,
        );
        write(
            &r.rustup_home
                .join("toolchains")
                .join("nightly-x86_64-pc-windows-msvc")
                .join("bin")
                .join("rustc.exe"),
            10,
            90,
        );

        // Dormant project (old sources + old target) vs active project (fresh Cargo.toml).
        write(&base.join("projects").join("old").join("Cargo.toml"), 5, 60);
        write(
            &base
                .join("projects")
                .join("old")
                .join("target")
                .join("debug")
                .join("a.rlib"),
            100,
            60,
        );
        write(&base.join("projects").join("live").join("Cargo.toml"), 5, 0);
        write(
            &base
                .join("projects")
                .join("live")
                .join("target")
                .join("debug")
                .join("a.rlib"),
            100,
            60,
        );
        let r = DevRoots::with_home(&base);

        let a = audit_rust(
            &r,
            &[],
            &scan_project_tree(&r.project_roots),
            now_unix_secs(),
        );
        assert_eq!(a["active_toolchain"], "stable-x86_64-pc-windows-msvc");
        for t in a["toolchains"].as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            if name.starts_with("stable") {
                assert_eq!(t["is_default"], true);
                assert!(
                    t["uninstall_cmd"].is_null(),
                    "default toolchain must never be flagged"
                );
            } else {
                assert_eq!(
                    t["uninstall_cmd"],
                    "rustup toolchain uninstall nightly-x86_64-pc-windows-msvc"
                );
            }
        }
        let targets = a["dormant_targets"].as_array().unwrap();
        assert_eq!(targets.len(), 1, "{targets:?}");
        assert!(targets[0]["path"].as_str().unwrap().contains("old"));

        // Short default name ("stable") still protects the full toolchain dir; unknown default
        // fails closed.
        fs::write(
            r.rustup_home.join("settings.toml"),
            "default_toolchain = \"stable\"\n",
        )
        .unwrap();
        let a = audit_rust(&r, &[], &ProjectTree::default(), 0);
        assert!(a["toolchains"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["is_default"] == true));
        fs::remove_file(r.rustup_home.join("settings.toml")).unwrap();
        let a = audit_rust(&r, &[], &ProjectTree::default(), 0);
        assert!(a["toolchains"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["uninstall_cmd"].is_null()));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn issue_117_hardlinked_node_modules_are_counted_once() {
        let base = tmp("node");
        let a = base
            .join("a")
            .join("node_modules")
            .join(".pnpm")
            .join("x")
            .join("lib.js");
        let b = base
            .join("b")
            .join("node_modules")
            .join(".pnpm")
            .join("x")
            .join("lib.js");
        write(&a, 1000, 40);
        fs::create_dir_all(b.parent().unwrap()).unwrap();
        fs::hard_link(&a, &b).unwrap();
        let plain = base.join("c").join("node_modules").join("y").join("lib.js");
        write(&plain, 500, 40);

        let (mut g, mut s) = (HashSet::new(), HashMap::new());
        let na = measure_node_modules(&base.join("a").join("node_modules"), &mut g, &mut s, false);
        let nb = measure_node_modules(&base.join("b").join("node_modules"), &mut g, &mut s, false);
        assert_eq!((na.own, nb.own), (1000, 1000), "each tree sees the file");
        assert_eq!(
            (na.globally_new, nb.globally_new),
            (1000, 0),
            "hardlink counted once overall"
        );

        let mut r = DevRoots::with_home(&base);
        r.project_roots = vec![base.clone()];
        let audit = audit_node(&scan_project_tree(&r.project_roots), now_unix_secs());
        assert_eq!(audit["total_node_modules_bytes"], 1500);
        assert_eq!(audit["top_node_modules"].as_array().unwrap().len(), 3);
        assert!(audit["top_node_modules"][0]["uses_pnpm_links"] == true);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn issue_118_virtual_disks_cross_reference_and_stay_read_only() {
        let base = tmp("vdisk");
        let r = DevRoots::with_home(&base);
        let vbox = r.home.join("VirtualBox VMs").join("Dev");
        write(&vbox.join("attached.vdi"), 300, 5);
        write(&vbox.join("orphan.vdi"), 200, 5);
        fs::write(
            vbox.join("Dev.vbox"),
            r#"<HardDisk location="Dev/attached.vdi" format="VDI"/>"#,
        )
        .unwrap();
        write(
            &r.home
                .join("Documents")
                .join("Virtual Machines")
                .join("w")
                .join("d.vmdk"),
            100,
            5,
        );
        write(
            &r.program_data
                .join("Microsoft")
                .join("Windows")
                .join("Hyper-V")
                .join("d_ABC.avhdx"),
            50,
            5,
        );
        write(&r.local.join("wsl").join("g").join("ext4.vhdx"), 400, 5);
        let before: Vec<_> = walk_files(&base);

        let disks = audit_virtual_disks(&r);
        let by = |n: &str| {
            disks
                .iter()
                .find(|d| d["path"].as_str().unwrap().ends_with(n))
                .unwrap()
        };
        assert_eq!(by("attached.vdi")["attached"], true);
        assert_eq!(by("orphan.vdi")["attached"], false);
        assert_eq!(by("d.vmdk")["provider"], "vmware");
        assert_eq!(by("d_ABC.avhdx")["format"], "avhdx");
        assert_eq!(by("ext4.vhdx")["provider"], "wsl2");
        assert!(disks.iter().all(|d| d["read_only"] == true));
        assert_eq!(disks.len(), 5);
        assert_eq!(before, walk_files(&base), "audit must not write anything");

        // UTF-16 (VMCX-style) config text is also cross-referenced.
        let utf16: Vec<u8> = "C:\\vm\\Disk.VHDX"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert!(text_mentions(&utf16, "disk.vhdx"));
        let _ = fs::remove_dir_all(&base);
    }

    fn walk_files(p: &Path) -> Vec<(PathBuf, u64)> {
        let mut v = Vec::new();
        let mut st = vec![p.to_path_buf()];
        while let Some(d) = st.pop() {
            for e in fs::read_dir(d).unwrap().flatten() {
                let m = e.metadata().unwrap();
                if m.is_dir() {
                    st.push(e.path())
                } else {
                    v.push((e.path(), m.len()))
                }
            }
        }
        v.sort();
        v
    }

    #[test]
    fn issue_119_sqlite_freelist_detected_from_100_byte_header_without_writes() {
        let base = tmp("db");
        let r = DevRoots::with_home(&base);
        let db = r.local.join("SomeApp").join("big.sqlite");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let mut h = vec![0u8; 100];
        h[..16].copy_from_slice(b"SQLite format 3\0");
        h[16..18].copy_from_slice(&4096u16.to_be_bytes());
        h[36..40].copy_from_slice(&20_000u32.to_be_bytes()); // 81.9 MB > 50 MB
        fs::write(&db, &h).unwrap();
        let small = r.local.join("SomeApp").join("small.db");
        h[36..40].copy_from_slice(&10u32.to_be_bytes());
        fs::write(&small, &h).unwrap();
        fs::write(
            r.local.join("SomeApp").join("fake.db"),
            b"not sqlite at all, just text",
        )
        .unwrap();
        let (before, mt) = (
            fs::read(&db).unwrap(),
            fs::metadata(&db).unwrap().modified().unwrap(),
        );

        assert_eq!(sqlite_freelist_bytes(&db), Some(81_920_000));
        h[16..18].copy_from_slice(&1u16.to_be_bytes());
        h[36..40].copy_from_slice(&1u32.to_be_bytes());
        fs::write(r.local.join("SomeApp").join("p64.sqlite3"), &h).unwrap();
        assert_eq!(
            sqlite_freelist_bytes(&r.local.join("SomeApp").join("p64.sqlite3")),
            Some(65_536)
        );
        assert_eq!(
            sqlite_freelist_bytes(&r.local.join("SomeApp").join("fake.db")),
            None
        );

        let rows = audit_databases(&r);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["engine"], "sqlite");
        assert_eq!(rows[0]["reclaimable_freelist_bytes"], 81_920_000u64);
        assert_eq!(fs::read(&db).unwrap(), before);
        assert_eq!(
            fs::metadata(&db).unwrap().modified().unwrap(),
            mt,
            "zero writes"
        );

        write(
            &r.program_files
                .join("PostgreSQL")
                .join("16")
                .join("data")
                .join("pg_wal")
                .join("0001"),
            100,
            5,
        );
        let rows = audit_databases(&r);
        assert!(rows
            .iter()
            .any(|v| v["engine"] == "postgres_wal" && v["size_bytes"] == 100));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn issue_121_ide_caches_found_and_user_settings_and_ai_dirs_excluded() {
        let base = tmp("ide");
        let r = DevRoots::with_home(&base);
        write(
            &r.roaming
                .join("Code")
                .join("CachedExtensionVSIXs")
                .join("a.vsix"),
            100,
            30,
        );
        write(&r.roaming.join("Cursor").join("logs").join("x.log"), 50, 30);
        write(
            &r.roaming.join("Code").join("User").join("settings.json"),
            10,
            30,
        );
        write(
            &r.roaming
                .join("Code")
                .join("User")
                .join("snippets")
                .join("a.json"),
            10,
            30,
        );
        write(
            &base.join(".cursor").join("extensions").join("e.js"),
            10,
            30,
        );
        write(
            &base.join(".claude").join("projects").join("p.json"),
            10,
            30,
        );
        write(&base.join(".gemini").join("settings.json"), 10, 30);
        write(
            &r.local
                .join("JetBrains")
                .join("IntelliJIdea2023.3")
                .join("caches")
                .join("c"),
            70,
            30,
        );
        write(
            &r.local
                .join("JetBrains")
                .join("IntelliJIdea2024.1")
                .join("caches")
                .join("c"),
            80,
            1,
        );
        write(
            &r.local
                .join("Microsoft")
                .join("VisualStudio")
                .join("17.0_abc")
                .join("ComponentModelCache")
                .join("m"),
            20,
            30,
        );

        let audit = build_dev_audit(&r, json!([]));
        let ide = audit["ide_bloat"].as_array().unwrap();
        let sub = |s: &str| ide.iter().filter(|i| i["subcategory"] == s).count();
        assert_eq!(
            (
                sub("CachedExtensionVSIXs"),
                sub("logs"),
                sub("caches"),
                sub("ComponentModelCache")
            ),
            (1, 1, 1, 1),
            "{ide:?}"
        );
        let all: String = ide
            .iter()
            .map(|i| i["path"].as_str().unwrap().to_string())
            .collect();
        for banned in [
            "settings.json",
            "snippets",
            "\\User\\",
            ".cursor",
            ".claude",
            ".gemini",
            "2024.1",
        ] {
            assert!(!all.contains(banned), "{banned} leaked into {all}");
        }
        // Safety layer independently blocks the AI-agent roots.
        let home = crate::safety::normalize_path_lower(&base.to_string_lossy());
        for p in [
            ".cursor\\extensions\\e.js",
            ".claude\\projects\\p.json",
            ".gemini\\settings.json",
        ] {
            let norm = format!("{home}\\{p}");
            assert!(
                crate::safety::check_ai_agent_protection(&norm, Some(&home)).is_some(),
                "{p}"
            );
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn issue_122_ml_caches_found_notebooks_and_base_conda_excluded() {
        let base = tmp("ml");
        let r = DevRoots::with_home(&base);
        write(
            &r.home
                .join(".cache")
                .join("wandb")
                .join("artifacts")
                .join("a"),
            100,
            30,
        );
        write(
            &r.home
                .join(".cache")
                .join("matplotlib")
                .join("fontlist.json"),
            10,
            30,
        );
        write(&r.home.join(".cache").join("numba").join("n.nbi"), 10, 30);
        write(&r.local.join("uv").join("cache").join("u"), 10, 30);
        write(
            &r.home.join(".config").join("wandb").join("settings"),
            10,
            30,
        ); // holds API key
        write(
            &r.home.join("miniconda3").join("condabin").join("conda.bat"),
            10,
            30,
        );
        write(
            &base.join("projects").join("nb").join("analysis.ipynb"),
            10,
            90,
        );
        write(
            &base
                .join("projects")
                .join("nb")
                .join(".ipynb_checkpoints")
                .join("analysis-checkpoint.ipynb"),
            10,
            90,
        );
        let r = DevRoots::with_home(&base);

        let audit = build_dev_audit(&r, json!([]));
        let ml = audit["python_ml"].as_array().unwrap();
        let tools: Vec<_> = ml.iter().map(|m| m["tool"].as_str().unwrap()).collect();
        for t in ["wandb", "matplotlib", "numba", "uv", "ipynb_checkpoints"] {
            assert!(tools.contains(&t), "missing {t}: {tools:?}");
        }
        let all: String = ml
            .iter()
            .map(|m| m["path"].as_str().unwrap().to_string())
            .collect();
        assert!(
            !all.contains("miniconda3")
                && !all.contains(".config")
                && !all.contains("analysis.ipynb")
        );
        assert_eq!(
            ml.iter().find(|m| m["tool"] == "uv").unwrap()["command_preview"],
            "uv cache prune"
        );

        // Only wandb/matplotlib/numba become CleanerItems (uv is covered by package specs,
        // checkpoints are advisory because `.ipynb` is protected).
        let items = phase4_cleaner_items(&r, 14);
        let paths: String = items.iter().map(|i| i.path.clone()).collect();
        assert!(paths.contains("wandb") && paths.contains("matplotlib") && paths.contains("numba"));
        assert!(
            !paths.contains("\\uv\\")
                && !paths.contains("checkpoints")
                && !paths.contains("miniconda3")
        );
        let _ = fs::remove_dir_all(&base);
    }
}

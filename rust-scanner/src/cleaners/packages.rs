use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, decode_child_output, dir_stats_bounded, now_unix_secs,
    unix_secs_to_rfc3339, CleanerItem, CleanerOptions, CleanerScanReport,
};
use crate::safety::normalize_path_lower;
use std::collections::HashSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub const DEFAULT_PACKAGE_CACHE_MIN_AGE_DAYS: u64 = 14;
const CREATE_NO_WINDOW: u32 = 0x08000000;
const MAX_PKG_WALK_ENTRIES: usize = 100_000;
const PACKAGE_CMD_TIMEOUT: Duration = Duration::from_secs(120);

/// Definition of a supported package manager cache.
#[derive(Clone, Debug)]
pub struct PackageCacheSpec {
    pub key: &'static str,
    pub display_name: &'static str,
    pub candidate_dirs: Vec<PathBuf>,
    /// Binary to look up on PATH to decide whether native clean command is available.
    pub detect_bin: Option<&'static str>,
    /// Human-readable preview of the native clean command.
    pub command_preview: Option<&'static str>,
    pub risk: &'static str,
}

/// Resolves a tool executable in `path_var`, properly handling Windows `.exe`, `.cmd`, and `.bat`
/// shims (and avoiding POSIX extensionless shell shims like `npm` when `npm.cmd` exists).
pub fn resolve_tool_in_paths(bin: &str, path_var: &OsStr) -> Option<PathBuf> {
    let trimmed = bin.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_ext = Path::new(trimmed).extension().is_some();
    let stem = if has_ext {
        Path::new(trimmed)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(trimmed)
    } else {
        trimmed
    };

    for dir in env::split_paths(path_var) {
        if has_ext {
            let exact = dir.join(trimmed);
            if exact.is_file() {
                return Some(exact);
            }
        }
        for ext in [".exe", ".cmd", ".bat"] {
            let candidate = dir.join(format!("{}{}", stem, ext));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Resolves a binary on `PATH` (including `.exe` / `.cmd` / `.bat` on Windows).
pub fn resolve_tool_on_path(bin: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    resolve_tool_in_paths(bin, &path_var)
}

/// Checks if a binary exists on `PATH` (including `.exe` / `.cmd` / `.bat` on Windows).
pub fn is_tool_on_path(bin: &str) -> bool {
    resolve_tool_on_path(bin).is_some()
}

fn is_hardlinked_store(key: &str) -> bool {
    matches!(key, "pnpm" | "conda" | "uv")
}

/// Resolves all 13 package manager cache locations from standard Windows environment variables.
pub fn default_package_cache_specs() -> Vec<PackageCacheSpec> {
    let home = env::var("USERPROFILE").ok().map(PathBuf::from);
    let local = env::var("LOCALAPPDATA").ok().map(PathBuf::from);
    let roaming = env::var("APPDATA").ok().map(PathBuf::from);
    let cargo_home = env::var("CARGO_HOME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".cargo")));
    let gopath = env::var("GOPATH")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join("go")));

    let mut specs = Vec::new();

    // 1. npm
    let mut npm_dirs = Vec::new();
    if let Some(ref l) = local {
        npm_dirs.push(l.join("npm-cache"));
    }
    if let Some(ref r) = roaming {
        npm_dirs.push(r.join("npm-cache"));
    }
    specs.push(PackageCacheSpec {
        key: "npm",
        display_name: "npm cache",
        candidate_dirs: npm_dirs,
        detect_bin: Some("npm"),
        command_preview: Some("npm cache clean --force"),
        risk: "safe",
    });

    // 2. pnpm
    let mut pnpm_dirs = Vec::new();
    if let Some(ref l) = local {
        pnpm_dirs.push(l.join("pnpm").join("store"));
    }
    if let Some(ref h) = home {
        pnpm_dirs.push(h.join(".pnpm-store"));
    }
    specs.push(PackageCacheSpec {
        key: "pnpm",
        display_name: "pnpm store",
        candidate_dirs: pnpm_dirs,
        detect_bin: Some("pnpm"),
        command_preview: Some("pnpm store prune"),
        risk: "safe",
    });

    // 3. yarn
    let mut yarn_dirs = Vec::new();
    if let Some(ref l) = local {
        yarn_dirs.push(l.join("Yarn").join("Cache"));
    }
    specs.push(PackageCacheSpec {
        key: "yarn",
        display_name: "Yarn cache",
        candidate_dirs: yarn_dirs,
        detect_bin: Some("yarn"),
        command_preview: Some("yarn cache clean"),
        risk: "safe",
    });

    // 4. bun
    let mut bun_dirs = Vec::new();
    if let Some(ref h) = home {
        bun_dirs.push(h.join(".bun").join("install").join("cache"));
    }
    specs.push(PackageCacheSpec {
        key: "bun",
        display_name: "Bun install cache",
        candidate_dirs: bun_dirs,
        detect_bin: Some("bun"),
        command_preview: Some("bun pm cache rm"),
        risk: "safe",
    });

    // 5. cargo registry (prefer `cargo-cache` if installed, else Recycle Bin)
    let mut cargo_dirs = Vec::new();
    if let Some(ref ch) = cargo_home {
        cargo_dirs.push(ch.join("registry").join("cache"));
        cargo_dirs.push(ch.join("registry").join("src"));
    }
    specs.push(PackageCacheSpec {
        key: "cargo",
        display_name: "Cargo registry cache",
        candidate_dirs: cargo_dirs,
        detect_bin: Some("cargo-cache"),
        command_preview: Some("cargo cache -a"),
        risk: "safe",
    });

    // 6. pip
    let mut pip_dirs = Vec::new();
    if let Some(ref l) = local {
        pip_dirs.push(l.join("pip").join("Cache"));
    }
    specs.push(PackageCacheSpec {
        key: "pip",
        display_name: "pip cache",
        candidate_dirs: pip_dirs,
        detect_bin: Some("pip"),
        command_preview: Some("pip cache purge"),
        risk: "safe",
    });

    // 7. uv
    let mut uv_dirs = Vec::new();
    if let Some(ref l) = local {
        uv_dirs.push(l.join("uv").join("cache"));
    }
    specs.push(PackageCacheSpec {
        key: "uv",
        display_name: "uv cache",
        candidate_dirs: uv_dirs,
        detect_bin: Some("uv"),
        command_preview: Some("uv cache prune"),
        risk: "safe",
    });

    // 8. poetry
    let mut poetry_dirs = Vec::new();
    if let Some(ref l) = local {
        poetry_dirs.push(l.join("pypoetry").join("Cache"));
    }
    specs.push(PackageCacheSpec {
        key: "poetry",
        display_name: "Poetry cache",
        candidate_dirs: poetry_dirs,
        detect_bin: Some("poetry"),
        command_preview: Some("poetry cache clear . --all --no-interaction"),
        risk: "safe",
    });

    // 9. conda pkgs
    let mut conda_dirs = Vec::new();
    if let Some(ref h) = home {
        conda_dirs.push(h.join(".conda").join("pkgs"));
        conda_dirs.push(h.join("miniconda3").join("pkgs"));
        conda_dirs.push(h.join("anaconda3").join("pkgs"));
    }
    specs.push(PackageCacheSpec {
        key: "conda",
        display_name: "Conda package cache",
        candidate_dirs: conda_dirs,
        detect_bin: Some("conda"),
        command_preview: Some("conda clean --packages --tarballs --yes"),
        risk: "safe",
    });

    // 10. NuGet
    let mut nuget_dirs = Vec::new();
    if let Some(ref h) = home {
        nuget_dirs.push(h.join(".nuget").join("packages"));
    }
    specs.push(PackageCacheSpec {
        key: "nuget",
        display_name: "NuGet package cache",
        candidate_dirs: nuget_dirs,
        detect_bin: Some("dotnet"),
        command_preview: Some("dotnet nuget locals all --clear"),
        risk: "moderate",
    });

    // 11. Gradle
    let mut gradle_dirs = Vec::new();
    if let Some(ref h) = home {
        gradle_dirs.push(h.join(".gradle").join("caches"));
    }
    specs.push(PackageCacheSpec {
        key: "gradle",
        display_name: "Gradle caches",
        candidate_dirs: gradle_dirs,
        detect_bin: None,
        command_preview: None,
        risk: "moderate",
    });

    // 12. Maven
    let mut maven_dirs = Vec::new();
    if let Some(ref h) = home {
        maven_dirs.push(h.join(".m2").join("repository"));
    }
    specs.push(PackageCacheSpec {
        key: "maven",
        display_name: "Maven local repository",
        candidate_dirs: maven_dirs,
        detect_bin: None,
        command_preview: None,
        risk: "moderate",
    });

    // 13. Go
    let mut go_dirs = Vec::new();
    if let Some(ref gp) = gopath {
        go_dirs.push(gp.join("pkg").join("mod").join("cache"));
    }
    if let Some(ref l) = local {
        go_dirs.push(l.join("go-build"));
    }
    specs.push(PackageCacheSpec {
        key: "go",
        display_name: "Go build/module cache",
        candidate_dirs: go_dirs,
        detect_bin: Some("go"),
        command_preview: Some("go clean -cache"),
        risk: "safe",
    });

    specs
}

struct MatchedCacheDir {
    dir: PathBuf,
    size_bytes: u64,
    newest_mtime: Option<u64>,
    file_count: usize,
    age_days: Option<u64>,
}

/// Scans the given `PackageCacheSpec` list with `min_age_days` filter.
/// Scans each spec's candidate directories in parallel with Rayon while preserving deterministic
/// output ordering and exact byte/age accounting.
pub fn scan_package_caches_with_specs(
    specs: &[PackageCacheSpec],
    min_age_days: u64,
) -> CleanerScanReport {
    use rayon::prelude::*;

    let now_secs = now_unix_secs();
    let per_spec: Vec<(Vec<String>, Vec<MatchedCacheDir>)> = specs
        .par_iter()
        .map(|spec| {
            let mut seen_dirs: HashSet<String> = HashSet::new();
            let mut unique_dirs: Vec<&PathBuf> = Vec::new();
            for dir in &spec.candidate_dirs {
                let norm_dir = normalize_path_lower(&dir.to_string_lossy());
                if seen_dirs.insert(norm_dir) {
                    unique_dirs.push(dir);
                }
            }
            let dir_results: Vec<(Option<String>, Option<MatchedCacheDir>)> = unique_dirs
                .par_iter()
                .map(|dir| {
                    let Ok(meta) = fs::symlink_metadata(dir) else {
                        return (None, None);
                    };
                    if !meta.is_dir()
                        || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
                    {
                        return (None, None);
                    }
                    let root_str = dir.to_string_lossy().to_string();
                    let (sz, newest_mt, file_count) = dir_stats_bounded(dir, MAX_PKG_WALK_ENTRIES);
                    if file_count == 0 && sz == 0 {
                        return (Some(root_str), None);
                    }
                    let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
                    if age_days.unwrap_or(0) < min_age_days {
                        return (Some(root_str), None);
                    }
                    (
                        Some(root_str),
                        Some(MatchedCacheDir {
                            dir: (*dir).clone(),
                            size_bytes: sz,
                            newest_mtime: newest_mt,
                            file_count,
                            age_days,
                        }),
                    )
                })
                .collect();
            let mut roots = Vec::new();
            let mut matched = Vec::new();
            for (r, m) in dir_results {
                if let Some(r) = r {
                    roots.push(r);
                }
                if let Some(m) = m {
                    matched.push(m);
                }
            }
            (roots, matched)
        })
        .collect();

    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    for (spec, (roots, matching_dirs)) in specs.iter().zip(per_spec.into_iter()) {
        scanned_roots.extend(roots);

        if matching_dirs.is_empty() {
            continue;
        }

        if is_hardlinked_store(spec.key) {
            // Content-addressed / hardlinked stores (`pnpm`, `conda`, `uv`) must be pruned via
            // their native CLI rather than deleting directories directly. Aggregate all detected
            // store locations into a single guided manual row so duplicate rows are never emitted.
            let total_sz = matching_dirs
                .iter()
                .map(|m| m.size_bytes)
                .fold(0u64, u64::saturating_add);
            let total_files = matching_dirs
                .iter()
                .map(|m| m.file_count)
                .fold(0usize, usize::saturating_add);
            let newest_mt = matching_dirs.iter().filter_map(|m| m.newest_mtime).max();
            let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
            let primary_dir = &matching_dirs[0].dir;
            let extra_locations = matching_dirs.len().saturating_sub(1);
            let label = if extra_locations > 0 {
                format!(
                    "{} ({} + {} more)",
                    spec.display_name,
                    primary_dir.to_string_lossy(),
                    extra_locations
                )
            } else {
                format!("{} ({})", spec.display_name, primary_dir.to_string_lossy())
            };
            let cmd_note = spec
                .command_preview
                .map(|c| format!("run `{}` manually", c))
                .unwrap_or_else(|| "prune using the package manager CLI".to_string());
            items.push(CleanerItem {
                id: format!("PKG-{}-{}", spec.key.to_uppercase(), next_id),
                cleaner: "packages".to_string(),
                subcategory: spec.key.to_string(),
                label,
                path: primary_dir.to_string_lossy().to_string(),
                size_bytes: total_sz,
                size_mb: bytes_to_mb(total_sz),
                age_days,
                last_used: newest_mt.and_then(unix_secs_to_rfc3339),
                risk: spec.risk.to_string(),
                preselected: false,
                action_kind: "info".to_string(),
                command_preview: spec.command_preview.map(str::to_string),
                requires_admin: false,
                info_only: true,
                reason: format!(
                    "{} ({} files) — content-addressed/hardlinked store; {} (not deleted directly)",
                    spec.display_name, total_files, cmd_note
                ),
                blocked_reason: None,
                model_name: None,
                is_dir: true,
            });
            next_id += 1;
            continue;
        }

        // Standalone non-hardlinked directory caches are cleaned reversibly via the Recycle Bin
        // (`recycle_dir`), keeping `command_preview` as an informational note only.
        for matched in matching_dirs {
            let reason = match spec.command_preview {
                Some(cmd) => format!(
                    "{} ({} files) — reversible via Recycle Bin (CLI alternative: `{}`)",
                    spec.display_name, matched.file_count, cmd
                ),
                None => format!(
                    "{} ({} files) — reversible via Recycle Bin",
                    spec.display_name, matched.file_count
                ),
            };
            items.push(CleanerItem {
                id: format!("PKG-{}-{}", spec.key.to_uppercase(), next_id),
                cleaner: "packages".to_string(),
                subcategory: spec.key.to_string(),
                label: format!("{} ({})", spec.display_name, matched.dir.to_string_lossy()),
                path: matched.dir.to_string_lossy().to_string(),
                size_bytes: matched.size_bytes,
                size_mb: bytes_to_mb(matched.size_bytes),
                age_days: matched.age_days,
                last_used: matched.newest_mtime.and_then(unix_secs_to_rfc3339),
                risk: spec.risk.to_string(),
                preselected: spec.risk == "safe",
                action_kind: "recycle_dir".to_string(),
                command_preview: spec.command_preview.map(str::to_string),
                requires_admin: false,
                info_only: false,
                reason,
                blocked_reason: None,
                model_name: None,
                is_dir: true,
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
        cleaner: "packages".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            "Standalone package caches move reversibly to the Recycle Bin with full Undo support."
                .to_string(),
            "Content-addressed/hardlinked stores (pnpm, conda, uv) are listed as guided manual CLI commands and excluded from Recycle Bin totals."
                .to_string(),
        ],
    }
}

/// Top-level package cache scan.
pub fn scan_package_caches(opts: &CleanerOptions) -> CleanerScanReport {
    let min_age_days = opts
        .min_age_days
        .unwrap_or(DEFAULT_PACKAGE_CACHE_MIN_AGE_DAYS);
    let specs = default_package_cache_specs();
    let mut report = scan_package_caches_with_specs(&specs, min_age_days);
    // Phase 4 (#115/#116/#121/#122): stale Gradle/NDK, sccache, dormant Rust `target/`, IDE and
    // ML caches. All Recycle-Bin items, never preselected.
    let roots = super::dev_env::phase4_dev::DevRoots::from_env();
    let extra = super::dev_env::phase4_dev::phase4_cleaner_items(&roots, min_age_days);
    report.total_cleanable_bytes += extra.iter().map(|i| i.size_bytes).sum::<u64>();
    report.total_cleanable_mb = bytes_to_mb(report.total_cleanable_bytes);
    report.items.extend(extra);
    report.item_count = report.items.len();
    report
}

/// Executes an allowlisted package manager cache clean command by `tool_key`.
/// NEVER executes arbitrary shell strings from client input.
/// Runs isolated (WS12 #2): returns `Err(msg)` on failure without aborting callers.
pub fn execute_allowlisted_package_cmd(tool_key: &str) -> Result<String, String> {
    let key = tool_key.trim().to_lowercase();
    let (program, args): (&str, &[&str]) = match key.as_str() {
        "npm" => ("npm.cmd", &["cache", "clean", "--force"]),
        "pnpm" => ("pnpm.cmd", &["store", "prune"]),
        "yarn" => ("yarn.cmd", &["cache", "clean"]),
        "bun" => ("bun", &["pm", "cache", "rm"]),
        "cargo" => ("cargo", &["cache", "-a"]),
        "pip" => ("pip", &["cache", "purge"]),
        "uv" => ("uv", &["cache", "prune"]),
        "poetry" => (
            "poetry",
            &["cache", "clear", ".", "--all", "--no-interaction"],
        ),
        "conda" => ("conda", &["clean", "--packages", "--tarballs", "--yes"]),
        "nuget" => ("dotnet", &["nuget", "locals", "all", "--clear"]),
        "go" => ("go", &["clean", "-cache"]),
        _ => {
            return Err(format!(
                "Blocked: '{}' is not an allowlisted package cache cleaner command",
                tool_key
            ));
        }
    };

    // Resolve the actual `.exe`/`.cmd`/`.bat` path on PATH so Windows batch shims
    // (e.g. `conda.bat`, `npm.cmd`, `yarn.cmd`) launch reliably via `Command::new`.
    let chosen_prog = resolve_tool_on_path(program).ok_or_else(|| {
        format!(
            "Executable `{}` was not found on PATH for `{} {}`",
            program,
            program,
            args.join(" ")
        )
    })?;
    let chosen_display = chosen_prog.to_string_lossy();

    let mut cmd = Command::new(&chosen_prog);
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    let output = crate::project_guard::run_command_with_timeout(&mut cmd, PACKAGE_CMD_TIMEOUT)
        .ok_or_else(|| {
            format!(
                "Command `{} {}` timed out after {}s or failed to launch",
                chosen_display,
                args.join(" "),
                PACKAGE_CMD_TIMEOUT.as_secs()
            )
        })?;

    if output.status.success() {
        let stdout = decode_child_output(&output.stdout).trim().to_string();
        if stdout.is_empty() {
            Ok(format!(
                "Executed `{} {}` successfully",
                chosen_display,
                args.join(" ")
            ))
        } else {
            Ok(format!(
                "Executed `{} {}`: {}",
                chosen_display,
                args.join(" "),
                stdout.lines().take(3).collect::<Vec<_>>().join(" | ")
            ))
        }
    } else {
        let code = output.status.code().unwrap_or(-1);
        let stderr = decode_child_output(&output.stderr).trim().to_string();
        Err(format!(
            "`{} {}` exited with code {}: {}",
            chosen_display,
            args.join(" "),
            code,
            if stderr.is_empty() {
                "no stderr output".to_string()
            } else {
                stderr.lines().take(3).collect::<Vec<_>>().join(" | ")
            }
        ))
    }
}

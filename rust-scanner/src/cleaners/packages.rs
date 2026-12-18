use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, dir_stats_bounded, now_unix_secs, unix_secs_to_rfc3339,
    CleanerItem, CleanerOptions, CleanerScanReport,
};
use std::env;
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

/// Checks if a binary exists on `PATH` (including `.exe` / `.cmd` / `.bat` on Windows).
pub fn is_tool_on_path(bin: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    let exts = ["", ".exe", ".cmd", ".bat"];
    for dir in env::split_paths(&path_var) {
        for ext in exts {
            let candidate = dir.join(format!("{}{}", bin, ext));
            if candidate.is_file() {
                return true;
            }
        }
    }
    false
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

/// Scans the given `PackageCacheSpec` list with `min_age_days` filter.
pub fn scan_package_caches_with_specs(
    specs: &[PackageCacheSpec],
    min_age_days: u64,
) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    for spec in specs {
        let native_available = spec.detect_bin.map(is_tool_on_path).unwrap_or(false);

        for dir in &spec.candidate_dirs {
            let Ok(meta) = fs::symlink_metadata(dir) else {
                continue;
            };
            if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                continue;
            }
            scanned_roots.push(dir.to_string_lossy().to_string());
            let (sz, newest_mt, file_count) = dir_stats_bounded(dir, MAX_PKG_WALK_ENTRIES);
            if file_count == 0 && sz == 0 {
                continue;
            }
            let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
            if age_days.unwrap_or(0) < min_age_days {
                continue;
            }

            let (action_kind, cmd_preview, reason) =
                if native_available && spec.command_preview.is_some() {
                    (
                        "package_cache_cmd".to_string(),
                        spec.command_preview.map(str::to_string),
                        format!(
                            "{} ({} files) — will run native command `{}` (isolated)",
                            spec.display_name,
                            file_count,
                            spec.command_preview.unwrap_or_default()
                        ),
                    )
                } else {
                    (
                        "recycle_dir".to_string(),
                        None,
                        format!(
                            "{} ({} files) — native CLI unavailable, will move to Recycle Bin",
                            spec.display_name, file_count
                        ),
                    )
                };

            // Never preselect raw `recycle_dir` fallback on content-addressed/hardlinked stores
            // (`pnpm/store`, `conda/pkgs`) when the native CLI is not on PATH (SYS-12).
            let risky_store_fallback =
                action_kind == "recycle_dir" && matches!(spec.key, "pnpm" | "conda");
            let preselected = spec.risk == "safe" && !risky_store_fallback;
            items.push(CleanerItem {
                id: format!("PKG-{}-{}", spec.key.to_uppercase(), next_id),
                cleaner: "packages".to_string(),
                subcategory: spec.key.to_string(),
                label: format!("{} ({})", spec.display_name, dir.to_string_lossy()),
                path: dir.to_string_lossy().to_string(),
                size_bytes: sz,
                size_mb: bytes_to_mb(sz),
                age_days,
                last_used: newest_mt.and_then(unix_secs_to_rfc3339),
                risk: spec.risk.to_string(),
                preselected,
                action_kind,
                command_preview: cmd_preview,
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
    let total_cleanable_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();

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
            "Prefers each package manager's native cache clean command when installed, falling back to Recycle Bin otherwise.".to_string(),
            "Each cleaner command runs isolated so one non-zero exit code never aborts remaining items (WS12 #2).".to_string(),
        ],
    }
}

/// Top-level package cache scan.
pub fn scan_package_caches(opts: &CleanerOptions) -> CleanerScanReport {
    let min_age_days = opts
        .min_age_days
        .unwrap_or(DEFAULT_PACKAGE_CACHE_MIN_AGE_DAYS);
    let specs = default_package_cache_specs();
    scan_package_caches_with_specs(&specs, min_age_days)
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

    // Fallback to non-.cmd name if .cmd isn't found directly
    let chosen_prog = if Path::new(program).extension().is_some() && !is_tool_on_path(program) {
        program.trim_end_matches(".cmd")
    } else {
        program
    };

    let mut cmd = Command::new(chosen_prog);
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    let output = crate::project_guard::run_command_with_timeout(&mut cmd, PACKAGE_CMD_TIMEOUT)
        .ok_or_else(|| {
            format!(
                "Command `{} {}` timed out after {}s or failed to launch",
                chosen_prog,
                args.join(" "),
                PACKAGE_CMD_TIMEOUT.as_secs()
            )
        })?;

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if stdout.is_empty() {
            Ok(format!(
                "Executed `{} {}` successfully",
                chosen_prog,
                args.join(" ")
            ))
        } else {
            Ok(format!(
                "Executed `{} {}`: {}",
                chosen_prog,
                args.join(" "),
                stdout.lines().take(3).collect::<Vec<_>>().join(" | ")
            ))
        }
    } else {
        let code = output.status.code().unwrap_or(-1);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(format!(
            "`{} {}` exited with code {}: {}",
            chosen_prog,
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

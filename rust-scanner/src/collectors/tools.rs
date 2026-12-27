use super::run_cmd_quiet;
use crate::paths::atomic_write_json;
use chrono::Utc;
use rayon::prelude::*;
use serde_json::{json, Value};
use std::env;
use std::path::Path;
/// Writes `tools_registry.json` documenting the self-contained native Rust engines and optional local CLIs.
pub fn collect_tools_registry(data_dir: &Path, on_log: &impl Fn(String)) -> Result<(), String> {
    let now = Utc::now().to_rfc3339();
    let exe_path = env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| "atlas.exe".to_string());

    let mut registry: Vec<Value> = vec![
        json!({
            "name": "ATLAS Native Rust Engine (atlas.exe)",
            "category": "Native Core Binary",
            "version": env!("CARGO_PKG_VERSION"),
            "source": "https://github.com/dark13b/Rust-PC-Cleaner",
            "location": exe_path,
            "reason": "Self-contained HTTP API, embedded dashboard, parallel storage scanner, and native collectors",
            "status": "Pre-installed (Verified)",
            "security_verification": "Local Standalone Rust Binary",
            "audit_tasks": ["All Phases"],
        }),
        json!({
            "name": "Rayon + BLAKE3 Parallel Scanner",
            "category": "Embedded Rust Engine",
            "version": "1.10 / 1.5",
            "source": "https://crates.io/crates/blake3",
            "location": "Embedded in atlas.exe",
            "reason": "Multi-threaded NTFS allocated-size walk and exact cryptographic duplicate verification",
            "status": "Pre-installed (Verified)",
            "security_verification": "Statically Linked Rust Crate",
            "audit_tasks": ["Storage Analysis", "Duplicate Detection"],
        }),
        json!({
            "name": "Win32 COM IFileOperation Recycle Bin Executor",
            "category": "Embedded Rust Engine",
            "version": "windows 0.57",
            "source": "https://learn.microsoft.com/windows/win32/api/shobjidl_core/nn-shobjidl_core-ifileoperation",
            "location": "Embedded in atlas.exe",
            "reason": "Reversible Recycle Bin moves (FOFX_RECYCLEONDELETE) with protected system & CAD/BIM guards",
            "status": "Pre-installed (Verified)",
            "security_verification": "Native Windows Shell API",
            "audit_tasks": ["Safe Cleanup Execution"],
        }),
        json!({
            "name": "sysinfo + windows-sys Native Telemetry",
            "category": "Embedded Rust Engine",
            "version": "sysinfo 0.33 / windows-sys 0.61",
            "source": "https://crates.io/crates/sysinfo",
            "location": "Embedded in atlas.exe",
            "reason": "Zero-dependency CPU, RAM, swap, process, disk, and Windows Registry inspection",
            "status": "Pre-installed (Verified)",
            "security_verification": "Statically Linked Rust Crate",
            "audit_tasks": ["System Inventory", "Performance", "Installed Software"],
        }),
    ];

    type OptionalCliSpec<'a> = (
        &'a str,
        &'a str,
        &'a [&'a str],
        &'a str,
        &'a str,
        &'a [&'a str],
    );
    let optional_clis: &[OptionalCliSpec<'_>] = &[
        (
            "nvidia-smi",
            "nvidia-smi",
            &["--query-gpu=driver_version", "--format=csv,noheader"],
            "https://www.nvidia.com/",
            "NVIDIA GPU temperature, VRAM, utilization, power, and driver diagnostics",
            &["Hardware Diagnostics", "RAM & Performance"],
        ),
        (
            "Git",
            "git",
            &["--version"],
            "https://git-scm.com/",
            "Read-only inspection of repositories, branches, worktrees, and stashes",
            &["Git Repositories", "Worktree Manager"],
        ),
        (
            "Docker CLI",
            "docker",
            &["--version"],
            "https://www.docker.com/",
            "Read-only inspection of Docker disk usage",
            &["Development Dependencies"],
        ),
        (
            "WSL",
            "wsl",
            &["--version"],
            "https://learn.microsoft.com/windows/wsl/",
            "Read-only inspection of installed WSL distributions",
            &["Development Dependencies"],
        ),
        (
            "winget",
            "winget",
            &["--version"],
            "https://github.com/microsoft/winget-cli",
            "Optional package version diagnostics",
            &["Installed Software"],
        ),
    ];

    let optional_entries: Vec<Value> = optional_clis
        .par_iter()
        .map(|(name, bin, args, source, reason, tasks)| {
            let ver = run_cmd_quiet(bin, args).and_then(|s| {
                s.lines()
                    .next()
                    .map(|l| l.chars().take(120).collect::<String>())
            });
            let installed = ver.is_some();
            json!({
                "name": name,
                "category": "Optional System CLI",
                "version": ver.unwrap_or_else(|| "not installed".to_string()),
                "source": source,
                "location": if installed { "PATH" } else { "N/A" },
                "reason": reason,
                "status": if installed { "Pre-installed (Verified)" } else { "Not Available" },
                "security_verification": if installed { "Local System Binary" } else { "Not Installed" },
                "audit_tasks": tasks,
            })
        })
        .collect();
    registry.extend(optional_entries);

    let installed_count = registry
        .iter()
        .filter(|r| {
            let st = r["status"].as_str().unwrap_or("");
            st.contains("Pre-installed") || (st.contains("Installed") && !st.contains("Not"))
        })
        .count();

    let out = json!({
        "generated_at": now,
        "total_entries": registry.len(),
        "installed_count": installed_count,
        "registry": registry,
    });
    atomic_write_json(&data_dir.join("tools_registry.json"), &out)
        .map_err(|e| format!("Failed to write tools_registry.json: {}", e))?;
    on_log(format!(
        "[RUST] Wrote tools_registry.json ({} entries, {} available)",
        registry.len(),
        installed_count
    ));
    Ok(())
}

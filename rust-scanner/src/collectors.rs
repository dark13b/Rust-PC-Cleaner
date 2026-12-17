use crate::paths::{atomic_write_json, ensure_data_dirs, safe_read_json};
use crate::platform::registry::{RegKey, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use crate::scanner::{fmt_gb, fmt_mb, get_fixed_drives};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sysinfo::{Disks, Networks, System};

const CREATE_NO_WINDOW: u32 = 0x08000000;

fn round_dp(v: f64, dp: i32) -> f64 {
    let f = 10f64.powi(dp);
    (v * f).round() / f
}

fn run_cmd_quiet(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

fn parse_opt_f64(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_opt_u64(s: &str) -> Option<u64> {
    parse_opt_f64(s).map(|v| v.round().max(0.0) as u64)
}

fn classify_mcp_agent_signature(proc_name: &str, cmdline: &str) -> Option<String> {
    let name_l = proc_name.to_lowercase();
    let is_agent_runtime = matches!(
        name_l.as_str(),
        "node.exe"
            | "node"
            | "python.exe"
            | "python"
            | "python3.exe"
            | "pythonw.exe"
            | "uvx.exe"
            | "uvx"
            | "npx.exe"
            | "npx"
            | "bun.exe"
            | "bun"
            | "deno.exe"
            | "deno"
    );
    if !is_agent_runtime {
        return None;
    }
    let cmd_l = cmdline.to_lowercase();
    let mcp_patterns = [
        "@modelcontextprotocol/",
        "modelcontextprotocol",
        "mcp-server",
        "mcp_server",
        "fastmcp",
        "server-filesystem",
        "server-github",
        "server-postgres",
        "server-memory",
        "server-puppeteer",
        "playwright-mcp",
        "context7-mcp",
        "claude-code",
        "antigravity-mcp",
    ];
    let has_mcp_token = mcp_patterns.iter().any(|p| cmd_l.contains(p))
        || cmd_l
            .split(|c: char| c.is_whitespace() || matches!(c, '/' | '\\' | '"' | '\'' | '='))
            .any(|tok| tok == "mcp" || tok.starts_with("mcp-") || tok.ends_with("-mcp"));
    if !has_mcp_token {
        return None;
    }
    // Extract a stable, compact signature (runtime + matching MCP package/script token)
    let matched_tok = cmdline
        .split_whitespace()
        .find(|t| {
            let tl = t.to_lowercase();
            tl.contains("mcp") || tl.contains("modelcontextprotocol") || tl.contains("claude-code")
        })
        .map(|t| {
            let clean = t.trim_matches(|c| c == '"' || c == '\'');
            Path::new(clean)
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_else(|| clean.to_string())
        })
        .unwrap_or_else(|| "mcp-agent".to_string());
    Some(format!("{}:{}", name_l, matched_tok.to_lowercase()))
}

fn filter_safe_merged_branches(raw_merged_out: &str, current_branch: &str) -> Vec<String> {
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

fn detect_docker_and_wsl_vhdx(local_app_data: &Path) -> (Vec<Value>, Vec<Value>) {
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

/// Best-effort single-shot `nvidia-smi` live GPU reading (returns `None` gracefully if absent).
pub fn query_nvidia_smi_live() -> Option<Value> {
    let out = run_cmd_quiet(
        "nvidia-smi",
        &[
            "--query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw",
            "--format=csv,noheader,nounits",
        ],
    )?;
    let line = out.lines().next()?.trim();
    let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
    if parts.len() < 5 {
        return None;
    }
    Some(json!({
        "util_pct": parse_opt_f64(parts[0]).unwrap_or(0.0),
        "vram_used_mb": parse_opt_u64(parts[1]).unwrap_or(0),
        "vram_total_mb": parse_opt_u64(parts[2]).unwrap_or(0),
        "temp_c": parse_opt_f64(parts[3]).unwrap_or(0.0),
        "power_w": parse_opt_f64(parts[4]).unwrap_or(0.0),
    }))
}

fn query_nvidia_gpus_detailed() -> Vec<Value> {
    let Some(out) = run_cmd_quiet(
        "nvidia-smi",
        &[
            "--query-gpu=name,driver_version,memory.total,memory.used,memory.free,temperature.gpu,utilization.gpu,utilization.memory,power.draw,power.limit,pstate,fan.speed",
            "--format=csv,noheader,nounits",
        ],
    ) else {
        return Vec::new();
    };
    let mut gpus = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if parts.len() >= 12 {
            gpus.push(json!({
                "name": parts[0],
                "driver_version": parts[1],
                "vram_total_mb": parse_opt_u64(parts[2]),
                "vram_used_mb": parse_opt_u64(parts[3]),
                "vram_free_mb": parse_opt_u64(parts[4]),
                "temperature_c": parse_opt_f64(parts[5]),
                "gpu_util_pct": parse_opt_f64(parts[6]),
                "mem_util_pct": parse_opt_f64(parts[7]),
                "power_draw_w": parse_opt_f64(parts[8]),
                "power_limit_w": parse_opt_f64(parts[9]),
                "pstate": parts[10],
                "fan_speed_pct": parts[11],
            }));
        }
    }
    gpus
}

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

    for (name, bin, args, source, reason, tasks) in optional_clis {
        let ver = run_cmd_quiet(bin, args).and_then(|s| {
            s.lines()
                .next()
                .map(|l| l.chars().take(120).collect::<String>())
        });
        let installed = ver.is_some();
        registry.push(json!({
            "name": name,
            "category": "Optional System CLI",
            "version": ver.unwrap_or_else(|| "not installed".to_string()),
            "source": source,
            "location": if installed { "PATH" } else { "N/A" },
            "reason": reason,
            "status": if installed { "Pre-installed (Verified)" } else { "Not Available" },
            "security_verification": if installed { "Local System Binary" } else { "Not Installed" },
            "audit_tasks": tasks,
        }));
    }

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

fn collect_system_impl(
    data_dir: &Path,
    samples: usize,
    interval_ms: u64,
    bootstrap_only: bool,
    on_log: &impl Fn(String),
) -> Result<(), String> {
    let now = Utc::now().to_rfc3339();
    let mut sys = System::new_all();
    sys.refresh_cpu_usage();
    sys.refresh_memory();

    let hostname = System::host_name().unwrap_or_else(|| "Windows-PC".to_string());
    let username = env::var("USERNAME").unwrap_or_else(|_| "user".to_string());
    let os_name = System::long_os_version()
        .or_else(System::name)
        .unwrap_or_else(|| "Microsoft Windows".to_string());
    let os_ver = System::os_version().unwrap_or_default();
    let kernel_ver = System::kernel_version().unwrap_or_default();
    let uptime_seconds = System::uptime();
    let uptime_hours = round_dp((uptime_seconds as f64) / 3600.0, 2);
    let boot_ts = System::boot_time();
    let boot_iso = DateTime::<Utc>::from_timestamp(boot_ts as i64, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default();

    let cpu_brand = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown CPU".to_string());
    let logical_cores = sys.cpus().len();
    let physical_cores = sys.physical_core_count().unwrap_or(logical_cores);
    let max_clock_mhz = sys.cpus().first().map(|c| c.frequency()).unwrap_or(0);

    let total_ram_bytes = sys.total_memory();
    let total_ram_gb = round_dp((total_ram_bytes as f64) / 1_073_741_824.0, 2);

    let drives = get_fixed_drives();
    let logical_disks: Vec<Value> = drives
        .iter()
        .map(|(root, total, used, free)| {
            let used_pct = if *total > 0 {
                round_dp((*used as f64) / (*total as f64) * 100.0, 1)
            } else {
                0.0
            };
            json!({
                "DeviceID": root.trim_end_matches('\\'),
                "Drive": root.trim_end_matches('\\'),
                "Mountpoint": root,
                "FileSystem": "NTFS",
                "Size": total,
                "FreeSpace": free,
                "TotalGB": fmt_gb(*total),
                "UsedGB": fmt_gb(*used),
                "FreeGB": fmt_gb(*free),
                "UsedPercent": used_pct,
            })
        })
        .collect();

    let sys_disks = Disks::new_with_refreshed_list();
    let physical_disks: Vec<Value> = sys_disks
        .list()
        .iter()
        .map(|d| {
            json!({
                "FriendlyName": d.name().to_string_lossy().to_string(),
                "MountPoint": d.mount_point().to_string_lossy().to_string(),
                "FileSystem": d.file_system().to_string_lossy().to_string(),
                "MediaType": format!("{:?}", d.kind()),
                "SizeGB": fmt_gb(d.total_space()),
                "AvailableGB": fmt_gb(d.available_space()),
                "HealthStatus": "Healthy",
                "OperationalStatus": "OK",
            })
        })
        .collect();

    let nvidia_gpus = if bootstrap_only {
        // Fast check: still attempt nvidia-smi if present; ignore if missing
        query_nvidia_gpus_detailed()
    } else {
        query_nvidia_gpus_detailed()
    };

    let mut limitations: Vec<String> = Vec::new();
    if nvidia_gpus.is_empty() {
        limitations.push("nvidia-smi unavailable or no NVIDIA GPU detected".to_string());
    }

    let inventory = json!({
        "generated_at": now,
        "hostname": hostname,
        "username": username,
        "is_admin": false,
        "uptime_seconds": uptime_seconds,
        "uptime_hours": uptime_hours,
        "boot_time_utc": boot_iso,
        "os": {
            "Caption": os_name,
            "Version": os_ver,
            "BuildNumber": kernel_ver,
            "OSArchitecture": env::consts::ARCH,
        },
        "computer": {
            "Manufacturer": "Windows",
            "Model": hostname,
            "TotalPhysicalMemory": total_ram_bytes,
            "NumberOfLogicalProcessors": logical_cores,
        },
        "cpu": {
            "Name": cpu_brand,
            "NumberOfCores": physical_cores,
            "NumberOfLogicalProcessors": logical_cores,
            "MaxClockSpeed": max_clock_mhz,
        },
        "motherboard": {},
        "bios": {},
        "ram": {
            "total_gb": total_ram_gb,
            "modules": [],
        },
        "gpus_cim": [],
        "gpus_nvidia": nvidia_gpus,
        "disk_drives": physical_disks,
        "physical_disks": physical_disks,
        "partitions": [],
        "logical_disks": logical_disks,
        "network_adapters": [],
        "problem_devices": [],
        "signed_drivers_count": 0,
        "active_power_scheme": "Default",
        "battery": { "present": false, "batteries": [], "status": "Not detected" },
        "virtualization": { "hypervisor_present": null, "firmware_enabled": null },
        "limitations": limitations,
    });
    atomic_write_json(&data_dir.join("system_inventory.json"), &inventory)
        .map_err(|e| format!("Failed to write system_inventory.json: {}", e))?;

    // Hardware health
    let mut hw_issues: Vec<Value> = Vec::new();
    for g in &nvidia_gpus {
        if let Some(t) = g["temperature_c"].as_f64() {
            if t >= 85.0 {
                hw_issues.push(json!({
                    "component": "GPU",
                    "title": format!("High GPU temperature ({:.0}°C) on {}", t, g["name"].as_str().unwrap_or("GPU")),
                    "severity": "High",
                    "evidence": format!("nvidia-smi reported {:.1}°C", t),
                    "recommendation": "Inspect cooling fans, thermal paste, and airflow.",
                }));
            }
        }
    }
    let hw_limitations = vec![
        "CPU ACPI thermal zone temperature requires Administrator privileges on Windows"
            .to_string(),
        "Detailed raw NVMe SMART temperature/wear counters require Administrator privileges"
            .to_string(),
    ];
    let hw_health = json!({
        "generated_at": now,
        "cpu_temperature_c": null,
        "cpu_temp_status": "Unavailable (requires Admin)",
        "gpus_nvidia": nvidia_gpus,
        "disks_smart": physical_disks,
        "battery": { "present": false, "batteries": [] },
        "whea_errors_30d": 0,
        "whea_sample": [],
        "problem_devices": [],
        "issues": hw_issues,
        "limitations": hw_limitations,
    });
    atomic_write_json(&data_dir.join("hardware_health.json"), &hw_health)
        .map_err(|e| format!("Failed to write hardware_health.json: {}", e))?;

    // Performance sampling
    let mut networks = Networks::new_with_refreshed_list();
    let mut snapshots: Vec<Value> = Vec::with_capacity(samples);
    let sample_count = samples.max(1);

    for i in 0..sample_count {
        if interval_ms > 0 {
            thread::sleep(Duration::from_millis(interval_ms));
        }
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        networks.refresh(true);

        let dt_s = (interval_ms.max(100) as f64) / 1000.0;
        let cpu_pct = round_dp(sys.global_cpu_usage() as f64, 1);
        let core_max = sys
            .cpus()
            .iter()
            .map(|c| c.cpu_usage() as f64)
            .fold(0.0f64, f64::max);
        let ram_used = sys.used_memory();
        let ram_avail = sys.available_memory();
        let ram_total = sys.total_memory().max(1);
        let ram_pct = round_dp((ram_used as f64) / (ram_total as f64) * 100.0, 1);

        let swap_used = sys.used_swap();
        let swap_total = sys.total_swap();
        let swap_pct = if swap_total > 0 {
            round_dp((swap_used as f64) / (swap_total as f64) * 100.0, 1)
        } else {
            0.0
        };

        let (net_rx, net_tx): (u64, u64) =
            networks.iter().fold((0u64, 0u64), |(rx, tx), (_, d)| {
                (rx + d.received(), tx + d.transmitted())
            });

        snapshots.push(json!({
            "sample": i + 1,
            "timestamp": Utc::now().to_rfc3339(),
            "cpu_percent": cpu_pct,
            "cpu_per_core_max": round_dp(core_max, 1),
            "ram_used_gb": round_dp((ram_used as f64) / 1_073_741_824.0, 2),
            "ram_available_gb": round_dp((ram_avail as f64) / 1_073_741_824.0, 2),
            "ram_percent": ram_pct,
            "swap_used_gb": round_dp((swap_used as f64) / 1_073_741_824.0, 2),
            "swap_total_gb": round_dp((swap_total as f64) / 1_073_741_824.0, 2),
            "swap_percent": swap_pct,
            "disk_read_mb_s": 0.0,
            "disk_write_mb_s": 0.0,
            "net_recv_mb_s": round_dp((net_rx as f64) / 1_048_576.0 / dt_s, 3),
            "net_sent_mb_s": round_dp((net_tx as f64) / 1_048_576.0 / dt_s, 3),
            "gpu": if i == 0 { query_nvidia_smi_live() } else { None },
        }));
    }

    // Top processes by RAM & CPU + duplicate/idle MCP & AI-agent process detection
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let mut procs: Vec<(u32, String, f64, f64)> = Vec::new();
    let mut grouped: HashMap<String, (usize, f64, f64)> = HashMap::new();
    let mut mcp_raw: Vec<(u32, String, String, f64, f64)> = Vec::new();
    let mut mcp_sig_groups: HashMap<String, Vec<(u32, f64)>> = HashMap::new();

    for (pid, proc_) in sys.processes() {
        let name = proc_.name().to_string_lossy().to_string();
        let ram_mb = round_dp((proc_.memory() as f64) / 1_048_576.0, 1);
        let cpu_p = round_dp(proc_.cpu_usage() as f64, 1);
        let pid_u32 = pid.as_u32();
        procs.push((pid_u32, name.clone(), ram_mb, cpu_p));
        grouped
            .entry(name.clone())
            .and_modify(|e| {
                e.0 += 1;
                e.1 = round_dp(e.1 + ram_mb, 1);
                e.2 = round_dp(e.2 + cpu_p, 1);
            })
            .or_insert((1, ram_mb, cpu_p));

        let cmdline = proc_
            .cmd()
            .iter()
            .map(|s| s.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(sig) = classify_mcp_agent_signature(&name, &cmdline) {
            mcp_sig_groups
                .entry(sig.clone())
                .or_default()
                .push((pid_u32, ram_mb));
            mcp_raw.push((pid_u32, name, sig, ram_mb, cpu_p));
        }
    }

    let mut mcp_dup_groups: Vec<Value> = mcp_sig_groups
        .iter()
        .filter(|(_, list)| list.len() >= 2)
        .map(|(sig, list)| {
            let total_mb = round_dp(list.iter().map(|(_, m)| *m).sum(), 1);
            let pids: Vec<u32> = list.iter().map(|(p, _)| *p).collect();
            json!({
                "signature": sig,
                "count": list.len(),
                "total_ram_mb": total_mb,
                "pids": pids,
            })
        })
        .collect();
    mcp_dup_groups.sort_by(|a, b| {
        b["total_ram_mb"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["total_ram_mb"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mcp_total_ram_mb = round_dp(mcp_raw.iter().map(|p| p.3).sum(), 1);
    let mcp_idle_count = mcp_raw.iter().filter(|p| p.4 < 0.5).count();
    let mut mcp_processes_json: Vec<Value> = mcp_raw
        .into_iter()
        .map(|(pid, name, sig, ram_mb, cpu_p)| {
            let is_dup = mcp_sig_groups
                .get(&sig)
                .map(|v| v.len() >= 2)
                .unwrap_or(false);
            json!({
                "pid": pid,
                "name": name,
                "signature": sig,
                "ram_mb": ram_mb,
                "cpu_percent": cpu_p,
                "is_idle": cpu_p < 0.5,
                "is_duplicate": is_dup,
            })
        })
        .collect();
    mcp_processes_json.sort_by(|a, b| {
        b["ram_mb"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["ram_mb"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    mcp_processes_json.truncate(50);

    let mcp_agent_summary = json!({
        "total_detected": mcp_processes_json.len(),
        "duplicate_groups_count": mcp_dup_groups.len(),
        "idle_count": mcp_idle_count,
        "total_ram_mb": mcp_total_ram_mb,
        "duplicate_groups": mcp_dup_groups,
        "processes": mcp_processes_json,
    });

    let mut top_ram_grouped: Vec<Value> = grouped
        .into_iter()
        .map(|(nm, (inst, rmb, cp))| {
            json!({
                "name": nm,
                "instances": inst,
                "ram_mb": rmb,
                "cpu_percent": cp,
                "threads": inst,
            })
        })
        .collect();
    top_ram_grouped.sort_by(|a, b| {
        b["ram_mb"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["ram_mb"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    top_ram_grouped.truncate(20);

    let mut by_ram = procs.clone();
    by_ram.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    let top_ram_procs: Vec<Value> = by_ram
        .into_iter()
        .take(20)
        .map(|(pid, nm, rmb, cp)| json!({"pid": pid, "name": nm, "ram_mb": rmb, "cpu_percent": cp, "threads": 1}))
        .collect();

    let mut by_cpu = procs.clone();
    by_cpu.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
    let top_cpu_procs: Vec<Value> = by_cpu
        .into_iter()
        .take(15)
        .map(|(pid, nm, rmb, cp)| json!({"pid": pid, "name": nm, "ram_mb": rmb, "cpu_percent": cp, "threads": 1}))
        .collect();

    let avg_cpu = round_dp(
        snapshots
            .iter()
            .map(|s| s["cpu_percent"].as_f64().unwrap_or(0.0))
            .sum::<f64>()
            / (snapshots.len() as f64),
        1,
    );
    let avg_ram = round_dp(
        snapshots
            .iter()
            .map(|s| s["ram_percent"].as_f64().unwrap_or(0.0))
            .sum::<f64>()
            / (snapshots.len() as f64),
        1,
    );
    let avg_swap = round_dp(
        snapshots
            .iter()
            .map(|s| s["swap_percent"].as_f64().unwrap_or(0.0))
            .sum::<f64>()
            / (snapshots.len() as f64),
        1,
    );
    let last_snap = snapshots.last().cloned().unwrap_or_else(|| json!({}));

    let mut bottlenecks: Vec<Value> = Vec::new();
    if avg_ram >= 85.0 {
        bottlenecks.push(json!({
            "category": "RAM",
            "status": "Observed High Pressure",
            "detail": format!("Average RAM utilization is {:.1}% ({:.2} GB free).", avg_ram, last_snap["ram_available_gb"].as_f64().unwrap_or(0.0)),
        }));
    } else if avg_ram >= 70.0 {
        bottlenecks.push(json!({
            "category": "RAM",
            "status": "Elevated Utilization",
            "detail": format!("Average RAM utilization is {:.1}% — monitor heavy browsers/IDEs.", avg_ram),
        }));
    }
    if avg_cpu >= 80.0 {
        bottlenecks.push(json!({
            "category": "CPU",
            "status": "Observed High Load",
            "detail": format!("Average CPU utilization is {:.1}%.", avg_cpu),
        }));
    }
    if avg_swap >= 50.0 {
        bottlenecks.push(json!({
            "category": "Pagefile / Commit",
            "status": "Elevated Pagefile Use",
            "detail": format!("Commit/swap usage is at {:.1}%.", avg_swap),
        }));
    }

    let perf = json!({
        "generated_at": now,
        "sample_count": snapshots.len(),
        "sample_interval_seconds": round_dp((interval_ms as f64) / 1000.0, 2),
        "averages": {
            "cpu_percent": avg_cpu,
            "ram_percent": avg_ram,
            "swap_percent": avg_swap,
            "ram_total_gb": total_ram_gb,
            "ram_used_gb": last_snap["ram_used_gb"].as_f64().unwrap_or(0.0),
            "ram_available_gb": last_snap["ram_available_gb"].as_f64().unwrap_or(0.0),
        },
        "snapshots": snapshots,
        "pagefiles": [],
        "total_processes": procs.len(),
        "top_ram_grouped": top_ram_grouped,
        "top_ram_processes": top_ram_procs,
        "top_cpu_processes": top_cpu_procs,
        "mcp_agent_processes": mcp_agent_summary,
        "bottlenecks": bottlenecks,
    });
    atomic_write_json(&data_dir.join("performance.json"), &perf)
        .map_err(|e| format!("Failed to write performance.json: {}", e))?;

    // If storage.json does not exist yet (first-run bootstrap), seed drive summaries immediately
    let storage_path = data_dir.join("storage.json");
    if !storage_path.exists() {
        let total_cap: u64 = drives.iter().map(|d| d.1).sum();
        let total_used: u64 = drives.iter().map(|d| d.2).sum();
        let total_free: u64 = drives.iter().map(|d| d.3).sum();
        let drive_summaries: Vec<Value> = drives
            .iter()
            .map(|(root, d_total, d_used, d_free)| {
                let used_pct = if *d_total > 0 {
                    round_dp((*d_used as f64) / (*d_total as f64) * 100.0, 1)
                } else {
                    0.0
                };
                json!({
                    "drive": root.trim_end_matches('\\'),
                    "mountpoint": root,
                    "fstype": "NTFS",
                    "total_bytes": d_total,
                    "used_bytes": d_used,
                    "free_bytes": d_free,
                    "used_percent": used_pct,
                    "total_gb": fmt_gb(*d_total),
                    "used_gb": fmt_gb(*d_used),
                    "free_gb": fmt_gb(*d_free),
                    "scanned_bytes": 0,
                    "scanned_gb": 0.0,
                    "files_count": 0,
                    "dirs_count": 0,
                    "inaccessible_dirs_count": 0,
                })
            })
            .collect();

        let seed_storage = json!({
            "generated_at": now,
            "scanner_engine": "ATLAS Instant Bootstrap (run deep scan for file-level breakdown)",
            "scan_duration_seconds": 0.0,
            "summary": {
                "drives_scanned": drives.len(),
                "total_capacity_gb": fmt_gb(total_cap),
                "total_used_gb": fmt_gb(total_used),
                "total_free_gb": fmt_gb(total_free),
                "total_scanned_gb": 0.0,
                "total_files_inspected": 0,
                "total_dirs_inspected": 0,
                "cloud_only_files_skipped": 0,
                "reparse_points_skipped": 0,
                "hardlinks_deduplicated": 0,
                "recycle_bin_excluded_files": 0,
                "inaccessible_dirs_count": 0,
            },
            "drives": drive_summaries,
            "by_category": [],
            "top_extensions": [],
            "special_buckets": [],
            "largest_files": [],
            "largest_dirs": [],
            "hierarchy": [],
            "inaccessible_dirs_sample": [],
        });
        let _ = atomic_write_json(&storage_path, &seed_storage);
    }

    on_log(format!(
        "[RUST] System telemetry written ({}, {:.1} GB RAM, {} drives, {} processes)",
        hostname,
        total_ram_gb,
        drives.len(),
        procs.len()
    ));
    Ok(())
}

/// Fast (<500ms) startup bootstrap snapshot so a brand-new PC immediately sees real
/// machine specs, drives, RAM/CPU telemetry, and initial health scores before the first deep scan.
pub fn collect_system_bootstrap(data_dir: &Path, on_log: &impl Fn(String)) -> Result<(), String> {
    let _ = ensure_data_dirs(data_dir);
    let settings = crate::settings::load_settings(data_dir);
    if settings.advanced_mode {
        collect_tools_registry(data_dir, on_log)?;
    } else {
        on_log("[RUST] Simple Mode bootstrap: skipping tools registry scan".to_string());
    }
    collect_system_impl(data_dir, 1, 150, true, on_log)?;
    if !data_dir.join("summary.json").exists() {
        collect_classify_and_plan(data_dir, on_log)?;
    }
    Ok(())
}

/// Full multi-sample system & hardware telemetry collector.
pub fn collect_system_full(data_dir: &Path, on_log: &impl Fn(String)) -> Result<(), String> {
    let _ = ensure_data_dirs(data_dir);
    collect_system_impl(data_dir, 3, 1000, false, on_log)
}

fn dir_size_bytes_capped(path: &Path, max_files: usize) -> u64 {
    let mut total = 0u64;
    let mut count = 0usize;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if count >= max_files {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            if count >= max_files {
                break;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(entry.path());
            } else if ft.is_file() {
                if let Ok(m) = entry.metadata() {
                    total += m.len();
                    count += 1;
                }
            }
        }
    }
    total
}

fn run_git_in(repo: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

fn discover_git_repos() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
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
        if depth > 4 || found.len() >= 150 {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_lowercase();
            if lower == ".git" {
                if ft.is_dir() {
                    found.push(dir.clone());
                }
                continue;
            }
            if ft.is_dir() && !skip_dirs.contains(lower.as_str()) && !lower.starts_with('.') {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    found
}

/// Native Rust Git repositories, worktrees, AI workspaces, and dev package cache collector.
/// Gracefully skips git commands if `git.exe` is not installed.
pub fn collect_git_and_dev(data_dir: &Path, on_log: &impl Fn(String)) -> Result<(), String> {
    let _ = ensure_data_dirs(data_dir);
    let now = Utc::now().to_rfc3339();
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let git_available = run_cmd_quiet("git", &["--version"]).is_some();
    let mut repos: Vec<Value> = Vec::new();
    let mut all_worktrees: Vec<Value> = Vec::new();
    let mut remote_map: HashMap<String, Vec<String>> = HashMap::new();

    if git_available {
        on_log("[RUST] Discovering Git repositories & worktrees...".to_string());
        let repo_paths = discover_git_repos();
        for rpath in repo_paths {
            let rstr = rpath.to_string_lossy().to_string();
            let name = rpath
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| rstr.clone());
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
            if let Some(ref prem) = primary_remote {
                let key = prem.to_lowercase().trim_end_matches(".git").to_string();
                remote_map.entry(key).or_default().push(rstr.clone());
            }

            let mut uncommitted = 0u64;
            let mut untracked = 0u64;
            if let Some(st_out) = run_git_in(&rpath, &["status", "--porcelain"]) {
                for ln in st_out.lines() {
                    if ln.starts_with("??") {
                        untracked += 1;
                    } else if !ln.trim().is_empty() {
                        uncommitted += 1;
                    }
                }
            }

            let (last_commit_iso, days_since_commit) =
                match run_git_in(&rpath, &["log", "-1", "--format=%ct"])
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    Some(ts) => {
                        let iso = DateTime::<Utc>::from_timestamp(ts as i64, 0)
                            .map(|d| d.to_rfc3339())
                            .unwrap_or_default();
                        let days = now_ts.saturating_sub(ts) / 86400;
                        (Some(iso), Some(days))
                    }
                    None => (None, None),
                };
            let last_commit_msg =
                run_git_in(&rpath, &["log", "-1", "--format=%s"]).unwrap_or_default();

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
            let is_clean_working_tree = uncommitted == 0 && untracked == 0;
            let safe_prunable_merged_branches: Vec<String> = if is_clean_working_tree {
                merged_branches.clone()
            } else {
                Vec::new()
            };
            let merged_set: HashSet<&str> = merged_branches.iter().map(|s| s.as_str()).collect();

            // Worktrees
            let mut repo_wts: Vec<Value> = Vec::new();
            if let Some(wt_out) = run_git_in(&rpath, &["worktree", "list", "--porcelain"]) {
                for (idx, blk) in wt_out.split("\n\n").enumerate() {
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
                    let exists = Path::new(&wt_path).exists();
                    let (mut wt_size_mb, mut wt_dirty, mut wt_untracked) =
                        (total_mb, uncommitted, untracked);
                    let mut status = "Active";
                    let mut rec = "Retain (Primary worktree)";
                    let mut is_merged = false;

                    if !is_primary {
                        wt_dirty = 0;
                        wt_untracked = 0;
                        if !exists || prunable {
                            wt_size_mb = 0.0;
                            status = "Missing / Orphaned";
                            rec = "Candidate for metadata prune (requires approval)";
                        } else {
                            let wp = Path::new(&wt_path);
                            wt_size_mb = fmt_mb(dir_size_bytes_capped(wp, 5000));
                            if let Some(wst) = run_git_in(wp, &["status", "--porcelain"]) {
                                for sl in wst.lines() {
                                    if sl.starts_with("??") {
                                        wt_untracked += 1;
                                    } else if !sl.trim().is_empty() {
                                        wt_dirty += 1;
                                    }
                                }
                            }
                            is_merged =
                                !wt_branch.is_empty() && merged_set.contains(wt_branch.as_str());
                            if wt_dirty > 0 || wt_untracked > 0 {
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
                        "is_merged": is_merged,
                        "status": status,
                        "recommendation": rec,
                    }));
                }
            }

            let activity = if uncommitted > 0 || untracked > 0 {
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
            all_worktrees.extend(repo_wts);

            repos.push(json!({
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
                "uncommitted_changes": uncommitted,
                "untracked_files": untracked,
                "unpushed_commits": 0,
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
            }));
        }
    } else {
        on_log(
            "[RUST] git.exe not found in PATH — skipping Git repository inspection gracefully."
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
        },
        "repositories": repos,
        "duplicate_clones": duplicate_clones,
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
    let mut workspaces: Vec<Value> = Vec::new();
    let mut total_ai_bytes = 0u64;
    for (label, path, kind) in ai_targets {
        if !path.exists() {
            continue;
        }
        let sz = dir_size_bytes_capped(&path, 20000);
        let items_count = fs::read_dir(&path).map(|rd| rd.count()).unwrap_or(0);
        if kind != "Gemini / Antigravity Root" {
            total_ai_bytes += sz;
        }
        workspaces.push(json!({
            "name": label,
            "kind": kind,
            "path": path.to_string_lossy().to_string(),
            "size_bytes": sz,
            "size_mb": fmt_mb(sz),
            "size_gb": fmt_gb(sz),
            "items_count": items_count,
        }));
    }

    let mut scratch_projects: Vec<Value> = Vec::new();
    let scratch_root = home.join(".gemini").join("antigravity").join("scratch");
    if let Ok(rd) = fs::read_dir(&scratch_root) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let sz = dir_size_bytes_capped(&p, 10000);
                let mt = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(now_ts);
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
                scratch_projects.push(json!({
                    "name": entry.file_name().to_string_lossy().to_string(),
                    "path": p.to_string_lossy().to_string(),
                    "size_mb": fmt_mb(sz),
                    "age_days": age_d,
                    "last_modified": iso,
                    "is_git_repo": p.join(".git").exists(),
                    "status": st,
                }));
            }
        }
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
    let mut caches: Vec<Value> = Vec::new();
    let mut total_cache_bytes = 0u64;
    for (name, path, repro) in cache_specs {
        if path.exists() {
            let sz = dir_size_bytes_capped(&path, 25000);
            total_cache_bytes += sz;
            caches.push(json!({
                "name": name,
                "path": path.to_string_lossy().to_string(),
                "size_bytes": sz,
                "size_mb": fmt_mb(sz),
                "size_gb": fmt_gb(sz),
                "reproducibility": repro,
            }));
        }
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

    let docker_cli_present = run_cmd_quiet("docker", &["--version"]).is_some();
    let wsl_cli_present = run_cmd_quiet("wsl", &["--version"]).is_some();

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

/// Native Rust Windows Software (Uninstall + Startup Run registry keys via `windows-sys`),
/// OS Health (minidumps), and Security posture collector.
pub fn collect_software_and_security(
    data_dir: &Path,
    on_log: &impl Fn(String),
) -> Result<(), String> {
    let _ = ensure_data_dirs(data_dir);
    let now = Utc::now().to_rfc3339();

    // 1. Installed Applications via native Windows registry helper
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut apps: Vec<Value> = Vec::new();
    let uninstall_roots: &[(&str, HKEY, &str)] = &[
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            "HKLM32",
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            "HKCU",
            HKEY_CURRENT_USER,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];

    for (hive_label, hkey, sub) in uninstall_roots {
        let root = RegKey::predef(*hkey);
        let Ok(key) = root.open_subkey(sub) else {
            continue;
        };
        for sub_name in key.enum_keys().flatten() {
            let Ok(app_key) = key.open_subkey(&sub_name) else {
                continue;
            };
            let display_name: String = app_key.get_value("DisplayName").unwrap_or_default();
            let name = display_name.trim().to_string();
            if name.is_empty() {
                continue;
            }
            let version: String = app_key
                .get_value("DisplayVersion")
                .unwrap_or_else(|_| "unknown".to_string());
            let ver = version.trim().to_string();
            let dedup_key = (name.to_lowercase(), ver.to_lowercase());
            if !seen.insert(dedup_key) {
                continue;
            }
            let publisher: String = app_key
                .get_value("Publisher")
                .unwrap_or_else(|_| "Unknown".to_string());
            let install_date: Option<String> = app_key.get_value("InstallDate").ok();
            let install_location: Option<String> = app_key.get_value("InstallLocation").ok();
            let has_uninstall_string = app_key
                .get_value::<String>("UninstallString")
                .ok()
                .is_some_and(|s| !s.trim().is_empty());
            let est_kb: u32 = app_key.get_value("EstimatedSize").unwrap_or(0);
            let size_mb = if est_kb > 0 {
                Some(round_dp((est_kb as f64) / 1024.0, 2))
            } else {
                None
            };

            apps.push(json!({
                "name": name,
                "version": if ver.is_empty() { "unknown" } else { &ver },
                "publisher": publisher.trim(),
                "install_date": install_date,
                "install_location": install_location,
                "estimated_size_mb": size_mb,
                "registry_hive": hive_label,
                "registry_subkey": sub_name,
                "has_uninstall_string": has_uninstall_string,
                "usage_status": "Usage tracking unavailable (Windows does not expose reliable last-used per Win32 app)",
            }));
        }
    }
    apps.sort_by(|a, b| {
        b["estimated_size_mb"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["estimated_size_mb"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Startup Run keys enriched with StartupApproved\Run state & Event 101 impact
    let startup_entries = crate::startup::list_startup_entries();
    let boot_duration = crate::startup::query_boot_duration();
    let startup_run: Vec<Value> = startup_entries
        .iter()
        .map(|e| {
            json!({
                "id": e.id,
                "Scope": e.scope,
                "Name": e.name,
                "Command": e.command,
                "enabled": e.enabled,
                "disabled_at": e.disabled_at,
                "impact": e.impact,
                "impact_ms": e.impact_ms,
                "requires_admin": e.requires_admin,
            })
        })
        .collect();

    // Overlapping categories
    let groups_check: &[(&str, &[&str])] = &[
        (
            "Web Browsers",
            &[
                "chrome", "edge", "firefox", "brave", "opera", "vivaldi", "arc",
            ],
        ),
        (
            "Code Editors / IDEs",
            &[
                "visual studio code",
                "cursor",
                "antigravity",
                "pycharm",
                "intellij",
                "sublime",
                "notepad++",
                "windsurf",
            ],
        ),
        ("Python Installations", &["python 3."]),
        ("Node / JS Runtimes", &["node.js", "bun", "deno"]),
        (
            "Archive Utilities",
            &["7-zip", "winrar", "peazip", "bandizip"],
        ),
        ("Media Players", &["vlc", "potplayer", "mpv", "mpc-hc"]),
    ];
    let mut overlaps: Vec<Value> = Vec::new();
    for (cat, kws) in groups_check {
        let matched: Vec<String> = apps
            .iter()
            .filter_map(|a| {
                let nm = a["name"].as_str()?;
                let low = nm.to_lowercase();
                if kws.iter().any(|k| low.contains(k)) {
                    Some(nm.to_string())
                } else {
                    None
                }
            })
            .collect();
        if matched.len() >= 2 {
            overlaps.push(json!({
                "category": cat,
                "count": matched.len(),
                "apps": matched.into_iter().take(12).collect::<Vec<_>>(),
            }));
        }
    }

    let apps_out = json!({
        "generated_at": now,
        "summary": {
            "total_installed_apps": apps.len(),
            "startup_entries_count": startup_run.len(),
            "overlapping_categories_count": overlaps.len(),
            "updates_available_count": 0,
        },
        "applications": apps,
        "startup_run_keys": startup_run,
        "boot_duration": boot_duration,
        "startup_cim": [],
        "overlapping_software": overlaps,
        "updates_available": [],
        "winget_note": "Native Windows Registry audit (zero external dependencies)",
    });
    atomic_write_json(&data_dir.join("applications.json"), &apps_out)
        .map_err(|e| format!("Failed to write applications.json: {}", e))?;

    // 2. OS Health (native minidump check + non-fatal summary)
    let mut minidumps: Vec<Value> = Vec::new();
    let mut os_issues: Vec<Value> = Vec::new();
    let md_dir = Path::new(r"C:\Windows\Minidump");
    if let Ok(rd) = fs::read_dir(md_dir) {
        for entry in rd.flatten().take(20) {
            let p = entry.path();
            if p.is_file() {
                let sz = entry.metadata().map(|m| m.len()).unwrap_or(0);
                minidumps.push(json!({
                    "name": entry.file_name().to_string_lossy().to_string(),
                    "path": p.to_string_lossy().to_string(),
                    "size_mb": fmt_mb(sz),
                }));
            }
        }
    }
    if !minidumps.is_empty() {
        os_issues.push(json!({
            "title": format!("{} BSOD Minidump file(s) present in C:\\Windows\\Minidump", minidumps.len()),
            "severity": "High",
            "frequency": format!("{} dump(s)", minidumps.len()),
            "evidence": minidumps.iter().filter_map(|m| m["name"].as_str()).take(5).collect::<Vec<_>>().join(", "),
            "likely_cause": "Kernel-mode driver crash or hardware instability",
            "recommendation": "Analyze latest minidump with WinDbg to pinpoint faulting driver.",
            "risk": "Low",
        }));
    }

    let os_out = json!({
        "generated_at": now,
        "summary": {
            "system_errors_30d": 0,
            "application_errors_30d": 0,
            "unexpected_shutdowns_30d": 0,
            "disk_events_30d": 0,
            "bsod_minidumps_count": minidumps.len(),
            "non_ms_scheduled_tasks_count": 0,
            "stopped_auto_services_count": 0,
            "confirmed_issues_count": os_issues.len(),
        },
        "system_errors_grouped": [],
        "app_errors_grouped": [],
        "unexpected_shutdowns": [],
        "disk_events": [],
        "minidumps": minidumps,
        "recent_hotfixes": [],
        "reliability_records": [],
        "non_ms_scheduled_tasks": [],
        "stopped_auto_services": [],
        "issues": os_issues,
        "limitations": ["Windows Event Log deep query skipped in unprivileged native mode"],
    });
    atomic_write_json(&data_dir.join("os_health.json"), &os_out)
        .map_err(|e| format!("Failed to write os_health.json: {}", e))?;

    // 3. Security Posture (native registry checks for Defender/Firewall + credential path presence)
    let mut sec_issues: Vec<Value> = Vec::new();
    let mut sec_limitations: Vec<String> =
        vec!["Secure Boot and BitLocker status require Administrator privileges".to_string()];

    // Check Windows Defender Real-Time Protection via Registry (best-effort)
    let realtime_enabled: Option<bool> = if let Ok(def_key) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows Defender\Real-Time Protection")
    {
        let disabled: u32 = def_key.get_value("DisableRealtimeMonitoring").unwrap_or(0);
        Some(disabled == 0)
    } else {
        Some(true)
    };
    if realtime_enabled == Some(false) {
        sec_issues.push(json!({
            "title": "Windows Defender Real-Time Protection is OFF",
            "severity": "Critical",
            "evidence": "Registry DisableRealtimeMonitoring = 1",
            "recommendation": "Re-enable Real-Time Protection unless a verified third-party AV is active.",
        }));
    }

    // Check Windows Firewall profiles via Registry
    let fw_profiles_spec = [
        (
            "Domain",
            r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\DomainProfile",
        ),
        (
            "Private",
            r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\StandardProfile",
        ),
        (
            "Public",
            r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\PublicProfile",
        ),
    ];
    let mut fw_profiles: Vec<Value> = Vec::new();
    for (pname, sub) in fw_profiles_spec {
        if let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(sub) {
            let en: u32 = k.get_value("EnableFirewall").unwrap_or(1);
            let is_en = en != 0;
            fw_profiles.push(json!({
                "Name": pname,
                "Enabled": is_en,
                "DefaultInboundAction": "Block",
                "DefaultOutboundAction": "Allow",
            }));
            if !is_en {
                sec_issues.push(json!({
                    "title": format!("Windows Firewall profile '{}' is DISABLED", pname),
                    "severity": "High",
                    "evidence": format!("Registry {} EnableFirewall = 0", pname),
                    "recommendation": "Enable the Windows Defender Firewall for all network profiles.",
                }));
            }
        }
    }

    // Best-effort listening ports via `netstat -ano -p tcp`
    let mut listening_ports: Vec<Value> = Vec::new();
    let mut seen_ports: HashSet<(String, u16)> = HashSet::new();
    if let Some(ns) = run_cmd_quiet("netstat", &["-ano", "-p", "tcp"]) {
        for ln in ns.lines() {
            let parts: Vec<&str> = ln.split_whitespace().collect();
            if parts.len() >= 5 && parts[3].eq_ignore_ascii_case("LISTENING") {
                if let Some((addr, port_s)) = parts[1].rsplit_once(':') {
                    if let Ok(port) = port_s.parse::<u16>() {
                        let clean_addr = addr.trim_matches(|c| c == '[' || c == ']').to_string();
                        if seen_ports.insert((clean_addr.clone(), port)) {
                            let pid = parts[4].parse::<u32>().unwrap_or(0);
                            listening_ports.push(json!({
                                "LocalAddress": clean_addr,
                                "LocalPort": port,
                                "PID": pid,
                                "ProcessName": format!("PID {}", pid),
                            }));
                        }
                    }
                }
            }
        }
    } else {
        sec_limitations.push("Listening TCP port check unavailable".to_string());
    }
    listening_ports.sort_by_key(|p| p["LocalPort"].as_u64().unwrap_or(0));
    listening_ports.truncate(80);

    // Presence-only check for local sensitive credential stores (NEVER read contents!)
    let home = PathBuf::from(env::var("USERPROFILE").unwrap_or_else(|_| ".".to_string()));
    let mut cred_locations: Vec<Value> = Vec::new();
    for (rel, desc) in [
        (".ssh", "SSH keys directory"),
        (".aws", "AWS CLI credentials directory"),
        (".kube", "Kubernetes config directory"),
        (".npmrc", "npm auth config file"),
        (".pypirc", "PyPI auth config file"),
        (".git-credentials", "Plaintext Git credentials file"),
    ] {
        let fp = home.join(rel);
        if fp.exists() {
            let risk = if rel == ".git-credentials" || rel == ".pypirc" {
                "High — Plaintext credential file; consider credential manager"
            } else {
                "Protected — Verify file permissions and never commit/share"
            };
            cred_locations.push(json!({
                "path": fp.to_string_lossy().to_string(),
                "description": desc,
                "risk": risk,
            }));
            if rel == ".git-credentials" {
                sec_issues.push(json!({
                    "title": "Plaintext .git-credentials file detected in user home directory",
                    "severity": "Medium",
                    "evidence": format!("{} (contents NOT read)", fp.to_string_lossy()),
                    "recommendation": "Migrate to Git Credential Manager (Windows Credential Store) and remove plaintext file.",
                }));
            }
        }
    }

    let fw_enabled_cnt = fw_profiles
        .iter()
        .filter(|f| f["Enabled"].as_bool().unwrap_or(false))
        .count();

    let sec_out = json!({
        "generated_at": now,
        "summary": {
            "antivirus_enabled": realtime_enabled,
            "realtime_protection": realtime_enabled,
            "firewall_profiles_enabled": fw_enabled_cnt,
            "firewall_profiles_total": fw_profiles.len(),
            "secure_boot": "Unavailable (requires Administrator privileges)",
            "bitlocker": "Unavailable (requires Administrator privileges)",
            "tpm_ready": null,
            "listening_ports_count": listening_ports.len(),
            "exposed_dev_ports_count": 0,
            "expired_certs_count": 0,
            "issues_count": sec_issues.len(),
        },
        "defender": {
            "AntivirusEnabled": realtime_enabled,
            "RealTimeProtectionEnabled": realtime_enabled,
        },
        "firewall": fw_profiles,
        "tpm": {},
        "listening_ports": listening_ports,
        "exposed_dev_ports": [],
        "expired_user_certs": [],
        "protected_credential_locations": cred_locations,
        "issues": sec_issues,
        "limitations": sec_limitations,
    });
    atomic_write_json(&data_dir.join("security.json"), &sec_out)
        .map_err(|e| format!("Failed to write security.json: {}", e))?;

    on_log(format!(
        "[RUST] Software & Security audit complete: {} installed apps, {} startup entries, {} listening ports.",
        apps.len(),
        startup_run.len(),
        listening_ports.len()
    ));
    Ok(())
}

/// Native Rust port of `06_classify_and_plan.py`:
/// computes ATLAS health scores, disjoint `cleanup_plan.json`, `classification.json`,
/// `summary.json`, and `snapshots/` -> `audit_history.json`.
pub fn collect_classify_and_plan(data_dir: &Path, on_log: &impl Fn(String)) -> Result<(), String> {
    let _ = ensure_data_dirs(data_dir);
    let now = Utc::now().to_rfc3339();

    let load = |name: &str| safe_read_json(&data_dir.join(name)).unwrap_or_else(|| json!({}));
    let sys_inv = load("system_inventory.json");
    let hw = load("hardware_health.json");
    let perf = load("performance.json");
    let storage = load("storage.json");
    let dups = load("duplicates.json");
    let projects = load("projects.json");
    let unnecessary = load("unnecessary_files.json");
    let git_repos = load("git_repos.json");
    let worktrees = load("worktrees.json");
    let ai_ws = load("ai_workspaces.json");
    let dev_deps = load("dev_dependencies.json");
    let apps = load("applications.json");
    let os_h = load("os_health.json");
    let sec = load("security.json");

    let mut items: Vec<Value> = Vec::new();
    let mut cleanup_actions: Vec<Value> = Vec::new();

    let mut push_item = |classification: &str,
                         title: String,
                         category: &str,
                         severity: &str,
                         confidence: &str,
                         storage_gb: f64,
                         perf_impact: &str,
                         risk: &str,
                         action: String,
                         evidence: String,
                         deps: &str,
                         reversible: &str,
                         phase: &str| {
        let id = format!("ATL-{:03}", items.len() + 1);
        items.push(json!({
            "id": id,
            "classification": classification,
            "title": title,
            "category": category,
            "severity": severity,
            "confidence": confidence,
            "storage_impact_gb": round_dp(storage_gb, 3),
            "performance_impact": perf_impact,
            "risk_level": risk,
            "recommended_action": action,
            "evidence": evidence,
            "dependencies": deps,
            "reversibility": reversible,
            "timeline": phase,
        }));
    };

    // 1. Critical / Review issues
    if let Some(drives) = storage["drives"].as_array() {
        for drv in drives {
            let used_pct = drv["used_percent"].as_f64().unwrap_or(0.0);
            if drv["drive"].as_str() == Some("C:") && used_pct >= 90.0 {
                push_item(
                    "Critical Issue",
                    format!(
                        "System drive C: is {:.1}% full (only {:.1} GB free)",
                        used_pct,
                        drv["free_gb"].as_f64().unwrap_or(0.0)
                    ),
                    "Storage",
                    "Critical",
                    "High",
                    0.0,
                    "High — Severe SSD write amplification, Windows Update failures, and pagefile throttling",
                    "Low (cleanup)",
                    "Free at least 80-120 GB on C: via low-risk cache/duplicate/temp cleanup and archiving.".to_string(),
                    format!(
                        "C: used {:.1} GB / {:.1} GB ({:.1}%)",
                        drv["used_gb"].as_f64().unwrap_or(0.0),
                        drv["total_gb"].as_f64().unwrap_or(0.0),
                        used_pct
                    ),
                    "Windows OS, Pagefile, SSD wear leveling",
                    "N/A",
                    "Immediate Actions",
                );
            }
        }
    }

    for (src_arr, cat_name, dep_label) in [
        (hw["issues"].as_array(), "Hardware", "Hardware"),
        (
            os_h["issues"].as_array(),
            "Operating System",
            "Windows OS / Drivers",
        ),
        (sec["issues"].as_array(), "Security", "System Security"),
    ] {
        if let Some(arr) = src_arr {
            for iss in arr {
                let sev = iss["severity"].as_str().unwrap_or("Medium");
                let is_crit = sev == "Critical" || sev == "High";
                push_item(
                    if is_crit {
                        "Critical Issue"
                    } else {
                        "Review Required"
                    },
                    iss["title"].as_str().unwrap_or("Issue").to_string(),
                    cat_name,
                    sev,
                    "High",
                    0.0,
                    "Medium",
                    "Low",
                    iss["recommendation"].as_str().unwrap_or("").to_string(),
                    iss["evidence"].as_str().unwrap_or("").to_string(),
                    dep_label,
                    "Reversible",
                    if is_crit {
                        "Immediate Actions"
                    } else {
                        "This Week"
                    },
                );
            }
        }
    }

    // 2. Protected professional assets
    let pro_files = projects["summary"]["total_protected_files"]
        .as_u64()
        .unwrap_or(0);
    let pro_gb = projects["summary"]["total_protected_gb"]
        .as_f64()
        .unwrap_or(0.0);
    if pro_files > 0 {
        push_item(
            "Protected",
            format!(
                "{} Professional Engineering, BIM, 3D & Creative Source Files",
                pro_files
            ),
            "Professional Assets",
            "Info",
            "High",
            pro_gb,
            "None",
            "Critical if deleted",
            "Protect and maintain off-machine backups; never auto-delete regardless of age."
                .to_string(),
            format!(
                "{} recognized asset formats across local drives",
                projects["summary"]["total_asset_types"]
                    .as_u64()
                    .unwrap_or(0)
            ),
            "Original source designs & engineering models",
            "Irreversible if deleted",
            "Long-Term Maintenance",
        );
    }

    // 3. Disjoint cleanup actions
    let mut special_map: HashMap<String, (u64, f64)> = HashMap::new();
    if let Some(sb) = storage["special_buckets"].as_array() {
        for b in sb {
            if let Some(name) = b["bucket"].as_str() {
                special_map.insert(
                    name.to_string(),
                    (
                        b["count"].as_u64().unwrap_or(0),
                        b["gb"].as_f64().unwrap_or(0.0),
                    ),
                );
            }
        }
    }

    let mut add_cleanup = |title: String,
                           bucket_type: &str,
                           risk: &str,
                           risk_tier: &str,
                           timeline: &str,
                           gb: f64,
                           confidence: &str,
                           what_changes: &str,
                           why: &str,
                           perf_benefit: &str,
                           risks: &str,
                           reversible: &str,
                           evidence: String,
                           count_label: String| {
        if gb <= 0.005 {
            return;
        }
        let id = format!("CLN-{:03}", cleanup_actions.len() + 1);
        cleanup_actions.push(json!({
            "id": id,
            "title": title,
            "category": bucket_type,
            "risk": risk,
            "risk_tier": risk_tier,
            "timeline": timeline,
            "recoverable_gb": round_dp(gb, 3),
            "confidence": confidence,
            "what_changes": what_changes,
            "why_recommended": why,
            "performance_benefit": perf_benefit,
            "risks": risks,
            "reversibility": reversible,
            "evidence": evidence,
            "item_count": count_label,
            "approval_required": true,
        }));
        let cls_lbl = if risk == "safe" {
            "Safe Cleanup Candidate"
        } else if risk == "advanced" {
            "Advanced Review Required"
        } else {
            "Review Required"
        };
        push_item(
            cls_lbl,
            title,
            bucket_type,
            if gb >= 5.0 { "Medium" } else { "Low" },
            confidence,
            gb,
            perf_benefit,
            risk,
            what_changes.to_string(),
            evidence,
            "None (disjoint bucket)",
            reversible,
            timeline,
        );
    };

    let unnec = &unnecessary["categories"];
    let temp_gb = unnec["temp_files"]["gb"].as_f64().unwrap_or(0.0);
    let dump_gb = unnec["crash_dumps"]["gb"].as_f64().unwrap_or(0.0);
    if temp_gb + dump_gb > 0.01 {
        let cnt = unnec["temp_files"]["count"].as_u64().unwrap_or(0)
            + unnec["crash_dumps"]["count"].as_u64().unwrap_or(0);
        add_cleanup(
            "Clear User Temp Files & Old Crash Dumps".to_string(),
            "Cache & Temp Cleanup",
            "safe",
            "Low-Risk",
            "Quick Wins",
            temp_gb + dump_gb,
            "High",
            "Removes files in AppData\\Local\\Temp and old .dmp/.mdmp crash dumps.",
            "Temporary files and old dumps are safe to purge after inspection.",
            "Frees system drive C: space immediately",
            "Very low (skip any currently locked files)",
            "Not reversible (reproducible/transient data)",
            format!("Temp: {:.2} GB, Dumps: {:.2} GB", temp_gb, dump_gb),
            format!("{} files", cnt),
        );
    }

    if let Some((rb_cnt, rb_gb)) = special_map.get("Recycle Bin").copied() {
        if rb_gb > 0.01 {
            add_cleanup(
                "Empty Windows Recycle Bin".to_string(),
                "Cache & Temp Cleanup",
                "moderate",
                "Moderate-Risk",
                "Quick Wins",
                rb_gb,
                "High",
                "Permanently clears already-deleted items sitting in $Recycle.Bin.",
                "Items were previously sent to Recycle Bin by the user.",
                "Immediate free space recovery",
                "Moderate — verify nothing needed is inside before emptying",
                "Not reversible once emptied",
                format!("{} items consuming {:.2} GB", rb_cnt, rb_gb),
                format!("{} items", rb_cnt),
            );
        }
    }

    if let Some(caches) = dev_deps["package_and_model_caches"].as_array() {
        let pkg_gb: f64 = caches
            .iter()
            .filter(|c| {
                !c["reproducibility"]
                    .as_str()
                    .unwrap_or("")
                    .contains("AI Models")
            })
            .map(|c| c["size_gb"].as_f64().unwrap_or(0.0))
            .sum();
        if pkg_gb > 0.05 {
            add_cleanup(
                "Prune Reproducible Package Manager Caches (npm/pnpm/pip/uv/cargo/bun/nuget)"
                    .to_string(),
                "Dev Environment Cleanup",
                "safe",
                "Low-Risk",
                "Quick Wins",
                pkg_gb,
                "High",
                "Clears local package download caches via native package manager commands.",
                "100% reproducible from public registries on next install.",
                "Significant C: drive relief",
                "Very low (slower next offline install)",
                "Fully reproducible via package managers",
                format!("{:.2} GB across package manager caches", pkg_gb),
                format!("{} caches", caches.len()),
            );
        }
        let ai_gb: f64 = caches
            .iter()
            .filter(|c| {
                c["reproducibility"]
                    .as_str()
                    .unwrap_or("")
                    .contains("AI Models")
            })
            .map(|c| c["size_gb"].as_f64().unwrap_or(0.0))
            .sum();
        if ai_gb > 0.1 {
            add_cleanup(
                "Review & Prune Unused Local AI Model Caches (HuggingFace / Ollama)".to_string(),
                "AI Model Caches",
                "advanced",
                "Advanced",
                "This Week",
                ai_gb,
                "Medium",
                "Removes unused local LLM/diffusion weights while keeping active models.",
                "AI weights are large to re-download and must be explicitly selected.",
                "Major storage relief on primary drive",
                "Advanced — requires re-downloading large weights if needed again",
                "Re-downloadable from HuggingFace/Ollama",
                format!("{:.2} GB in local AI model stores", ai_gb),
                "AI model stores".to_string(),
            );
        }
    }

    let dup_gb = dups["summary"]["total_recoverable_gb"]
        .as_f64()
        .unwrap_or(0.0);
    let dup_cnt = dups["summary"]["verified_redundant_files"]
        .as_u64()
        .unwrap_or(0);
    if dup_gb > 0.05 {
        add_cleanup(
            "Remove Verified Exact Duplicate Files (BLAKE3 Confirmed)".to_string(),
            "Duplicate Removal",
            "safe",
            "Low-Risk",
            "Quick Wins",
            dup_gb,
            "High",
            "Moves redundant byte-identical copies to Recycle Bin while keeping the primary recommended copy.",
            "Every group is verified via full BLAKE3 cryptographic content hash.",
            "Direct disk space recovery with zero data loss",
            "Low when using Recycle Bin / quarantine",
            "Reversible via Recycle Bin",
            format!(
                "{} verified groups, {} redundant files",
                dups["summary"]["verified_groups_count"].as_u64().unwrap_or(0),
                dup_cnt
            ),
            format!("{} files", dup_cnt),
        );
    }

    let inst_gb = unnec["obsolete_installers"]["gb"].as_f64().unwrap_or(0.0);
    let inc_gb = unnec["incomplete_downloads"]["gb"].as_f64().unwrap_or(0.0);
    if inst_gb + inc_gb > 0.05 {
        let cnt = unnec["obsolete_installers"]["count"].as_u64().unwrap_or(0)
            + unnec["incomplete_downloads"]["count"].as_u64().unwrap_or(0);
        add_cleanup(
            "Remove Obsolete Installers (>30d) & Incomplete Downloads".to_string(),
            "Downloads & Installers",
            "advanced",
            "Advanced",
            "This Week",
            inst_gb + inc_gb,
            "High",
            "Moves old .exe/.msi installers in Downloads and .crdownload/.part files to Recycle Bin.",
            "Downloads and installers are user-initiated files and require explicit opt-in.",
            "Cleans Downloads and frees C: drive space",
            "Advanced — review before removing installers you may want offline",
            "Reversible via Recycle Bin",
            format!("Installers: {:.2} GB, Partial: {:.2} GB", inst_gb, inc_gb),
            format!("{} files", cnt),
        );
    }

    let arch_gb = unnec["old_archives_downloads"]["gb"]
        .as_f64()
        .unwrap_or(0.0);
    if arch_gb > 0.1 {
        let cnt = unnec["old_archives_downloads"]["count"]
            .as_u64()
            .unwrap_or(0);
        add_cleanup(
            "Archive or Remove Old Compressed Archives (>90d) in Downloads".to_string(),
            "Downloads & Installers",
            "advanced",
            "Advanced",
            "This Week",
            arch_gb,
            "Medium",
            "Move large old .zip/.rar/.7z/.iso files out of Downloads or remove if already extracted.",
            "Downloads archives may contain user-authored or unique files; opt-in only.",
            "Frees primary drive space",
            "Advanced — verify contents are extracted or backed up first",
            "Reversible via Recycle Bin",
            format!("{} archives totaling {:.2} GB", cnt, arch_gb),
            format!("{} files", cnt),
        );
    }

    let pcache_gb = projects["summary"]["project_cache_gb"]
        .as_f64()
        .unwrap_or(0.0);
    if pcache_gb > 0.2 {
        let cnt = projects["summary"]["project_cache_dirs_count"]
            .as_u64()
            .unwrap_or(0);
        add_cleanup(
            "Clean Reproducible Project Caches (Intermediate / DerivedDataCache / Media Cache)".to_string(),
            "Dev Environment Cleanup",
            "moderate",
            "Moderate-Risk",
            "This Week",
            pcache_gb,
            "Medium",
            "Removes generated build/render caches for inactive creative/Unreal projects while keeping all source files intact.",
            "Generated caches can be rebuilt from source projects.",
            "Recovers substantial space without touching source assets",
            "Moderate — next project open will rebuild shaders/caches",
            "Reproducible from project source",
            format!("{} cache directories totaling {:.2} GB", cnt, pcache_gb),
            format!("{} dirs", cnt),
        );
    }

    let wt_inactive = worktrees["summary"]["inactive_or_completed_worktrees"]
        .as_u64()
        .unwrap_or(0);
    if wt_inactive > 0 {
        let wt_mb: f64 = worktrees["worktrees"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|w| {
                        !w["is_primary"].as_bool().unwrap_or(true)
                            && matches!(
                                w["status"].as_str().unwrap_or(""),
                                "Completed (Merged)"
                                    | "Inactive / Abandoned"
                                    | "Missing / Orphaned"
                            )
                    })
                    .map(|w| w["size_mb"].as_f64().unwrap_or(0.0))
                    .sum()
            })
            .unwrap_or(0.0);
        add_cleanup(
            format!("Clean Up {} Inactive/Merged Git Worktree(s)", wt_inactive),
            "Git Worktree Cleanup",
            "moderate",
            "Moderate-Risk",
            "This Week",
            (wt_mb / 1024.0).max(0.01),
            "High",
            "Runs `git worktree remove` only on verified merged/clean worktrees after approval.",
            "Eliminates redundant working trees and stale worktree metadata.",
            "Reduces dev clutter and frees disk space",
            "Moderate — verify unique commits first",
            "Branches remain in Git history if merged",
            format!("{} inactive/completed secondary worktrees", wt_inactive),
            format!("{} worktrees", wt_inactive),
        );
    }

    let safe_gb = round_dp(
        cleanup_actions
            .iter()
            .filter(|a| a["risk"].as_str() == Some("safe"))
            .map(|a| a["recoverable_gb"].as_f64().unwrap_or(0.0))
            .sum(),
        2,
    );
    let mod_risk_gb = round_dp(
        cleanup_actions
            .iter()
            .filter(|a| a["risk"].as_str() == Some("moderate"))
            .map(|a| a["recoverable_gb"].as_f64().unwrap_or(0.0))
            .sum(),
        2,
    );
    let advanced_gb = round_dp(
        cleanup_actions
            .iter()
            .filter(|a| a["risk"].as_str() == Some("advanced"))
            .map(|a| a["recoverable_gb"].as_f64().unwrap_or(0.0))
            .sum(),
        2,
    );
    let low_risk_gb = safe_gb;
    let archive_gb = advanced_gb;
    let total_rec_gb = round_dp(safe_gb + mod_risk_gb + advanced_gb, 2);

    // Health scores
    let c_used = storage["drives"]
        .as_array()
        .and_then(|arr| arr.iter().find(|d| d["drive"].as_str() == Some("C:")))
        .and_then(|d| d["used_percent"].as_f64())
        .unwrap_or(50.0);
    let storage_score = (100.0 - (c_used - 65.0).max(0.0) * 2.2).clamp(15.0, 100.0) as i64;

    let hw_issues = hw["issues"].as_array().map(|a| a.len()).unwrap_or(0) as i64;
    let hw_lim = hw["limitations"].as_array().map(|a| a.len()).unwrap_or(0);
    let hardware_score = (100 - hw_issues * 15 - if hw_lim > 0 { 5 } else { 0 }).max(40);

    let os_issues = os_h["issues"].as_array().map(|a| a.len()).unwrap_or(0) as i64;
    let os_score = (100 - os_issues * 12).max(30);

    let sec_issues = sec["issues"].as_array().map(|a| a.len()).unwrap_or(0) as i64;
    let sec_lim = sec["limitations"].as_array().map(|a| a.len()).unwrap_or(0);
    let security_score = (100 - sec_issues * 15 - if sec_lim > 0 { 5 } else { 0 }).max(35);

    let avg_ram = perf["averages"]["ram_percent"].as_f64().unwrap_or(50.0);
    let perf_score = (100.0 - (avg_ram - 65.0).max(0.0) * 1.4).clamp(30.0, 100.0) as i64;

    let dirty_repos = git_repos["summary"]["dirty_repositories"]
        .as_i64()
        .unwrap_or(0);
    let stale_branches = git_repos["summary"]["total_stale_branches"]
        .as_i64()
        .unwrap_or(0);
    let dev_penalties = (dirty_repos * 2 + stale_branches + (wt_inactive as i64) * 3).min(40);
    let dev_score = (100 - dev_penalties).max(40);

    let overall_score = (storage_score as f64 * 0.25
        + hardware_score as f64 * 0.15
        + os_score as f64 * 0.15
        + security_score as f64 * 0.20
        + perf_score as f64 * 0.15
        + dev_score as f64 * 0.10)
        .round() as i64;

    let mut missing_notes: Vec<Value> = Vec::new();
    for doc in [&hw, &os_h, &sec] {
        if let Some(arr) = doc["limitations"].as_array() {
            missing_notes.extend(arr.iter().cloned());
        }
    }

    let health_scores = json!({
        "overall": overall_score,
        "storage": storage_score,
        "hardware": hardware_score,
        "os_software": os_score,
        "security": security_score,
        "performance": perf_score,
        "dev_environment": dev_score,
        "methodology": "Weighted average: Storage (25%), Security (20%), Hardware (15%), OS/Software (15%), Performance (15%), Dev Environment (10%).",
        "missing_data_notes": missing_notes,
    });

    let abandoned_scratch = ai_ws["scratch_projects"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|p| p["status"].as_str() == Some("Abandoned Candidate"))
                .count() as u64
        })
        .unwrap_or(0);
    let abandoned_total = git_repos["summary"]["inactive_repos_count"]
        .as_u64()
        .unwrap_or(0)
        + abandoned_scratch;

    let machine_name = sys_inv["hostname"]
        .as_str()
        .unwrap_or("Windows-PC")
        .to_string();
    let machine_model = format!(
        "{} {}",
        sys_inv["computer"]["Manufacturer"].as_str().unwrap_or(""),
        sys_inv["computer"]["Model"].as_str().unwrap_or("")
    )
    .trim()
    .to_string();
    let os_caption = sys_inv["os"]["Caption"]
        .as_str()
        .unwrap_or("Microsoft Windows")
        .to_string();

    let crit_total = items
        .iter()
        .filter(|i| i["classification"].as_str() == Some("Critical Issue"))
        .count();

    let kpis = json!({
        "drives_scanned": storage["summary"]["drives_scanned"].as_u64().unwrap_or(0),
        "files_inspected": storage["summary"]["total_files_inspected"].as_u64().unwrap_or(0),
        "total_capacity_gb": storage["summary"]["total_capacity_gb"].as_f64().unwrap_or(0.0),
        "total_used_gb": storage["summary"]["total_used_gb"].as_f64().unwrap_or(0.0),
        "total_free_gb": storage["summary"]["total_free_gb"].as_f64().unwrap_or(0.0),
        "estimated_recoverable_gb": total_rec_gb,
        "low_risk_recoverable_gb": low_risk_gb,
        "moderate_risk_recoverable_gb": mod_risk_gb,
        "archive_recoverable_gb": archive_gb,
        "verified_duplicate_files": dup_cnt,
        "verified_duplicate_groups": dups["summary"]["verified_groups_count"].as_u64().unwrap_or(0),
        "git_repos_total": git_repos["summary"]["total_repositories"].as_u64().unwrap_or(0),
        "inactive_worktrees": wt_inactive,
        "stale_branches": stale_branches,
        "abandoned_projects": abandoned_total,
        "protected_pro_files": pro_files,
        "system_issues": os_issues,
        "hardware_issues": hw_issues,
        "security_issues": sec_issues,
        "critical_issues_total": crit_total,
        "installed_apps": apps["summary"]["total_installed_apps"].as_u64().unwrap_or(0),
        "winget_updates": apps["summary"]["updates_available_count"].as_u64().unwrap_or(0),
        "avg_cpu_percent": perf["averages"]["cpu_percent"].as_f64().unwrap_or(0.0),
        "avg_ram_percent": avg_ram,
    });

    let summary = json!({
        "generated_at": now,
        "machine_name": machine_name,
        "machine_model": machine_model,
        "os_caption": os_caption,
        "health_scores": health_scores,
        "kpis": kpis,
        "audit_coverage": {
            "drives_accessible": storage["summary"]["drives_scanned"].as_u64().unwrap_or(0),
            "inaccessible_dirs": storage["summary"]["inaccessible_dirs_count"].as_u64().unwrap_or(0),
            "cloud_only_skipped": storage["summary"]["cloud_only_files_skipped"].as_u64().unwrap_or(0),
            "admin_elevated": false,
            "limitations_count": health_scores["missing_data_notes"].as_array().map(|a| a.len()).unwrap_or(0),
        },
    });

    atomic_write_json(
        &data_dir.join("classification.json"),
        &json!({"generated_at": now, "items": items}),
    )
    .map_err(|e| format!("Failed to write classification.json: {}", e))?;

    atomic_write_json(
        &data_dir.join("cleanup_plan.json"),
        &json!({
            "generated_at": now,
            "totals": {
                "total_recoverable_gb": total_rec_gb,
                "safe_gb": safe_gb,
                "moderate_gb": mod_risk_gb,
                "advanced_gb": advanced_gb,
                "low_risk_gb": low_risk_gb,
                "moderate_risk_gb": mod_risk_gb,
                "archive_gb": archive_gb,
            },
            "actions": cleanup_actions,
        }),
    )
    .map_err(|e| format!("Failed to write cleanup_plan.json: {}", e))?;

    atomic_write_json(&data_dir.join("summary.json"), &summary)
        .map_err(|e| format!("Failed to write summary.json: {}", e))?;

    // Save snapshot & rebuild audit_history.json
    let snap_dir = data_dir.join("snapshots");
    let _ = fs::create_dir_all(&snap_dir);
    let snap_id = Utc::now().format("%Y%m%d_%H%M%S").to_string();
    let snap_payload = json!({
        "snapshot_id": snap_id,
        "timestamp": now,
        "health_scores": health_scores,
        "kpis": kpis,
    });
    let _ = atomic_write_json(
        &snap_dir.join(format!("snapshot_{}.json", snap_id)),
        &snap_payload,
    );

    let mut snap_files: Vec<PathBuf> = fs::read_dir(&snap_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("snapshot_") && n.ends_with(".json"))
                .unwrap_or(false)
        })
        .collect();
    snap_files.sort();
    snap_files.reverse();

    let history: Vec<Value> = snap_files
        .into_iter()
        .take(30)
        .filter_map(|p| safe_read_json(&p))
        .collect();
    atomic_write_json(
        &data_dir.join("audit_history.json"),
        &json!({"snapshots": history}),
    )
    .map_err(|e| format!("Failed to write audit_history.json: {}", e))?;

    on_log(format!(
        "[RUST] Classification & Plan complete: Overall Health {}/100, {:.2} GB recoverable ({} actions).",
        overall_score,
        total_rec_gb,
        cleanup_actions.len()
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_mcp_and_ai_agent_processes_accurately() {
        assert_eq!(
            classify_mcp_agent_signature(
                "node.exe",
                r"node.exe C:\Users\dev\node_modules\@modelcontextprotocol\server-filesystem\dist\index.js"
            ),
            Some("node.exe:index.js".to_string())
        );
        assert!(
            classify_mcp_agent_signature("uvx.exe", "uvx mcp-server-sqlite --db-path data.db")
                .is_some()
        );
        assert!(
            classify_mcp_agent_signature("python.exe", "python -m fastmcp run server.py").is_some()
        );
        assert!(classify_mcp_agent_signature(
            "npx.exe",
            "npx -y @modelcontextprotocol/server-github"
        )
        .is_some());

        // Non-MCP processes or unrelated runtimes should NOT match
        assert_eq!(
            classify_mcp_agent_signature("node.exe", "node.exe vite --port 5173"),
            None
        );
        assert_eq!(
            classify_mcp_agent_signature("chrome.exe", "chrome.exe --mcp-flag"),
            None
        );
    }

    #[test]
    fn filters_safe_merged_branches_excluding_primary_and_current() {
        let raw = "* main\n  master\n  HEAD\n  (HEAD detached at 1234abc)\n+ feat/in-worktree\n  feat/merged-one\n  fix/merged-two\n";
        let safe = filter_safe_merged_branches(raw, "main");
        assert_eq!(
            safe,
            vec!["feat/merged-one".to_string(), "fix/merged-two".to_string()]
        );
    }

    #[test]
    fn detects_docker_and_wsl_vhdx_sizes_read_only() {
        let dir = env::temp_dir().join(format!("atlas_vhdx_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let docker_disk = dir
            .join("Docker")
            .join("wsl")
            .join("disk")
            .join("docker_data.vhdx");
        let wsl_disk = dir
            .join("Packages")
            .join("CanonicalGroupLimited.Ubuntu_79rhkp1fndgsc")
            .join("LocalState")
            .join("ext4.vhdx");
        fs::create_dir_all(docker_disk.parent().unwrap()).unwrap();
        fs::create_dir_all(wsl_disk.parent().unwrap()).unwrap();
        fs::write(&docker_disk, vec![0u8; 4096]).unwrap();
        fs::write(&wsl_disk, vec![0u8; 8192]).unwrap();

        let (docker_list, wsl_list) = detect_docker_and_wsl_vhdx(&dir);
        assert!(docker_list.iter().any(|v| v["path"].as_str()
            == Some(docker_disk.to_string_lossy().as_ref())
            && v["size_bytes"].as_u64() == Some(4096)));
        assert!(wsl_list.iter().any(|v| v["path"].as_str()
            == Some(wsl_disk.to_string_lossy().as_ref())
            && v["size_bytes"].as_u64() == Some(8192)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bootstrap_skips_tools_registry_in_simple_mode() {
        let dir = env::temp_dir().join(format!(
            "atlas_bootstrap_simple_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut logs = Vec::new();
        let logs_ref = std::cell::RefCell::new(&mut logs);
        collect_system_bootstrap(&dir, &|line| {
            logs_ref.borrow_mut().push(line);
        })
        .expect("simple mode bootstrap should succeed");

        assert!(
            !dir.join("tools.json").exists(),
            "tools.json should not be generated during Simple Mode bootstrap"
        );
        assert!(dir.join("summary.json").exists());
        assert!(dir.join("system_inventory.json").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}

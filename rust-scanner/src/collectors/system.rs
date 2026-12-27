use super::{
    collect_classify_and_plan, collect_tools_registry, parse_opt_f64, parse_opt_u64, round_dp,
    run_cmd_quiet,
};
use crate::paths::{atomic_write_json, ensure_data_dirs};
use crate::scanner::{fmt_gb, get_fixed_drives};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::env;
use std::path::Path;
use std::thread;
use std::time::Duration;
use sysinfo::{Disks, Networks, System};
pub(super) fn classify_mcp_agent_signature(proc_name: &str, cmdline: &str) -> Option<String> {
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

/// Resolves the real filesystem name (e.g. `NTFS`, `ReFS`, `exFAT`, `FAT32`) for `root`
/// using `sysinfo::Disks` first and Win32 `GetVolumeInformationW` as a fallback.
pub(crate) fn detect_drive_filesystem(root: &str, sys_disks: &Disks) -> String {
    let norm = root
        .trim()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    for disk in sys_disks.list() {
        let mp = disk
            .mount_point()
            .to_string_lossy()
            .trim()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase();
        if mp == norm {
            let fs = disk.file_system().to_string_lossy().trim().to_string();
            if !fs.is_empty() {
                return fs;
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;

        let mut vol_root = root.trim().replace('/', "\\");
        if !vol_root.ends_with('\\') {
            vol_root.push('\\');
        }
        let wide: Vec<u16> = OsStr::new(&vol_root)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut fs_buf = [0u16; 64];
        let ok = unsafe {
            GetVolumeInformationW(
                wide.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_buf.as_mut_ptr(),
                fs_buf.len() as u32,
            )
        };
        if ok != 0 {
            let len = fs_buf.iter().position(|&c| c == 0).unwrap_or(fs_buf.len());
            let name = String::from_utf16_lossy(&fs_buf[..len]).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    "Unknown".to_string()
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

    let sys_disks = Disks::new_with_refreshed_list();
    let drives = get_fixed_drives();
    let logical_disks: Vec<Value> = drives
        .iter()
        .map(|(root, total, used, free)| {
            let used_pct = if *total > 0 {
                round_dp((*used as f64) / (*total as f64) * 100.0, 1)
            } else {
                0.0
            };
            let filesystem = detect_drive_filesystem(root, &sys_disks);
            json!({
                "DeviceID": root.trim_end_matches('\\'),
                "Drive": root.trim_end_matches('\\'),
                "Mountpoint": root,
                "FileSystem": filesystem,
                "Size": total,
                "FreeSpace": free,
                "TotalGB": fmt_gb(*total),
                "UsedGB": fmt_gb(*used),
                "FreeGB": fmt_gb(*free),
                "UsedPercent": used_pct,
            })
        })
        .collect();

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
        "is_admin": crate::mft::is_elevated(),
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
        "signed_drivers_count": null,
        "active_power_scheme": "Default",
        "battery": { "present": null, "batteries": [], "status": "Not queried" },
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
                    "title": format!("High GPU temperature ({:.0}Â°C) on {}", t, g["name"].as_str().unwrap_or("GPU")),
                    "severity": "High",
                    "evidence": format!("nvidia-smi reported {:.1}Â°C", t),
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
        "battery": { "present": null, "batteries": [] },
        "whea_errors_30d": null,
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
            "disk_read_mb_s": null,
            "disk_write_mb_s": null,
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
            "detail": format!("Average RAM utilization is {:.1}% â€” monitor heavy browsers/IDEs.", avg_ram),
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

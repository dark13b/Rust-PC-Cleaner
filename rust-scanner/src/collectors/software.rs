use super::{round_dp, run_cmd_quiet};
use crate::paths::{atomic_write_json, ensure_data_dirs};
use crate::platform::registry::{RegKey, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use crate::scanner::fmt_mb;
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
/// Resolves the Windows Minidump directory from `%SystemRoot%` / `%WINDIR%`
/// instead of hardcoding `C:\Windows\Minidump`.
pub(crate) fn resolve_minidump_dir(system_root: Option<&str>, windir: Option<&str>) -> PathBuf {
    let base = system_root
        .or(windir)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(r"C:\Windows");
    PathBuf::from(base).join("Minidump")
}

/// Evaluates Windows Defender Real-Time Protection status from both the standard
/// registry key and Group Policy (`Policies\Microsoft\Windows Defender`) override key.
/// Returns `Some(false)` if either explicitly disables RTP (`!= 0`), `Some(true)` only
/// if at least one key was readable and neither disables it, and `None` when unreadable.
pub(crate) fn evaluate_defender_realtime_status(
    standard_key_readable: bool,
    standard_disabled: Option<u32>,
    policy_key_readable: bool,
    policy_disabled: Option<u32>,
) -> Option<bool> {
    if standard_disabled.is_some_and(|v| v != 0) || policy_disabled.is_some_and(|v| v != 0) {
        return Some(false);
    }
    if standard_key_readable || policy_key_readable {
        return Some(true);
    }
    None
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
            // A33: Preserve distinct registry (hive, subkey) installations rather than collapsing
            // different installations that share a display name and version.
            let dedup_key = (hive_label.to_string(), sub_name.to_lowercase());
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
                "install_id": format!("{}:{}", hive_label, sub_name),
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
            "updates_available_count": Value::Null,
            "updates_checked": false,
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
    let md_dir = resolve_minidump_dir(
        env::var("SystemRoot").ok().as_deref(),
        env::var("WINDIR").ok().as_deref(),
    );
    if let Ok(rd) = fs::read_dir(&md_dir) {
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
            "title": format!("{} BSOD Minidump file(s) present in {}", minidumps.len(), md_dir.display()),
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
        "coverage_status": "partial",
        "summary": {
            "system_errors_30d": Value::Null,
            "application_errors_30d": Value::Null,
            "unexpected_shutdowns_30d": Value::Null,
            "disk_events_30d": Value::Null,
            "bsod_minidumps_count": minidumps.len(),
            "non_ms_scheduled_tasks_count": Value::Null,
            "stopped_auto_services_count": Value::Null,
            "confirmed_issues_count": os_issues.len(),
            "event_log_collected": false,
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

    // Check Windows Defender Real-Time Protection via both standard & Group Policy registry keys.
    // Never fabricate `Some(true)` when neither key is readable (fail honest -> `None`).
    let (std_readable, std_disabled) = match RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows Defender\Real-Time Protection")
    {
        Ok(def_key) => (
            true,
            def_key.get_value::<u32>("DisableRealtimeMonitoring").ok(),
        ),
        Err(_) => (false, None),
    };
    let (pol_readable, pol_disabled) = match RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection")
    {
        Ok(pol_key) => (
            true,
            pol_key.get_value::<u32>("DisableRealtimeMonitoring").ok(),
        ),
        Err(_) => (false, None),
    };
    let realtime_enabled =
        evaluate_defender_realtime_status(std_readable, std_disabled, pol_readable, pol_disabled);
    if realtime_enabled == Some(false) {
        sec_issues.push(json!({
            "title": "Windows Defender Real-Time Protection is OFF",
            "severity": "Critical",
            "evidence": "Registry DisableRealtimeMonitoring != 0 (standard or Group Policy)",
            "recommendation": "Re-enable Real-Time Protection unless a verified third-party AV is active.",
        }));
    } else if realtime_enabled.is_none() {
        sec_limitations.push(
            "Windows Defender Real-Time Protection registry keys unreadable; status unknown"
                .to_string(),
        );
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
        match RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(sub) {
            Ok(k) => match k.get_value::<u32>("EnableFirewall") {
                Ok(en) => {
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
                Err(_) => {
                    // A31: Do not fabricate Enabled=true when the registry value is unreadable/absent.
                    fw_profiles.push(json!({
                        "Name": pname,
                        "Enabled": Value::Null,
                        "DefaultInboundAction": Value::Null,
                        "DefaultOutboundAction": Value::Null,
                    }));
                    sec_limitations.push(format!(
                        "Windows Firewall '{}' profile EnableFirewall value unreadable; state unknown",
                        pname
                    ));
                }
            },
            Err(_) => {
                fw_profiles.push(json!({
                    "Name": pname,
                    "Enabled": Value::Null,
                    "DefaultInboundAction": Value::Null,
                    "DefaultOutboundAction": Value::Null,
                }));
                sec_limitations.push(format!(
                    "Windows Firewall '{}' profile registry key unreadable; state unknown",
                    pname
                ));
            }
        }
    }

    // Best-effort listening ports via System32 `netstat.exe -ano -p tcp`
    let mut listening_ports: Vec<Value> = Vec::new();
    let mut seen_ports: HashSet<(String, u16)> = HashSet::new();
    let netstat_exe = crate::platform::resolve_system32_exe("netstat.exe");
    if let Some(ns) = run_cmd_quiet(&netstat_exe, &["-ano", "-p", "tcp"]) {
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
                "High â€” Plaintext credential file; consider credential manager"
            } else {
                "Protected â€” Verify file permissions and never commit/share"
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

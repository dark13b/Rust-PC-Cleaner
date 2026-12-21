//! Phase 5 Storage Audits & Guided Workflows:
//! - Read-only `vssadmin list shadowstorage` parser + safe MaxSize guidance.
//! - WSL2 `.vhdx` sparse/shrink preview & opt-in `wsl --manage <distro> --set-sparse true`.
//!
//! Never deletes shadow copies or `.vhdx` files.

use crate::cleaners::dev_env::{build_vhdx_shrink_guidance, scan_wsl_docker_vhdx_with_roots};
use crate::cleaners::CleanerScanReport;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct VssShadowStorageEntry {
    pub for_volume: String,
    pub on_volume: String,
    pub used_raw: String,
    pub allocated_raw: String,
    pub max_raw: String,
    pub used_bytes: Option<u64>,
    pub allocated_bytes: Option<u64>,
    pub max_bytes: Option<u64>,
    pub max_percent: Option<f64>,
    pub guidance: String,
    pub preview_command: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VssAuditReport {
    pub read_only: bool,
    pub requires_admin: bool,
    pub entries: Vec<VssShadowStorageEntry>,
    pub raw_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WslVhdxWorkflowItem {
    pub label: String,
    pub distro: String,
    pub runtime: String,
    pub path: String,
    pub size_mb: String,
    pub commands: Vec<String>,
    pub set_sparse_supported: bool,
    pub warning: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WslVhdxWorkflowReport {
    pub read_only: bool,
    pub items: Vec<WslVhdxWorkflowItem>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WslSparseExecOutcome {
    pub ok: bool,
    pub distro: String,
    pub dry_run: bool,
    pub command: String,
    pub output: String,
}

/// Parses human-readable byte sizes such as `12.5 GB`, `400 MB`, `2.1 TB`, or `512 KB`.
pub fn parse_size_bytes(raw: &str) -> Option<u64> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.starts_with("unbounded") {
        return None;
    }
    let num_part: String = lower
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
        .collect();
    let num = num_part.replace(',', ".").parse::<f64>().ok()?;
    let unit = lower[num_part.len()..].trim();
    let mult = if unit.starts_with("tb") {
        1_099_511_627_776.0
    } else if unit.starts_with("gb") {
        1_073_741_824.0
    } else if unit.starts_with("mb") {
        1_048_576.0
    } else if unit.starts_with("kb") {
        1024.0
    } else if unit.starts_with("byte") || unit == "b" {
        1.0
    } else {
        return None;
    };
    Some((num * mult).round().max(0.0) as u64)
}

fn extract_percent(raw: &str) -> Option<f64> {
    let open = raw.find('(')?;
    let close = raw[open..].find(')')?;
    let inside = raw[open + 1..open + close].trim().trim_end_matches('%');
    inside.replace(',', ".").parse::<f64>().ok()
}

fn extract_drive_letter(for_volume: &str) -> String {
    if let Some(idx) = for_volume.find('(') {
        let rest = &for_volume[idx + 1..];
        if let Some(end) = rest.find(')') {
            let inside = rest[..end].trim();
            if inside.len() >= 2 && inside.as_bytes()[1] == b':' {
                return inside[..2].to_string();
            }
        }
    }
    "C:".to_string()
}

fn build_vss_guidance(
    for_volume: &str,
    on_volume: &str,
    max_raw: &str,
    max_pct: Option<f64>,
) -> (String, String) {
    let for_drv = extract_drive_letter(for_volume);
    let on_drv = extract_drive_letter(on_volume);
    let preview = format!("vssadmin resize shadowstorage /for={for_drv} /on={on_drv} /maxsize=10%");
    let lower = max_raw.to_ascii_lowercase();
    let guidance = if lower.contains("unbounded") {
        "MaxSize is UNBOUNDED; consider capping it to 5%–10% to keep restore points without starving free space.".to_string()
    } else if max_pct.is_some_and(|p| p > 15.0) {
        format!(
            "MaxSize is {:.0}% (above 15%). Lowering to 10% frees reserve headroom while preserving recent restore points.",
            max_pct.unwrap_or(0.0)
        )
    } else {
        "Shadow storage cap looks healthy (<= 15%). No change needed.".to_string()
    };
    (guidance, preview)
}

/// Parses `vssadmin list shadowstorage` output into structured entries (pure, testable).
pub fn parse_vss_shadow_storage(output: &str) -> Vec<VssShadowStorageEntry> {
    let mut entries = Vec::new();
    let mut for_vol: Option<String> = None;
    let mut on_vol: Option<String> = None;
    let mut used = String::new();
    let mut allocated = String::new();
    let mut max_raw = String::new();

    let flush = |entries: &mut Vec<VssShadowStorageEntry>,
                 for_vol: &mut Option<String>,
                 on_vol: &mut Option<String>,
                 used: &mut String,
                 allocated: &mut String,
                 max_raw: &mut String| {
        if let (Some(fv), Some(ov)) = (for_vol.take(), on_vol.take()) {
            let max_percent = extract_percent(max_raw);
            let (guidance, preview_command) = build_vss_guidance(&fv, &ov, max_raw, max_percent);
            entries.push(VssShadowStorageEntry {
                for_volume: fv,
                on_volume: ov,
                used_raw: used.clone(),
                allocated_raw: allocated.clone(),
                max_raw: max_raw.clone(),
                used_bytes: parse_size_bytes(used),
                allocated_bytes: parse_size_bytes(allocated),
                max_bytes: parse_size_bytes(max_raw),
                max_percent,
                guidance,
                preview_command,
            });
            used.clear();
            allocated.clear();
            max_raw.clear();
        }
    };

    for line in output.lines() {
        let trimmed = line.trim();
        if let Some((_, val)) = trimmed.split_once(':') {
            let key = trimmed[..trimmed.len() - val.len() - 1]
                .trim()
                .to_ascii_lowercase();
            let v = val.trim().to_string();
            if key.starts_with("for volume") {
                flush(
                    &mut entries,
                    &mut for_vol,
                    &mut on_vol,
                    &mut used,
                    &mut allocated,
                    &mut max_raw,
                );
                for_vol = Some(v);
            } else if key.starts_with("shadow copy storage volume") {
                on_vol = Some(v);
            } else if key.starts_with("used shadow copy storage space") {
                used = v;
            } else if key.starts_with("allocated shadow copy storage space") {
                allocated = v;
            } else if key.starts_with("maximum shadow copy storage space") {
                max_raw = v;
            }
        }
    }
    flush(
        &mut entries,
        &mut for_vol,
        &mut on_vol,
        &mut used,
        &mut allocated,
        &mut max_raw,
    );
    entries
}

/// Runs read-only `vssadmin list shadowstorage` via System32 absolute path.
pub fn audit_vss_shadow_storage() -> VssAuditReport {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let exe = crate::platform::resolve_system32_exe("vssadmin.exe");
        let mut cmd = Command::new(exe);
        cmd.args(["list", "shadowstorage"])
            .creation_flags(CREATE_NO_WINDOW);
        match crate::project_guard::run_command_with_timeout(
            &mut cmd,
            std::time::Duration::from_secs(10),
        ) {
            Some(out) => {
                let stdout = crate::cleaners::decode_child_output(&out.stdout);
                let entries = parse_vss_shadow_storage(&stdout);
                let raw_error = if !out.status.success() && entries.is_empty() {
                    let err = crate::cleaners::decode_child_output(&out.stderr);
                    let msg = if err.trim().is_empty() {
                        stdout.trim().to_string()
                    } else {
                        err.trim().to_string()
                    };
                    Some(msg)
                } else {
                    None
                };
                VssAuditReport {
                    read_only: true,
                    requires_admin: raw_error.as_deref().is_some_and(|m| {
                        m.to_ascii_lowercase().contains("permission")
                            || m.to_ascii_lowercase().contains("privilege")
                            || m.to_ascii_lowercase().contains("admin")
                    }),
                    entries,
                    raw_error,
                }
            }
            None => VssAuditReport {
                read_only: true,
                requires_admin: true,
                entries: Vec::new(),
                raw_error: Some("vssadmin.exe timed out or could not be executed".to_string()),
            },
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        VssAuditReport {
            read_only: true,
            requires_admin: false,
            entries: Vec::new(),
            raw_error: Some("VSS shadow storage is only available on Windows".to_string()),
        }
    }
}

/// Validates a WSL2 distribution name against command/argument injection.
pub fn validate_wsl_distro_name(distro: &str) -> Result<String, String> {
    let trimmed = distro.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.starts_with('-') {
        return Err("Invalid WSL distribution name".to_string());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!(
            "WSL distro name '{trimmed}' contains unsafe characters"
        ));
    }
    Ok(trimmed.to_string())
}

/// Builds a guided WSL2 / Docker Desktop `.vhdx` sparse/shrink workflow from scanned `.vhdx` items.
pub fn build_wsl_vhdx_workflow(roots: Option<&[PathBuf]>) -> WslVhdxWorkflowReport {
    let default_roots;
    let search_roots = match roots {
        Some(r) => r,
        None => {
            default_roots = crate::cleaners::dev_env::default_vhdx_search_roots();
            &default_roots
        }
    };
    let report: CleanerScanReport = scan_wsl_docker_vhdx_with_roots(search_roots);
    let mut items = Vec::new();
    for info in report.info_items {
        let is_docker = info.subcategory.to_ascii_lowercase().contains("docker")
            || info.label.to_ascii_lowercase().contains("docker");
        let runtime = if is_docker { "docker_desktop" } else { "wsl2" };
        let distro = info
            .label
            .strip_prefix("WSL2: ")
            .unwrap_or(&info.label)
            .to_string();
        let guidance =
            build_vhdx_shrink_guidance(std::path::Path::new(&info.path), runtime, &info.label);
        let commands = if is_docker {
            vec![
                "wsl --shutdown".to_string(),
                format!("Optimize-VHD -Path \"{}\" -Mode Full", info.path),
            ]
        } else {
            let safe_d =
                validate_wsl_distro_name(&distro).unwrap_or_else(|_| "<Distro>".to_string());
            vec![
                "wsl --shutdown".to_string(),
                format!("wsl --manage {safe_d} --set-sparse true"),
                format!("Optimize-VHD -Path \"{}\" -Mode Full", info.path),
            ]
        };
        items.push(WslVhdxWorkflowItem {
            label: info.label,
            distro,
            runtime: runtime.to_string(),
            path: info.path,
            size_mb: format!("{:.1}", info.size_mb),
            commands,
            set_sparse_supported: !is_docker,
            warning: guidance,
        });
    }
    WslVhdxWorkflowReport {
        read_only: true,
        items,
        notes: report.notes,
    }
}

/// Opt-in execution of `wsl --manage <distro> --set-sparse true`.
/// Dry-run unless `confirmed == true`. Never deletes any `.vhdx`.
pub fn execute_wsl_set_sparse(
    distro: &str,
    confirmed: bool,
) -> Result<WslSparseExecOutcome, String> {
    let clean = validate_wsl_distro_name(distro)?;
    let cmd_preview = format!("wsl --manage {clean} --set-sparse true");
    if !confirmed {
        return Ok(WslSparseExecOutcome {
            ok: true,
            distro: clean,
            dry_run: true,
            command: cmd_preview,
            output: "Dry-run preview only. Pass confirmed: true to enable sparse VHDX mode."
                .to_string(),
        });
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let exe = crate::platform::resolve_system32_exe("wsl.exe");
        let mut cmd = Command::new(exe);
        cmd.args(["--manage", &clean, "--set-sparse", "true"])
            .creation_flags(CREATE_NO_WINDOW);
        let out = crate::project_guard::run_command_with_timeout(
            &mut cmd,
            std::time::Duration::from_secs(30),
        )
        .ok_or_else(|| "wsl.exe timed out or was not found".to_string())?;
        let text = if out.status.success() {
            crate::cleaners::decode_child_output(&out.stdout)
        } else {
            crate::cleaners::decode_child_output(&out.stderr)
        };
        Ok(WslSparseExecOutcome {
            ok: out.status.success(),
            distro: clean,
            dry_run: false,
            command: cmd_preview,
            output: text.trim().to_string(),
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("WSL2 sparse mode is only available on Windows".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vssadmin_shadowstorage_output_and_gives_guidance() {
        let sample = "\
vssadmin 1.1 - Volume Shadow Copy Service administrative command-line tool
(C) Copyright 2001-2013 Microsoft Corp.

Shadow Copy Storage association
   For volume: (C:)\\\\?\\Volume{abc-123}\\
   Shadow Copy Storage volume: (C:)\\\\?\\Volume{abc-123}\\
   Used Shadow Copy Storage space: 12.5 GB (5%)
   Allocated Shadow Copy Storage space: 15.0 GB (6%)
   Maximum Shadow Copy Storage space: UNBOUNDED (100%)

Shadow Copy Storage association
   For volume: (D:)\\\\?\\Volume{def-456}\\
   Shadow Copy Storage volume: (D:)\\\\?\\Volume{def-456}\\
   Used Shadow Copy Storage space: 512 MB (1%)
   Allocated Shadow Copy Storage space: 1.0 GB (2%)
   Maximum Shadow Copy Storage space: 10.0 GB (10%)
";
        let entries = parse_vss_shadow_storage(sample);
        assert_eq!(entries.len(), 2);
        assert!(entries[0].guidance.contains("UNBOUNDED"));
        assert!(entries[0].preview_command.contains("/for=C:"));
        assert_eq!(entries[1].max_percent, Some(10.0));
        assert!(entries[1].guidance.contains("healthy"));
        assert_eq!(parse_size_bytes("512 MB"), Some(512 * 1_048_576));
        assert_eq!(parse_size_bytes("UNBOUNDED (100%)"), None);
    }

    #[test]
    fn validates_wsl_distro_names_and_dry_runs_set_sparse() {
        assert!(validate_wsl_distro_name("Ubuntu-22.04").is_ok());
        assert!(validate_wsl_distro_name("Ubuntu; rm -rf /").is_err());
        assert!(validate_wsl_distro_name("--shutdown").is_err());
        assert!(validate_wsl_distro_name("").is_err());

        let preview = execute_wsl_set_sparse("Ubuntu-22.04", false).unwrap();
        assert!(preview.dry_run);
        assert_eq!(
            preview.command,
            "wsl --manage Ubuntu-22.04 --set-sparse true"
        );
    }
}

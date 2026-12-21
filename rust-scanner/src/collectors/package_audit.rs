//! Unified Package Manager Audit & WinGet Bundle Export (read-only).
//!
//! Audits WinGet, Scoop, Chocolatey, Pip, Npm (global), and Cargo installed packages
//! using timeout-bounded read-only CLI calls, and builds:
//! - Unified `apps-bundle.json`
//! - WinGet import schema JSON (`winget import -i ...`).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackageEntry {
    pub manager: String,
    pub id: String,
    pub name: String,
    pub version: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackageAuditReport {
    pub generated_at: String,
    pub managers_found: Vec<String>,
    pub total_packages: usize,
    pub packages: Vec<PackageEntry>,
}

fn run_pkg_cmd(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = crate::project_guard::run_command_with_timeout(&mut cmd, Duration::from_secs(12))?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        None
    }
}

/// Parses `winget list --disable-interactivity` table output (pure, testable).
pub fn parse_winget_list(output: &str) -> Vec<PackageEntry> {
    let mut items = Vec::new();
    let mut past_sep = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !past_sep {
            if trimmed.starts_with("---") && trimmed.len() >= 10 {
                past_sep = true;
            }
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 2 {
            continue;
        }
        // WinGet IDs typically contain a dot or backslash (e.g. Git.Git, Microsoft.VisualStudioCode).
        if let Some(id_idx) = cols
            .iter()
            .position(|c| (c.contains('.') || c.contains('\\')) && !c.starts_with('v'))
        {
            let name = if id_idx > 0 {
                cols[..id_idx].join(" ")
            } else {
                cols[id_idx].to_string()
            };
            let id = cols[id_idx].to_string();
            let version = cols.get(id_idx + 1).map(|v| v.to_string());
            items.push(PackageEntry {
                manager: "winget".to_string(),
                id,
                name,
                version,
            });
        }
    }
    items
}

/// Parses `scoop list` output (pure, testable).
pub fn parse_scoop_list(output: &str) -> Vec<PackageEntry> {
    let mut items = Vec::new();
    let mut past_sep = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !past_sep {
            if trimmed.starts_with("---") {
                past_sep = true;
            }
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if !cols.is_empty() {
            items.push(PackageEntry {
                manager: "scoop".to_string(),
                id: cols[0].to_string(),
                name: cols[0].to_string(),
                version: cols.get(1).map(|s| s.to_string()),
            });
        }
    }
    items
}

/// Parses `choco list --local-only` / `choco list` output (pure, testable).
pub fn parse_choco_list(output: &str) -> Vec<PackageEntry> {
    let mut items = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("Chocolatey")
            || trimmed.contains("packages installed")
        {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() == 2 && cols[1].chars().next().is_some_and(|c| c.is_ascii_digit()) {
            items.push(PackageEntry {
                manager: "choco".to_string(),
                id: cols[0].to_string(),
                name: cols[0].to_string(),
                version: Some(cols[1].to_string()),
            });
        }
    }
    items
}

/// Parses `pip list --format=json` output (pure, testable).
pub fn parse_pip_json(output: &str) -> Vec<PackageEntry> {
    let Ok(arr) = serde_json::from_str::<Vec<Value>>(output) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            let name = v.get("name")?.as_str()?.to_string();
            let version = v.get("version").and_then(Value::as_str).map(str::to_string);
            Some(PackageEntry {
                manager: "pip".to_string(),
                id: name.clone(),
                name,
                version,
            })
        })
        .collect()
}

/// Parses `npm list -g --depth=0 --json` output (pure, testable).
pub fn parse_npm_json(output: &str) -> Vec<PackageEntry> {
    let Ok(val) = serde_json::from_str::<Value>(output) else {
        return Vec::new();
    };
    let Some(deps) = val.get("dependencies").and_then(Value::as_object) else {
        return Vec::new();
    };
    deps.iter()
        .map(|(name, info)| PackageEntry {
            manager: "npm".to_string(),
            id: name.clone(),
            name: name.clone(),
            version: info
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
        .collect()
}

/// Parses `cargo install --list` output (pure, testable).
pub fn parse_cargo_install_list(output: &str) -> Vec<PackageEntry> {
    let mut items = Vec::new();
    for line in output.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            continue;
        }
        let trimmed = line.trim();
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() >= 2 && cols[1].starts_with('v') {
            let ver = cols[1]
                .trim_start_matches('v')
                .trim_end_matches(':')
                .to_string();
            items.push(PackageEntry {
                manager: "cargo".to_string(),
                id: cols[0].to_string(),
                name: cols[0].to_string(),
                version: Some(ver),
            });
        }
    }
    items
}

/// Audits all installed packages across available package managers (read-only).
pub fn audit_installed_packages() -> PackageAuditReport {
    let mut managers_found = Vec::new();
    let mut packages = Vec::new();

    if let Some(out) = run_pkg_cmd(
        "winget",
        &[
            "list",
            "--disable-interactivity",
            "--accept-source-agreements",
        ],
    ) {
        managers_found.push("winget".to_string());
        packages.extend(parse_winget_list(&out));
    }
    if let Some(out) = run_pkg_cmd("scoop", &["list"]) {
        managers_found.push("scoop".to_string());
        packages.extend(parse_scoop_list(&out));
    }
    if let Some(out) = run_pkg_cmd("choco", &["list"]) {
        managers_found.push("choco".to_string());
        packages.extend(parse_choco_list(&out));
    }
    if let Some(out) = run_pkg_cmd("pip", &["list", "--format=json"]) {
        managers_found.push("pip".to_string());
        packages.extend(parse_pip_json(&out));
    }
    if let Some(out) = run_pkg_cmd("npm", &["list", "-g", "--depth=0", "--json"]) {
        managers_found.push("npm".to_string());
        packages.extend(parse_npm_json(&out));
    }
    if let Some(out) = run_pkg_cmd("cargo", &["install", "--list"]) {
        managers_found.push("cargo".to_string());
        packages.extend(parse_cargo_install_list(&out));
    }

    PackageAuditReport {
        generated_at: crate::journal::now_rfc3339(),
        managers_found,
        total_packages: packages.len(),
        packages,
    }
}

/// Exports a WinGet-compatible `import` JSON document from audited WinGet packages.
pub fn build_winget_export_json(report: &PackageAuditReport) -> Value {
    let pkgs: Vec<Value> = report
        .packages
        .iter()
        .filter(|p| p.manager == "winget")
        .map(|p| json!({ "PackageIdentifier": p.id }))
        .collect();
    json!({
        "$schema": "https://aka.ms/winget-packages.schema.2.0.json",
        "CreationDate": report.generated_at,
        "Sources": [{
            "Packages": pkgs,
            "SourceDetails": {
                "Argument": "https://cdn.winget.microsoft.com/cache",
                "Identifier": "Microsoft.Winget.Source_8wekyb3d8bbwe",
                "Name": "winget",
                "Type": "Microsoft.PreIndexed.Package"
            }
        }]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers_handle_all_six_package_managers() {
        let winget = "Name       Id              Version\n----------------------------------\nGit        Git.Git         2.47.0\n";
        assert_eq!(parse_winget_list(winget)[0].id, "Git.Git");

        let scoop = "Installed apps:\nName Version\n---- -------\nripgrep 14.1.0\n";
        assert_eq!(parse_scoop_list(scoop)[0].name, "ripgrep");

        let choco = "Chocolatey v2.3.0\n7zip 24.9.0\n1 packages installed.\n";
        assert_eq!(parse_choco_list(choco)[0].id, "7zip");

        let pip = r#"[{"name":"ruff","version":"0.8.0"}]"#;
        assert_eq!(parse_pip_json(pip)[0].name, "ruff");

        let npm = r#"{"dependencies":{"typescript":{"version":"5.7.2"}}}"#;
        assert_eq!(parse_npm_json(npm)[0].version.as_deref(), Some("5.7.2"));

        let cargo = "bat v0.24.0:\n    bat.exe\n";
        let c = parse_cargo_install_list(cargo);
        assert_eq!(c[0].id, "bat");
        assert_eq!(c[0].version.as_deref(), Some("0.24.0"));
    }

    #[test]
    fn winget_export_emits_valid_schema_bundle() {
        let rep = PackageAuditReport {
            generated_at: "2026-01-01T00:00:00Z".to_string(),
            managers_found: vec!["winget".to_string(), "cargo".to_string()],
            total_packages: 2,
            packages: vec![
                PackageEntry {
                    manager: "winget".to_string(),
                    id: "Git.Git".to_string(),
                    name: "Git".to_string(),
                    version: Some("2.47.0".to_string()),
                },
                PackageEntry {
                    manager: "cargo".to_string(),
                    id: "bat".to_string(),
                    name: "bat".to_string(),
                    version: Some("0.24.0".to_string()),
                },
            ],
        };
        let bundle = build_winget_export_json(&rep);
        assert_eq!(
            bundle["Sources"][0]["Packages"][0]["PackageIdentifier"],
            "Git.Git"
        );
        assert_eq!(
            bundle["Sources"][0]["Packages"].as_array().unwrap().len(),
            1
        );
    }
}

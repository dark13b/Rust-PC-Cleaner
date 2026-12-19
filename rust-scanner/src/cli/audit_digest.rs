//! Phase 4 CLI commands: `atlas digest` (`#158`) and `atlas audit` (`#159`).
//! Strictly read-only except when `--output <path>` is explicitly supplied.

#[allow(clippy::duplicate_mod)]
#[path = "../collectors/autoruns_audit.rs"]
mod autoruns_audit;
#[allow(clippy::duplicate_mod)]
#[path = "../collectors/battery_health.rs"]
mod battery_health;
#[allow(clippy::duplicate_mod)]
#[path = "../collectors/smart_nvme.rs"]
mod smart_nvme;

use crate::paths::{atomic_replace_file, safe_read_json};
use crate::platform::tray::{send_growth_toast, xml_escape, GrowthAlertReport};
use crate::snapshots::{compute_snapshot_diff, DiffBaseline};
use chrono::Utc;
use serde::Serialize;
use serde_json::{json, Value};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
pub struct DriveDigestRow {
    pub drive: String,
    pub total_gb: f64,
    pub free_gb: f64,
    pub free_pct: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct DigestReport {
    pub generated_at: String,
    pub baseline: String,
    pub delta_bytes: i64,
    pub delta_gb: f64,
    pub top_growers: Vec<Value>,
    pub drives: Vec<DriveDigestRow>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AuditFinding {
    pub rule_id: String,
    pub category: String,
    pub level: String, // "error" | "warning" | "note"
    pub message: String,
    pub location: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AuditReport {
    pub generated_at: String,
    pub redacted: bool,
    pub total_findings: usize,
    pub findings: Vec<AuditFinding>,
}

fn read_drive_summaries(data_dir: &Path) -> Vec<DriveDigestRow> {
    let Some(storage) = safe_read_json(&data_dir.join("storage.json")) else {
        return Vec::new();
    };
    storage
        .get("drives")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|d| {
                    let drive = d
                        .get("root")
                        .or_else(|| d.get("drive"))
                        .or_else(|| d.get("mount"))
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_string();
                    let total_gb = d.get("total_gb").and_then(Value::as_f64).unwrap_or(0.0);
                    let free_gb = d.get("free_gb").and_then(Value::as_f64).unwrap_or(0.0);
                    let free_pct = if total_gb > 0.0 {
                        ((free_gb / total_gb) * 1000.0).round() / 10.0
                    } else {
                        0.0
                    };
                    DriveDigestRow {
                        drive,
                        total_gb,
                        free_gb,
                        free_pct,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn build_digest_report(data_dir: &Path) -> DigestReport {
    let diff = compute_snapshot_diff(data_dir, DiffBaseline::LastWeek);
    let top_growers: Vec<Value> = diff
        .entries
        .iter()
        .take(15)
        .filter_map(|g| serde_json::to_value(g).ok())
        .collect();
    DigestReport {
        generated_at: Utc::now().to_rfc3339(),
        baseline: "last_week".to_string(),
        delta_bytes: diff.total_delta_bytes,
        delta_gb: diff.total_delta_gb,
        top_growers,
        drives: read_drive_summaries(data_dir),
        note: diff.note,
    }
}

pub fn format_digest(report: &DigestReport, format: &str) -> String {
    match format {
        "json" => serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string()),
        "html" => {
            let mut rows = String::new();
            for d in &report.drives {
                rows.push_str(&format!(
                    "<tr><td>{}</td><td>{:.1} GB</td><td>{:.1} GB</td><td>{:.1}%</td></tr>",
                    xml_escape(&d.drive),
                    d.total_gb,
                    d.free_gb,
                    d.free_pct
                ));
            }
            let mut growers = String::new();
            for g in &report.top_growers {
                let path = g.get("path").and_then(Value::as_str).unwrap_or("");
                let delta_gb = g.get("delta_gb").and_then(Value::as_f64).unwrap_or(0.0);
                growers.push_str(&format!(
                    "<li><code>{}</code>: {:+.2} GB</li>",
                    xml_escape(path),
                    delta_gb
                ));
            }
            format!(
                "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>ATLAS Weekly Digest</title></head>\
<body><h1>ATLAS Weekly Storage Digest</h1><p>Generated: {}</p><p>7-day delta: {:+.2} GB ({} bytes)</p>\
<h2>Drives</h2><table><thead><tr><th>Drive</th><th>Total</th><th>Free</th><th>Free %</th></tr></thead><tbody>{}</tbody></table>\
<h2>Top Growers</h2><ul>{}</ul></body></html>",
                xml_escape(&report.generated_at),
                report.delta_gb,
                report.delta_bytes,
                rows,
                growers
            )
        }
        _ => {
            let mut out = format!(
                "# ATLAS Weekly Storage Digest\n\n- Generated: {}\n- Baseline: {}\n- 7-day delta: {:+.2} GB ({} bytes)\n",
                report.generated_at, report.baseline, report.delta_gb, report.delta_bytes
            );
            if let Some(ref note) = report.note {
                out.push_str(&format!("- Note: {note}\n"));
            }
            out.push_str("\n## Drives\n");
            if report.drives.is_empty() {
                out.push_str("- No drive summary found in storage.json.\n");
            } else {
                for d in &report.drives {
                    out.push_str(&format!(
                        "- {} — {:.1} GB free / {:.1} GB total ({:.1}%)\n",
                        d.drive, d.free_gb, d.total_gb, d.free_pct
                    ));
                }
            }
            out.push_str("\n## Top Growers\n");
            if report.top_growers.is_empty() {
                out.push_str("- No growth entries available.\n");
            } else {
                for g in &report.top_growers {
                    let path = g.get("path").and_then(Value::as_str).unwrap_or("");
                    let delta_gb = g.get("delta_gb").and_then(Value::as_f64).unwrap_or(0.0);
                    out.push_str(&format!("- `{path}`: {delta_gb:+.2} GB\n"));
                }
            }
            out
        }
    }
}

pub fn maybe_send_digest_toast(report: &DigestReport) -> Result<(), String> {
    let top_folder = report
        .top_growers
        .first()
        .and_then(|v| v.get("path"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let top_folder_delta_gb = report
        .top_growers
        .first()
        .and_then(|v| v.get("delta_gb"))
        .and_then(Value::as_f64);
    let alert = GrowthAlertReport {
        triggered: report.delta_bytes > 0,
        read_only: true,
        baseline: report.baseline.clone(),
        total_delta_gb: report.delta_gb,
        threshold_gb: 0.0,
        top_folder,
        top_folder_delta_gb,
        title: "ATLAS Weekly Storage Digest".to_string(),
        message: format!(
            "7-day delta: {:+.2} GB across {} drive(s)",
            report.delta_gb,
            report.drives.len()
        ),
        dashboard_url: "http://127.0.0.1:8742".to_string(),
    };
    send_growth_toast(&alert)
}

/// Validates and atomically writes `content` to `output_path` via temp file + `atomic_replace_file`.
/// Rejects UNC/device paths, control chars, wildcards, non-report extensions, directories, and reparse points.
pub fn atomic_write_text(output_path: &Path, content: &str) -> Result<(), String> {
    let raw = output_path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Output path cannot be empty".to_string());
    }
    if trimmed
        .chars()
        .any(|c| c.is_ascii_control() || matches!(c, '"' | '*' | '?'))
    {
        return Err("Output path contains invalid characters".to_string());
    }
    let unified = trimmed.replace('/', "\\");
    if unified.starts_with(r"\\") {
        return Err("UNC and Win32 device output paths are not permitted".to_string());
    }
    let ext_ok = output_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "md" | "json" | "html" | "sarif" | "txt"
            )
        });
    if !ext_ok {
        return Err(
            "Output file must use a report extension (.md, .json, .html, .sarif, or .txt)"
                .to_string(),
        );
    }
    if let Ok(meta) = fs::symlink_metadata(output_path) {
        if meta.is_dir() {
            return Err("Output path is a directory".to_string());
        }
        if (meta.file_attributes() & 0x0400) != 0 {
            return Err("Output path must not be a symlink or reparse point".to_string());
        }
    }
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!("Cannot create output directory '{}': {e}", parent.display())
            })?;
        }
    }
    let tmp = output_path.with_extension(format!("atlas-tmp-{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("Cannot create temp output '{}': {e}", tmp.display()))?;
    f.write_all(content.as_bytes())
        .map_err(|e| format!("Failed writing temp output '{}': {e}", tmp.display()))?;
    f.sync_all()
        .map_err(|e| format!("Failed syncing temp output '{}': {e}", tmp.display()))?;
    drop(f);
    atomic_replace_file(&tmp, output_path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed replacing output '{}': {e}", output_path.display())
    })
}

pub fn build_audit_report(data_dir: &Path, redact: bool) -> AuditReport {
    let mut findings = Vec::new();

    // 1. Storage hygiene from storage.json
    for d in read_drive_summaries(data_dir) {
        if d.total_gb > 0.0 && (d.free_pct < 10.0 || d.free_gb < 15.0) {
            findings.push(AuditFinding {
                rule_id: "ATLAS-STORAGE-LOW-FREE".to_string(),
                category: "storage".to_string(),
                level: if d.free_pct < 5.0 { "error" } else { "warning" }.to_string(),
                message: format!(
                    "Drive {} has low free space: {:.1} GB ({:.1}%)",
                    d.drive, d.free_gb, d.free_pct
                ),
                location: Some(d.drive),
            });
        }
    }
    if let Some(storage) = safe_read_json(&data_dir.join("storage.json")) {
        let inacc = storage
            .pointer("/summary/inaccessible_dirs_count")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if inacc > 0 {
            findings.push(AuditFinding {
                rule_id: "ATLAS-STORAGE-INACCESSIBLE".to_string(),
                category: "storage".to_string(),
                level: "note".to_string(),
                message: format!("{inacc} directories were inaccessible during the last scan"),
                location: Some(data_dir.join("storage.json").to_string_lossy().to_string()),
            });
        }
    }

    // 2. Autoruns / startup hygiene (read-only)
    let autoruns = autoruns_audit::collect_autoruns_audit();
    for entry in autoruns.entries {
        if !entry.exists {
            findings.push(AuditFinding {
                rule_id: "ATLAS-STARTUP-ORPHAN".to_string(),
                category: "startup".to_string(),
                level: "warning".to_string(),
                message: format!("Startup/autorun '{}' references missing binary", entry.name),
                location: Some(entry.binary_path),
            });
        } else if !entry.is_microsoft && !entry.authenticode_trusted {
            findings.push(AuditFinding {
                rule_id: "ATLAS-SECURITY-UNSIGNED-AUTORUN".to_string(),
                category: "security".to_string(),
                level: "note".to_string(),
                message: format!(
                    "Non-Microsoft autorun '{}' lacks trusted Authenticode signature",
                    entry.name
                ),
                location: Some(entry.binary_path),
            });
        }
    }

    // 3. SMART NVMe/SATA health
    let smart = smart_nvme::collect_smart_health();
    for drive in smart.drives {
        if drive.backup_soon_alert || drive.media_errors.unwrap_or(0) > 0 {
            findings.push(AuditFinding {
                rule_id: "ATLAS-SMART-HEALTH".to_string(),
                category: "smart".to_string(),
                level: "error".to_string(),
                message: format!(
                    "Drive '{}' reports SMART warning (media_errors={:?}, wear_used_pct={:?})",
                    drive.model, drive.media_errors, drive.wear_used_pct
                ),
                location: Some(drive.device),
            });
        }
    }

    // 4. Battery wear
    let battery = battery_health::collect_battery_health();
    if battery.has_battery {
        if let Some(wear) = battery.wear_pct {
            if wear >= 35.0 {
                findings.push(AuditFinding {
                    rule_id: "ATLAS-BATTERY-WEAR".to_string(),
                    category: "battery".to_string(),
                    level: "warning".to_string(),
                    message: format!("Battery wear level is {wear:.1}%"),
                    location: None,
                });
            }
        }
    }

    // 5. Security summary from software.json if present
    if let Some(sw) = safe_read_json(&data_dir.join("software.json")) {
        if let Some(issues) = sw.pointer("/security/warnings").and_then(Value::as_array) {
            for w in issues.iter().take(20) {
                if let Some(msg) = w.as_str() {
                    findings.push(AuditFinding {
                        rule_id: "ATLAS-SECURITY-NOTE".to_string(),
                        category: "security".to_string(),
                        level: "note".to_string(),
                        message: msg.to_string(),
                        location: None,
                    });
                }
            }
        }
    }

    let mut report = AuditReport {
        generated_at: Utc::now().to_rfc3339(),
        redacted: redact,
        total_findings: findings.len(),
        findings,
    };
    if redact {
        let userprofile = env::var("USERPROFILE").ok();
        let username = env::var("USERNAME").ok();
        let computername = env::var("COMPUTERNAME").ok();
        for f in &mut report.findings {
            f.message = redact_pii_with(
                &f.message,
                userprofile.as_deref(),
                username.as_deref(),
                computername.as_deref(),
            );
            f.location = f.location.take().map(|loc| {
                redact_pii_with(
                    &loc,
                    userprofile.as_deref(),
                    username.as_deref(),
                    computername.as_deref(),
                )
            });
        }
    }
    report
}

pub fn format_audit(report: &AuditReport, format: &str) -> String {
    // Redaction is applied strictly to finding fields in `build_audit_report` BEFORE
    // serialization so JSON keys, SARIF schema fields, and HTML tags are never corrupted.
    match format {
        "sarif" => {
            let results: Vec<Value> = report
                .findings
                .iter()
                .map(|f| {
                    let mut r = json!({
                        "ruleId": f.rule_id,
                        "level": f.level,
                        "message": { "text": f.message },
                    });
                    if let Some(ref loc) = f.location {
                        r["locations"] = json!([{
                            "physicalLocation": {
                                "artifactLocation": { "uri": loc }
                            }
                        }]);
                    }
                    r
                })
                .collect();
            let sarif = json!({
                "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
                "version": "2.1.0",
                "runs": [{
                    "tool": {
                        "driver": {
                            "name": "ATLAS",
                            "version": env!("CARGO_PKG_VERSION"),
                        }
                    },
                    "results": results,
                }]
            });
            serde_json::to_string_pretty(&sarif).unwrap_or_else(|_| "{}".to_string())
        }
        "html" => {
            let mut rows = String::new();
            for f in &report.findings {
                rows.push_str(&format!(
                    "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td><code>{}</code></td></tr>",
                    xml_escape(&f.rule_id),
                    xml_escape(&f.category),
                    xml_escape(&f.level),
                    xml_escape(&f.message),
                    xml_escape(f.location.as_deref().unwrap_or("")),
                ));
            }
            format!(
                "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>ATLAS Hygiene Audit</title></head>\
<body><h1>ATLAS Hygiene Audit</h1><p>Generated: {} | Findings: {} | Redacted: {}</p>\
<table><thead><tr><th>Rule</th><th>Category</th><th>Level</th><th>Message</th><th>Location</th></tr></thead><tbody>{}</tbody></table></body></html>",
                xml_escape(&report.generated_at),
                report.total_findings,
                report.redacted,
                rows
            )
        }
        _ => serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string()),
    }
}

fn replace_ascii_ci(input: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return input.to_string();
    }
    let hay_low = input.to_ascii_lowercase();
    let ned_low = needle.to_ascii_lowercase();
    if hay_low.len() != input.len() {
        // Fallback for non-ASCII case changes: do exact replace
        return input.replace(needle, replacement);
    }
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = hay_low[pos..].find(&ned_low) {
        let hit = pos + rel;
        out.push_str(&input[pos..hit]);
        out.push_str(replacement);
        pos = hit + ned_low.len();
    }
    out.push_str(&input[pos..]);
    out
}

fn scrub_users_segments(input: &str) -> String {
    // Replaces `<drive>:\Users\<name>` or `<drive>:/Users/<name>` with `<drive>:\Users\<USER>`
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 9 <= bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && matches!(bytes[i + 2], b'\\' | b'/')
            && input.get(i + 3..i + 9).is_some_and(|s| {
                s.eq_ignore_ascii_case("users\\") || s.eq_ignore_ascii_case("users/")
            })
        {
            let sep = input.as_bytes()[i + 2] as char;
            let name_start = i + 9;
            let mut end = name_start;
            while end < bytes.len()
                && !matches!(
                    bytes[end],
                    b'\\'
                        | b'/'
                        | b'"'
                        | b'\''
                        | b' '
                        | b'\t'
                        | b'\r'
                        | b'\n'
                        | b','
                        | b';'
                        | b')'
                        | b']'
                        | b'}'
                        | b'<'
                )
            {
                end += 1;
            }
            if end > name_start {
                out.push(bytes[i] as char);
                out.push(':');
                out.push(sep);
                out.push_str("Users");
                out.push(sep);
                out.push_str("<USER>");
                i = end;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn scrub_sids(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        if input
            .get(i..i + 9)
            .is_some_and(|s| s.eq_ignore_ascii_case("S-1-5-21-"))
        {
            let mut end = i + 9;
            let bytes = input.as_bytes();
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'-') {
                end += 1;
            }
            if end > i + 9 {
                out.push_str("<SID>");
                i = end;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn replace_ascii_ci_bounded(input: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return input.to_string();
    }
    let hay_low = input.to_ascii_lowercase();
    let ned_low = needle.to_ascii_lowercase();
    if hay_low.len() != input.len() {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = hay_low[pos..].find(&ned_low) {
        let hit = pos + rel;
        let end = hit + ned_low.len();
        let left_ok = hit == 0 || !bytes[hit - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            out.push_str(&input[pos..hit]);
            out.push_str(replacement);
            pos = end;
        } else {
            out.push_str(&input[pos..hit + 1]);
            pos = hit + 1;
        }
    }
    out.push_str(&input[pos..]);
    out
}

/// Scrubs `%USERPROFILE%` (both `\` and `/`), `?:/Users/<name>`, `USERNAME`, `COMPUTERNAME`,
/// and Windows domain/local SIDs (`S-1-5-21-*`).
pub fn redact_pii_with(
    input: &str,
    userprofile: Option<&str>,
    username: Option<&str>,
    computername: Option<&str>,
) -> String {
    let mut s = input.to_string();
    if let Some(up) = userprofile.filter(|v| !v.trim().is_empty()) {
        let up_fwd = up.replace('\\', "/");
        let up_bwd = up.replace('/', "\\");
        let up_esc = up_bwd.replace('\\', "\\\\");
        s = replace_ascii_ci(&s, &up_esc, "<USERPROFILE>");
        s = replace_ascii_ci(&s, &up_bwd, "<USERPROFILE>");
        s = replace_ascii_ci(&s, &up_fwd, "<USERPROFILE>");
    }
    s = scrub_users_segments(&s);
    s = scrub_sids(&s);
    if let Some(u) = username.filter(|v| v.len() >= 2) {
        s = replace_ascii_ci_bounded(&s, u, "<USER>");
    }
    if let Some(c) = computername.filter(|v| v.len() >= 2) {
        s = replace_ascii_ci_bounded(&s, c, "<HOST>");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_formats_md_json_html() {
        let dir = env::temp_dir().join(format!("atlas_digest_t_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("storage.json"),
            r#"{"drives":[{"root":"C:\\","total_gb":500.0,"free_gb":200.0}]}"#,
        )
        .unwrap();

        let rep = build_digest_report(&dir);
        let md = format_digest(&rep, "md");
        assert!(md.contains("ATLAS Weekly Storage Digest"));
        let js: Value = serde_json::from_str(&format_digest(&rep, "json")).unwrap();
        assert_eq!(js["baseline"], json!("last_week"));
        let html = format_digest(&rep, "html");
        assert!(html.contains("<!doctype html>"));

        let out_file = dir.join("out").join("digest.md");
        atomic_write_text(&out_file, &md).unwrap();
        assert_eq!(fs::read_to_string(&out_file).unwrap(), md);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_sarif_html_json_and_redact_pii_scrubs_identifiers() {
        let sample = r#"C:\Users\AliceSmith\docs and C:/Users/AliceSmith/pics on WORKSTATION-99 SID S-1-5-21-123456-789012-345678-1001 user=AliceSmith"#;
        let scrubbed = redact_pii_with(
            sample,
            Some(r"C:\Users\AliceSmith"),
            Some("AliceSmith"),
            Some("WORKSTATION-99"),
        );
        assert!(
            !scrubbed.contains("AliceSmith"),
            "leaked username: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("WORKSTATION-99"),
            "leaked host: {scrubbed}"
        );
        assert!(!scrubbed.contains("S-1-5-21-"), "leaked SID: {scrubbed}");
        assert!(scrubbed.contains("<USERPROFILE>"));
        assert!(scrubbed.contains("<HOST>"));
        assert!(scrubbed.contains("<SID>"));

        let rep = AuditReport {
            generated_at: "2026-12-19T00:00:00Z".to_string(),
            redacted: true,
            total_findings: 1,
            findings: vec![AuditFinding {
                rule_id: "ATLAS-TEST".to_string(),
                category: "storage".to_string(),
                level: "warning".to_string(),
                message: "Low space".to_string(),
                location: Some("C:\\".to_string()),
            }],
        };
        let sarif: Value = serde_json::from_str(&format_audit(&rep, "sarif")).unwrap();
        assert_eq!(sarif["version"], json!("2.1.0"));
        let html = format_audit(&rep, "html");
        assert!(html.contains("ATLAS Hygiene Audit"));
        let js: Value = serde_json::from_str(&format_audit(&rep, "json")).unwrap();
        assert_eq!(js["total_findings"], json!(1));
    }

    #[test]
    fn redaction_respects_boundaries_and_never_corrupts_json_keys() {
        let msg = redact_pii_with(
            "version=2.1.0 driver=ntfs user=er host=tr entries=3",
            None,
            Some("er"),
            Some("tr"),
        );
        assert!(msg.contains("version=2.1.0"), "corrupted version: {msg}");
        assert!(msg.contains("driver=ntfs"), "corrupted driver: {msg}");
        assert!(msg.contains("entries=3"), "corrupted entries: {msg}");
        assert!(msg.contains("user=<USER>"), "missed user: {msg}");
        assert!(msg.contains("host=<HOST>"), "missed host: {msg}");

        let rep = AuditReport {
            generated_at: "2026-12-19T00:00:00Z".to_string(),
            redacted: true,
            total_findings: 1,
            findings: vec![AuditFinding {
                rule_id: "ATLAS-TEST".to_string(),
                category: "storage".to_string(),
                level: "warning".to_string(),
                message: msg,
                location: Some(r"C:\Users\<USER>\test.txt".to_string()),
            }],
        };
        let sarif_str = format_audit(&rep, "sarif");
        let sarif: Value = serde_json::from_str(&sarif_str).expect("SARIF must remain valid JSON");
        assert_eq!(sarif["version"], json!("2.1.0"));
        assert_eq!(sarif["runs"][0]["tool"]["driver"]["name"], json!("ATLAS"));
    }

    #[test]
    fn atomic_write_text_rejects_unc_device_and_non_report_paths() {
        assert!(atomic_write_text(Path::new(r"\\attacker\share\report.html"), "x").is_err());
        assert!(atomic_write_text(Path::new(r"\\.\pipe\foo.json"), "x").is_err());
        assert!(atomic_write_text(Path::new(r"C:\temp\payload.exe"), "x").is_err());
        assert!(atomic_write_text(Path::new(""), "x").is_err());
    }
}

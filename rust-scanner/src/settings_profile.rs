//! Export/Import of portable `atlas-profile.toml` (secret-free settings, exclusions, presets).
//!
//! Zero external TOML crate required: implements a strict, flat-section TOML codec
//! that refuses secret/danger keys (`api_key`, `ai_key`, `ai_endpoint`, `danger_mode_*`).

use crate::settings::{load_settings, save_settings, AtlasSettings, MAX_EXCLUSIONS};
use std::path::Path;

pub const PROFILE_SCHEMA_VERSION: u32 = 1;

const FORBIDDEN_PROFILE_KEYS: &[&str] = &[
    "api_key",
    "ai_api_key",
    "ai_key",
    "ai_endpoint",
    "ai_config",
    "danger_mode_enabled",
    "danger_mode_expires_at_unix",
];

fn escape_toml_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn unescape_toml_str(raw: &str) -> Result<String, String> {
    let inner = raw
        .trim()
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or_else(|| format!("Expected quoted TOML string, got '{raw}'"))?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => return Err(format!("Unsupported TOML escape '\\{other}'")),
                None => return Err("Trailing backslash in TOML string".to_string()),
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

/// Serializes safe, secret-free `AtlasSettings` to `atlas-profile.toml`.
pub fn format_profile_toml(settings: &AtlasSettings) -> String {
    let s = settings.clone().sanitize();
    let mut out = String::new();
    out.push_str(
        "# ATLAS Portable Profile (secret-free; Danger Mode & AI keys are never exported)\n",
    );
    out.push_str(&format!("schema_version = {PROFILE_SCHEMA_VERSION}\n\n"));
    out.push_str("[settings]\n");
    out.push_str(&format!(
        "min_project_age_days = {}\n",
        s.min_project_age_days
    ));
    out.push_str(&format!("font_scale = {}\n", s.font_scale));
    out.push_str(&format!("reduced_motion = {}\n", s.reduced_motion));
    out.push_str(&format!(
        "tray_alerts_enabled = {}\n",
        s.tray_alerts_enabled
    ));
    out.push_str(&format!(
        "tray_alert_threshold_gb = {}\n",
        s.tray_alert_threshold_gb
    ));
    out.push_str(&format!(
        "tray_alert_interval_hours = {}\n",
        s.tray_alert_interval_hours
    ));
    out.push_str(&format!("advanced_mode = {}\n", s.advanced_mode));
    out.push_str(&format!("high_contrast = {}\n", s.high_contrast));
    if let Some(ref cp) = s.chart_palette {
        out.push_str(&format!("chart_palette = \"{}\"\n", escape_toml_str(cp)));
    }
    if let Some(ref lang) = s.language {
        out.push_str(&format!("language = \"{}\"\n", escape_toml_str(lang)));
    }
    if let Some(ref tm) = s.theme_mode {
        out.push_str(&format!("theme_mode = \"{}\"\n", escape_toml_str(tm)));
    }

    out.push_str("\n[exclusions]\nitems = [\n");
    for ex in &s.exclusions {
        out.push_str(&format!("  \"{}\",\n", escape_toml_str(ex)));
    }
    out.push_str("]\n");

    if !s.saved_cleanup_profiles.is_empty() {
        out.push_str("\n[presets]\njson = \"");
        if let Ok(raw) = serde_json::to_string(&s.saved_cleanup_profiles) {
            out.push_str(&escape_toml_str(&raw));
        }
        out.push_str("\"\n");
    }
    out
}

/// Parses `atlas-profile.toml` into a sanitized `AtlasSettings` while preserving
/// existing `danger_mode_enabled` = false and rejecting forbidden keys.
pub fn parse_profile_toml(toml_str: &str, base: &AtlasSettings) -> Result<AtlasSettings, String> {
    if toml_str.len() > 256 * 1024 {
        return Err("Profile TOML exceeds maximum size (256 KiB)".to_string());
    }
    let mut settings = base.clone();
    // Imported profiles may never enable Danger Mode.
    settings.danger_mode_enabled = false;
    settings.danger_mode_expires_at_unix = None;

    let mut section = String::new();
    let mut in_exclusions_array = false;
    let mut parsed_exclusions: Vec<String> = Vec::new();
    let mut saw_exclusions = false;

    for (line_no, raw_line) in toml_str.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if in_exclusions_array {
            if line == "]" || line == "]," {
                in_exclusions_array = false;
                continue;
            }
            let item_raw = line.trim_end_matches(',').trim();
            parsed_exclusions.push(
                unescape_toml_str(item_raw).map_err(|e| format!("Line {}: {e}", line_no + 1))?,
            );
            if parsed_exclusions.len() > MAX_EXCLUSIONS {
                return Err(format!("Exclusions exceed max limit of {MAX_EXCLUSIONS}"));
            }
            continue;
        }
        if let Some(sec) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = sec.trim().to_ascii_lowercase();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("Line {}: expected key = value", line_no + 1));
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if FORBIDDEN_PROFILE_KEYS.contains(&key.as_str()) {
            return Err(format!(
                "Forbidden key '{key}' in profile TOML (secrets and Danger Mode cannot be imported)"
            ));
        }

        match (section.as_str(), key.as_str()) {
            ("", "schema_version") => {
                let ver: u32 = val
                    .parse()
                    .map_err(|_| format!("Invalid schema_version '{val}'"))?;
                if ver != PROFILE_SCHEMA_VERSION {
                    return Err(format!("Unsupported profile schema_version {ver}"));
                }
            }
            ("settings", "min_project_age_days") => {
                settings.min_project_age_days = val
                    .parse()
                    .map_err(|_| format!("Invalid min_project_age_days '{val}'"))?;
            }
            ("settings", "font_scale") => {
                settings.font_scale = val
                    .parse()
                    .map_err(|_| format!("Invalid font_scale '{val}'"))?;
            }
            ("settings", "reduced_motion") => {
                settings.reduced_motion = parse_bool(val)?;
            }
            ("settings", "tray_alerts_enabled") => {
                settings.tray_alerts_enabled = parse_bool(val)?;
            }
            ("settings", "tray_alert_threshold_gb") => {
                settings.tray_alert_threshold_gb = val
                    .parse()
                    .map_err(|_| format!("Invalid tray_alert_threshold_gb '{val}'"))?;
            }
            ("settings", "tray_alert_interval_hours") => {
                settings.tray_alert_interval_hours = val
                    .parse()
                    .map_err(|_| format!("Invalid tray_alert_interval_hours '{val}'"))?;
            }
            ("settings", "advanced_mode") => {
                settings.advanced_mode = parse_bool(val)?;
            }
            ("settings", "high_contrast") => {
                settings.high_contrast = parse_bool(val)?;
            }
            ("settings", "chart_palette") => {
                settings.chart_palette = Some(unescape_toml_str(val)?);
            }
            ("settings", "language") => {
                settings.language = Some(unescape_toml_str(val)?);
            }
            ("settings", "theme_mode") => {
                settings.theme_mode = Some(unescape_toml_str(val)?);
            }
            ("exclusions", "items") => {
                saw_exclusions = true;
                if val == "[]" {
                    parsed_exclusions.clear();
                } else if val == "[" {
                    in_exclusions_array = true;
                } else {
                    return Err("Exclusions items must be formatted as a TOML array".to_string());
                }
            }
            ("presets", "json") => {
                let raw_json = unescape_toml_str(val)?;
                let parsed: Vec<serde_json::Value> = serde_json::from_str(&raw_json)
                    .map_err(|e| format!("Invalid presets JSON: {e}"))?;
                settings.saved_cleanup_profiles = parsed;
            }
            _ => {
                return Err(format!("Unknown key '{key}' in section '[{section}]'"));
            }
        }
    }

    if in_exclusions_array {
        return Err("Unclosed exclusions array in profile TOML".to_string());
    }
    if saw_exclusions {
        settings.exclusions = parsed_exclusions;
    }
    Ok(settings.sanitize())
}

fn parse_bool(raw: &str) -> Result<bool, String> {
    match raw {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("Expected boolean true/false, got '{raw}'")),
    }
}

/// Exports the current `<data_dir>/settings.json` into `atlas-profile.toml` text.
pub fn export_profile_toml(data_dir: &Path) -> String {
    let settings = load_settings(data_dir);
    format_profile_toml(&settings)
}

/// Validates and imports an `atlas-profile.toml` string into `<data_dir>/settings.json`.
pub fn import_profile_toml(data_dir: &Path, toml_str: &str) -> Result<AtlasSettings, String> {
    let current = load_settings(data_dir);
    let updated = parse_profile_toml(toml_str, &current)?;
    save_settings(data_dir, &updated)?;
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_toml_roundtrip_and_rejects_secrets() {
        let s = AtlasSettings {
            min_project_age_days: 30,
            font_scale: 120,
            reduced_motion: true,
            language: Some("ar".to_string()),
            theme_mode: Some("dark".to_string()),
            exclusions: vec![r"D:\Important\Projects".to_string(), "*.psd".to_string()],
            saved_cleanup_profiles: vec![serde_json::json!({"name": "weekly"})],
            ..Default::default()
        };

        let toml = format_profile_toml(&s);
        assert!(toml.contains("schema_version = 1"));
        assert!(!toml.contains("danger_mode"));

        let parsed = parse_profile_toml(&toml, &AtlasSettings::default()).unwrap();
        assert_eq!(parsed.min_project_age_days, 30);
        assert_eq!(parsed.font_scale, 120);
        assert!(parsed.reduced_motion);
        assert_eq!(parsed.language.as_deref(), Some("ar"));
        assert_eq!(parsed.exclusions, s.exclusions);
        assert_eq!(parsed.saved_cleanup_profiles.len(), 1);
        assert!(!parsed.danger_mode_enabled);

        let bad_danger = "[settings]\ndanger_mode_enabled = true\n";
        assert!(parse_profile_toml(bad_danger, &AtlasSettings::default()).is_err());
        let bad_key = "[settings]\napi_key = \"sk-secret\"\n";
        assert!(parse_profile_toml(bad_key, &AtlasSettings::default()).is_err());
    }
}

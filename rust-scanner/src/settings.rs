use crate::paths::{atomic_write_json, safe_read_json};
use crate::safety::{normalize_path_lower, BlockReason};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const SETTINGS_FILENAME: &str = "settings.json";
pub const DEFAULT_MIN_PROJECT_AGE_DAYS: u64 = 14;
pub const MIN_FONT_SCALE: u16 = 90;
pub const MAX_FONT_SCALE: u16 = 150;
pub const DEFAULT_FONT_SCALE: u16 = 100;

fn default_min_project_age_days() -> u64 {
    DEFAULT_MIN_PROJECT_AGE_DAYS
}

fn default_font_scale() -> u16 {
    DEFAULT_FONT_SCALE
}

fn default_tray_alert_threshold_gb() -> u32 {
    crate::platform::tray::DEFAULT_GROWTH_ALERT_THRESHOLD_GB
}

fn default_tray_alert_interval_hours() -> u32 {
    crate::platform::tray::DEFAULT_GROWTH_ALERT_INTERVAL_HOURS
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AtlasSettings {
    /// User exclusion paths and glob patterns (e.g. `D:\Important`, `*.psd`, `C:\Work\**\secrets`).
    #[serde(default)]
    pub exclusions: Vec<String>,
    /// Minimum age (in days) before project build artifacts are eligible for cleanup (WS4/WS5).
    #[serde(default = "default_min_project_age_days")]
    pub min_project_age_days: u64,
    /// Duplicate group hashes (`hash_sha256`) permanently ignored by the user (WS12 #5).
    #[serde(default)]
    pub ignored_duplicate_groups: Vec<String>,
    /// UI font scale percentage (90..=150) for HiDPI accessibility (WS12 #6).
    #[serde(default = "default_font_scale")]
    pub font_scale: u16,
    /// User preference to reduce motion in addition to OS `prefers-reduced-motion` (WS12 #6).
    #[serde(default)]
    pub reduced_motion: bool,
    /// Opt-in Danger Mode for permanent deletion (strictly disabled by default; requires
    /// explicit unlock + per-batch typed confirmation phrase).
    #[serde(default)]
    pub danger_mode_enabled: bool,
    /// Opt-in Windows System Tray scheduled read-only growth alerts (#54, disabled by default).
    #[serde(default)]
    pub tray_alerts_enabled: bool,
    /// Growth threshold in GB before triggering a read-only Windows Toast alert (#54).
    #[serde(default = "default_tray_alert_threshold_gb")]
    pub tray_alert_threshold_gb: u32,
    /// Scheduled read-only check interval in hours when `--tray` mode is running (#54).
    #[serde(default = "default_tray_alert_interval_hours")]
    pub tray_alert_interval_hours: u32,
    /// Opt-in Advanced Mode exposing all telemetry/dev/system views and full rescans
    /// (defaults to `false` for calm Simple Mode).
    #[serde(default)]
    pub advanced_mode: bool,
}

impl Default for AtlasSettings {
    fn default() -> Self {
        Self {
            exclusions: Vec::new(),
            min_project_age_days: DEFAULT_MIN_PROJECT_AGE_DAYS,
            ignored_duplicate_groups: Vec::new(),
            font_scale: DEFAULT_FONT_SCALE,
            reduced_motion: false,
            danger_mode_enabled: false,
            tray_alerts_enabled: false,
            tray_alert_threshold_gb: crate::platform::tray::DEFAULT_GROWTH_ALERT_THRESHOLD_GB,
            tray_alert_interval_hours: crate::platform::tray::DEFAULT_GROWTH_ALERT_INTERVAL_HOURS,
            advanced_mode: false,
        }
    }
}

impl AtlasSettings {
    /// Sanitizes and clamps settings values before saving or serving.
    pub fn sanitize(mut self) -> Self {
        self.font_scale = self.font_scale.clamp(MIN_FONT_SCALE, MAX_FONT_SCALE);
        self.min_project_age_days = self.min_project_age_days.clamp(1, 3650);
        self.tray_alert_threshold_gb = self.tray_alert_threshold_gb.clamp(
            crate::platform::tray::MIN_GROWTH_ALERT_THRESHOLD_GB,
            crate::platform::tray::MAX_GROWTH_ALERT_THRESHOLD_GB,
        );
        self.tray_alert_interval_hours = self.tray_alert_interval_hours.clamp(1, 168);

        let mut seen_ex = HashSet::new();
        self.exclusions = self
            .exclusions
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && seen_ex.insert(s.to_lowercase()))
            .take(500)
            .collect();

        let mut seen_dup = HashSet::new();
        self.ignored_duplicate_groups = self
            .ignored_duplicate_groups
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && seen_dup.insert(s.to_lowercase()))
            .take(2000)
            .collect();

        self
    }
}

pub fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SETTINGS_FILENAME)
}

/// Loads `<data_dir>/settings.json`, returning safe defaults if missing or malformed.
pub fn load_settings(data_dir: &Path) -> AtlasSettings {
    let path = settings_path(data_dir);
    let Some(val) = safe_read_json(&path) else {
        return AtlasSettings::default();
    };
    serde_json::from_value::<AtlasSettings>(val)
        .map(AtlasSettings::sanitize)
        .unwrap_or_default()
}

/// Atomically persists `<data_dir>/settings.json` after sanitization.
pub fn save_settings(data_dir: &Path, settings: &AtlasSettings) -> Result<AtlasSettings, String> {
    let clean = settings.clone().sanitize();
    let val =
        serde_json::to_value(&clean).map_err(|e| format!("Failed to serialize settings: {}", e))?;
    atomic_write_json(&settings_path(data_dir), &val)
        .map_err(|e| format!("Failed to write settings.json: {}", e))?;
    Ok(clean)
}

/// Adds a duplicate group hash to `ignored_duplicate_groups` and persists `settings.json`.
pub fn ignore_duplicate_group(data_dir: &Path, hash: &str) -> Result<AtlasSettings, String> {
    let trimmed = hash.trim();
    if trimmed.is_empty() {
        return Err("Duplicate group hash cannot be empty".to_string());
    }
    let mut settings = load_settings(data_dir);
    if !settings
        .ignored_duplicate_groups
        .iter()
        .any(|h| h.eq_ignore_ascii_case(trimmed))
    {
        settings.ignored_duplicate_groups.push(trimmed.to_string());
    }
    save_settings(data_dir, &settings)
}

/// Removes a duplicate group hash from `ignored_duplicate_groups` and persists `settings.json`.
pub fn unignore_duplicate_group(data_dir: &Path, hash: &str) -> Result<AtlasSettings, String> {
    let trimmed = hash.trim();
    let mut settings = load_settings(data_dir);
    settings
        .ignored_duplicate_groups
        .retain(|h| !h.eq_ignore_ascii_case(trimmed));
    save_settings(data_dir, &settings)
}

/// Normalizes a pattern for Windows case-insensitive glob/path matching.
fn normalize_rule_lower(rule: &str) -> String {
    let unified = rule.trim().replace('/', "\\");
    let stripped = unified
        .strip_prefix("\\\\?\\")
        .or_else(|| unified.strip_prefix("\\\\.\\"))
        .unwrap_or(&unified);
    stripped.trim_end_matches('\\').to_lowercase()
}

/// Case-insensitive Windows path glob matcher supporting:
/// - `**` matches zero or more characters including `\`
/// - `*` matches zero or more characters except `\`
/// - `?` matches any single character except `\`
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    let (m, n) = (pat.len(), txt.len());

    // Dynamic programming table: dp[i][j] = whether pat[i..] matches txt[j..]
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[m][n] = true;

    // Trailing `*` / `**` can match empty text
    let mut i = m;
    while i > 0 {
        i -= 1;
        if pat[i] == '*' {
            dp[i][n] = dp[i + 1][n];
        } else {
            break;
        }
    }

    for i in (0..m).rev() {
        let is_double_star = pat[i] == '*' && i + 1 < m && pat[i + 1] == '*';
        for j in (0..n).rev() {
            if is_double_star {
                // `**` matches empty (skip both `*`) or consumes any char (including `\`)
                dp[i][j] = dp[i + 2][j] || dp[i][j + 1];
            } else if pat[i] == '*' {
                // `*` matches empty or any single char except `\`
                dp[i][j] = dp[i + 1][j] || (txt[j] != '\\' && dp[i][j + 1]);
            } else if pat[i] == '?' {
                dp[i][j] = txt[j] != '\\' && dp[i + 1][j + 1];
            } else {
                dp[i][j] = pat[i] == txt[j] && dp[i + 1][j + 1];
            }
        }
    }

    dp[0][0]
}

/// Checks if a normalized Windows path matches a single user exclusion rule.
/// - Rules with no wildcards (`*`, `?`) match exact paths OR any descendant inside that folder.
/// - Rules with wildcards match against the full normalized path; if the rule contains no `\`,
///   it also matches against the basename/filename (e.g. `*.bak` matches `C:\Temp\foo.bak`).
pub fn path_matches_exclusion_rule(path_norm: &str, raw_rule: &str) -> bool {
    let rule = normalize_rule_lower(raw_rule);
    if rule.is_empty() {
        return false;
    }

    let has_wildcard = rule.contains('*') || rule.contains('?');
    if !has_wildcard {
        return path_norm == rule || path_norm.starts_with(&format!("{}\\", rule));
    }

    if glob_match(&rule, path_norm) {
        return true;
    }

    // If pattern has no directory separator (e.g. `*.rvt`, `secret_*.txt`), match filename too.
    if !rule.contains('\\') {
        if let Some(fname) = path_norm.rsplit('\\').next() {
            if glob_match(&rule, fname) {
                return true;
            }
        }
    }

    false
}

/// Returns the first matching exclusion rule if `path` is excluded by `exclusions`.
pub fn matches_any_exclusion(path: &str, exclusions: &[String]) -> Option<String> {
    if exclusions.is_empty() {
        return None;
    }
    let norm = normalize_path_lower(path);
    if norm.is_empty() {
        return None;
    }
    for rule in exclusions {
        if path_matches_exclusion_rule(&norm, rule) {
            return Some(rule.clone());
        }
    }
    None
}

/// Checks `path` against a list of exclusion rules and returns a `BlockReason` if excluded.
pub fn check_exclusions_list(path: &str, exclusions: &[String]) -> Result<(), BlockReason> {
    if let Some(rule) = matches_any_exclusion(path, exclusions) {
        return Err(BlockReason::new(
            "user_excluded",
            format!("Excluded by user rule: {}", rule),
        ));
    }
    Ok(())
}

/// Loads `settings.json` from `data_dir` and checks if `path` is excluded by user rules.
pub fn check_user_exclusions(path: &Path, data_dir: &Path) -> Result<(), BlockReason> {
    let settings = load_settings(data_dir);
    check_exclusions_list(&path.to_string_lossy(), &settings.exclusions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "atlas_settings_test_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn settings_roundtrip_and_sanitize() {
        let dir = make_temp_dir("roundtrip");
        let input = AtlasSettings {
            exclusions: vec![
                "  C:\\Work\\Keep  ".to_string(),
                "c:\\work\\keep".to_string(), // duplicate case-insensitive
                "".to_string(),
                "*.bak".to_string(),
            ],
            min_project_age_days: 30,
            ignored_duplicate_groups: vec!["abc123".to_string(), "ABC123".to_string()],
            font_scale: 200, // should clamp to 150
            reduced_motion: true,
            danger_mode_enabled: false,
            ..AtlasSettings::default()
        };
        let saved = save_settings(&dir, &input).expect("save settings");
        assert_eq!(saved.font_scale, 150);
        assert_eq!(saved.exclusions.len(), 2);
        assert_eq!(saved.ignored_duplicate_groups.len(), 1);

        let loaded = load_settings(&dir);
        assert_eq!(loaded, saved);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn glob_and_prefix_exclusion_matching() {
        let rules = vec![
            r"D:\Archives\Tax2025".to_string(),
            "*.keepme".to_string(),
            r"C:\Users\Dev\Projects\**\secrets\*".to_string(),
            r"C:\Temp\report_?.log".to_string(),
        ];

        assert!(matches_any_exclusion(r"D:\Archives\Tax2025", &rules).is_some());
        assert!(matches_any_exclusion(r"d:/archives/tax2025/q1/receipt.pdf", &rules).is_some());
        assert!(matches_any_exclusion(r"D:\Archives\Tax2025_old\a.txt", &rules).is_none());

        assert!(matches_any_exclusion(r"C:\Temp\notes.keepme", &rules).is_some());
        assert!(matches_any_exclusion(r"C:\Temp\notes.txt", &rules).is_none());

        assert!(
            matches_any_exclusion(r"C:\Users\Dev\Projects\app\sub\secrets\key.pem", &rules)
                .is_some()
        );
        assert!(matches_any_exclusion(r"C:\Temp\report_1.log", &rules).is_some());
        assert!(matches_any_exclusion(r"C:\Temp\report_12.log", &rules).is_none());
    }

    #[test]
    fn ignore_and_unignore_duplicate_groups() {
        let dir = make_temp_dir("dup_ignore");
        let s1 = ignore_duplicate_group(&dir, "deadbeef").expect("ignore");
        assert_eq!(s1.ignored_duplicate_groups, vec!["deadbeef".to_string()]);
        let s2 = ignore_duplicate_group(&dir, "DEADBEEF").expect("ignore dedup");
        assert_eq!(s2.ignored_duplicate_groups.len(), 1);
        let s3 = unignore_duplicate_group(&dir, "deadbeef").expect("unignore");
        assert!(s3.ignored_duplicate_groups.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_settings_without_advanced_mode_defaults_to_false() {
        let dir = make_temp_dir("legacy_advanced_mode");
        let legacy_json = r#"{
            "exclusions": ["D:\\Keep"],
            "min_project_age_days": 21,
            "font_scale": 110,
            "reduced_motion": true
        }"#;
        fs::write(settings_path(&dir), legacy_json).unwrap();

        let loaded = load_settings(&dir);
        assert!(!loaded.advanced_mode);
        assert_eq!(loaded.min_project_age_days, 21);
        assert_eq!(loaded.font_scale, 110);
        assert!(loaded.reduced_motion);
        assert_eq!(loaded.exclusions, vec!["D:\\Keep".to_string()]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn advanced_mode_roundtrip_true() {
        let dir = make_temp_dir("advanced_mode_true");
        let input = AtlasSettings {
            advanced_mode: true,
            ..AtlasSettings::default()
        };
        let saved = save_settings(&dir, &input).expect("save settings");
        assert!(saved.advanced_mode);

        let loaded = load_settings(&dir);
        assert!(loaded.advanced_mode);
        assert_eq!(loaded, saved);

        let raw = fs::read_to_string(settings_path(&dir)).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["advanced_mode"], serde_json::json!(true));

        let _ = fs::remove_dir_all(&dir);
    }
}

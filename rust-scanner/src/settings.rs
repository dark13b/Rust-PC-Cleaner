use crate::paths::atomic_write_json;
use crate::safety::{normalize_path_lower, BlockReason};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const MAX_EXCLUSIONS: usize = 500;
pub const MAX_EXCLUSION_RULE_LEN: usize = 512;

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
    #[serde(
        default = "default_min_project_age_days",
        alias = "build_artifact_min_age_days"
    )]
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
    /// High-contrast accessibility theme preference (defaults to `false`).
    #[serde(default)]
    pub high_contrast: bool,
    /// Optional chart color palette identifier (e.g. `"default"`, `"colorblind"`, `"high-contrast"`).
    #[serde(default)]
    pub chart_palette: Option<String>,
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
            high_contrast: false,
            chart_palette: None,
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
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= MAX_EXCLUSION_RULE_LEN
                    && seen_ex.insert(s.to_lowercase())
            })
            .collect();

        let mut seen_dup = HashSet::new();
        self.ignored_duplicate_groups = self
            .ignored_duplicate_groups
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && seen_dup.insert(s.to_lowercase()))
            .take(2000)
            .collect();

        self.chart_palette = self
            .chart_palette
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s.len() <= 64);

        self
    }
}

pub fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SETTINGS_FILENAME)
}

/// Loads `<data_dir>/settings.json`, returning safe defaults if missing or malformed.
pub fn load_settings(data_dir: &Path) -> AtlasSettings {
    SafetyPolicy::load(data_dir)
        .map(|policy| policy.settings)
        .unwrap_or_default()
}

fn validate_policy_fields(settings: &AtlasSettings) -> Result<(), String> {
    if settings.exclusions.len() > MAX_EXCLUSIONS {
        return Err(format!(
            "Settings support up to {MAX_EXCLUSIONS} exclusions"
        ));
    }
    for rule in &settings.exclusions {
        if rule.trim().len() > MAX_EXCLUSION_RULE_LEN {
            return Err(format!(
                "Exclusion rule exceeds maximum length of {MAX_EXCLUSION_RULE_LEN} bytes"
            ));
        }
    }
    if !(1..=3650).contains(&settings.min_project_age_days) {
        return Err("Project age must be between 1 and 3650 days".to_string());
    }
    Ok(())
}

/// Validated, immutable safety settings from one data directory.
#[derive(Clone, Debug)]
pub struct SafetyPolicy {
    pub settings: AtlasSettings,
    pub revision: String,
}

impl SafetyPolicy {
    pub fn load(data_dir: &Path) -> Result<Self, String> {
        let path = settings_path(data_dir);
        let mut doc: serde_json::Value = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw)
                .map_err(|err| format!("Invalid settings.json: {err}"))?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
            Err(err) => return Err(format!("Cannot read settings.json: {err}")),
        };
        let fields = doc
            .as_object_mut()
            .ok_or("Settings must be a JSON object")?;
        let version = fields.remove("policy_version");
        if version
            .as_ref()
            .is_some_and(|value| value.as_u64() != Some(1))
        {
            return Err("Unsupported settings policy version".to_string());
        }
        let old_age = fields.remove("build_artifact_min_age_days");
        let nested = fields.remove("project_guard");
        if !fields.contains_key("min_project_age_days") {
            if let Some(age) =
                old_age.or_else(|| nested.as_ref()?.get("min_project_age_days").cloned())
            {
                fields.insert("min_project_age_days".to_string(), age);
            }
        }
        let settings: AtlasSettings =
            serde_json::from_value(doc).map_err(|err| format!("Invalid settings.json: {err}"))?;
        validate_policy_fields(&settings)?;
        let settings = settings.sanitize();
        let bytes = serde_json::to_vec(&settings).map_err(|err| err.to_string())?;
        Ok(Self {
            settings,
            revision: blake3::hash(&bytes).to_hex().to_string(),
        })
    }
}

/// Atomically persists `<data_dir>/settings.json` after sanitization.
pub fn save_settings(data_dir: &Path, settings: &AtlasSettings) -> Result<AtlasSettings, String> {
    validate_policy_fields(settings)?;
    let clean = settings.clone().sanitize();
    let mut val =
        serde_json::to_value(&clean).map_err(|e| format!("Failed to serialize settings: {}", e))?;
    val["policy_version"] = serde_json::json!(1);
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
    let mut settings = SafetyPolicy::load(data_dir)?.settings;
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
    let mut settings = SafetyPolicy::load(data_dir)?.settings;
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
///
/// Uses O(n) rolling 1D DP to avoid quadratic memory allocation.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    let (m, n) = (pat.len(), txt.len());

    // Rolling DP rows: next1 = dp[i+1], next2 = dp[i+2], curr = dp[i]
    let mut next2 = vec![false; n + 1];
    let mut next1 = vec![false; n + 1];
    let mut curr = vec![false; n + 1];
    next1[n] = true;

    for i in (0..m).rev() {
        curr.fill(false);
        let is_double_star = pat[i] == '*' && i + 1 < m && pat[i + 1] == '*';
        if pat[i] == '*' {
            curr[n] = next1[n];
        }
        for j in (0..n).rev() {
            if is_double_star {
                // `**` matches empty (skip both `*`) or consumes any char (including `\`)
                curr[j] = next2[j] || curr[j + 1];
            } else if pat[i] == '*' {
                // `*` matches empty or any single char except `\`
                curr[j] = next1[j] || (txt[j] != '\\' && curr[j + 1]);
            } else if pat[i] == '?' {
                curr[j] = txt[j] != '\\' && next1[j + 1];
            } else {
                curr[j] = pat[i] == txt[j] && next1[j + 1];
            }
        }
        std::mem::swap(&mut next2, &mut next1);
        std::mem::swap(&mut next1, &mut curr);
    }

    next1[0]
}

/// Resolves a non-wildcard exclusion path to its canonical normalized lowercase path when it exists
/// on disk (handling junctions, symlinks, and 8.3 short paths — SAFE-05).
fn canonicalize_exclusion_rule_lower(raw_rule: &str) -> Option<String> {
    let trimmed = raw_rule.trim();
    if trimmed.is_empty() || trimmed.contains('*') || trimmed.contains('?') {
        return None;
    }
    let p = Path::new(trimmed);
    #[cfg(target_os = "windows")]
    let canon = crate::safety::canonicalize_with_winapi(p)
        .ok()
        .or_else(|| std::fs::canonicalize(p).ok())?;
    #[cfg(not(target_os = "windows"))]
    let canon = std::fs::canonicalize(p).ok()?;
    let norm = normalize_path_lower(&canon.to_string_lossy());
    if norm.is_empty() {
        None
    } else {
        Some(norm)
    }
}

/// Checks if a normalized Windows path matches a single user exclusion rule.
/// - Rules with no wildcards (`*`, `?`) match exact paths OR any descendant inside that folder,
///   checking both the raw normalized rule and its canonical target if it exists on disk.
/// - Rules with wildcards match against the full normalized path; if the rule contains no `\`,
///   it also matches against the basename/filename (e.g. `*.bak` matches `C:\Temp\foo.bak`).
pub fn path_matches_exclusion_rule(path_norm: &str, raw_rule: &str) -> bool {
    let rule = normalize_rule_lower(raw_rule);
    if rule.is_empty() {
        return false;
    }

    let has_wildcard = rule.contains('*') || rule.contains('?');
    if !has_wildcard {
        if path_norm == rule || path_norm.starts_with(&format!("{}\\", rule)) {
            return true;
        }
        if let Some(canon_rule) = canonicalize_exclusion_rule_lower(raw_rule) {
            if canon_rule != rule
                && (path_norm == canon_rule || path_norm.starts_with(&format!("{}\\", canon_rule)))
            {
                return true;
            }
        }
        return false;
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

/// Loads `settings.json` from `data_dir` fail-closed and checks if `path` is excluded by user rules.
pub fn check_user_exclusions(path: &Path, data_dir: &Path) -> Result<(), BlockReason> {
    let policy = SafetyPolicy::load(data_dir)
        .map_err(|err| BlockReason::new("invalid_safety_policy", err))?;
    check_exclusions_list(&path.to_string_lossy(), &policy.settings.exclusions)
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

    #[test]
    fn high_contrast_and_chart_palette_backward_compatible_and_roundtrip() {
        let dir = make_temp_dir("a11y_fields");
        // Legacy JSON omitting high_contrast & chart_palette must load cleanly with defaults
        fs::write(settings_path(&dir), r#"{"font_scale":115}"#).unwrap();
        let legacy = load_settings(&dir);
        assert!(!legacy.high_contrast);
        assert_eq!(legacy.chart_palette, None);
        assert_eq!(legacy.font_scale, 115);

        // Saving explicit values persists and sanitizes whitespace/empty
        let custom = AtlasSettings {
            high_contrast: true,
            chart_palette: Some("  okabe-ito  ".to_string()),
            ..AtlasSettings::default()
        };
        let saved = save_settings(&dir, &custom).expect("save a11y settings");
        assert!(saved.high_contrast);
        assert_eq!(saved.chart_palette.as_deref(), Some("okabe-ito"));
        assert_eq!(load_settings(&dir), saved);

        // Blank chart_palette normalizes to None
        let blank = AtlasSettings {
            chart_palette: Some("   ".to_string()),
            ..AtlasSettings::default()
        };
        let saved_blank = save_settings(&dir, &blank).expect("save blank palette");
        assert_eq!(saved_blank.chart_palette, None);

        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod policy_validation_tests {
    use super::*;

    #[test]
    fn rejects_corrupt_and_oversized_policy_and_reads_legacy_age() {
        let root = std::env::temp_dir().join(crate::action::generate_plan_id());
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(
            SafetyPolicy::load(&root)
                .unwrap()
                .settings
                .min_project_age_days,
            14
        );
        std::fs::write(
            settings_path(&root),
            r#"{"build_artifact_min_age_days":30}"#,
        )
        .unwrap();
        assert_eq!(
            SafetyPolicy::load(&root)
                .unwrap()
                .settings
                .min_project_age_days,
            30
        );
        let invalid = AtlasSettings {
            exclusions: (0..=MAX_EXCLUSIONS)
                .map(|index| format!("rule-{index}"))
                .collect(),
            ..AtlasSettings::default()
        };
        assert!(save_settings(&root, &invalid).is_err());
        std::fs::write(settings_path(&root), serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(SafetyPolicy::load(&root).is_err());
        std::fs::write(settings_path(&root), "bad settings").unwrap();
        assert!(SafetyPolicy::load(&root).is_err());
        // SYS-04: check_user_exclusions must fail closed on corrupt settings.json
        let err = check_user_exclusions(Path::new(r"C:\Temp\file.txt"), &root)
            .expect_err("corrupt settings must fail closed");
        assert_eq!(err.code, "invalid_safety_policy");

        // SYS-16: oversized exclusion rule rejected
        let oversized = AtlasSettings {
            exclusions: vec!["a".repeat(MAX_EXCLUSION_RULE_LEN + 1)],
            ..AtlasSettings::default()
        };
        assert!(save_settings(&root, &oversized).is_err());

        // SAFE-05: relative/unnormalized exclusion pointing to existing dir matches canonical path
        let target_dir = root.join("KeepMe");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dot_rule = format!("{}\\.\\KeepMe", root.to_string_lossy());
        let child = target_dir.join("notes.txt");
        assert!(
            matches_any_exclusion(&child.to_string_lossy(), &[dot_rule]).is_some(),
            "canonicalized exclusion rule must match child"
        );

        std::fs::remove_dir_all(root).unwrap();
    }
}

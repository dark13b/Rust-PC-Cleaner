//! Declarative community cleaner rules engine (`rules.d/*.toml`) — Issue #55.
//!
//! Zero-dependency TOML rule-pack parser, strict safety validator (`atlas rules verify`),
//! dry-run evaluator, and built-in declarative packs for:
//! - #40 IDE & mobile SDK caches (Visual Studio, JetBrains, Gradle, Android SDK)
//! - #43 Creative/3D/VFX caches (DaVinci Resolve, Cinema 4D, Houdini)
//! - #44 Safe Electron desktop app caches (Figma, Discord, Slack, Teams, VS Code)
//! - #47 GPU shader caches & driver installers (NVIDIA, AMD, Intel, DirectX)
//! - #64 Multi-launcher gaming caches & Xbox/MS Store read-only audit

use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, dir_stats_bounded, metadata_age_and_last_used,
    now_unix_secs, unix_secs_to_rfc3339, CleanerItem, CleanerOptions, CleanerScanReport,
};
use crate::paths::resolve_data_dir_path;
use crate::safety::{
    check_deletable_with_context, has_path_traversal, normalize_path_lower, SafetyContext,
    PROTECTED_KEYSTORE_EXTS, PROTECTED_PRO_EXTS, PROTECTED_VIRTUAL_DISK_EXTS,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, OPEN_EXISTING,
};

const MAX_RULE_WALK_ENTRIES: usize = 50_000;

/// Forbidden path segments that indicate credentials, auth sessions, saves, or system roots.
const FORBIDDEN_AUTH_SEGMENTS: &[&str] = &[
    "cookies",
    "local storage",
    "session storage",
    "indexeddb",
    "login data",
    "web data",
    "preferences",
    "network\\cookies",
    "keystore",
    "keystores",
    ".ssh",
    ".gnupg",
    ".aws",
    "credentials",
    "userdata",
    "savegames",
    "saved games",
    "keymaps",
    "plugins",
    "options",
    "codestyles",
];

const PROTECTED_SYSTEM_PREFIXES: &[&str] = &[
    "c:\\windows",
    "c:\\program files",
    "c:\\program files (x86)",
    "c:\\programdata",
    "%systemroot%",
    "%windir%",
    "%programfiles%",
    "%programfiles(x86)%",
    "%programdata%",
];

const BARE_ENV_ROOTS: &[&str] = &[
    "%userprofile%",
    "%appdata%",
    "%localappdata%",
    "%temp%",
    "%tmp%",
    "%programdata%",
    "%systemroot%",
    "%systemdrive%",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RulePack {
    pub name: String,
    pub category: String,
    pub description: String,
    pub rules: Vec<CleanerRule>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CleanerRule {
    pub id: String,
    pub app: String,
    pub subcategory: String,
    pub paths: Vec<String>,
    pub globs: Vec<String>,
    pub min_age_days: u64,
    pub risk: String,
    pub action: String,
    pub requires_admin: bool,
    pub protected_extensions: Vec<String>,
    pub exclude_names: Vec<String>,
    pub reason: String,
    pub notice: Option<String>,
    pub command_preview: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuleValidationError {
    pub rule_id: String,
    pub field: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

fn rule_err(
    rule_id: impl Into<String>,
    field: impl Into<String>,
    message: impl Into<String>,
    line: Option<usize>,
) -> RuleValidationError {
    RuleValidationError {
        rule_id: rule_id.into(),
        field: field.into(),
        message: message.into(),
        line,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuleVerifyReport {
    pub ok: bool,
    pub pack_name: String,
    pub category: String,
    pub rule_count: usize,
    pub errors: Vec<RuleValidationError>,
    pub dry_run_report: Option<CleanerScanReport>,
}

// ============================================================================
// Minimal zero-dependency TOML subset parser for cleaner rule packs
// ============================================================================

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
        } else if ch == '\'' && !in_double {
            in_single = !in_single;
        } else if ch == '#' && !in_double && !in_single {
            return &line[..idx];
        }
    }
    line
}

fn parse_toml_string(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if let Some(inner) = s.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        return Ok(inner.to_string());
    }
    let Some(inner) = s.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
        return Err(format!("Expected quoted string, got: {}", s));
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => return Err("Trailing backslash in string".to_string()),
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

fn parse_toml_string_array(raw: &str) -> Result<Vec<String>, String> {
    let s = raw.trim();
    let Some(inner) = s.strip_prefix('[').and_then(|v| v.strip_suffix(']')) else {
        return Err(format!("Expected array [...], got: {}", s));
    };
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    for ch in inner.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if in_double && ch == '\\' {
            cur.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            cur.push(ch);
        } else if ch == '\'' && !in_double {
            in_single = !in_single;
            cur.push(ch);
        } else if ch == ',' && !in_double && !in_single {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                items.push(parse_toml_string(trimmed)?);
            }
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        items.push(parse_toml_string(trimmed)?);
    }
    Ok(items)
}

/// Parses a declarative TOML rule pack (`[pack]` + one or more `[[rule]]` blocks).
pub fn parse_rule_pack(toml_src: &str) -> Result<RulePack, Vec<RuleValidationError>> {
    parse_rule_pack_with_lines(toml_src).map(|(pack, _)| pack)
}

fn parse_rule_pack_with_lines(
    toml_src: &str,
) -> Result<(RulePack, Vec<usize>), Vec<RuleValidationError>> {
    let mut pack = RulePack::default();
    let mut rule_lines: Vec<usize> = Vec::new();
    let mut errors = Vec::new();
    let mut in_pack = false;
    let mut cur_rule: Option<(CleanerRule, usize)> = None;

    let lines: Vec<&str> = toml_src.lines().collect();
    let mut idx = 0usize;
    while idx < lines.len() {
        let line_no = idx + 1;
        let raw_line = strip_toml_comment(lines[idx]).trim();
        idx += 1;
        if raw_line.is_empty() {
            continue;
        }
        if raw_line == "[pack]" {
            if let Some((r, ln)) = cur_rule.take() {
                pack.rules.push(r);
                rule_lines.push(ln);
            }
            in_pack = true;
            continue;
        }
        if raw_line == "[[rule]]" {
            if let Some((r, ln)) = cur_rule.take() {
                pack.rules.push(r);
                rule_lines.push(ln);
            }
            in_pack = false;
            cur_rule = Some((
                CleanerRule {
                    action: "recycle".to_string(),
                    risk: "safe".to_string(),
                    ..Default::default()
                },
                line_no,
            ));
            continue;
        }

        // Accumulate multi-line arrays `[ ... ]`
        let mut stmt = raw_line.to_string();
        if let Some((_, rhs)) = stmt.split_once('=') {
            if rhs.trim_start().starts_with('[') && !rhs.trim_end().ends_with(']') {
                while idx < lines.len() {
                    let next = strip_toml_comment(lines[idx]).trim();
                    idx += 1;
                    stmt.push(' ');
                    stmt.push_str(next);
                    if next.ends_with(']') {
                        break;
                    }
                }
            }
        }

        let Some((k, v)) = stmt.split_once('=') else {
            errors.push(rule_err(
                cur_rule
                    .as_ref()
                    .map(|(r, _)| r.id.clone())
                    .unwrap_or_else(|| "pack".to_string()),
                "syntax",
                format!("Invalid TOML line: {}", stmt),
                Some(line_no),
            ));
            continue;
        };
        let key = k.trim();
        let val = v.trim();

        if in_pack {
            match key {
                "name" => match parse_toml_string(val) {
                    Ok(s) => pack.name = s,
                    Err(e) => errors.push(rule_err("pack", "name", e, Some(line_no))),
                },
                "category" => match parse_toml_string(val) {
                    Ok(s) => pack.category = s,
                    Err(e) => errors.push(rule_err("pack", "category", e, Some(line_no))),
                },
                "description" => match parse_toml_string(val) {
                    Ok(s) => pack.description = s,
                    Err(e) => errors.push(rule_err("pack", "description", e, Some(line_no))),
                },
                other => errors.push(rule_err(
                    "pack",
                    other,
                    format!("Unknown [pack] field '{}'", other),
                    Some(line_no),
                )),
            }
        } else if let Some((ref mut rule, _)) = cur_rule {
            let rid = if rule.id.is_empty() {
                "rule".to_string()
            } else {
                rule.id.clone()
            };
            let mut push_err = |field: &str, msg: String| {
                errors.push(rule_err(rid.clone(), field, msg, Some(line_no)));
            };
            match key {
                "id" => match parse_toml_string(val) {
                    Ok(s) => rule.id = s,
                    Err(e) => push_err("id", e),
                },
                "app" => match parse_toml_string(val) {
                    Ok(s) => rule.app = s,
                    Err(e) => push_err("app", e),
                },
                "subcategory" => match parse_toml_string(val) {
                    Ok(s) => rule.subcategory = s,
                    Err(e) => push_err("subcategory", e),
                },
                "paths" => match parse_toml_string_array(val) {
                    Ok(a) => rule.paths = a,
                    Err(e) => push_err("paths", e),
                },
                "globs" => match parse_toml_string_array(val) {
                    Ok(a) => rule.globs = a,
                    Err(e) => push_err("globs", e),
                },
                "protected_extensions" => match parse_toml_string_array(val) {
                    Ok(a) => rule.protected_extensions = a,
                    Err(e) => push_err("protected_extensions", e),
                },
                "exclude_names" => match parse_toml_string_array(val) {
                    Ok(a) => rule.exclude_names = a,
                    Err(e) => push_err("exclude_names", e),
                },
                "min_age_days" => match val.parse::<u64>() {
                    Ok(n) => rule.min_age_days = n,
                    Err(_) => push_err("min_age_days", format!("Invalid integer: {}", val)),
                },
                "risk" => match parse_toml_string(val) {
                    Ok(s) => rule.risk = s,
                    Err(e) => push_err("risk", e),
                },
                "action" => match parse_toml_string(val) {
                    Ok(s) => rule.action = s,
                    Err(e) => push_err("action", e),
                },
                "requires_admin" => match val {
                    "true" => rule.requires_admin = true,
                    "false" => rule.requires_admin = false,
                    _ => push_err("requires_admin", format!("Invalid bool: {}", val)),
                },
                "reason" => match parse_toml_string(val) {
                    Ok(s) => rule.reason = s,
                    Err(e) => push_err("reason", e),
                },
                "notice" => match parse_toml_string(val) {
                    Ok(s) => rule.notice = Some(s),
                    Err(e) => push_err("notice", e),
                },
                "command_preview" => match parse_toml_string(val) {
                    Ok(s) => rule.command_preview = Some(s),
                    Err(e) => push_err("command_preview", e),
                },
                other => push_err(other, format!("Unknown [[rule]] field '{}'", other)),
            }
        } else {
            errors.push(rule_err(
                "root",
                key,
                "Key-value pair found outside [pack] or [[rule]]",
                Some(line_no),
            ));
        }
    }

    if let Some((r, ln)) = cur_rule.take() {
        pack.rules.push(r);
        rule_lines.push(ln);
    }

    if !errors.is_empty() {
        return Err(errors);
    }
    Ok((pack, rule_lines))
}

// ============================================================================
// Strict safety validation (`atlas rules verify`)
// ============================================================================

const PROTECTED_SYSTEM_ROOT_SEGMENTS: &[&str] = &[
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "boot",
    "efi",
    "recovery",
    "system volume information",
    "$recycle.bin",
];

const USER_KNOWN_FOLDER_SEGMENTS: &[&str] = &[
    "desktop",
    "documents",
    "downloads",
    "pictures",
    "videos",
    "music",
    "onedrive",
    "contacts",
    "favorites",
    "links",
    "saved games",
    "searches",
];

fn is_drive_root_template(lower: &str) -> bool {
    let trimmed = lower.trim_end_matches(['\\', '/']);
    let b = trimmed.as_bytes();
    (b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || trimmed.is_empty()
        || trimmed == "*"
}

fn is_drive_letter_segment(seg: &str) -> bool {
    let b = seg.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn validate_rule_path_candidate(
    raw_path: &str,
    p_trimmed: &str,
    rid: &str,
    is_info_only: bool,
    rule_line: Option<usize>,
    errors: &mut Vec<RuleValidationError>,
) {
    if is_drive_root_template(p_trimmed) {
        errors.push(rule_err(
            rid,
            "paths",
            format!("Drive root or wildcard root is forbidden: '{}'", raw_path),
            rule_line,
        ));
        return;
    }
    if p_trimmed.starts_with("\\\\") || p_trimmed.starts_with("//") {
        errors.push(rule_err(
            rid,
            "paths",
            format!("UNC or device path prefix is forbidden: '{}'", raw_path),
            rule_line,
        ));
    }
    if p_trimmed.contains("**") {
        errors.push(rule_err(
            rid,
            "paths",
            format!("Recursive '**' wildcard is forbidden: '{}'", raw_path),
            rule_line,
        ));
    }
    if has_path_traversal(raw_path) {
        errors.push(rule_err(
            rid,
            "paths",
            format!("Path traversal ('..') is forbidden: '{}'", raw_path),
            rule_line,
        ));
    }
    if BARE_ENV_ROOTS.contains(&p_trimmed) {
        errors.push(rule_err(
            rid,
            "paths",
            format!(
                "Bare environment root '{}' is forbidden; specify a cache subdirectory",
                raw_path
            ),
            rule_line,
        ));
    }

    let segments: Vec<&str> = p_trimmed.split('\\').filter(|s| !s.is_empty()).collect();

    if !is_info_only {
        // Block wildcards immediately beneath a drive root (`C:\*`, `C:\Win*`) or bare env root
        // (`%USERPROFILE%\*`, `%APPDATA%\*`, `%LOCALAPPDATA%\*`, `%SystemDrive%\*`) (SYS-03).
        if segments.len() >= 2
            && (is_drive_letter_segment(segments[0]) || BARE_ENV_ROOTS.contains(&segments[0]))
            && (segments[1].contains('*') || segments[1].contains('?'))
        {
            errors.push(rule_err(
                rid,
                "paths",
                format!(
                    "Wildcard in top-level root segment is forbidden: '{}'",
                    raw_path
                ),
                rule_line,
            ));
        }

        // Block `%SystemDrive%` templates and system root directories on ANY drive letter
        if segments
            .first()
            .is_some_and(|s| *s == "%systemdrive%" || *s == "%systemroot%" || *s == "%windir%")
        {
            errors.push(rule_err(
                rid,
                "paths",
                format!(
                    "System drive/root template '{}' cannot use action='recycle'",
                    raw_path
                ),
                rule_line,
            ));
        }
        if segments.len() >= 2
            && is_drive_letter_segment(segments[0])
            && PROTECTED_SYSTEM_ROOT_SEGMENTS.contains(&segments[1])
        {
            errors.push(rule_err(
                rid,
                "paths",
                format!(
                    "System directory '{}' cannot use action='recycle' (use action='info')",
                    raw_path
                ),
                rule_line,
            ));
        }
        // Protect `<drive>:\Users`, `<drive>:\Users\<profile>`, `<drive>:\Users\*`,
        // `<drive>:\Users\<profile>\*`, and bare `AppData\{Local,Roaming}` roots.
        if segments.len() >= 2 && is_drive_letter_segment(segments[0]) && segments[1] == "users" {
            let unsafe_users_target = segments.len() <= 3
                || segments[2].contains('*')
                || segments[2].contains('?')
                || (segments.len() == 4
                    && (segments[3].contains('*')
                        || segments[3].contains('?')
                        || segments[3] == "appdata"))
                || (segments.len() == 5
                    && segments[3] == "appdata"
                    && matches!(segments[4], "local" | "roaming" | "locallow" | "*"))
                || (segments.len() == 6
                    && segments[3] == "appdata"
                    && matches!(segments[4], "local" | "roaming" | "locallow")
                    && (segments[5].contains('*') || segments[5].contains('?')));
            if unsafe_users_target {
                errors.push(rule_err(
                    rid,
                    "paths",
                    format!(
                        "User profile or bare AppData root '{}' cannot use action='recycle'",
                        raw_path
                    ),
                    rule_line,
                ));
            }
        }

        for sys in PROTECTED_SYSTEM_PREFIXES {
            if p_trimmed == *sys || p_trimmed.starts_with(&format!("{}\\", sys)) {
                errors.push(rule_err(
                    rid,
                    "paths",
                    format!(
                        "System directory '{}' cannot use action='recycle' (use action='info')",
                        raw_path
                    ),
                    rule_line,
                ));
            }
        }

        // Block user Known Folder roots (`%USERPROFILE%\Documents`, `%USERPROFILE%\Desktop\*`,
        // `C:\Users\Alice\Documents`, etc.) unless targeting a specific nested app cache leaf.
        let known_folder_idx = if segments.first() == Some(&"%userprofile%") {
            Some(1usize)
        } else if segments.len() >= 3
            && is_drive_letter_segment(segments[0])
            && segments[1] == "users"
        {
            Some(3usize)
        } else {
            None
        };
        if let Some(kf_idx) = known_folder_idx {
            if let Some(kf_seg) = segments.get(kf_idx) {
                if USER_KNOWN_FOLDER_SEGMENTS.contains(kf_seg) {
                    let is_bare_or_wildcard_child = segments.len() == kf_idx + 1
                        || (segments.len() == kf_idx + 2
                            && (segments[kf_idx + 1].contains('*')
                                || segments[kf_idx + 1].contains('?')));
                    if is_bare_or_wildcard_child {
                        errors.push(rule_err(
                            rid,
                            "paths",
                            format!(
                                "User Known Folder '{}' cannot be targeted directly or with a broad wildcard",
                                raw_path
                            ),
                            rule_line,
                        ));
                    }
                }
            }
        }
    }

    // Reject auth/session/cookie/credential/save paths
    for forbidden in FORBIDDEN_AUTH_SEGMENTS {
        if segments.contains(forbidden) || p_trimmed.contains(forbidden) {
            errors.push(rule_err(
                rid,
                "paths",
                format!(
                    "Protected auth/session/config path segment '{}' is forbidden in '{}'",
                    forbidden, raw_path
                ),
                rule_line,
            ));
        }
    }
}

/// Validates a parsed `RulePack`, rejecting unsafe paths, globs, system directories,
/// drive roots, auth/cookie paths, and protected extensions.
pub fn validate_rule_pack(pack: &RulePack) -> Vec<RuleValidationError> {
    validate_rule_pack_with_lines(pack, &[])
}

fn validate_rule_pack_with_lines(
    pack: &RulePack,
    rule_lines: &[usize],
) -> Vec<RuleValidationError> {
    let mut errors = Vec::new();
    if pack.name.trim().is_empty() {
        errors.push(rule_err("pack", "name", "Pack name is required", Some(1)));
    }
    if pack.category.trim().is_empty() {
        errors.push(rule_err(
            "pack",
            "category",
            "Pack category is required",
            Some(1),
        ));
    }
    if pack.rules.is_empty() {
        errors.push(rule_err(
            "pack",
            "rules",
            "Rule pack must declare at least one [[rule]]",
            Some(1),
        ));
    }

    for (rule_idx, rule) in pack.rules.iter().enumerate() {
        let rline = rule_lines.get(rule_idx).copied();
        let rid = if rule.id.is_empty() {
            "<missing-id>".to_string()
        } else {
            rule.id.clone()
        };
        if rule.id.trim().is_empty() {
            errors.push(rule_err(rid.clone(), "id", "Rule id is required", rline));
        }
        if rule.app.trim().is_empty() {
            errors.push(rule_err(
                rid.clone(),
                "app",
                "Rule app name is required",
                rline,
            ));
        }
        if !matches!(rule.risk.as_str(), "safe" | "moderate" | "advanced") {
            errors.push(rule_err(
                rid.clone(),
                "risk",
                format!(
                    "Invalid risk '{}'; must be safe|moderate|advanced",
                    rule.risk
                ),
                rline,
            ));
        }
        if !matches!(rule.action.as_str(), "recycle" | "info") {
            errors.push(rule_err(
                rid.clone(),
                "action",
                format!("Invalid action '{}'; must be recycle|info", rule.action),
                rline,
            ));
        }
        if rule.paths.is_empty() {
            errors.push(rule_err(
                rid.clone(),
                "paths",
                "Rule must specify at least one target path",
                rline,
            ));
        }

        let is_info_only = rule.action == "info";

        for raw_path in &rule.paths {
            let p_norm = raw_path.trim().replace('/', "\\").to_lowercase();
            let p_trimmed = p_norm.trim_end_matches('\\');
            validate_rule_path_candidate(
                raw_path,
                p_trimmed,
                &rid,
                is_info_only,
                rline,
                &mut errors,
            );

            // Also validate expanded env-var form so sneaky env vars (e.g., %WINDIR%, %COMSPEC%,
            // %SYSTEMDRIVE%\Windows) cannot bypass static template checks (SYS-03).
            if raw_path.contains('%') {
                if let Some(expanded) = expand_env_vars(raw_path, None) {
                    let exp_norm = expanded.trim().replace('/', "\\").to_lowercase();
                    let exp_trimmed = exp_norm.trim_end_matches('\\');
                    if exp_trimmed != p_trimmed {
                        let before_len = errors.len();
                        validate_rule_path_candidate(
                            raw_path,
                            exp_trimmed,
                            &rid,
                            is_info_only,
                            rline,
                            &mut errors,
                        );
                        // Avoid duplicating identical errors if raw validation already caught it
                        if errors.len() > before_len && before_len > 0 {
                            let mut seen_msgs = std::collections::HashSet::new();
                            errors.retain(|e| {
                                seen_msgs.insert((
                                    e.rule_id.clone(),
                                    e.field.clone(),
                                    e.message.clone(),
                                ))
                            });
                        }
                    }
                }
            }
        }

        for glob in &rule.globs {
            let g_lower = glob.trim().to_lowercase();
            if g_lower.contains("..") {
                errors.push(rule_err(
                    rid.clone(),
                    "globs",
                    format!("Glob traversal is forbidden: '{}'", glob),
                    rline,
                ));
            }
            for ext in PROTECTED_PRO_EXTS
                .iter()
                .chain(PROTECTED_KEYSTORE_EXTS.iter())
                .chain(PROTECTED_VIRTUAL_DISK_EXTS.iter())
            {
                if g_lower.ends_with(ext) {
                    errors.push(rule_err(
                        rid.clone(),
                        "globs",
                        format!("Glob '{}' targets protected extension '{}'", glob, ext),
                        rline,
                    ));
                }
            }
        }
    }

    errors
}

// ============================================================================
// Path template expansion, wildcard segment matching & dry-run execution
// ============================================================================

/// Simple glob matcher supporting `*` and `?` (case-insensitive ASCII).
pub fn glob_matches(pattern: &str, text: &str) -> bool {
    let p: Vec<u8> = pattern.to_ascii_lowercase().into_bytes();
    let t: Vec<u8> = text.to_ascii_lowercase().into_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn expand_env_vars(
    template: &str,
    env_overrides: Option<&HashMap<String, String>>,
) -> Option<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push('%');
            out.push_str(after);
            return Some(out);
        };
        let var_name = &after[..end];
        let val = env_overrides
            .and_then(|m| {
                m.get(var_name)
                    .or_else(|| m.get(&var_name.to_uppercase()))
                    .cloned()
            })
            .or_else(|| env::var(var_name).ok())?;
        if val.trim().is_empty() {
            return None;
        }
        out.push_str(val.trim_end_matches(['\\', '/']));
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

fn is_reparse_point_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0)
        .unwrap_or(true)
}

/// Expands path templates that may contain `*` in intermediate directory segments,
/// strictly refusing to traverse symlinks/junctions at ANY segment (SYS-03).
fn resolve_wildcard_paths(expanded: &str) -> Vec<PathBuf> {
    let unified = expanded.replace('/', "\\");
    if !unified.contains('*') && !unified.contains('?') {
        let p = PathBuf::from(&unified);
        return if p.exists() && !is_reparse_point_path(&p) {
            vec![p]
        } else {
            Vec::new()
        };
    }

    let parts: Vec<&str> = unified.split('\\').collect();
    if parts.is_empty() {
        return Vec::new();
    }

    let mut current: Vec<PathBuf> = if parts[0].ends_with(':') {
        vec![PathBuf::from(format!("{}\\", parts[0]))]
    } else {
        vec![PathBuf::from(parts[0])]
    };

    for seg in &parts[1..] {
        if seg.is_empty() {
            continue;
        }
        let mut next = Vec::new();
        if seg.contains('*') || seg.contains('?') {
            for base in &current {
                let Ok(rd) = fs::read_dir(base) else {
                    continue;
                };
                for entry in rd.flatten() {
                    let ep = entry.path();
                    if is_reparse_point_path(&ep) {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().to_string();
                    if glob_matches(seg, &name) {
                        next.push(ep);
                    }
                }
            }
        } else {
            for base in &current {
                let candidate = base.join(seg);
                if candidate.exists() && !is_reparse_point_path(&candidate) {
                    next.push(candidate);
                }
            }
        }
        current = next;
        if current.is_empty() {
            break;
        }
    }

    current
}

fn is_file_locked(path: &Path) -> bool {
    // Never open with write access during dry-run scans and never hydrate cloud placeholders (SYS-16).
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let attrs = meta.file_attributes();
    if (attrs
        & (FILE_ATTRIBUTE_REPARSE_POINT.0
            | FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0))
        != 0
    {
        return true;
    }

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // Exclusive read-only probe (dwShareMode = 0) detects active read OR write locks without mutating.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_GENERIC_READ,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle != INVALID_HANDLE_VALUE {
        unsafe {
            CloseHandle(handle);
        }
        return false;
    }
    let err = unsafe { GetLastError() };
    err == ERROR_SHARING_VIOLATION || err == ERROR_LOCK_VIOLATION
}

/// Single-pass bounded inspection of a candidate directory for `rules_engine` (B05):
/// simultaneously checks for protected files, forbidden auth segments, and reparse points
/// (fail-closed if unreadable or entry budget exceeded — SYS-03) while aggregating
/// `(total_bytes, newest_mtime, file_count)`.
fn inspect_dir_for_rule(
    dir: &Path,
    rule: &CleanerRule,
    max_entries: usize,
) -> Option<(u64, Option<u64>, u64)> {
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    let mut total_bytes = 0u64;
    let mut newest_mtime: Option<u64> = None;
    let mut file_count = 0u64;

    while let Some(cur) = stack.pop() {
        let rd = fs::read_dir(&cur).ok()?;
        for entry in rd {
            let entry = entry.ok()?;
            seen += 1;
            if seen > max_entries {
                return None;
            }
            let p = entry.path();
            let meta = fs::symlink_metadata(&p).ok()?;
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                return None;
            }
            if is_protected_file(&p, rule) {
                return None;
            }
            if meta.is_dir() {
                stack.push(p);
            } else {
                if let Some(mt) = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                {
                    newest_mtime = Some(newest_mtime.map_or(mt, |prev| prev.max(mt)));
                }
                file_count += 1;
                total_bytes = total_bytes.saturating_add(meta.len());
            }
        }
    }

    let newest_mtime = newest_mtime.or_else(|| {
        fs::symlink_metadata(dir)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
    });
    Some((total_bytes, newest_mtime, file_count))
}

fn is_protected_file(path: &Path, rule: &CleanerRule) -> bool {
    let name_lower = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    for ex in &rule.exclude_names {
        if name_lower == ex.to_lowercase() {
            return true;
        }
    }
    if let Some(ext) = path.extension() {
        let dot_ext = format!(".{}", ext.to_string_lossy().to_lowercase());
        if PROTECTED_PRO_EXTS.contains(&dot_ext.as_str())
            || PROTECTED_KEYSTORE_EXTS.contains(&dot_ext.as_str())
            || PROTECTED_VIRTUAL_DISK_EXTS.contains(&dot_ext.as_str())
            || rule
                .protected_extensions
                .iter()
                .any(|e| e.eq_ignore_ascii_case(&dot_ext))
        {
            return true;
        }
    }
    let norm = normalize_path_lower(&path.to_string_lossy());
    FORBIDDEN_AUTH_SEGMENTS
        .iter()
        .any(|seg| norm.split('\\').any(|s| s == *seg))
}

/// Evaluates a validated `RulePack` into a `CleanerScanReport`.
/// Every `action = "recycle"` path is gated by `safety::check_deletable_with_context`.
pub fn scan_rule_pack(
    pack: &RulePack,
    opts: &CleanerOptions,
    env_overrides: Option<&HashMap<String, String>>,
) -> CleanerScanReport {
    scan_rule_pack_inner(pack, opts, env_overrides, false, None)
}

fn scan_rule_pack_inner(
    pack: &RulePack,
    opts: &CleanerOptions,
    env_overrides: Option<&HashMap<String, String>>,
    is_community: bool,
    data_dir: Option<&Path>,
) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let safety_ctx = SafetyContext::for_data_dir(data_dir);
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut info_items = Vec::new();
    let mut notes = Vec::new();
    let mut locked_skipped = 0usize;
    let mut next_id = 1usize;

    for rule in &pack.rules {
        if let Some(ref notice) = rule.notice {
            if !notes.contains(notice) {
                notes.push(notice.clone());
            }
        }
        let min_age = opts.min_age_days.unwrap_or(rule.min_age_days);
        let is_info = rule.action == "info";

        for raw_path in &rule.paths {
            let Some(expanded) = expand_env_vars(raw_path, env_overrides) else {
                continue;
            };
            let resolved = resolve_wildcard_paths(&expanded);
            for target_dir in resolved {
                let Ok(meta) = fs::symlink_metadata(&target_dir) else {
                    continue;
                };
                if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                    continue;
                }
                let dir_str = target_dir.to_string_lossy().to_string();
                if !scanned_roots.contains(&dir_str) {
                    scanned_roots.push(dir_str.clone());
                }

                if is_info {
                    let (sz, newest_mt, file_count) = if meta.is_dir() {
                        dir_stats_bounded(&target_dir, MAX_RULE_WALK_ENTRIES)
                    } else {
                        let (mt, _, _) = metadata_age_and_last_used(&meta, now_secs);
                        (meta.len(), mt, 1)
                    };
                    if sz == 0 && file_count == 0 {
                        continue;
                    }
                    let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
                    info_items.push(CleanerItem {
                        id: format!("{}-{}", rule.id, next_id),
                        cleaner: pack.category.clone(),
                        subcategory: rule.subcategory.clone(),
                        label: format!("{} ({} files)", rule.app, file_count),
                        path: dir_str,
                        size_bytes: sz,
                        size_mb: bytes_to_mb(sz),
                        age_days,
                        last_used: newest_mt.and_then(unix_secs_to_rfc3339),
                        risk: rule.risk.clone(),
                        preselected: false,
                        action_kind: "info".to_string(),
                        command_preview: rule.command_preview.clone(),
                        requires_admin: rule.requires_admin,
                        info_only: true,
                        reason: rule.reason.clone(),
                        blocked_reason: Some(
                            "Read-only audit: use guided command or OS settings".to_string(),
                        ),
                        model_name: None,
                        is_dir: meta.is_dir(),
                    });
                    next_id += 1;
                    continue;
                }

                if !meta.is_dir() {
                    continue;
                }

                // Walk immediate children (or nested files when globs are specified)
                let Ok(rd) = fs::read_dir(&target_dir) else {
                    continue;
                };
                for entry in rd.flatten() {
                    let fname = entry.file_name().to_string_lossy().to_string();
                    // Apply cheap filename glob filter FIRST before any stat/walk/safety calls (B05).
                    if !rule.globs.is_empty() && !rule.globs.iter().any(|g| glob_matches(g, &fname))
                    {
                        continue;
                    }

                    let p = entry.path();
                    let Ok(emeta) = fs::symlink_metadata(&p) else {
                        continue;
                    };
                    if (emeta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                        continue;
                    }
                    if is_protected_file(&p, rule) {
                        continue;
                    }

                    // Compute size & age (combining protected-file + size/mtime walk for dirs)
                    // and apply cheap min_age filter BEFORE expensive check_deletable_with_context (B05).
                    let (sz, age_days, last_used, is_dir) = if emeta.is_dir() {
                        let Some((s, newest_mt, fc)) =
                            inspect_dir_for_rule(&p, rule, MAX_RULE_WALK_ENTRIES)
                        else {
                            continue;
                        };
                        if s == 0 && fc == 0 {
                            continue;
                        }
                        let age = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
                        if age.unwrap_or(0) < min_age {
                            continue;
                        }
                        (s, age, newest_mt.and_then(unix_secs_to_rfc3339), true)
                    } else {
                        let (_mt, age, lu) = metadata_age_and_last_used(&emeta, now_secs);
                        if age.unwrap_or(0) < min_age {
                            continue;
                        }
                        // Skip locked files gracefully without failing the batch (#44, #47)
                        if is_file_locked(&p) {
                            locked_skipped += 1;
                            continue;
                        }
                        (emeta.len(), age, lu, false)
                    };

                    // Mandatory safety::check_deletable gate (#55 AC3)
                    let blocked = check_deletable_with_context(&p, &safety_ctx)
                        .err()
                        .map(|r| r.message);

                    items.push(CleanerItem {
                        id: format!("{}-{}", rule.id, next_id),
                        cleaner: pack.category.clone(),
                        subcategory: rule.subcategory.clone(),
                        label: format!("{} — {}", rule.app, fname),
                        path: p.to_string_lossy().to_string(),
                        size_bytes: sz,
                        size_mb: bytes_to_mb(sz),
                        age_days,
                        last_used,
                        risk: rule.risk.clone(),
                        preselected: !is_community
                            && rule.risk == "safe"
                            && !rule.requires_admin
                            && blocked.is_none(),
                        action_kind: if is_dir {
                            "recycle_dir".to_string()
                        } else {
                            "recycle_file".to_string()
                        },
                        command_preview: rule.command_preview.clone(),
                        requires_admin: rule.requires_admin,
                        info_only: false,
                        reason: rule.reason.clone(),
                        blocked_reason: blocked,
                        model_name: None,
                        is_dir,
                    });
                    next_id += 1;
                }
            }
        }
    }

    if locked_skipped > 0 {
        notes.push(format!(
            "Skipped {} locked/in-use cache file(s) safely without failing the batch.",
            locked_skipped
        ));
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items
        .iter()
        .filter(|i| !i.info_only && i.blocked_reason.is_none())
        .map(|i| i.size_bytes)
        .sum();

    CleanerScanReport {
        cleaner: pack.category.clone(),
        min_age_days: opts.min_age_days.unwrap_or(0),
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items,
        items,
        notes,
    }
}

/// Validates a TOML rule pack string and optionally runs a dry-run preview (`atlas rules verify`).
pub fn verify_rule_pack_str(
    toml_src: &str,
    env_overrides: Option<&HashMap<String, String>>,
) -> RuleVerifyReport {
    let report = validate_rule_pack_str_only(toml_src);
    if !report.ok {
        return report;
    }
    let Ok((pack, _)) = parse_rule_pack_with_lines(toml_src) else {
        return report;
    };
    let dry_run = scan_rule_pack(&pack, &CleanerOptions::default(), env_overrides);
    RuleVerifyReport {
        dry_run_report: Some(dry_run),
        ..report
    }
}

/// Validates a TOML rule pack string without scanning the host filesystem (`atlas rules validate`).
pub fn validate_rule_pack_str_only(toml_src: &str) -> RuleVerifyReport {
    match parse_rule_pack_with_lines(toml_src) {
        Err(errors) => RuleVerifyReport {
            ok: false,
            pack_name: String::new(),
            category: String::new(),
            rule_count: 0,
            errors,
            dry_run_report: None,
        },
        Ok((pack, rule_lines)) => {
            let errors = validate_rule_pack_with_lines(&pack, &rule_lines);
            RuleVerifyReport {
                ok: errors.is_empty(),
                pack_name: pack.name,
                category: pack.category,
                rule_count: pack.rules.len(),
                errors,
                dry_run_report: None,
            }
        }
    }
}

/// Validates a `.toml` rule pack file on disk without scanning host paths (`atlas rules validate`).
pub fn validate_rule_file_only(path: &Path) -> RuleVerifyReport {
    match fs::read_to_string(path) {
        Ok(content) => validate_rule_pack_str_only(&content),
        Err(e) => RuleVerifyReport {
            ok: false,
            pack_name: String::new(),
            category: String::new(),
            rule_count: 0,
            errors: vec![rule_err(
                "file",
                "path",
                format!("Failed to read '{}': {}", path.display(), e),
                None,
            )],
            dry_run_report: None,
        },
    }
}

/// Validates a `.toml` rule pack file and runs a strictly read-only dry-run match preview
/// sandboxed to `fixture_dir` (`atlas rules test <file.toml> --dir <fixture>`).
pub fn test_rule_file_in_dir(path: &Path, fixture_dir: &Path) -> Result<RuleVerifyReport, String> {
    let meta = fs::symlink_metadata(fixture_dir).map_err(|e| {
        format!(
            "Fixture directory '{}' is inaccessible: {e}",
            fixture_dir.display()
        )
    })?;
    if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        return Err(format!(
            "Fixture directory '{}' is a symlink or reparse point (refusing to follow)",
            fixture_dir.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!(
            "Fixture path '{}' is not a directory",
            fixture_dir.display()
        ));
    }

    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) => {
            return Ok(RuleVerifyReport {
                ok: false,
                pack_name: String::new(),
                category: String::new(),
                rule_count: 0,
                errors: vec![rule_err(
                    "file",
                    "path",
                    format!("Failed to read '{}': {}", path.display(), e),
                    None,
                )],
                dry_run_report: None,
            });
        }
    };

    let (mut pack, rule_lines) = match parse_rule_pack_with_lines(&content) {
        Ok(v) => v,
        Err(errors) => {
            return Ok(RuleVerifyReport {
                ok: false,
                pack_name: String::new(),
                category: String::new(),
                rule_count: 0,
                errors,
                dry_run_report: None,
            });
        }
    };
    let errors = validate_rule_pack_with_lines(&pack, &rule_lines);
    if !errors.is_empty() {
        return Ok(RuleVerifyReport {
            ok: false,
            pack_name: pack.name,
            category: pack.category,
            rule_count: pack.rules.len(),
            errors,
            dry_run_report: None,
        });
    }

    let fixture_str = fixture_dir.to_string_lossy().to_string();
    let fixture_norm = normalize_path_lower(&fixture_str);
    let mut env_overrides = HashMap::new();
    for key in [
        "LOCALAPPDATA",
        "APPDATA",
        "USERPROFILE",
        "TEMP",
        "TMP",
        "PROGRAMDATA",
    ] {
        env_overrides.insert(key.to_string(), fixture_str.clone());
    }

    // Filter out any literal rule paths that resolve outside `fixture_dir` so host drives are never scanned.
    for rule in &mut pack.rules {
        rule.paths.retain(|raw_p| {
            let Some(exp) = expand_env_vars(raw_p, Some(&env_overrides)) else {
                return false;
            };
            let norm = normalize_path_lower(&exp);
            norm == fixture_norm || norm.starts_with(&format!("{}\\", fixture_norm))
        });
    }

    let dry_run = scan_rule_pack(&pack, &CleanerOptions::default(), Some(&env_overrides));
    Ok(RuleVerifyReport {
        ok: true,
        pack_name: pack.name,
        category: pack.category,
        rule_count: pack.rules.len(),
        errors: Vec::new(),
        dry_run_report: Some(dry_run),
    })
}

/// Validates a `.toml` rule pack file on disk (`atlas rules verify <file.toml>`).
pub fn verify_rule_file(path: &Path) -> RuleVerifyReport {
    match fs::read_to_string(path) {
        Ok(content) => verify_rule_pack_str(&content, None),
        Err(e) => RuleVerifyReport {
            ok: false,
            pack_name: String::new(),
            category: String::new(),
            rule_count: 0,
            errors: vec![rule_err(
                "file",
                "path",
                format!("Failed to read '{}': {}", path.display(), e),
                None,
            )],
            dry_run_report: None,
        },
    }
}

/// Loads all valid community rule packs from `<data_dir>/rules.d/*.toml`.
pub fn load_community_rule_packs(rules_dir: Option<&Path>) -> Vec<RulePack> {
    let dir = rules_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| resolve_data_dir_path(false).join("rules.d"));
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut packs = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension()
            .map(|e| e.eq_ignore_ascii_case("toml"))
            .unwrap_or(false)
        {
            if let Ok(src) = fs::read_to_string(&p) {
                if let Ok(pack) = parse_rule_pack(&src) {
                    if validate_rule_pack(&pack).is_empty() {
                        packs.push(pack);
                    }
                }
            }
        }
    }
    packs
}

// ============================================================================
// Built-in declarative TOML rule packs (#40, #43, #44, #47, #64)
// ============================================================================

/// Issue #40: IDE & mobile SDK bloat cleaner (Visual Studio, JetBrains, Gradle, Android SDK).
pub const BUILTIN_IDE_SDK_PACK: &str = r#"
[pack]
name = "ide-mobile-sdk"
category = "ide_sdk"
description = "Safe IDE and mobile SDK cache cleaner (Visual Studio, JetBrains, Gradle, Android SDK)"

[[rule]]
id = "IDE-VS-CACHE"
app = "Visual Studio"
subcategory = "visual_studio_cache"
paths = [
  "%LOCALAPPDATA%\\Microsoft\\VisualStudio\\*\\ComponentModelCache",
  "%LOCALAPPDATA%\\Microsoft\\VisualStudio\\*\\ImageLibrary",
  "%LOCALAPPDATA%\\Microsoft\\VisualStudio\\*\\MEFCacheBackup"
]
min_age_days = 7
risk = "safe"
action = "recycle"
exclude_names = ["Settings", "Extensions"]
reason = "Visual Studio regenerable MEF/component cache (IDE settings and extensions untouched)"

[[rule]]
id = "IDE-JETBRAINS-CACHE"
app = "JetBrains IDEs"
subcategory = "jetbrains_cache"
paths = [
  "%LOCALAPPDATA%\\JetBrains\\*\\caches",
  "%LOCALAPPDATA%\\JetBrains\\*\\log",
  "%LOCALAPPDATA%\\JetBrains\\*\\tmp"
]
min_age_days = 14
risk = "safe"
action = "recycle"
exclude_names = ["options", "keymaps", "plugins", "codestyles"]
reason = "JetBrains regenerable index/log cache (configs, keymaps, and plugins untouched)"

[[rule]]
id = "IDE-GRADLE-WRAPPER"
app = "Gradle Wrapper"
subcategory = "gradle_wrapper_dists"
paths = [
  "%USERPROFILE%\\.gradle\\wrapper\\dists",
  "%USERPROFILE%\\.gradle\\daemon"
]
min_age_days = 30
risk = "moderate"
action = "recycle"
reason = "Old Gradle wrapper distributions and daemon logs (re-downloaded on demand)"

[[rule]]
id = "IDE-ANDROID-SDK"
app = "Android SDK"
subcategory = "android_sdk_cache"
paths = [
  "%LOCALAPPDATA%\\Android\\Sdk\\.temp",
  "%LOCALAPPDATA%\\Android\\Sdk\\.downloadIntermediates",
  "%USERPROFILE%\\.android\\cache",
  "%USERPROFILE%\\.android\\build-cache"
]
min_age_days = 14
risk = "safe"
action = "recycle"
protected_extensions = [".jks", ".keystore"]
exclude_names = ["debug.keystore", "avd"]
reason = "Android SDK download/build cache (signing keystores and AVDs strictly protected)"
"#;

/// Issue #43: Cinema 4D, Houdini & DaVinci Resolve render/sim/proxy caches.
pub const BUILTIN_CREATIVE_3D_PACK: &str = r#"
[pack]
name = "creative-3d-vfx"
category = "creative_caches"
description = "DaVinci Resolve CacheClip/ProxyMedia and Cinema 4D / Houdini render and sim caches"

[[rule]]
id = "VFX-DAVINCI"
app = "DaVinci Resolve"
subcategory = "davinci_cache"
paths = [
  "%APPDATA%\\Blackmagic Design\\DaVinci Resolve\\Support\\CacheClip",
  "%LOCALAPPDATA%\\Blackmagic Design\\DaVinci Resolve\\CacheClip",
  "%USERPROFILE%\\Videos\\CacheClip",
  "%USERPROFILE%\\Videos\\ProxyMedia"
]
min_age_days = 14
risk = "moderate"
action = "recycle"
protected_extensions = [".drp", ".mov", ".mp4", ".braw", ".r3d"]
reason = "DaVinci Resolve regenerable CacheClip/ProxyMedia (project .drp and raw footage protected)"

[[rule]]
id = "VFX-C4D"
app = "Cinema 4D"
subcategory = "cinema4d_cache"
paths = [
  "%APPDATA%\\MAXON\\*\\cache",
  "%LOCALAPPDATA%\\MAXON\\*\\cache",
  "%APPDATA%\\Maxon\\*\\cache"
]
min_age_days = 14
risk = "moderate"
action = "recycle"
protected_extensions = [".c4d"]
reason = "Cinema 4D render/texture cache (master .c4d projects strictly protected)"

[[rule]]
id = "VFX-HOUDINI"
app = "Houdini"
subcategory = "houdini_cache"
paths = [
  "%LOCALAPPDATA%\\Temp\\houdini_temp",
  "%USERPROFILE%\\Documents\\houdini*\\cache"
]
min_age_days = 14
risk = "moderate"
action = "recycle"
protected_extensions = [".hip", ".hiplc", ".hipnc"]
reason = "Houdini simulation/temp cache (master .hip/.hiplc/.hipnc scenes strictly protected)"
"#;

/// Issue #44: Safe Electron desktop app cache cleaner (Figma, Discord, Slack, Teams, VS Code).
pub const BUILTIN_ELECTRON_PACK: &str = r#"
[pack]
name = "electron-desktop-apps"
category = "electron"
description = "Safe Chromium cache cleaner for Figma, Discord, Slack, Teams, and VS Code (never logs users out)"

[[rule]]
id = "ELC-FIGMA"
app = "Figma"
subcategory = "electron_figma"
paths = [
  "%APPDATA%\\Figma\\Cache",
  "%APPDATA%\\Figma\\Code Cache",
  "%APPDATA%\\Figma\\GPUCache",
  "%APPDATA%\\Figma\\DawnCache",
  "%APPDATA%\\Figma\\Crashpad\\reports"
]
min_age_days = 7
risk = "safe"
action = "recycle"
exclude_names = ["Cookies", "Local Storage", "Session Storage", "IndexedDB", "Preferences"]
reason = "Figma regenerable Chromium cache (sessions, cookies, and auth tokens untouched)"

[[rule]]
id = "ELC-DISCORD"
app = "Discord"
subcategory = "electron_discord"
paths = [
  "%APPDATA%\\discord\\Cache",
  "%APPDATA%\\discord\\Code Cache",
  "%APPDATA%\\discord\\GPUCache",
  "%APPDATA%\\discord\\DawnCache",
  "%APPDATA%\\discord\\Crashpad\\reports"
]
min_age_days = 7
risk = "safe"
action = "recycle"
exclude_names = ["Cookies", "Local Storage", "Session Storage", "IndexedDB", "Preferences"]
reason = "Discord regenerable Chromium cache (login sessions and tokens untouched)"

[[rule]]
id = "ELC-SLACK"
app = "Slack"
subcategory = "electron_slack"
paths = [
  "%APPDATA%\\Slack\\Cache",
  "%APPDATA%\\Slack\\Code Cache",
  "%APPDATA%\\Slack\\GPUCache",
  "%APPDATA%\\Slack\\DawnCache",
  "%APPDATA%\\Slack\\Crashpad\\reports"
]
min_age_days = 7
risk = "safe"
action = "recycle"
exclude_names = ["Cookies", "Local Storage", "Session Storage", "IndexedDB", "Preferences"]
reason = "Slack regenerable Chromium cache (workspace logins untouched)"

[[rule]]
id = "ELC-TEAMS"
app = "Microsoft Teams"
subcategory = "electron_teams"
paths = [
  "%APPDATA%\\Microsoft\\Teams\\Cache",
  "%APPDATA%\\Microsoft\\Teams\\Code Cache",
  "%APPDATA%\\Microsoft\\Teams\\GPUCache",
  "%APPDATA%\\Microsoft\\Teams\\DawnCache",
  "%LOCALAPPDATA%\\Packages\\MSTeams_8wekyb3d8bbwe\\LocalCache\\Microsoft\\MSTeams\\EBWebView\\Default\\Cache",
  "%LOCALAPPDATA%\\Packages\\MSTeams_8wekyb3d8bbwe\\LocalCache\\Microsoft\\MSTeams\\EBWebView\\Default\\Code Cache",
  "%LOCALAPPDATA%\\Packages\\MSTeams_8wekyb3d8bbwe\\LocalCache\\Microsoft\\MSTeams\\EBWebView\\Default\\GPUCache"
]
min_age_days = 7
risk = "safe"
action = "recycle"
exclude_names = ["Cookies", "Local Storage", "Session Storage", "IndexedDB", "Preferences"]
reason = "Microsoft Teams regenerable cache (sign-in sessions untouched)"

[[rule]]
id = "ELC-VSCODE"
app = "VS Code"
subcategory = "electron_vscode"
paths = [
  "%APPDATA%\\Code\\Cache",
  "%APPDATA%\\Code\\CachedData",
  "%APPDATA%\\Code\\CachedExtensionVSIXs",
  "%APPDATA%\\Code\\Code Cache",
  "%APPDATA%\\Code\\GPUCache",
  "%APPDATA%\\Code\\DawnCache",
  "%APPDATA%\\Code\\Crashpad\\reports"
]
min_age_days = 7
risk = "safe"
action = "recycle"
exclude_names = ["Cookies", "Local Storage", "Session Storage", "IndexedDB", "Preferences", "User"]
reason = "VS Code regenerable cache (User settings, keybindings, and extensions untouched)"
"#;

/// Issue #47: GPU shader cache & extracted driver installer cleaner (NVIDIA, AMD, Intel, DirectX).
pub const BUILTIN_GPU_SHADERS_PACK: &str = r#"
[pack]
name = "gpu-shaders-installers"
category = "gpu_shaders"
description = "NVIDIA, AMD, Intel, and DirectX shader caches plus extracted GPU driver installers"

[[rule]]
id = "GPU-NVIDIA-SHADER"
app = "NVIDIA Shader Cache"
subcategory = "nvidia_shader_cache"
paths = [
  "%LOCALAPPDATA%\\NVIDIA\\DXCache",
  "%LOCALAPPDATA%\\NVIDIA\\GLCache",
  "%LOCALAPPDATA%\\NVIDIA Corporation\\NV_Cache"
]
min_age_days = 7
risk = "safe"
action = "recycle"
notice = "Shader rebuild notice: games will rebuild compiled shaders once on next launch."
reason = "NVIDIA compiled shader cache (rebuilt automatically on next game launch)"

[[rule]]
id = "GPU-NVIDIA-INSTALLER"
app = "NVIDIA Driver Installer"
subcategory = "nvidia_installer"
paths = ["C:\\NVIDIA"]
min_age_days = 7
risk = "safe"
action = "recycle"
reason = "Extracted NVIDIA driver installer leftovers (already installed)"

[[rule]]
id = "GPU-AMD-SHADER"
app = "AMD Shader Cache"
subcategory = "amd_shader_cache"
paths = [
  "%LOCALAPPDATA%\\AMD\\DxCache",
  "%LOCALAPPDATA%\\AMD\\GLCache",
  "%LOCALAPPDATA%\\AMD\\VkCache"
]
min_age_days = 7
risk = "safe"
action = "recycle"
notice = "Shader rebuild notice: games will rebuild compiled shaders once on next launch."
reason = "AMD compiled shader cache (rebuilt automatically on next game launch)"

[[rule]]
id = "GPU-AMD-INSTALLER"
app = "AMD Driver Installer"
subcategory = "amd_installer"
paths = ["C:\\AMD"]
min_age_days = 7
risk = "safe"
action = "recycle"
reason = "Extracted AMD driver installer leftovers (already installed)"

[[rule]]
id = "GPU-INTEL-SHADER"
app = "Intel Shader Cache"
subcategory = "intel_shader_cache"
paths = ["%LOCALAPPDATA%\\Intel\\ShaderCache"]
min_age_days = 7
risk = "safe"
action = "recycle"
notice = "Shader rebuild notice: games will rebuild compiled shaders once on next launch."
reason = "Intel GPU shader cache (rebuilt automatically on next launch)"

[[rule]]
id = "GPU-DX-SHADER"
app = "DirectX Shader Cache"
subcategory = "directx_shader_cache"
paths = ["%LOCALAPPDATA%\\D3DSCache"]
min_age_days = 7
risk = "safe"
action = "recycle"
notice = "Shader rebuild notice: games will rebuild compiled shaders once on next launch."
reason = "DirectX system shader cache (rebuilt automatically on next launch)"
"#;

/// Issue #64: Xbox App, Microsoft Store (read-only audit), Epic, Battle.net, Riot, EA & Ubisoft caches.
pub const BUILTIN_GAMING_LAUNCHERS_PACK: &str = r#"
[pack]
name = "gaming-launchers"
category = "gaming_launchers"
description = "Read-only Xbox/WindowsApps audit plus user-writable launcher caches for Epic, Battle.net, Riot, EA, Ubisoft"

[[rule]]
id = "GAME-XBOX-AUDIT"
app = "Xbox Games / WindowsApps"
subcategory = "xbox_msstore_audit"
paths = [
  "C:\\XboxGames",
  "C:\\Program Files\\WindowsApps"
]
min_age_days = 0
risk = "advanced"
action = "info"
requires_admin = true
command_preview = "Get-AppxPackage | Where-Object { $_.IsFramework -eq $false } | Select-Object Name, PackageFullName"
reason = "Permission-protected Xbox/Microsoft Store game packages (read-only audit; uninstall via Settings > Installed Apps or Remove-AppxPackage)"

[[rule]]
id = "GAME-EPIC-CACHE"
app = "Epic Games Launcher"
subcategory = "epic_cache"
paths = [
  "%LOCALAPPDATA%\\EpicGamesLauncher\\Saved\\webcache",
  "%LOCALAPPDATA%\\EpicGamesLauncher\\Saved\\webcache_4430",
  "%LOCALAPPDATA%\\EpicGamesLauncher\\Saved\\Logs"
]
min_age_days = 7
risk = "safe"
action = "recycle"
exclude_names = ["Config", "SaveGames"]
reason = "Epic Games Launcher webcache and logs (installed games and saves untouched)"

[[rule]]
id = "GAME-BNET-CACHE"
app = "Battle.net"
subcategory = "battlenet_cache"
paths = [
  "%LOCALAPPDATA%\\Battle.net\\Cache",
  "%APPDATA%\\Battle.net\\Logs"
]
min_age_days = 7
risk = "safe"
action = "recycle"
reason = "Battle.net launcher cache and logs (games and sessions untouched)"

[[rule]]
id = "GAME-RIOT-CACHE"
app = "Riot Client"
subcategory = "riot_cache"
paths = [
  "%LOCALAPPDATA%\\Riot Games\\Riot Client\\Logs",
  "%LOCALAPPDATA%\\Riot Games\\Riot Client\\Cache"
]
min_age_days = 7
risk = "safe"
action = "recycle"
exclude_names = ["Config", "Data"]
reason = "Riot Client logs and cache (game installs and login data untouched)"

[[rule]]
id = "GAME-EA-CACHE"
app = "EA App"
subcategory = "ea_cache"
paths = [
  "%LOCALAPPDATA%\\Electronic Arts\\EA Desktop\\Cache",
  "%LOCALAPPDATA%\\Electronic Arts\\EA Desktop\\Logs"
]
min_age_days = 7
risk = "safe"
action = "recycle"
reason = "EA App launcher cache and logs (game installs and saves untouched)"

[[rule]]
id = "GAME-UBISOFT-CACHE"
app = "Ubisoft Connect"
subcategory = "ubisoft_cache"
paths = [
  "%LOCALAPPDATA%\\Ubisoft Game Launcher\\cache",
  "%LOCALAPPDATA%\\Ubisoft Game Launcher\\logs"
]
min_age_days = 7
risk = "safe"
action = "recycle"
exclude_names = ["savegames"]
reason = "Ubisoft Connect launcher cache and logs (savegames and installs untouched)"
"#;

pub fn builtin_rule_packs() -> Vec<RulePack> {
    [
        BUILTIN_IDE_SDK_PACK,
        BUILTIN_CREATIVE_3D_PACK,
        BUILTIN_ELECTRON_PACK,
        BUILTIN_GPU_SHADERS_PACK,
        BUILTIN_GAMING_LAUNCHERS_PACK,
    ]
    .iter()
    .filter_map(|src| parse_rule_pack(src).ok())
    .collect()
}

pub fn scan_builtin_pack(pack_src: &str, opts: &CleanerOptions) -> CleanerScanReport {
    scan_builtin_pack_with_data_dir(pack_src, opts, None)
}

/// Data-dir-aware variant of [`scan_builtin_pack`] so `SafetyContext` uses the active `data_dir` (A34).
pub fn scan_builtin_pack_with_data_dir(
    pack_src: &str,
    opts: &CleanerOptions,
    data_dir: Option<&Path>,
) -> CleanerScanReport {
    match parse_rule_pack(pack_src) {
        Ok(pack) => scan_rule_pack_inner(&pack, opts, None, false, data_dir),
        Err(_) => CleanerScanReport {
            cleaner: "rules".to_string(),
            min_age_days: opts.min_age_days.unwrap_or(0),
            scanned_roots: Vec::new(),
            total_cleanable_bytes: 0,
            total_cleanable_mb: 0.0,
            item_count: 0,
            info_items: Vec::new(),
            items: Vec::new(),
            notes: vec!["Failed to parse built-in rule pack".to_string()],
        },
    }
}

pub fn scan_community_rules(opts: &CleanerOptions) -> Vec<CleanerScanReport> {
    scan_community_rules_with_data_dir(
        opts,
        &resolve_data_dir_path(crate::paths::is_portable_mode()),
    )
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommunityPackSummary {
    pub file_name: String,
    pub name: String,
    pub rule_count: usize,
    pub target_summary: Vec<String>,
    pub signature_status: String,
    pub publisher_pubkey_hex: Option<String>,
    pub fingerprint_blake3: String,
    pub trusted: bool,
    pub dry_run_only: bool,
}

/// Lists all valid community rule packs in `<data_dir>/rules.d/*.toml` with Ed25519 trust metadata.
pub fn list_community_rule_packs(data_dir: &Path) -> Vec<CommunityPackSummary> {
    let dir = data_dir.join("rules.d");
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if !p
            .extension()
            .map(|e| e.eq_ignore_ascii_case("toml"))
            .unwrap_or(false)
        {
            continue;
        }
        let Ok(raw_bytes) = fs::read(&p) else {
            continue;
        };
        let Ok(src) = std::str::from_utf8(&raw_bytes) else {
            continue;
        };
        let Ok(pack) = parse_rule_pack(src) else {
            continue;
        };
        if !validate_rule_pack(&pack).is_empty() {
            continue;
        }
        let ver =
            crate::cleaners::rule_signing::verify_pack_file_signature(&p, &raw_bytes, data_dir);
        let trusted = ver.status.is_verified();
        let target_summary: Vec<String> = pack
            .rules
            .iter()
            .flat_map(|r| r.paths.iter().cloned())
            .take(12)
            .collect();
        out.push(CommunityPackSummary {
            file_name: entry.file_name().to_string_lossy().to_string(),
            name: pack.name,
            rule_count: pack.rules.len(),
            target_summary,
            signature_status: ver.status.as_str().to_string(),
            publisher_pubkey_hex: ver.publisher_pubkey_hex,
            fingerprint_blake3: ver.fingerprint_blake3,
            trusted,
            dry_run_only: !trusted,
        });
    }
    out.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    out
}

/// Scans community rule packs in `<data_dir>/rules.d/*.toml`, enforcing Ed25519 trust policy:
/// unsigned, untrusted, or tampered packs NEVER auto-preselect and remain strictly dry-run-only.
pub fn scan_community_rules_with_data_dir(
    opts: &CleanerOptions,
    data_dir: &Path,
) -> Vec<CleanerScanReport> {
    let dir = data_dir.join("rules.d");
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut reports = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if !p
            .extension()
            .map(|e| e.eq_ignore_ascii_case("toml"))
            .unwrap_or(false)
        {
            continue;
        }
        let Ok(raw_bytes) = fs::read(&p) else {
            continue;
        };
        let Ok(src) = std::str::from_utf8(&raw_bytes) else {
            continue;
        };
        let Ok(pack) = parse_rule_pack(src) else {
            continue;
        };
        if !validate_rule_pack(&pack).is_empty() {
            continue;
        }
        let ver =
            crate::cleaners::rule_signing::verify_pack_file_signature(&p, &raw_bytes, data_dir);
        let mut rep = scan_rule_pack_inner(&pack, opts, None, true, Some(data_dir));
        if !ver.status.is_verified() {
            enforce_dry_run_only_report(&mut rep, ver.status.as_str());
        }
        reports.push(rep);
    }
    reports
}

/// Forces all items in an unverified community pack report to `preselected = false` and
/// `info_only = true` (`action_kind = "info"`), zeroing cleanable totals.
pub fn enforce_dry_run_only_report(report: &mut CleanerScanReport, sig_status: &str) {
    for item in &mut report.items {
        item.preselected = false;
        item.info_only = true;
        item.action_kind = "info".to_string();
        item.blocked_reason = Some(format!(
            "Unverified community rule pack ({sig_status}): dry-run only until publisher is trusted."
        ));
    }
    report.total_cleanable_bytes = 0;
    report.total_cleanable_mb = 0.0;
    report.notes.push(format!(
        "Pack signature status '{sig_status}': items kept dry-run-only (preselected=false, info_only=true)."
    ));
}

#[cfg(test)]
mod signing_tests {
    use super::*;

    #[test]
    fn unsigned_community_pack_forces_dry_run_and_never_preselects() {
        let dir = std::env::temp_dir().join(format!(
            "atlas_comm_rule_sig_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let rules_dir = dir.join("rules.d");
        let cache_dir = dir.join("DummyAppCache");
        fs::create_dir_all(&rules_dir).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();
        fs::write(cache_dir.join("old.tmp"), b"stale cache").unwrap();

        let pack_src = format!(
            "[pack]\nname = \"unsigned-demo\"\ncategory = \"community_demo\"\n\n[[rule]]\nid = \"CD-1\"\napp = \"Dummy\"\nsubcategory = \"dummy\"\npaths = [\"{}\"]\nmin_age_days = 0\nrisk = \"safe\"\naction = \"recycle\"\nreason = \"test\"\n",
            cache_dir.to_string_lossy().replace('\\', "\\\\")
        );
        fs::write(rules_dir.join("unsigned.toml"), &pack_src).unwrap();

        let list = list_community_rule_packs(&dir);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].signature_status, "unsigned");
        assert!(!list[0].trusted);
        assert!(list[0].dry_run_only);

        let reports = scan_community_rules_with_data_dir(&CleanerOptions::default(), &dir);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].total_cleanable_bytes, 0);
        for item in &reports[0].items {
            assert!(!item.preselected);
            assert!(item.info_only);
            assert_eq!(item.action_kind, "info");
        }

        let _ = fs::remove_dir_all(&dir);
    }
}

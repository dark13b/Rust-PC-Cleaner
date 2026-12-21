//! Safe `winapp2.ini` -> ATLAS `rules.d/*.toml` importer.
//!
//! Strictly rejects any entry touching:
//! - Registry keys (`RegKey*` entries are never converted or executed)
//! - `FORBIDDEN_AUTH_SEGMENTS` (cookies, tokens, sessions, saved games, keystores, etc.)
//! - `PROTECTED_SYSTEM_PREFIXES` / `BARE_ENV_ROOTS` / drive roots / traversal / protected extensions
//!
//! Every candidate rule is validated directly through `rules_engine::validate_rule_pack`.

use crate::cleaners::rules_engine::{validate_rule_pack, CleanerRule, RulePack};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportedWinapp2Rule {
    pub id: String,
    pub app: String,
    pub paths: Vec<String>,
    pub globs: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RejectedWinapp2Rule {
    pub section: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Winapp2ImportReport {
    pub ok: bool,
    pub dry_run: bool,
    pub pack_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_path: Option<String>,
    pub imported_count: usize,
    pub rejected_count: usize,
    pub skipped_regkeys_count: usize,
    pub toml_preview: String,
    pub imported_rules: Vec<ImportedWinapp2Rule>,
    pub rejected_rules: Vec<RejectedWinapp2Rule>,
}

fn sanitize_id(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "imported-rule".to_string()
    } else {
        trimmed.to_string()
    }
}

fn escape_toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_toml_array(items: &[String]) -> String {
    let parts: Vec<String> = items.iter().map(|s| escape_toml_str(s)).collect();
    format!("[{}]", parts.join(", "))
}

/// Renders a `RulePack` into valid TOML consumable by `rules_engine::parse_rule_pack`.
pub fn render_rule_pack_toml(pack: &RulePack) -> String {
    let mut lines = Vec::new();
    lines.push("[pack]".to_string());
    lines.push(format!("name = {}", escape_toml_str(&pack.name)));
    lines.push(format!("category = {}", escape_toml_str(&pack.category)));
    lines.push(format!(
        "description = {}",
        escape_toml_str(&pack.description)
    ));

    for rule in &pack.rules {
        lines.push(String::new());
        lines.push("[[rule]]".to_string());
        lines.push(format!("id = {}", escape_toml_str(&rule.id)));
        lines.push(format!("app = {}", escape_toml_str(&rule.app)));
        lines.push(format!(
            "subcategory = {}",
            escape_toml_str(&rule.subcategory)
        ));
        lines.push(format!("paths = {}", format_toml_array(&rule.paths)));
        lines.push(format!("globs = {}", format_toml_array(&rule.globs)));
        lines.push(format!("min_age_days = {}", rule.min_age_days));
        lines.push(format!("risk = {}", escape_toml_str(&rule.risk)));
        lines.push(format!("action = {}", escape_toml_str(&rule.action)));
        lines.push(format!("requires_admin = {}", rule.requires_admin));
        if !rule.exclude_names.is_empty() {
            lines.push(format!(
                "exclude_names = {}",
                format_toml_array(&rule.exclude_names)
            ));
        }
        lines.push(format!("reason = {}", escape_toml_str(&rule.reason)));
        if let Some(ref notice) = rule.notice {
            lines.push(format!("notice = {}", escape_toml_str(notice)));
        }
    }

    lines.push(String::new());
    lines.join("\n")
}

struct IniSection {
    name: String,
    entries: Vec<(String, String)>,
}

fn parse_winapp2_sections(src: &str) -> Vec<IniSection> {
    let mut sections: Vec<IniSection> = Vec::new();
    let mut current: Option<IniSection> = None;

    for raw in src.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if let Some(sec) = current.take() {
                sections.push(sec);
            }
            current = Some(IniSection {
                name: inner.trim().trim_end_matches('*').trim().to_string(),
                entries: Vec::new(),
            });
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if let Some(ref mut sec) = current {
                sec.entries
                    .push((k.trim().to_string(), v.trim().to_string()));
            }
        }
    }
    if let Some(sec) = current {
        sections.push(sec);
    }
    sections
}

fn parse_filekey_value(val: &str) -> Option<(String, Vec<String>)> {
    let mut parts = val.split('|');
    let raw_path = parts.next()?.trim();
    if raw_path.is_empty() {
        return None;
    }
    let pattern = parts.next().map(str::trim).unwrap_or("*.*");
    let globs: Vec<String> = pattern
        .split(';')
        .map(str::trim)
        .filter(|g| !g.is_empty() && *g != "*.*" && *g != "*")
        .map(str::to_string)
        .collect();
    Some((raw_path.to_string(), globs))
}

/// Contract-aligned `winapp2.ini` importer.
///
/// Always drops `RegKey*` entries and validates every candidate rule through
/// `rules_engine::validate_rule_pack`. Writes `<data_dir>/rules.d/<pack_name>.toml`
/// only when `save_to_data_dir` is `Some` and at least one valid rule survived.
pub fn import_winapp2_ini(
    ini_content: &str,
    pack_name: &str,
    save_to_data_dir: Option<&Path>,
) -> Result<Winapp2ImportReport, String> {
    let clean_pack_name = if pack_name.trim().is_empty() {
        "winapp2-imported"
    } else {
        pack_name.trim()
    };
    let sections = parse_winapp2_sections(ini_content);
    let mut accepted_rules = Vec::new();
    let mut imported_rules = Vec::new();
    let mut rejected_rules = Vec::new();
    let mut skipped_regkeys_count = 0usize;

    for sec in sections {
        let mut has_regkey = false;
        let mut exclude_names = Vec::new();
        let mut warning: Option<String> = None;

        for (k, v) in &sec.entries {
            let kl = k.to_ascii_lowercase();
            if kl.starts_with("regkey") {
                has_regkey = true;
                skipped_regkeys_count += 1;
                rejected_rules.push(RejectedWinapp2Rule {
                    section: sec.name.clone(),
                    reason: format!(
                        "Registry key '{k}' rejected (ATLAS never cleans registry keys)"
                    ),
                });
            } else if kl.starts_with("excludekey") {
                if let Some(last) = v.split('|').nth(2) {
                    let trimmed = last.trim();
                    if !trimmed.is_empty() {
                        exclude_names.push(trimmed.to_string());
                    }
                }
            } else if kl == "warning" && !v.is_empty() {
                warning = Some(v.clone());
            }
        }

        if has_regkey {
            rejected_rules.push(RejectedWinapp2Rule {
                section: sec.name.clone(),
                reason: "Section rejected because it contains RegKey entries".to_string(),
            });
            continue;
        }

        let sec_slug = sanitize_id(&sec.name);
        let mut key_idx = 0usize;
        for (k, v) in &sec.entries {
            if !k.to_ascii_lowercase().starts_with("filekey") {
                continue;
            }
            key_idx += 1;
            let Some((raw_path, globs)) = parse_filekey_value(v) else {
                rejected_rules.push(RejectedWinapp2Rule {
                    section: sec.name.clone(),
                    reason: format!("Malformed {k}: missing target path"),
                });
                continue;
            };

            let candidate = CleanerRule {
                id: format!("winapp2-{}-{}", sec_slug, key_idx),
                app: sec.name.clone(),
                subcategory: "winapp2_imported".to_string(),
                paths: vec![raw_path.clone()],
                globs: globs.clone(),
                min_age_days: 7,
                risk: "moderate".to_string(),
                action: "recycle".to_string(),
                requires_admin: false,
                protected_extensions: Vec::new(),
                exclude_names: exclude_names.clone(),
                reason: format!("Imported from winapp2.ini section '{}'", sec.name),
                notice: warning.clone(),
                command_preview: None,
            };

            let probe_pack = RulePack {
                name: clean_pack_name.to_string(),
                category: "community_rules".to_string(),
                description: "Imported from winapp2.ini (strictly validated)".to_string(),
                rules: vec![candidate.clone()],
            };
            let errs = validate_rule_pack(&probe_pack);
            if errs.is_empty() {
                imported_rules.push(ImportedWinapp2Rule {
                    id: candidate.id.clone(),
                    app: candidate.app.clone(),
                    paths: candidate.paths.clone(),
                    globs: candidate.globs.clone(),
                });
                accepted_rules.push(candidate);
            } else {
                let reason = errs
                    .into_iter()
                    .map(|e| e.message)
                    .collect::<Vec<_>>()
                    .join("; ");
                rejected_rules.push(RejectedWinapp2Rule {
                    section: sec.name.clone(),
                    reason,
                });
            }
        }
    }

    let pack = RulePack {
        name: clean_pack_name.to_string(),
        category: "community_rules".to_string(),
        description: "Imported from winapp2.ini with ATLAS rules_engine validation".to_string(),
        rules: accepted_rules,
    };
    let toml_preview = render_rule_pack_toml(&pack);
    let mut saved_path: Option<String> = None;
    let dry_run = save_to_data_dir.is_none();

    if let Some(data_dir) = save_to_data_dir {
        if !pack.rules.is_empty() {
            let errs = validate_rule_pack(&pack);
            if !errs.is_empty() {
                return Err(format!(
                    "Refusing to save invalid rule pack: {}",
                    errs[0].message
                ));
            }
            let rules_dir = data_dir.join("rules.d");
            fs::create_dir_all(&rules_dir).map_err(|e| e.to_string())?;
            let slug = sanitize_id(clean_pack_name);
            let target: PathBuf = rules_dir.join(format!("{slug}.toml"));
            fs::write(&target, &toml_preview)
                .map_err(|e| format!("Failed to write '{}': {e}", target.display()))?;
            saved_path = Some(target.to_string_lossy().to_string());
        }
    }

    Ok(Winapp2ImportReport {
        ok: true,
        dry_run,
        pack_name: clean_pack_name.to_string(),
        saved_path,
        imported_count: imported_rules.len(),
        rejected_count: rejected_rules.len(),
        skipped_regkeys_count,
        toml_preview,
        imported_rules,
        rejected_rules,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaners::rules_engine::parse_rule_pack;

    #[test]
    fn imports_safe_rules_and_rejects_auth_registry_and_system_entries() {
        let ini = r#"
[ExampleApp Cache *]
FileKey1=%LocalAppData%\ExampleApp\Cache|*.tmp;*.cache|RECURSE

[Browser Cookies *]
FileKey1=%LocalAppData%\Google\Chrome\User Data\Default\Network\Cookies|*.*

[Bad Registry Entry *]
RegKey1=HKCU\Software\Example|SomeValue
FileKey1=%LocalAppData%\OtherApp\Cache|*.*

[Windows System *]
FileKey1=%SystemRoot%\System32\Logs|*.*

[Bad CAD Glob *]
FileKey1=%LocalAppData%\CadApp\Temp|*.dwg
"#;

        let report = import_winapp2_ini(ini, "winapp2-test", None).unwrap();
        assert!(report.ok && report.dry_run);
        assert_eq!(report.imported_count, 1);
        assert_eq!(report.skipped_regkeys_count, 1);
        assert!(report.rejected_count >= 4);
        assert!(report
            .rejected_rules
            .iter()
            .any(|r| r.reason.contains("RegKey")));
        assert!(report
            .rejected_rules
            .iter()
            .any(|r| r.reason.contains("cookies")));
        assert!(report
            .rejected_rules
            .iter()
            .any(|r| r.reason.contains("System directory")));
        assert!(report
            .rejected_rules
            .iter()
            .any(|r| r.reason.contains(".dwg")));

        let reparsed = parse_rule_pack(&report.toml_preview).expect("valid TOML output");
        assert_eq!(reparsed.rules.len(), 1);
        assert_eq!(reparsed.rules[0].globs, vec!["*.tmp", "*.cache"]);
        assert!(validate_rule_pack(&reparsed).is_empty());

        // Save into temp rules.d
        let tmp = std::env::temp_dir().join(format!(
            "atlas_winapp2_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let saved = import_winapp2_ini(ini, "winapp2-test", Some(&tmp)).unwrap();
        assert!(!saved.dry_run);
        let sp = PathBuf::from(saved.saved_path.unwrap());
        assert!(sp.is_file());
        let _ = fs::remove_dir_all(&tmp);
    }
}

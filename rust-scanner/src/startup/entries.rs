use super::approved::{
    classify_impact, decode_startup_approved, encode_startup_approved, extract_exe_basename_lower,
    unix_secs_to_rfc3339,
};
use super::boot_events::{query_boot_duration, query_startup_impacts};
use super::{
    StartupApprovedState, StartupEntry, StartupOverview, StartupScope, StartupToggleResult,
    CREATE_NO_WINDOW, SCHTASKS_TIMEOUT,
};
use crate::journal::{
    append_record, new_item_id, new_session_id, now_rfc3339, read_all_records, JournalRecord,
};
use crate::platform::registry::{RegKey, RegValue, KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_BINARY};
use crate::platform::resolve_system32_exe;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
// ============================================================================
// Startup Manager: list, reversible toggle via StartupApproved\Run, undo
// ============================================================================

fn read_approved_state_for_entry(scope: StartupScope, name: &str) -> StartupApprovedState {
    let root = RegKey::predef(scope.hkey());
    let Ok(approved_key) = root.open_subkey_with_flags(scope.approved_subkey(), KEY_READ) else {
        return StartupApprovedState {
            enabled: true,
            disabled_at_unix_secs: None,
            raw_flag: 0x02,
        };
    };
    match approved_key.get_raw_value(name) {
        Ok(val) => decode_startup_approved(&val.bytes),
        Err(_) => StartupApprovedState {
            enabled: true,
            disabled_at_unix_secs: None,
            raw_flag: 0x02,
        },
    }
}

/// Normalizes a scheduled task name by converting `/` to `\`, collapsing consecutive
/// backslashes, and ensuring a single leading `\` so prefix protections cannot be bypassed
/// by omitting the leading backslash (`Microsoft\Windows\...` vs `\Microsoft\Windows\...`).
fn normalize_task_name_for_protection(name: &str) -> String {
    let unified = name.trim().replace('/', "\\");
    let stripped = unified.trim_start_matches('\\');
    let mut out = String::with_capacity(stripped.len() + 1);
    out.push('\\');
    let mut prev_sep = true;
    for ch in stripped.chars() {
        if ch == '\\' {
            if !prev_sep {
                out.push('\\');
                prev_sep = true;
            }
        } else {
            out.push(ch);
            prev_sep = false;
        }
    }
    out
}

/// Returns true if a Scheduled Task, Registry Run entry, or Startup Folder item belongs to
/// critical Windows/Microsoft OS or security infrastructure that must never be disabled.
pub fn is_protected_startup_item(name: &str, command: &str) -> bool {
    let n = name.trim().to_lowercase();
    let n_task = normalize_task_name_for_protection(name).to_lowercase();
    let c = crate::platform::expand_env_strings_win(command)
        .trim()
        .replace('/', "\\")
        .to_lowercase();
    n_task.starts_with("\\microsoft\\windows\\")
        || n_task.starts_with("\\microsoft\\office\\")
        || n.contains("windows defender")
        || n.contains("securityhealth")
        || c.contains("\\windows\\system32\\securityhealthsystray.exe")
        || c.contains("\\windows\\system32\\")
        || c.contains("\\windows\\syswow64\\")
        || c.contains("\\windows defender\\")
        || c.contains("mpcmdrun.exe")
        || c.contains("msmpeng.exe")
}

/// Resolves the Windows user or common Startup Folder path.
pub fn startup_folder_path(scope: StartupScope) -> Option<PathBuf> {
    match scope {
        StartupScope::StartupFolderUser => env::var("APPDATA").ok().map(|base| {
            PathBuf::from(base)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Startup")
        }),
        StartupScope::StartupFolderCommon => env::var("ProgramData").ok().map(|base| {
            PathBuf::from(base)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Startup")
        }),
        _ => None,
    }
}

/// Enumerates `.lnk`, `.url`, `.exe`, `.bat`, `.cmd` entries in a Startup Folder.
pub fn list_startup_folder_entries_in(
    dir: &Path,
    scope: StartupScope,
    impacts: &HashMap<String, u64>,
) -> Vec<StartupEntry> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().to_string();
        if file_name.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        let approved = read_approved_state_for_entry(scope, &file_name);
        let cmd_str = path.to_string_lossy().to_string();
        let impact_ms =
            extract_exe_basename_lower(&cmd_str).and_then(|exe| impacts.get(&exe).copied());
        let impact = classify_impact(impact_ms).to_string();
        let protected = is_protected_startup_item(&file_name, &cmd_str);
        out.push(StartupEntry {
            id: format!("{}:{}", scope.as_str(), file_name),
            scope: scope.as_str().to_string(),
            source: scope.source_badge().to_string(),
            name: file_name,
            command: cmd_str,
            enabled: approved.enabled,
            disabled_at: approved
                .disabled_at_unix_secs
                .and_then(unix_secs_to_rfc3339),
            impact,
            impact_ms,
            requires_admin: scope.requires_admin(),
            protected,
        });
    }
    out
}

/// Parses a single CSV line respecting quoted fields and escaped `""`.
fn parse_csv_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            }
            '"' if !in_quotes && cur.is_empty() => {
                in_quotes = true;
            }
            ',' if !in_quotes => {
                fields.push(std::mem::take(&mut cur));
            }
            other => cur.push(other),
        }
    }
    fields.push(cur);
    fields
}

fn is_localized_logon_trigger(trigger_lower: &str) -> bool {
    const LOGON_TOKENS: &[&str] = &[
        "logon",
        "log on",
        "anmeld",
        "ouverture de session",
        "connexion",
        "inicio de sesi",
        "iniciar sesi",
        "acceso",
        "ログオン",
        "登录",
        "登入",
        "로그온",
        "oturum",
        "تسجيل الدخول",
    ];
    LOGON_TOKENS.iter().any(|tok| trigger_lower.contains(tok))
}

fn is_localized_disabled_status(status_lower: &str) -> bool {
    const DISABLED_TOKENS: &[&str] = &[
        "disabled",
        "deaktiviert",
        "désactivé",
        "deshabilitado",
        "無効",
        "已禁用",
        "已停用",
        "사용 안 함",
        "devre dışı",
        "معطل",
    ];
    DISABLED_TOKENS.iter().any(|tok| status_lower.contains(tok))
}

/// Parses `schtasks /Query /FO CSV /V` output and returns deduplicated logon-triggered
/// Scheduled Tasks as `StartupEntry` items, flagging protected Microsoft/OS tasks.
/// Supports both English header matching and positional fallback for non-English Windows locales.
pub fn parse_logon_scheduled_tasks_csv(
    csv: &str,
    impacts: &HashMap<String, u64>,
) -> Vec<StartupEntry> {
    let mut lines = csv.lines().filter(|l| !l.trim().is_empty());
    let Some(header_line) = lines.next() else {
        return Vec::new();
    };
    let headers: Vec<String> = parse_csv_fields(header_line)
        .into_iter()
        .map(|h| h.trim().trim_start_matches('\u{feff}').to_lowercase())
        .collect();

    let col_idx = |candidates: &[&str]| -> Option<usize> {
        headers
            .iter()
            .position(|h| candidates.iter().any(|c| h == c))
    };

    // Match English headers first; fall back to the fixed `schtasks /Query /FO CSV /V`
    // positional schema (19+ columns across all Windows locales).
    let (task_name_col, status_col, trigger_col, cmd_col) =
        if let Some(tn) = col_idx(&["taskname", "task name"]) {
            (
                tn,
                col_idx(&["scheduled task state", "status"]),
                col_idx(&["schedule type", "trigger"]),
                col_idx(&["task to run", "command"]),
            )
        } else if headers.len() >= 19 {
            (1usize, Some(11usize), Some(18usize), Some(8usize))
        } else {
            return Vec::new();
        };

    let header_task_label = headers.get(task_name_col).cloned().unwrap_or_default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut entries = Vec::new();

    for line in lines {
        let fields = parse_csv_fields(line);
        let Some(task_name_raw) = fields.get(task_name_col) else {
            continue;
        };
        let task_name = task_name_raw.trim();
        if task_name.is_empty()
            || task_name.eq_ignore_ascii_case("taskname")
            || (!header_task_label.is_empty() && task_name.to_lowercase() == header_task_label)
        {
            continue;
        }

        let trigger = trigger_col
            .and_then(|i| fields.get(i))
            .map(|s| s.trim().to_lowercase())
            .unwrap_or_default();
        if !is_localized_logon_trigger(&trigger) {
            continue;
        }

        let dedup_key = task_name.to_lowercase();
        if !seen.insert(dedup_key) {
            continue;
        }

        let status = status_col
            .and_then(|i| fields.get(i))
            .map(|s| s.trim().to_lowercase())
            .unwrap_or_default();
        let enabled = !is_localized_disabled_status(&status);
        let command = cmd_col
            .and_then(|i| fields.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let impact_ms =
            extract_exe_basename_lower(&command).and_then(|exe| impacts.get(&exe).copied());
        let impact = classify_impact(impact_ms).to_string();
        let protected = is_protected_startup_item(task_name, &command);

        entries.push(StartupEntry {
            id: format!("{}:{}", StartupScope::ScheduledTask.as_str(), task_name),
            scope: StartupScope::ScheduledTask.as_str().to_string(),
            source: StartupScope::ScheduledTask.source_badge().to_string(),
            name: task_name.to_string(),
            command,
            enabled,
            disabled_at: None,
            impact,
            impact_ms,
            requires_admin: true,
            protected,
        });
    }

    entries
}

fn unescape_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        if let Some(semi) = after_amp.find(';') {
            let entity = &after_amp[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after_amp[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn find_xml_tag_span(xml: &str, tag: &str) -> Option<(usize, usize, bool, usize)> {
    let open = format!("<{}", tag);
    let mut search_from = 0usize;
    while let Some(rel) = xml[search_from..].find(&open) {
        let start = search_from + rel;
        let after_name = &xml[start + open.len()..];
        let next_ch = after_name.chars().next()?;
        if !(next_ch == '>' || next_ch == '/' || next_ch.is_ascii_whitespace()) {
            search_from = start + open.len();
            continue;
        }
        let gt_rel = after_name.find('>')?;
        let open_end = start + open.len() + gt_rel + 1;
        let self_closing = after_name[..gt_rel].trim_end().ends_with('/');
        return Some((start, open_end, self_closing, open_end));
    }
    None
}

fn extract_xml_tag_text(xml: &str, tag: &str) -> Option<String> {
    let (_, open_end, self_closing, _) = find_xml_tag_span(xml, tag)?;
    if self_closing {
        return Some(String::new());
    }
    let close = format!("</{}>", tag);
    let content = &xml[open_end..];
    let end = content.find(&close)?;
    Some(unescape_xml_entities(content[..end].trim()))
}

/// Extracts all `<Exec>` `<Command>`/`<Arguments>` entries from Task Scheduler XML,
/// properly handling self-closing tags (e.g. `<Arguments/>`) and unescaping XML entities.
fn extract_exec_commands(xml: &str) -> Vec<String> {
    let mut commands = Vec::new();
    let mut cursor = xml;
    while let Some((_, open_end, self_closing, _)) = find_xml_tag_span(cursor, "Exec") {
        if self_closing {
            cursor = &cursor[open_end..];
            continue;
        }
        let body = &cursor[open_end..];
        let Some(close_pos) = body.find("</Exec>") else {
            break;
        };
        let exec_block = &body[..close_pos];
        let cmd_part = extract_xml_tag_text(exec_block, "Command").unwrap_or_default();
        let args_part = extract_xml_tag_text(exec_block, "Arguments").unwrap_or_default();
        let full_cmd = if args_part.is_empty() {
            cmd_part
        } else if cmd_part.is_empty() {
            args_part
        } else {
            format!("{} {}", cmd_part, args_part)
        };
        if !full_cmd.is_empty() {
            commands.push(full_cmd);
        }
        cursor = &body[close_pos + "</Exec>".len()..];
    }
    // Defensive fallback for malformed XML containing `<Command>` outside `<Exec>`
    if commands.is_empty() {
        let cmd_part = extract_xml_tag_text(xml, "Command").unwrap_or_default();
        let args_part = extract_xml_tag_text(xml, "Arguments").unwrap_or_default();
        let full_cmd = if args_part.is_empty() {
            cmd_part
        } else if cmd_part.is_empty() {
            args_part
        } else {
            format!("{} {}", cmd_part, args_part)
        };
        if !full_cmd.is_empty() {
            commands.push(full_cmd);
        }
    }
    commands
}

/// Locale-independent parser for `schtasks /Query /XML ONE` output (SYS-16).
/// Works across all Windows display languages by inspecting standard Task Scheduler XML tags
/// (`<URI>`, `<LogonTrigger>`, `<Enabled>`, `<Command>`, `<Arguments>`).
pub fn parse_logon_scheduled_tasks_xml(
    xml: &str,
    impacts: &HashMap<String, u64>,
) -> Vec<StartupEntry> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut entries = Vec::new();

    for chunk in xml.split("</Task>") {
        if !chunk.contains("<Task") || !chunk.contains("<LogonTrigger") {
            continue;
        }
        let Some(task_name) = extract_xml_tag_text(chunk, "URI") else {
            continue;
        };
        let task_name = task_name.trim();
        if task_name.is_empty() {
            continue;
        }
        if !seen.insert(task_name.to_lowercase()) {
            continue;
        }

        // Check <Settings><Enabled>false</Enabled>
        let enabled = chunk
            .find("<Settings")
            .and_then(|pos| extract_xml_tag_text(&chunk[pos..], "Enabled"))
            .map(|v| !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true);

        let exec_commands = extract_exec_commands(chunk);
        let command = exec_commands.first().cloned().unwrap_or_default();
        let impact_ms =
            extract_exe_basename_lower(&command).and_then(|exe| impacts.get(&exe).copied());
        let impact = classify_impact(impact_ms).to_string();
        let protected = is_protected_startup_item(task_name, "")
            || exec_commands
                .iter()
                .any(|c| is_protected_startup_item(task_name, c));

        entries.push(StartupEntry {
            id: format!("{}:{}", StartupScope::ScheduledTask.as_str(), task_name),
            scope: StartupScope::ScheduledTask.as_str().to_string(),
            source: StartupScope::ScheduledTask.source_badge().to_string(),
            name: task_name.to_string(),
            command,
            enabled,
            disabled_at: None,
            impact,
            impact_ms,
            requires_admin: true,
            protected,
        });
    }

    entries
}

fn query_single_scheduled_task_xml(task_name: &str) -> Option<String> {
    let mut cmd = Command::new(resolve_system32_exe("schtasks.exe"));
    cmd.args(["/Query", "/TN", task_name, "/XML"])
        .creation_flags(CREATE_NO_WINDOW);
    let out = crate::project_guard::run_command_with_timeout(&mut cmd, SCHTASKS_TIMEOUT)?;
    if !out.status.success() {
        return None;
    }
    let decoded = crate::platform::decode_windows_cli_output(&out.stdout);
    if decoded.trim().is_empty() {
        None
    } else {
        Some(decoded)
    }
}

fn query_logon_scheduled_tasks(impacts: &HashMap<String, u64>) -> Vec<StartupEntry> {
    // Prefer locale-independent `/XML ONE` output (works on non-English Windows — SYS-16).
    let mut xml_cmd = Command::new(resolve_system32_exe("schtasks.exe"));
    xml_cmd
        .args(["/Query", "/XML", "ONE"])
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(out) =
        crate::project_guard::run_command_with_timeout(&mut xml_cmd, SCHTASKS_TIMEOUT)
    {
        if out.status.success() {
            let xml = crate::platform::decode_windows_cli_output(&out.stdout);
            if xml.contains("<Task") {
                return parse_logon_scheduled_tasks_xml(&xml, impacts);
            }
        }
    }

    // Fallback to CSV output on older systems
    let mut cmd = Command::new(resolve_system32_exe("schtasks.exe"));
    cmd.args(["/Query", "/FO", "CSV", "/V"])
        .creation_flags(CREATE_NO_WINDOW);
    let Some(out) = crate::project_guard::run_command_with_timeout(&mut cmd, SCHTASKS_TIMEOUT)
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let csv = crate::platform::decode_windows_cli_output(&out.stdout);
    parse_logon_scheduled_tasks_csv(&csv, impacts)
}

/// Validates scheduled task XML before toggling. Fails closed whenever `!enable` and XML
/// metadata could not be queried, or when the task executes a protected OS/security binary
/// or lacks a `<LogonTrigger>`.
pub(crate) fn validate_scheduled_task_toggle(
    norm_task_name: &str,
    enable: bool,
    task_xml: Option<&str>,
) -> Result<(), String> {
    if enable {
        return Ok(());
    }
    let Some(xml) = task_xml else {
        return Err(format!(
            "Blocked: could not read scheduled task XML for '{}' (fail-closed; refusing to disable unverified task)",
            norm_task_name
        ));
    };
    if is_protected_startup_item(norm_task_name, "") {
        return Err(format!(
            "Blocked: '{}' is a protected Windows/Microsoft OS startup item and cannot be disabled",
            norm_task_name
        ));
    }
    let exec_commands = extract_exec_commands(xml);
    for full_cmd in &exec_commands {
        if is_protected_startup_item(norm_task_name, full_cmd) {
            return Err(format!(
                "Blocked: '{}' executes a protected OS/security binary and cannot be disabled",
                norm_task_name
            ));
        }
    }
    if !xml.contains("<LogonTrigger") {
        return Err(format!(
            "Blocked: scheduled task '{}' is not a logon startup task",
            norm_task_name
        ));
    }
    Ok(())
}

/// Lists all Windows startup entries across Registry `Run` keys (HKCU, HKLM, HKLM32),
/// User & Common Startup Folders, and logon-triggered Scheduled Tasks, enriched with
/// enabled/disabled status, source badges, protection flags, and Event 101 impact.
pub fn list_startup_entries() -> Vec<StartupEntry> {
    let impacts = query_startup_impacts();
    let mut entries = Vec::new();

    for scope in [StartupScope::Hkcu, StartupScope::Hklm, StartupScope::Hklm32] {
        let root = RegKey::predef(scope.hkey());
        let Ok(run_key) = root.open_subkey_with_flags(scope.run_subkey(), KEY_READ) else {
            continue;
        };
        for (name, val) in run_key.enum_values().flatten() {
            let cmd_str = format!("{}", val);
            let approved = read_approved_state_for_entry(scope, &name);
            let impact_ms =
                extract_exe_basename_lower(&cmd_str).and_then(|exe| impacts.get(&exe).copied());
            let impact = classify_impact(impact_ms).to_string();
            let protected = is_protected_startup_item(&name, &cmd_str);

            entries.push(StartupEntry {
                id: format!("{}:{}", scope.as_str(), name),
                scope: scope.as_str().to_string(),
                source: scope.source_badge().to_string(),
                name,
                command: cmd_str,
                enabled: approved.enabled,
                disabled_at: approved
                    .disabled_at_unix_secs
                    .and_then(unix_secs_to_rfc3339),
                impact,
                impact_ms,
                requires_admin: scope.requires_admin(),
                protected,
            });
        }
    }

    for folder_scope in [
        StartupScope::StartupFolderUser,
        StartupScope::StartupFolderCommon,
    ] {
        if let Some(dir) = startup_folder_path(folder_scope) {
            entries.extend(list_startup_folder_entries_in(&dir, folder_scope, &impacts));
        }
    }

    entries.extend(query_logon_scheduled_tasks(&impacts));

    entries.sort_by(|a, b| {
        a.scope
            .cmp(&b.scope)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries
}

pub fn get_startup_overview() -> StartupOverview {
    StartupOverview {
        entries: list_startup_entries(),
        boot_duration: query_boot_duration(),
    }
}

/// Reversibly enables or disables a startup entry across Registry Run keys,
/// Startup Folder shortcuts (`StartupApproved\StartupFolder`), or logon Scheduled Tasks.
/// NEVER deletes Run registry values, shortcut files, or scheduled tasks.
/// Refuses disabling protected Windows/Microsoft OS items.
/// Appends an audit record to `<data_dir>/journal.jsonl` so Undo can reverse it.
pub fn toggle_startup_entry(
    data_dir: &Path,
    scope_str: &str,
    name: &str,
    enable: bool,
) -> Result<StartupToggleResult, String> {
    let scope = StartupScope::parse(scope_str).ok_or_else(|| {
        format!(
            "Unsupported startup scope '{}'; expected HKCU, HKLM, HKLM32, STARTUP_USER, STARTUP_COMMON, or SCHEDULED_TASK",
            scope_str
        )
    })?;
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() || trimmed_name.contains('\0') {
        return Err("Invalid startup entry name".to_string());
    }

    if !enable && is_protected_startup_item(trimmed_name, "") {
        return Err(format!(
            "Blocked: '{}' is a protected Windows/Microsoft OS startup item and cannot be disabled",
            trimmed_name
        ));
    }

    verify_startup_journal_writable(data_dir)?;
    let session_id = new_session_id();
    let item_id = new_item_id();
    let action_kind = if enable {
        "startup_enable"
    } else {
        "startup_disable"
    };

    if matches!(scope, StartupScope::ScheduledTask) {
        if trimmed_name.starts_with('-')
            || trimmed_name.contains("..")
            || trimmed_name.contains('/')
        {
            return Err("Invalid scheduled task name".to_string());
        }
        let norm_task_name = normalize_task_name_for_protection(trimmed_name);
        if !enable && is_protected_startup_item(&norm_task_name, "") {
            return Err(format!(
                "Blocked: '{}' is a protected Windows/Microsoft OS startup item and cannot be disabled",
                norm_task_name
            ));
        }
        // Inspect the actual task XML to check its command/actions and verify protection (SYS-05).
        // Fail closed when disabling if XML cannot be verified.
        let task_xml = query_single_scheduled_task_xml(&norm_task_name);
        validate_scheduled_task_toggle(&norm_task_name, enable, task_xml.as_deref())?;
        let previous_enabled = scheduled_task_enabled_from_xml(task_xml.as_deref());
        let original_path = format!("{}\\Task\\{}", scope.as_str(), norm_task_name);
        let flag = if enable { "/ENABLE" } else { "/DISABLE" };
        let mut cmd = Command::new(resolve_system32_exe("schtasks.exe"));
        cmd.args(["/Change", "/TN", &norm_task_name, flag])
            .creation_flags(CREATE_NO_WINDOW);
        let res = crate::project_guard::run_command_with_timeout(&mut cmd, SCHTASKS_TIMEOUT);
        return match res {
            Some(out) if out.status.success() => {
                append_record(
                    data_dir,
                    &JournalRecord {
                        item_id: item_id.clone(),
                        session_id: session_id.clone(),
                        timestamp: now_rfc3339(),
                        action_kind: action_kind.to_string(),
                        original_path,
                        size: 0,
                        mtime: None,
                        plan_id: None,
                        result: "ok".to_string(),
                        error: None,
                        restored_path: previous_enabled.map(encode_prev_startup_state),
                        restored_item_id: None,
                    },
                )
                .map_err(|e| {
                    format!(
                        "Scheduled task '{}' toggled, but audit journal append failed: {e}",
                        norm_task_name
                    )
                })?;
                Ok(StartupToggleResult {
                    ok: true,
                    scope: scope.as_str().to_string(),
                    name: norm_task_name,
                    enabled: enable,
                    previous_enabled: previous_enabled.unwrap_or(enable),
                    session_id,
                    item_id,
                    error: None,
                })
            }
            Some(out) => {
                let stderr = crate::platform::decode_windows_cli_output(&out.stderr)
                    .trim()
                    .to_string();
                let err_msg = format!(
                    "Failed to {} scheduled task '{}' (Administrator privileges may be required): {}",
                    if enable { "enable" } else { "disable" },
                    norm_task_name,
                    stderr
                );
                let _ = append_record(
                    data_dir,
                    &JournalRecord {
                        item_id: item_id.clone(),
                        session_id: session_id.clone(),
                        timestamp: now_rfc3339(),
                        action_kind: action_kind.to_string(),
                        original_path,
                        size: 0,
                        mtime: None,
                        plan_id: None,
                        result: "error".to_string(),
                        error: Some(err_msg.clone()),
                        restored_path: None,
                        restored_item_id: None,
                    },
                );
                Err(err_msg)
            }
            None => Err(format!(
                "Timed out or failed running schtasks for '{}'",
                norm_task_name
            )),
        };
    }

    let root = RegKey::predef(scope.hkey());
    let (original_path, actual_command) = match scope {
        StartupScope::StartupFolderUser | StartupScope::StartupFolderCommon => {
            if trimmed_name.contains('\\')
                || trimmed_name.contains('/')
                || trimmed_name.contains("..")
            {
                return Err("Invalid startup folder shortcut name".to_string());
            }
            let folder = startup_folder_path(scope)
                .ok_or_else(|| format!("Startup folder unavailable for {}", scope.as_str()))?;
            let shortcut_path = folder.join(trimmed_name);
            if !shortcut_path.is_file() {
                return Err(format!(
                    "Startup shortcut '{}' not found in {}",
                    trimmed_name,
                    folder.display()
                ));
            }
            let resolved_target = fs::read(&shortcut_path)
                .ok()
                .and_then(|bytes| {
                    crate::cleaners::hygiene::parse_lnk_target_bytes(&bytes, Some(&folder))
                })
                .unwrap_or_else(|| shortcut_path.to_string_lossy().to_string());
            (
                format!("{}\\StartupFolder\\{}", scope.as_str(), trimmed_name),
                resolved_target,
            )
        }
        _ => {
            let run_key = root
                .open_subkey_with_flags(scope.run_subkey(), KEY_READ)
                .map_err(|e| format!("Could not open {} Run key: {}", scope.as_str(), e))?;

            // Verify the Run entry exists (never invent or delete Run entries) and read its command.
            let raw_val = run_key.get_raw_value(trimmed_name).map_err(|_| {
                format!(
                    "Startup entry '{}' not found in {}\\{}",
                    trimmed_name,
                    scope.as_str(),
                    scope.run_subkey()
                )
            })?;
            let cmd_str = format!("{}", raw_val);
            (
                format!("{}\\Run\\{}", scope.as_str(), trimmed_name),
                cmd_str,
            )
        }
    };

    // Enforce protection against the actual resolved command as well as the entry name (SYS-05).
    if !enable && is_protected_startup_item(trimmed_name, &actual_command) {
        return Err(format!(
            "Blocked: '{}' executes a protected Windows/Microsoft OS startup binary and cannot be disabled",
            trimmed_name
        ));
    }

    let prev = read_approved_state_for_entry(scope, trimmed_name);
    let encoded = encode_startup_approved(enable, None);
    let reg_val = RegValue {
        bytes: encoded.to_vec(),
        vtype: REG_BINARY,
    };

    let write_res = root
        .create_subkey_with_flags(scope.approved_subkey(), KEY_SET_VALUE | KEY_WRITE)
        .and_then(|(approved_key, _)| approved_key.set_raw_value(trimmed_name, &reg_val));

    match write_res {
        Ok(()) => {
            append_record(
                data_dir,
                &JournalRecord {
                    item_id: item_id.clone(),
                    session_id: session_id.clone(),
                    timestamp: now_rfc3339(),
                    action_kind: action_kind.to_string(),
                    original_path,
                    size: 0,
                    mtime: None,
                    plan_id: None,
                    result: "ok".to_string(),
                    error: None,
                    restored_path: Some(encode_prev_startup_state(prev.enabled)),
                    restored_item_id: None,
                },
            )
            .map_err(|e| {
                format!(
                    "Startup entry '{}' updated, but audit journal append failed: {e}",
                    trimmed_name
                )
            })?;
            Ok(StartupToggleResult {
                ok: true,
                scope: scope.as_str().to_string(),
                name: trimmed_name.to_string(),
                enabled: enable,
                previous_enabled: prev.enabled,
                session_id,
                item_id,
                error: None,
            })
        }
        Err(e) => {
            let err_msg = if scope.requires_admin() {
                format!(
                    "Failed to update {} StartupApproved (Administrator privileges may be required): {}",
                    scope.as_str(),
                    e
                )
            } else {
                format!("Failed to update {} StartupApproved: {}", scope.as_str(), e)
            };
            let _ = append_record(
                data_dir,
                &JournalRecord {
                    item_id: item_id.clone(),
                    session_id: session_id.clone(),
                    timestamp: now_rfc3339(),
                    action_kind: action_kind.to_string(),
                    original_path,
                    size: 0,
                    mtime: None,
                    plan_id: None,
                    result: "error".to_string(),
                    error: Some(err_msg.clone()),
                    restored_path: None,
                    restored_item_id: None,
                },
            );
            Err(err_msg)
        }
    }
}

fn verify_startup_journal_writable(data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Audit data directory unavailable (fail-closed): {e}"))?;
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("journal.jsonl"))
        .map_err(|e| format!("Audit journal is not writable (fail-closed): {e}"))?;
    Ok(())
}

fn scheduled_task_enabled_from_xml(xml: Option<&str>) -> Option<bool> {
    let text = xml?;
    let lower = text.to_ascii_lowercase();
    let start = lower.find("<settings>")?;
    let rest = &lower[start + "<settings>".len()..];
    let end = rest.find("</settings>")?;
    let settings_block = &rest[..end];
    if let Some(en_start) = settings_block.find("<enabled>") {
        let after = &settings_block[en_start + "<enabled>".len()..];
        let en_end = after.find("</enabled>")?;
        match after[..en_end].trim() {
            "false" => Some(false),
            "true" => Some(true),
            _ => None,
        }
    } else {
        // Task Scheduler XML defaults `<Settings><Enabled>` to true when omitted inside `<Settings>`.
        Some(true)
    }
}

fn encode_prev_startup_state(prev_enabled: bool) -> String {
    format!("prev_enabled={prev_enabled}")
}

fn parse_prev_startup_state(restored_path: Option<&str>) -> Option<bool> {
    let raw = restored_path?;
    if let Some(val) = raw.strip_prefix("prev_enabled=") {
        match val.trim() {
            "true" => return Some(true),
            "false" => return Some(false),
            _ => {}
        }
    }
    None
}

/// Parses a startup journal `original_path` (`"{SCOPE}\\{Run|StartupFolder|Task}\\{Name}"`)
/// back into `(scope, name)`.
pub fn parse_startup_journal_path(original_path: &str) -> Option<(StartupScope, String)> {
    let mut parts = original_path.splitn(3, '\\');
    let scope_str = parts.next()?;
    let mid = parts.next()?;
    let name = parts.next()?;
    if name.is_empty()
        || !(mid.eq_ignore_ascii_case("Run")
            || mid.eq_ignore_ascii_case("StartupFolder")
            || mid.eq_ignore_ascii_case("Task"))
    {
        return None;
    }
    let scope = StartupScope::parse(scope_str)?;
    Some((scope, name.to_string()))
}

/// Reverses a previously recorded `startup_enable` or `startup_disable` journal entry by `item_id`.
pub fn undo_startup_toggle(data_dir: &Path, item_id: &str) -> Result<StartupToggleResult, String> {
    let records = read_all_records(data_dir);
    let target = records
        .iter()
        .find(|r| {
            r.item_id == item_id.trim()
                && r.result == "ok"
                && (r.action_kind == "startup_enable" || r.action_kind == "startup_disable")
        })
        .ok_or_else(|| format!("Startup toggle record '{}' not found in journal", item_id))?;

    let (scope, name) = parse_startup_journal_path(&target.original_path)
        .ok_or_else(|| format!("Malformed startup journal path '{}'", target.original_path))?;

    // Restore the exact recorded previous state when present; fall back to inverting action_kind
    // only for legacy journal records written before A26.
    let restore_enable = parse_prev_startup_state(target.restored_path.as_deref())
        .unwrap_or_else(|| target.action_kind == "startup_disable");
    let res = toggle_startup_entry(data_dir, scope.as_str(), &name, restore_enable)?;

    // Record restore link in journal
    append_record(
        data_dir,
        &JournalRecord {
            item_id: new_item_id(),
            session_id: res.session_id.clone(),
            timestamp: now_rfc3339(),
            action_kind: "restore".to_string(),
            original_path: target.original_path.clone(),
            size: 0,
            mtime: None,
            plan_id: None,
            result: "ok".to_string(),
            error: None,
            restored_path: Some(if restore_enable {
                "enabled".to_string()
            } else {
                "disabled".to_string()
            }),
            restored_item_id: Some(target.item_id.clone()),
        },
    )
    .map_err(|e| format!("Startup undo applied, but restore journal append failed: {e}"))?;

    Ok(res)
}

#[cfg(test)]
mod a26_tests {
    use super::*;

    #[test]
    fn scheduled_task_enabled_reads_settings_not_trigger_enabled() {
        let enabled_task_with_disabled_trigger = r#"
            <Task>
              <Triggers><LogonTrigger><Enabled>false</Enabled></LogonTrigger></Triggers>
              <Settings><Enabled>true</Enabled></Settings>
            </Task>
        "#;
        assert_eq!(
            scheduled_task_enabled_from_xml(Some(enabled_task_with_disabled_trigger)),
            Some(true)
        );

        let disabled_task = r#"
            <Task>
              <Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
              <Settings><Enabled>false</Enabled></Settings>
            </Task>
        "#;
        assert_eq!(
            scheduled_task_enabled_from_xml(Some(disabled_task)),
            Some(false)
        );

        let omitted_in_settings = r#"
            <Task>
              <Triggers><LogonTrigger><Enabled>false</Enabled></LogonTrigger></Triggers>
              <Settings><AllowStartOnDemand>true</AllowStartOnDemand></Settings>
            </Task>
        "#;
        assert_eq!(
            scheduled_task_enabled_from_xml(Some(omitted_in_settings)),
            Some(true)
        );

        let disabled_with_whitespace = r#"
            <Task>
              <Settings><Enabled> false </Enabled></Settings>
            </Task>
        "#;
        assert_eq!(
            scheduled_task_enabled_from_xml(Some(disabled_with_whitespace)),
            Some(false)
        );

        assert_eq!(scheduled_task_enabled_from_xml(None), None);
        assert_eq!(scheduled_task_enabled_from_xml(Some("<Task></Task>")), None);
    }
}

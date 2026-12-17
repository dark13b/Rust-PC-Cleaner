use crate::journal::{
    append_record, new_item_id, new_session_id, now_rfc3339, read_all_records, JournalRecord,
};
use crate::safety::{check_deletable_with_context, SafetyContext};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use winreg::enums::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_BINARY,
    REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_QWORD, REG_SZ,
};
use winreg::{RegKey, RegValue, HKEY};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const WINDOWS_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
const MAX_LEFTOVER_DIR_WALK: usize = 50_000;

const RUN_SUBKEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const RUN32_SUBKEY: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_APPROVED_RUN: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const STARTUP_APPROVED_RUN32: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32";
const STARTUP_APPROVED_FOLDER: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";
const SCHTASKS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const UNINSTALL_SUBKEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL32_SUBKEY: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

const GENERIC_STOPWORDS: &[&str] = &[
    "microsoft",
    "windows",
    "adobe",
    "google",
    "apple",
    "intel",
    "nvidia",
    "amd",
    "common",
    "system",
    "temp",
    "tmp",
    "cache",
    "caches",
    "data",
    "app",
    "apps",
    "application",
    "applications",
    "program",
    "programs",
    "files",
    "users",
    "user",
    "local",
    "roaming",
    "default",
    "packages",
    "package",
    "software",
    "inc",
    "llc",
    "ltd",
    "corp",
    "corporation",
    "technologies",
    "technology",
    "studio",
    "studios",
    "update",
    "updater",
    "installer",
    "setup",
    "runtime",
    "redistributable",
    "client",
    "server",
    "service",
    "services",
    "helper",
    "tool",
    "tools",
    "edition",
    "pro",
    "home",
    "free",
    "desktop",
    "launcher",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartupScope {
    Hkcu,
    Hklm,
    Hklm32,
    StartupFolderUser,
    StartupFolderCommon,
    ScheduledTask,
}

impl StartupScope {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "HKCU" => Some(Self::Hkcu),
            "HKLM" => Some(Self::Hklm),
            "HKLM32" | "HKLM_WOW6432" => Some(Self::Hklm32),
            "STARTUP_USER" | "STARTUP_FOLDER_USER" => Some(Self::StartupFolderUser),
            "STARTUP_COMMON" | "STARTUP_FOLDER_COMMON" => Some(Self::StartupFolderCommon),
            "SCHEDULED_TASK" | "TASK" => Some(Self::ScheduledTask),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Hkcu => "HKCU",
            Self::Hklm => "HKLM",
            Self::Hklm32 => "HKLM32",
            Self::StartupFolderUser => "STARTUP_USER",
            Self::StartupFolderCommon => "STARTUP_COMMON",
            Self::ScheduledTask => "SCHEDULED_TASK",
        }
    }

    pub fn source_badge(&self) -> &'static str {
        match self {
            Self::Hkcu | Self::Hklm | Self::Hklm32 => "registry",
            Self::StartupFolderUser | Self::StartupFolderCommon => "startup_folder",
            Self::ScheduledTask => "scheduled_task",
        }
    }

    pub fn hkey(&self) -> HKEY {
        match self {
            Self::Hkcu | Self::StartupFolderUser => HKEY_CURRENT_USER,
            Self::Hklm | Self::Hklm32 | Self::StartupFolderCommon | Self::ScheduledTask => {
                HKEY_LOCAL_MACHINE
            }
        }
    }

    pub fn run_subkey(&self) -> &'static str {
        match self {
            Self::Hkcu | Self::Hklm => RUN_SUBKEY,
            Self::Hklm32 => RUN32_SUBKEY,
            Self::StartupFolderUser | Self::StartupFolderCommon => STARTUP_APPROVED_FOLDER,
            Self::ScheduledTask => "",
        }
    }

    pub fn approved_subkey(&self) -> &'static str {
        match self {
            Self::Hkcu | Self::Hklm => STARTUP_APPROVED_RUN,
            Self::Hklm32 => STARTUP_APPROVED_RUN32,
            Self::StartupFolderUser | Self::StartupFolderCommon => STARTUP_APPROVED_FOLDER,
            Self::ScheduledTask => "",
        }
    }

    pub fn requires_admin(&self) -> bool {
        !matches!(self, Self::Hkcu | Self::StartupFolderUser)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UninstallHive {
    Hklm,
    Hklm32,
    Hkcu,
}

impl UninstallHive {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "HKLM" => Some(Self::Hklm),
            "HKLM32" | "HKLM_WOW6432" => Some(Self::Hklm32),
            "HKCU" => Some(Self::Hkcu),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Hklm => "HKLM",
            Self::Hklm32 => "HKLM32",
            Self::Hkcu => "HKCU",
        }
    }

    pub fn hkey(&self) -> HKEY {
        match self {
            Self::Hklm | Self::Hklm32 => HKEY_LOCAL_MACHINE,
            Self::Hkcu => HKEY_CURRENT_USER,
        }
    }

    pub fn reg_root_name(&self) -> &'static str {
        match self {
            Self::Hklm | Self::Hklm32 => "HKEY_LOCAL_MACHINE",
            Self::Hkcu => "HKEY_CURRENT_USER",
        }
    }

    pub fn uninstall_subkey(&self) -> &'static str {
        match self {
            Self::Hklm | Self::Hkcu => UNINSTALL_SUBKEY,
            Self::Hklm32 => UNINSTALL32_SUBKEY,
        }
    }

    pub fn full_key_path(&self, subkey: &str) -> String {
        format!(
            "{}\\{}\\{}",
            self.reg_root_name(),
            self.uninstall_subkey(),
            subkey
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupApprovedState {
    pub enabled: bool,
    pub disabled_at_unix_secs: Option<u64>,
    pub raw_flag: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StartupEntry {
    pub id: String,
    pub scope: String,
    #[serde(default = "default_startup_source")]
    pub source: String,
    pub name: String,
    pub command: String,
    pub enabled: bool,
    pub disabled_at: Option<String>,
    pub impact: String,
    pub impact_ms: Option<u64>,
    pub requires_admin: bool,
    #[serde(default)]
    pub protected: bool,
}

fn default_startup_source() -> String {
    "registry".to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BootDurationInfo {
    pub available: bool,
    pub boot_time_ms: Option<u64>,
    pub main_path_boot_time_ms: Option<u64>,
    pub post_boot_time_ms: Option<u64>,
    pub recorded_at: Option<String>,
    pub source: String,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StartupOverview {
    pub entries: Vec<StartupEntry>,
    pub boot_duration: BootDurationInfo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StartupToggleResult {
    pub ok: bool,
    pub scope: String,
    pub name: String,
    pub enabled: bool,
    pub previous_enabled: bool,
    pub session_id: String,
    pub item_id: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UninstallLaunchResult {
    pub ok: bool,
    pub display_name: String,
    pub executable: String,
    pub args: Vec<String>,
    pub stripped_silent_flags: Vec<String>,
    pub session_id: String,
    pub item_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LeftoverFileEntry {
    pub path: String,
    pub root_label: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub file_count: usize,
    pub deletable: bool,
    pub block_reason: Option<String>,
    pub risk: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LeftoverRegistryKey {
    pub hive: String,
    pub subkey: String,
    pub full_path: String,
    pub display_name: String,
    pub publisher: Option<String>,
    pub install_location: Option<String>,
    pub uninstall_string: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LeftoverScanResult {
    pub app_name: String,
    pub publisher: Option<String>,
    pub files: Vec<LeftoverFileEntry>,
    pub registry_keys: Vec<LeftoverRegistryKey>,
    pub total_deletable_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegBackupValue {
    Sz(String),
    ExpandSz(String),
    Dword(u32),
    Qword(u64),
    Binary(Vec<u8>),
    MultiSz(Vec<String>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegBackupResult {
    pub backup_path: String,
    pub full_key_path: String,
    pub content: String,
    pub value_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegRemoveResult {
    pub ok: bool,
    pub full_key_path: String,
    pub backup_path: String,
    pub session_id: String,
    pub item_id: String,
}

// ============================================================================
// StartupApproved\Run binary encoding/decoding (Task Manager compatible)
// ============================================================================

/// Returns current wall-clock time as a Windows FILETIME (100-ns intervals since 1601-01-01 UTC).
pub fn current_windows_filetime() -> u64 {
    let unix_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let unix_100ns = (unix_nanos / 100) as u64;
    unix_100ns.saturating_add(WINDOWS_TO_UNIX_EPOCH_SECS * 10_000_000)
}

/// Converts a Windows FILETIME (100-ns intervals since 1601-01-01 UTC) to Unix timestamp seconds.
pub fn filetime_to_unix_secs(ft: u64) -> Option<u64> {
    if ft == 0 {
        return None;
    }
    let secs = ft / 10_000_000;
    secs.checked_sub(WINDOWS_TO_UNIX_EPOCH_SECS)
}

/// Decodes a Windows `StartupApproved\Run` REG_BINARY value (typically 12 bytes).
///
/// Windows Task Manager convention:
/// - Byte 0 even (`0x02`, `0x06`, `0x00`): enabled.
/// - Byte 0 odd (`0x03`, `0x07`, `0x01`): disabled; bytes 4..12 hold the little-endian
///   Windows `FILETIME` when the entry was disabled.
pub fn decode_startup_approved(bytes: &[u8]) -> StartupApprovedState {
    if bytes.is_empty() {
        return StartupApprovedState {
            enabled: true,
            disabled_at_unix_secs: None,
            raw_flag: 0x02,
        };
    }
    let flag = bytes[0];
    let enabled = (flag & 0x01) == 0;
    let disabled_at_unix_secs = if !enabled && bytes.len() >= 12 {
        let mut ft_bytes = [0u8; 8];
        ft_bytes.copy_from_slice(&bytes[4..12]);
        filetime_to_unix_secs(u64::from_le_bytes(ft_bytes))
    } else {
        None
    };

    StartupApprovedState {
        enabled,
        disabled_at_unix_secs,
        raw_flag: flag,
    }
}

/// Encodes a 12-byte `StartupApproved\Run` REG_BINARY value matching Windows Task Manager.
///
/// - `enabled = true`: `[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]`
/// - `enabled = false`: `[0x03, 0, 0, 0, <8-byte LE FILETIME>]`
pub fn encode_startup_approved(enabled: bool, filetime_100ns: Option<u64>) -> [u8; 12] {
    let mut buf = [0u8; 12];
    if enabled {
        buf[0] = 0x02;
    } else {
        buf[0] = 0x03;
        let ft = filetime_100ns.unwrap_or_else(current_windows_filetime);
        buf[4..12].copy_from_slice(&ft.to_le_bytes());
    }
    buf
}

fn unix_secs_to_rfc3339(secs: u64) -> Option<String> {
    DateTime::<Utc>::from_timestamp(secs as i64, 0)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

fn classify_impact(impact_ms: Option<u64>) -> &'static str {
    match impact_ms {
        Some(ms) if ms >= 1000 => "high",
        Some(ms) if ms >= 300 => "medium",
        Some(_) => "low",
        None => "not_measured",
    }
}

fn extract_exe_basename_lower(command: &str) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe_part = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        trimmed.split_whitespace().next().unwrap_or("")
    };
    Path::new(exe_part)
        .file_name()
        .map(|f| f.to_string_lossy().to_lowercase())
}

// ============================================================================
// Event Log (read-only) boot duration & startup impact parsing
// ============================================================================

fn extract_xml_data_value(xml: &str, name: &str) -> Option<String> {
    for quote in ['\'', '"'] {
        let needle = format!("Name={}{}{}>", quote, name, quote);
        if let Some(start) = xml.find(&needle) {
            let after = &xml[start + needle.len()..];
            if let Some(end) = after.find("</Data>") {
                return Some(after[..end].trim().to_string());
            }
        }
    }
    None
}

fn extract_xml_attr(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let tag_needle = format!("<{}", tag);
    let tag_start = xml.find(&tag_needle)?;
    let tag_slice = &xml[tag_start..];
    let tag_end = tag_slice.find('>')?;
    let header = &tag_slice[..tag_end];
    for quote in ['\'', '"'] {
        let attr_needle = format!("{}={}", attr, quote);
        if let Some(a_start) = header.find(&attr_needle) {
            let val_start = a_start + attr_needle.len();
            let rest = &header[val_start..];
            if let Some(v_end) = rest.find(quote) {
                return Some(rest[..v_end].to_string());
            }
        }
    }
    None
}

/// Parses Event ID 100 XML from `Microsoft-Windows-Diagnostics-Performance/Operational`.
pub fn parse_boot_duration_xml(xml: &str) -> Option<BootDurationInfo> {
    let boot_time_ms = extract_xml_data_value(xml, "BootTime").and_then(|v| v.parse::<u64>().ok());
    let main_path_boot_time_ms =
        extract_xml_data_value(xml, "MainPathBootTime").and_then(|v| v.parse::<u64>().ok());
    let post_boot_time_ms =
        extract_xml_data_value(xml, "BootPostBootTime").and_then(|v| v.parse::<u64>().ok());
    if boot_time_ms.is_none() && main_path_boot_time_ms.is_none() {
        return None;
    }
    let recorded_at = extract_xml_attr(xml, "TimeCreated", "SystemTime");
    Some(BootDurationInfo {
        available: true,
        boot_time_ms,
        main_path_boot_time_ms,
        post_boot_time_ms,
        recorded_at,
        source: "Microsoft-Windows-Diagnostics-Performance/Operational (Event 100)".to_string(),
        note: None,
    })
}

/// Parses Event ID 101 XML events to map lowercase executable names to startup duration in ms.
pub fn parse_startup_degradation_xml(xml: &str) -> HashMap<String, u64> {
    let mut map: HashMap<String, u64> = HashMap::new();
    for chunk in xml.split("</Event>") {
        if !chunk.contains("<Event") {
            continue;
        }
        let name = extract_xml_data_value(chunk, "Name")
            .or_else(|| extract_xml_data_value(chunk, "FileName"));
        let total_ms =
            extract_xml_data_value(chunk, "TotalTime").and_then(|v| v.parse::<u64>().ok());
        if let (Some(n), Some(ms)) = (name, total_ms) {
            let base = Path::new(&n)
                .file_name()
                .map(|f| f.to_string_lossy().to_lowercase())
                .unwrap_or_else(|| n.to_lowercase());
            if !base.is_empty() {
                map.entry(base)
                    .and_modify(|prev| {
                        if ms > *prev {
                            *prev = ms;
                        }
                    })
                    .or_insert(ms);
            }
        }
    }
    map
}

fn run_wevtutil_query(query: &str, count: usize) -> Result<String, String> {
    let count_arg = format!("/c:{}", count);
    let out = Command::new("wevtutil")
        .args([
            "qe",
            "Microsoft-Windows-Diagnostics-Performance/Operational",
            query,
            &count_arg,
            "/rd:true",
            "/f:xml",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("wevtutil unavailable: {}", e))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "Diagnostics-Performance event log inaccessible".to_string()
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Read-only query of the latest Windows boot duration (Event ID 100).
/// Gracefully returns `available: false` if inaccessible or no events exist.
pub fn query_boot_duration() -> BootDurationInfo {
    let source = "Microsoft-Windows-Diagnostics-Performance/Operational (Event 100)".to_string();
    match run_wevtutil_query("/q:*[System[(EventID=100)]]", 1) {
        Ok(xml) => match parse_boot_duration_xml(&xml) {
            Some(info) => info,
            None => BootDurationInfo {
                available: false,
                boot_time_ms: None,
                main_path_boot_time_ms: None,
                post_boot_time_ms: None,
                recorded_at: None,
                source,
                note: Some(
                    "No Event 100 boot performance record found in Windows Event Log".to_string(),
                ),
            },
        },
        Err(err) => BootDurationInfo {
            available: false,
            boot_time_ms: None,
            main_path_boot_time_ms: None,
            post_boot_time_ms: None,
            recorded_at: None,
            source,
            note: Some(format!("Unavailable (read-only): {}", err)),
        },
    }
}

fn query_startup_impacts() -> HashMap<String, u64> {
    match run_wevtutil_query("/q:*[System[(EventID=101)]]", 40) {
        Ok(xml) => parse_startup_degradation_xml(&xml),
        Err(_) => HashMap::new(),
    }
}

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

/// Returns true if a Scheduled Task name or command belongs to critical Windows/Microsoft OS
/// infrastructure that should be flagged as protected and never auto-disabled.
pub fn is_protected_startup_item(name: &str, command: &str) -> bool {
    let n = name.trim().to_lowercase();
    let c = command.trim().to_lowercase();
    n.starts_with("\\microsoft\\windows\\")
        || n.starts_with("\\microsoft\\office\\")
        || n.contains("windows defender")
        || n.contains("securityhealth")
        || c.contains("\\windows\\system32\\securityhealthsystray.exe")
        || c.contains("\\windows defender\\")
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

/// Parses `schtasks /Query /FO CSV /V` output and returns deduplicated logon-triggered
/// Scheduled Tasks as `StartupEntry` items, flagging protected Microsoft/OS tasks.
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
        .map(|h| h.trim().to_lowercase())
        .collect();

    let col_idx = |candidates: &[&str]| -> Option<usize> {
        headers
            .iter()
            .position(|h| candidates.iter().any(|c| h == c))
    };

    let Some(task_name_col) = col_idx(&["taskname", "task name"]) else {
        return Vec::new();
    };
    let status_col = col_idx(&["scheduled task state", "status"]);
    let trigger_col = col_idx(&["schedule type", "trigger"]);
    let cmd_col = col_idx(&["task to run", "command"]);

    let mut seen: HashSet<String> = HashSet::new();
    let mut entries = Vec::new();

    for line in lines {
        let fields = parse_csv_fields(line);
        let Some(task_name_raw) = fields.get(task_name_col) else {
            continue;
        };
        let task_name = task_name_raw.trim();
        if task_name.is_empty() || task_name.eq_ignore_ascii_case("taskname") {
            continue;
        }

        let trigger = trigger_col
            .and_then(|i| fields.get(i))
            .map(|s| s.trim().to_lowercase())
            .unwrap_or_default();
        if !trigger.contains("logon") && !trigger.contains("log on") {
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
        let enabled = !status.contains("disabled");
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

fn query_logon_scheduled_tasks(impacts: &HashMap<String, u64>) -> Vec<StartupEntry> {
    let mut cmd = Command::new("schtasks");
    cmd.args(["/Query", "/FO", "CSV", "/V"])
        .creation_flags(CREATE_NO_WINDOW);
    let Some(out) = crate::project_guard::run_command_with_timeout(&mut cmd, SCHTASKS_TIMEOUT)
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let csv = String::from_utf8_lossy(&out.stdout);
    parse_logon_scheduled_tasks_csv(&csv, impacts)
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

    let session_id = new_session_id();
    let item_id = new_item_id();
    let action_kind = if enable {
        "startup_enable"
    } else {
        "startup_disable"
    };

    if matches!(scope, StartupScope::ScheduledTask) {
        if trimmed_name.starts_with('-') {
            return Err("Invalid scheduled task name".to_string());
        }
        let original_path = format!("{}\\Task\\{}", scope.as_str(), trimmed_name);
        let flag = if enable { "/ENABLE" } else { "/DISABLE" };
        let mut cmd = Command::new("schtasks");
        cmd.args(["/Change", "/TN", trimmed_name, flag])
            .creation_flags(CREATE_NO_WINDOW);
        let res = crate::project_guard::run_command_with_timeout(&mut cmd, SCHTASKS_TIMEOUT);
        return match res {
            Some(out) if out.status.success() => {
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
                        result: "ok".to_string(),
                        error: None,
                        restored_path: None,
                        restored_item_id: None,
                    },
                );
                Ok(StartupToggleResult {
                    ok: true,
                    scope: scope.as_str().to_string(),
                    name: trimmed_name.to_string(),
                    enabled: enable,
                    previous_enabled: !enable,
                    session_id,
                    item_id,
                    error: None,
                })
            }
            Some(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let err_msg = format!(
                    "Failed to {} scheduled task '{}' (Administrator privileges may be required): {}",
                    if enable { "enable" } else { "disable" },
                    trimmed_name,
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
                trimmed_name
            )),
        };
    }

    let root = RegKey::predef(scope.hkey());
    let original_path = match scope {
        StartupScope::StartupFolderUser | StartupScope::StartupFolderCommon => {
            if trimmed_name.contains('\\')
                || trimmed_name.contains('/')
                || trimmed_name.contains("..")
            {
                return Err("Invalid startup folder shortcut name".to_string());
            }
            let folder = startup_folder_path(scope)
                .ok_or_else(|| format!("Startup folder unavailable for {}", scope.as_str()))?;
            if !folder.join(trimmed_name).is_file() {
                return Err(format!(
                    "Startup shortcut '{}' not found in {}",
                    trimmed_name,
                    folder.display()
                ));
            }
            format!("{}\\StartupFolder\\{}", scope.as_str(), trimmed_name)
        }
        _ => {
            let run_key = root
                .open_subkey_with_flags(scope.run_subkey(), KEY_READ)
                .map_err(|e| format!("Could not open {} Run key: {}", scope.as_str(), e))?;

            // Verify the Run entry exists (never invent or delete Run entries).
            if run_key.get_raw_value(trimmed_name).is_err() {
                return Err(format!(
                    "Startup entry '{}' not found in {}\\{}",
                    trimmed_name,
                    scope.as_str(),
                    scope.run_subkey()
                ));
            }
            format!("{}\\Run\\{}", scope.as_str(), trimmed_name)
        }
    };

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
                    result: "ok".to_string(),
                    error: None,
                    restored_path: None,
                    restored_item_id: None,
                },
            );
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

    let restore_enable = target.action_kind == "startup_disable";
    let res = toggle_startup_entry(data_dir, scope.as_str(), &name, restore_enable)?;

    // Record restore link in journal
    let _ = append_record(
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
    );

    Ok(res)
}

// ============================================================================
// Uninstall launcher (visibly, NEVER silent)
// ============================================================================

pub fn validate_uninstall_subkey(subkey: &str) -> Result<&str, String> {
    let s = subkey.trim();
    if s.is_empty()
        || s.contains('\\')
        || s.contains('/')
        || s.contains('\0')
        || s == "."
        || s == ".."
    {
        return Err("Invalid Uninstall registry subkey name".to_string());
    }
    Ok(s)
}

/// Parses a Windows `UninstallString` into `(executable, args)` and strips any silent/quiet
/// flags so that uninstallers are NEVER run silently without the user seeing them.
pub fn parse_uninstall_command(raw: &str) -> Result<(String, Vec<String>, Vec<String>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("UninstallString is empty".to_string());
    }

    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in trimmed.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    if tokens.is_empty() {
        return Err("Could not parse executable from UninstallString".to_string());
    }

    // Handle unquoted paths with spaces like `C:\Program Files\App\uninstall.exe /arg`
    // if the first token does not look like a complete executable and a `.exe` token appears later.
    let (exe, raw_args) = if !trimmed.starts_with('"')
        && !tokens[0].to_ascii_lowercase().ends_with(".exe")
        && !tokens[0].eq_ignore_ascii_case("msiexec")
        && !tokens[0].eq_ignore_ascii_case("rundll32")
    {
        if let Some(exe_idx) = tokens
            .iter()
            .position(|t| t.to_ascii_lowercase().ends_with(".exe"))
        {
            let joined_exe = tokens[..=exe_idx].join(" ");
            let rest = tokens[exe_idx + 1..].to_vec();
            (joined_exe, rest)
        } else {
            (tokens[0].clone(), tokens[1..].to_vec())
        }
    } else {
        (tokens[0].clone(), tokens[1..].to_vec())
    };

    let mut clean_args = Vec::with_capacity(raw_args.len());
    let mut stripped = Vec::new();
    for arg in raw_args {
        let lower = arg.to_ascii_lowercase();
        let is_silent_flag = matches!(
            lower.as_str(),
            "/quiet"
                | "-quiet"
                | "--quiet"
                | "/qn"
                | "/qb!"
                | "/silent"
                | "-silent"
                | "--silent"
                | "/verysilent"
                | "-verysilent"
                | "--verysilent"
                | "/s"
                | "-s"
        );
        if is_silent_flag {
            stripped.push(arg);
        } else {
            clean_args.push(arg);
        }
    }

    Ok((exe, clean_args, stripped))
}

/// Looks up the app's `UninstallString` directly from the Windows Registry (never trusting
/// commands from the client) and launches it visibly for the user.
pub fn launch_app_uninstall(
    data_dir: &Path,
    hive_str: &str,
    subkey: &str,
) -> Result<UninstallLaunchResult, String> {
    let hive = UninstallHive::parse(hive_str)
        .ok_or_else(|| format!("Invalid Uninstall hive '{}'", hive_str))?;
    let subkey = validate_uninstall_subkey(subkey)?;

    let root = RegKey::predef(hive.hkey());
    let uninstall_root = root
        .open_subkey_with_flags(hive.uninstall_subkey(), KEY_READ)
        .map_err(|e| format!("Could not open Uninstall registry root: {}", e))?;
    let app_key = uninstall_root
        .open_subkey_with_flags(subkey, KEY_READ)
        .map_err(|e| format!("Uninstall key '{}' not found: {}", subkey, e))?;

    let display_name: String = app_key
        .get_value("DisplayName")
        .unwrap_or_else(|_| subkey.to_string());
    // Deliberately read UninstallString (NEVER QuietUninstallString).
    let uninstall_str: String = app_key
        .get_value("UninstallString")
        .map_err(|_| format!("Application '{}' has no UninstallString", display_name))?;

    let (exe, args, stripped) = parse_uninstall_command(&uninstall_str)?;

    // Spawn visibly (deliberately NO CREATE_NO_WINDOW).
    Command::new(&exe)
        .args(&args)
        .spawn()
        .map_err(|e| format!("Failed to launch uninstaller '{}': {}", exe, e))?;

    let session_id = new_session_id();
    let item_id = new_item_id();
    let _ = append_record(
        data_dir,
        &JournalRecord {
            item_id: item_id.clone(),
            session_id: session_id.clone(),
            timestamp: now_rfc3339(),
            action_kind: "uninstall_launch".to_string(),
            original_path: hive.full_key_path(subkey),
            size: 0,
            mtime: None,
            plan_id: None,
            result: "ok".to_string(),
            error: None,
            restored_path: None,
            restored_item_id: None,
        },
    );

    Ok(UninstallLaunchResult {
        ok: true,
        display_name,
        executable: exe,
        args,
        stripped_silent_flags: stripped,
        session_id,
        item_id,
    })
}

// ============================================================================
// Leftover scanner (Temp-dir testable + check_deletable)
// ============================================================================

fn normalize_identifier(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn extract_significant_tokens(s: &str) -> Vec<String> {
    let stopwords: HashSet<&str> = GENERIC_STOPWORDS.iter().copied().collect();
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .map(|tok| tok.to_ascii_lowercase())
        .filter(|tok| {
            tok.len() >= 4
                && !stopwords.contains(tok.as_str())
                && !tok.chars().all(|c| c.is_ascii_digit())
        })
        .collect()
}

fn dir_name_matches_app(dir_name: &str, app_name: &str) -> bool {
    let dir_norm = normalize_identifier(dir_name);
    let app_norm = normalize_identifier(app_name);
    if dir_norm.len() < 4 || app_norm.len() < 4 {
        return false;
    }
    let stopwords: HashSet<&str> = GENERIC_STOPWORDS.iter().copied().collect();
    if stopwords.contains(dir_norm.as_str()) {
        return false;
    }
    if dir_norm == app_norm {
        return true;
    }
    // Check if the full app name (normalized, >= 6 chars) is contained in dir_name or vice versa
    if app_norm.len() >= 6 && dir_norm.contains(&app_norm) {
        return true;
    }
    if dir_norm.len() >= 6 && app_norm.contains(&dir_norm) {
        return true;
    }
    // Check significant multi-token match
    let app_tokens = extract_significant_tokens(app_name);
    let dir_tokens = extract_significant_tokens(dir_name);
    if app_tokens.is_empty() || dir_tokens.is_empty() {
        return false;
    }
    // Single-token app name must match an exact significant token in dir_name
    if app_tokens.len() == 1 {
        let tok = &app_tokens[0];
        return tok.len() >= 5 && dir_tokens.iter().any(|dt| dt == tok);
    }
    // Multi-token app name: require at least 2 matching significant tokens
    let matches = app_tokens
        .iter()
        .filter(|at| dir_tokens.iter().any(|dt| dt == *at))
        .count();
    matches >= 2
}

fn dir_name_matches_publisher(dir_name: &str, publisher: &str) -> bool {
    let dir_norm = normalize_identifier(dir_name);
    let pub_norm = normalize_identifier(publisher);
    if dir_norm.len() < 4 || pub_norm.len() < 4 {
        return false;
    }
    if dir_norm == pub_norm {
        return true;
    }
    let pub_tokens = extract_significant_tokens(publisher);
    let dir_tokens = extract_significant_tokens(dir_name);
    pub_tokens
        .first()
        .is_some_and(|pt| pt.len() >= 4 && dir_tokens.iter().any(|dt| dt == pt))
}

fn measure_path_size_and_count(path: &Path) -> (u64, usize) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (0, 0);
    };
    if meta.is_file() {
        return (meta.len(), 1);
    }
    if !meta.is_dir() {
        return (0, 0);
    }
    let mut total_bytes = 0u64;
    let mut count = 0usize;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            count += 1;
            if count >= MAX_LEFTOVER_DIR_WALK {
                return (total_bytes, count);
            }
            let p = entry.path();
            if let Ok(m) = fs::symlink_metadata(&p) {
                if m.is_file() {
                    total_bytes = total_bytes.saturating_add(m.len());
                } else if m.is_dir() && !m.file_type().is_symlink() {
                    stack.push(p);
                }
            }
        }
    }
    (total_bytes, count)
}

/// Scans the given root directories (e.g. `%APPDATA%`, `%LOCALAPPDATA%`, `%ProgramData%` in prod,
/// or temporary directories in tests) for leftover folders/files matching `app_name` (and
/// `<Publisher>/<AppName>` two-level folders). Every candidate is validated through
/// `safety::check_deletable_with_context`.
pub fn scan_leftover_dirs_in_roots(
    app_name: &str,
    publisher: Option<&str>,
    roots: &[(&str, PathBuf)],
    safety_ctx: &SafetyContext,
) -> Vec<LeftoverFileEntry> {
    let mut found: Vec<LeftoverFileEntry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (root_label, root_path) in roots {
        let Ok(rd) = fs::read_dir(root_path) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();

            let mut candidates: Vec<PathBuf> = Vec::new();
            if dir_name_matches_app(&name, app_name) {
                candidates.push(p.clone());
            } else if let Some(pub_str) = publisher {
                if p.is_dir() && dir_name_matches_publisher(&name, pub_str) {
                    // Check children inside the publisher folder (never flag the whole publisher folder!)
                    if let Ok(sub_rd) = fs::read_dir(&p) {
                        for sub_entry in sub_rd.flatten() {
                            let sub_name = sub_entry.file_name().to_string_lossy().to_string();
                            if dir_name_matches_app(&sub_name, app_name) {
                                candidates.push(sub_entry.path());
                            }
                        }
                    }
                }
            }

            for cand in candidates {
                let key = cand.to_string_lossy().to_lowercase();
                if !seen.insert(key) {
                    continue;
                }
                let is_dir = cand.is_dir();
                let (size_bytes, file_count) = measure_path_size_and_count(&cand);
                let (deletable, block_reason) =
                    match check_deletable_with_context(&cand, safety_ctx) {
                        Ok(_) => (true, None),
                        Err(reason) => (false, Some(reason.message)),
                    };
                found.push(LeftoverFileEntry {
                    path: cand.to_string_lossy().to_string(),
                    root_label: (*root_label).to_string(),
                    is_dir,
                    size_bytes,
                    file_count,
                    deletable,
                    block_reason,
                    risk: "moderate".to_string(),
                });
            }
        }
    }

    found.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    found
}

fn default_leftover_roots() -> Vec<(&'static str, PathBuf)> {
    let mut roots = Vec::new();
    if let Ok(v) = env::var("APPDATA") {
        if !v.trim().is_empty() {
            roots.push(("%APPDATA%", PathBuf::from(v)));
        }
    }
    if let Ok(v) = env::var("LOCALAPPDATA") {
        if !v.trim().is_empty() {
            roots.push(("%LOCALAPPDATA%", PathBuf::from(v)));
        }
    }
    if let Ok(v) = env::var("ProgramData") {
        if !v.trim().is_empty() {
            roots.push(("%ProgramData%", PathBuf::from(v)));
        }
    }
    roots
}

/// Scans Windows Uninstall registry roots for keys matching `app_name` (or orphaned keys whose
/// `InstallLocation` and uninstaller binary no longer exist on disk). Read-only.
pub fn scan_orphaned_uninstall_keys(app_name_filter: Option<&str>) -> Vec<LeftoverRegistryKey> {
    let mut out = Vec::new();
    let filter_norm = app_name_filter.map(str::trim).filter(|s| !s.is_empty());

    for hive in [
        UninstallHive::Hklm,
        UninstallHive::Hklm32,
        UninstallHive::Hkcu,
    ] {
        let root = RegKey::predef(hive.hkey());
        let Ok(key) = root.open_subkey_with_flags(hive.uninstall_subkey(), KEY_READ) else {
            continue;
        };
        for sub_name in key.enum_keys().flatten() {
            let Ok(app_key) = key.open_subkey_with_flags(&sub_name, KEY_READ) else {
                continue;
            };
            let display_name: String = app_key.get_value("DisplayName").unwrap_or_default();
            let display_trimmed = display_name.trim().to_string();
            let effective_name = if display_trimmed.is_empty() {
                sub_name.clone()
            } else {
                display_trimmed.clone()
            };

            let publisher: Option<String> = app_key
                .get_value::<String, _>("Publisher")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let install_location: Option<String> = app_key
                .get_value::<String, _>("InstallLocation")
                .ok()
                .map(|s| s.trim().trim_matches('"').to_string())
                .filter(|s| !s.is_empty());
            let uninstall_string: Option<String> = app_key
                .get_value::<String, _>("UninstallString")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            let install_missing = install_location
                .as_deref()
                .is_some_and(|loc| !Path::new(loc).exists());
            let uninstaller_missing = uninstall_string
                .as_deref()
                .and_then(|u| parse_uninstall_command(u).ok())
                .is_some_and(|(exe, _, _)| {
                    let p = Path::new(&exe);
                    p.is_absolute() && !p.exists()
                });

            if let Some(target_app) = filter_norm {
                let matched = dir_name_matches_app(&effective_name, target_app)
                    || dir_name_matches_app(&sub_name, target_app);
                if !matched {
                    continue;
                }
                let reason = if install_missing && uninstaller_missing {
                    "Orphaned: InstallLocation and uninstaller binary no longer exist".to_string()
                } else if install_missing {
                    "InstallLocation folder no longer exists on disk".to_string()
                } else if uninstaller_missing {
                    "Uninstaller binary no longer exists on disk".to_string()
                } else {
                    "Matching Uninstall registry key (verify app is uninstalled before removing)"
                        .to_string()
                };
                out.push(LeftoverRegistryKey {
                    hive: hive.as_str().to_string(),
                    subkey: sub_name.clone(),
                    full_path: hive.full_key_path(&sub_name),
                    display_name: effective_name,
                    publisher,
                    install_location,
                    uninstall_string,
                    reason,
                });
            } else if install_missing && uninstaller_missing {
                out.push(LeftoverRegistryKey {
                    hive: hive.as_str().to_string(),
                    subkey: sub_name.clone(),
                    full_path: hive.full_key_path(&sub_name),
                    display_name: effective_name,
                    publisher,
                    install_location,
                    uninstall_string,
                    reason: "Orphaned: InstallLocation and uninstaller binary no longer exist"
                        .to_string(),
                });
            }
        }
    }

    out.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });
    out
}

pub fn scan_app_leftovers(
    data_dir: &Path,
    app_name: &str,
    publisher: Option<&str>,
) -> LeftoverScanResult {
    let trimmed = app_name.trim();
    let roots = default_leftover_roots();
    let safety_ctx = SafetyContext {
        data_dir: Some(data_dir.to_path_buf()),
        settings_dir: Some(data_dir.to_path_buf()),
        ..Default::default()
    };

    let files = if trimmed.is_empty() {
        Vec::new()
    } else {
        scan_leftover_dirs_in_roots(trimmed, publisher, &roots, &safety_ctx)
    };
    let registry_keys = scan_orphaned_uninstall_keys(if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    });
    let total_deletable_bytes = files
        .iter()
        .filter(|f| f.deletable)
        .map(|f| f.size_bytes)
        .sum();

    LeftoverScanResult {
        app_name: trimmed.to_string(),
        publisher: publisher.map(|s| s.to_string()),
        files,
        registry_keys,
        total_deletable_bytes,
    }
}

// ============================================================================
// .reg backup formatting, export, and opt-in per-key removal
// ============================================================================

fn escape_reg_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

fn format_hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect::<Vec<_>>()
        .join(",")
}

fn encode_utf16le_nul(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((s.len() + 1) * 2);
    for u in s.encode_utf16().chain(std::iter::once(0u16)) {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

/// Formats a Windows Registry Editor Version 5.00 `.reg` backup file for a single key and its values.
pub fn format_reg_backup(full_key_path: &str, values: &[(String, RegBackupValue)]) -> String {
    let mut out = String::new();
    out.push_str("Windows Registry Editor Version 5.00\r\n\r\n");
    out.push_str(&format!("[{}]\r\n", full_key_path));

    for (name, val) in values {
        let lhs = if name.is_empty() {
            "@".to_string()
        } else {
            format!("\"{}\"", escape_reg_string(name))
        };
        match val {
            RegBackupValue::Sz(s) => {
                out.push_str(&format!("{}=\"{}\"\r\n", lhs, escape_reg_string(s)));
            }
            RegBackupValue::ExpandSz(s) => {
                let bytes = encode_utf16le_nul(s);
                out.push_str(&format!("{}=hex(2):{}\r\n", lhs, format_hex_bytes(&bytes)));
            }
            RegBackupValue::Dword(d) => {
                out.push_str(&format!("{}=dword:{:08x}\r\n", lhs, d));
            }
            RegBackupValue::Qword(q) => {
                out.push_str(&format!(
                    "{}=hex(b):{}\r\n",
                    lhs,
                    format_hex_bytes(&q.to_le_bytes())
                ));
            }
            RegBackupValue::Binary(b) => {
                out.push_str(&format!("{}=hex:{}\r\n", lhs, format_hex_bytes(b)));
            }
            RegBackupValue::MultiSz(lines) => {
                let mut bytes = Vec::new();
                for line in lines {
                    bytes.extend_from_slice(&encode_utf16le_nul(line));
                }
                bytes.extend_from_slice(&[0u8, 0u8]);
                out.push_str(&format!("{}=hex(7):{}\r\n", lhs, format_hex_bytes(&bytes)));
            }
        }
    }
    out.push_str("\r\n");
    out
}

fn reg_value_to_backup(val: &RegValue) -> RegBackupValue {
    match val.vtype {
        REG_SZ => {
            let s = decode_utf16le_lossy(&val.bytes);
            RegBackupValue::Sz(s)
        }
        REG_EXPAND_SZ => {
            let s = decode_utf16le_lossy(&val.bytes);
            RegBackupValue::ExpandSz(s)
        }
        REG_DWORD if val.bytes.len() >= 4 => {
            let mut b = [0u8; 4];
            b.copy_from_slice(&val.bytes[..4]);
            RegBackupValue::Dword(u32::from_le_bytes(b))
        }
        REG_QWORD if val.bytes.len() >= 8 => {
            let mut b = [0u8; 8];
            b.copy_from_slice(&val.bytes[..8]);
            RegBackupValue::Qword(u64::from_le_bytes(b))
        }
        REG_MULTI_SZ => {
            let u16s: Vec<u16> = val
                .bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let parts: Vec<String> = u16s
                .split(|&u| u == 0)
                .filter(|slice| !slice.is_empty())
                .map(String::from_utf16_lossy)
                .collect();
            RegBackupValue::MultiSz(parts)
        }
        _ => RegBackupValue::Binary(val.bytes.clone()),
    }
}

fn decode_utf16le_lossy(bytes: &[u8]) -> String {
    let mut u16s: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    while u16s.last() == Some(&0) {
        u16s.pop();
    }
    String::from_utf16_lossy(&u16s)
}

fn sanitize_filename_part(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "uninstall_key".to_string()
    } else {
        cleaned
    }
}

/// Exports a `.reg` backup for a validated Uninstall registry subkey into `<data_dir>/reg_backups/`.
pub fn export_uninstall_key_reg_backup(
    data_dir: &Path,
    hive_str: &str,
    subkey: &str,
) -> Result<RegBackupResult, String> {
    let hive = UninstallHive::parse(hive_str)
        .ok_or_else(|| format!("Invalid Uninstall hive '{}'", hive_str))?;
    let subkey = validate_uninstall_subkey(subkey)?;

    let root = RegKey::predef(hive.hkey());
    let uninstall_root = root
        .open_subkey_with_flags(hive.uninstall_subkey(), KEY_READ)
        .map_err(|e| format!("Could not open Uninstall root: {}", e))?;
    let app_key = uninstall_root
        .open_subkey_with_flags(subkey, KEY_READ)
        .map_err(|e| format!("Uninstall key '{}' not found: {}", subkey, e))?;

    let mut values: Vec<(String, RegBackupValue)> = Vec::new();
    for (vname, rval) in app_key.enum_values().flatten() {
        values.push((vname, reg_value_to_backup(&rval)));
    }
    values.sort_by_key(|a| a.0.to_lowercase());

    let full_key_path = hive.full_key_path(subkey);
    let content = format_reg_backup(&full_key_path, &values);

    let backup_dir = data_dir.join("reg_backups");
    fs::create_dir_all(&backup_dir)
        .map_err(|e| format!("Failed to create reg_backups directory: {}", e))?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S");
    let filename = format!(
        "{}_{}_{}.reg",
        hive.as_str(),
        sanitize_filename_part(subkey),
        ts
    );
    let backup_path = backup_dir.join(filename);
    fs::write(&backup_path, content.as_bytes())
        .map_err(|e| format!("Failed to write .reg backup file: {}", e))?;

    Ok(RegBackupResult {
        backup_path: backup_path.to_string_lossy().to_string(),
        full_key_path,
        content,
        value_count: values.len(),
    })
}

/// Opt-in per-key removal of a validated Uninstall registry key.
/// ALWAYS exports a `.reg` backup to `<data_dir>/reg_backups/` FIRST and verifies it exists
/// on disk before removing the key. Records the removal in `journal.jsonl`.
pub fn remove_uninstall_key_with_backup(
    data_dir: &Path,
    hive_str: &str,
    subkey: &str,
) -> Result<RegRemoveResult, String> {
    let hive = UninstallHive::parse(hive_str)
        .ok_or_else(|| format!("Invalid Uninstall hive '{}'", hive_str))?;
    let subkey = validate_uninstall_subkey(subkey)?;

    // Mandatory .reg backup BEFORE any removal (fail closed).
    let backup = export_uninstall_key_reg_backup(data_dir, hive.as_str(), subkey)?;
    if !Path::new(&backup.backup_path).is_file() {
        return Err(
            "Refused to remove registry key: .reg backup file verification failed".to_string(),
        );
    }

    let root = RegKey::predef(hive.hkey());
    let uninstall_root = root
        .open_subkey_with_flags(hive.uninstall_subkey(), KEY_WRITE)
        .map_err(|e| {
            format!(
                "Could not open Uninstall root for write (Administrator privileges may be required): {}",
                e
            )
        })?;
    uninstall_root.delete_subkey_all(subkey).map_err(|e| {
        format!(
            "Failed to delete Uninstall key '{}' (backup preserved at '{}'): {}",
            backup.full_key_path, backup.backup_path, e
        )
    })?;

    let session_id = new_session_id();
    let item_id = new_item_id();
    let _ = append_record(
        data_dir,
        &JournalRecord {
            item_id: item_id.clone(),
            session_id: session_id.clone(),
            timestamp: now_rfc3339(),
            action_kind: "registry_uninstall_key_remove".to_string(),
            original_path: backup.full_key_path.clone(),
            size: 0,
            mtime: None,
            plan_id: None,
            result: "ok".to_string(),
            error: None,
            restored_path: Some(backup.backup_path.clone()),
            restored_item_id: None,
        },
    );

    Ok(RegRemoveResult {
        ok: true,
        full_key_path: backup.full_key_path,
        backup_path: backup.backup_path,
        session_id,
        item_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    fn make_temp_dir(label: &str) -> PathBuf {
        let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("atlas_ws9_{}_{}_{}", label, std::process::id(), n));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn test_startup_approved_encode_decode_enabled_and_disabled() {
        // Enabled: 12 bytes starting with 0x02, remaining zero
        let enabled_bytes = encode_startup_approved(true, None);
        assert_eq!(enabled_bytes.len(), 12);
        assert_eq!(enabled_bytes[0], 0x02);
        assert_eq!(&enabled_bytes[1..], &[0u8; 11]);

        let decoded_en = decode_startup_approved(&enabled_bytes);
        assert!(decoded_en.enabled);
        assert_eq!(decoded_en.raw_flag, 0x02);
        assert_eq!(decoded_en.disabled_at_unix_secs, None);

        // Disabled: 12 bytes starting with 0x03 + 8-byte Windows FILETIME
        // 2026-01-01T00:00:00Z -> unix 1767225600
        let unix_ts: u64 = 1_767_225_600;
        let ft = (unix_ts + WINDOWS_TO_UNIX_EPOCH_SECS) * 10_000_000;
        let disabled_bytes = encode_startup_approved(false, Some(ft));
        assert_eq!(disabled_bytes.len(), 12);
        assert_eq!(disabled_bytes[0], 0x03);
        assert_eq!(&disabled_bytes[1..4], &[0u8; 3]);

        let decoded_dis = decode_startup_approved(&disabled_bytes);
        assert!(!decoded_dis.enabled);
        assert_eq!(decoded_dis.raw_flag, 0x03);
        assert_eq!(decoded_dis.disabled_at_unix_secs, Some(unix_ts));

        // Windows also uses 0x06 (enabled) and 0x07 (disabled)
        assert!(decode_startup_approved(&[0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).enabled);
        assert!(!decode_startup_approved(&[0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).enabled);

        // Empty slice defaults to enabled
        assert!(decode_startup_approved(&[]).enabled);
    }

    #[test]
    fn test_parse_startup_journal_path() {
        assert_eq!(
            parse_startup_journal_path(r"HKCU\Run\Discord"),
            Some((StartupScope::Hkcu, "Discord".to_string()))
        );
        assert_eq!(
            parse_startup_journal_path(r"HKLM\Run\My App\Nested"),
            Some((StartupScope::Hklm, r"My App\Nested".to_string()))
        );
        assert_eq!(parse_startup_journal_path(r"HKCU\Other\Foo"), None);
        assert_eq!(parse_startup_journal_path(r"INVALID\Run\Foo"), None);
    }

    #[test]
    fn test_parse_boot_duration_and_startup_impact_xml() {
        let sample_event_100 = r#"<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'>
          <System>
            <EventID>100</EventID>
            <TimeCreated SystemTime='2026-04-10T08:15:30.1234567Z'/>
          </System>
          <EventData>
            <Data Name='MainPathBootTime'>14200</Data>
            <Data Name='BootPostBootTime'>9800</Data>
            <Data Name='BootTime'>24000</Data>
          </EventData>
        </Event>"#;

        let info = parse_boot_duration_xml(sample_event_100).expect("parse Event 100");
        assert!(info.available);
        assert_eq!(info.boot_time_ms, Some(24000));
        assert_eq!(info.main_path_boot_time_ms, Some(14200));
        assert_eq!(info.post_boot_time_ms, Some(9800));
        assert_eq!(
            info.recorded_at.as_deref(),
            Some("2026-04-10T08:15:30.1234567Z")
        );

        let sample_event_101 = r#"<Event>
          <EventData>
            <Data Name='Name'>C:\Program Files\HeavyApp\heavy.exe</Data>
            <Data Name='TotalTime'>1850</Data>
          </EventData>
        </Event>
        <Event>
          <EventData>
            <Data Name="FileName">quick.exe</Data>
            <Data Name="TotalTime">180</Data>
          </EventData>
        </Event>"#;

        let impacts = parse_startup_degradation_xml(sample_event_101);
        assert_eq!(impacts.get("heavy.exe"), Some(&1850));
        assert_eq!(impacts.get("quick.exe"), Some(&180));
        assert_eq!(classify_impact(impacts.get("heavy.exe").copied()), "high");
        assert_eq!(classify_impact(impacts.get("quick.exe").copied()), "low");
        assert_eq!(classify_impact(None), "not_measured");
    }

    #[test]
    fn test_parse_uninstall_command_strips_silent_flags() {
        let (exe, args, stripped) = parse_uninstall_command(
            r#""C:\Program Files\AcmeWidget\unins000.exe" /VERYSILENT /NORESTART"#,
        )
        .expect("parse quoted uninstall command");
        assert_eq!(exe, r"C:\Program Files\AcmeWidget\unins000.exe");
        assert_eq!(args, vec!["/NORESTART"]);
        assert_eq!(stripped, vec!["/VERYSILENT"]);

        let (msi_exe, msi_args, msi_stripped) =
            parse_uninstall_command("MsiExec.exe /X{1234-5678} /qn").expect("parse msiexec");
        assert_eq!(msi_exe, "MsiExec.exe");
        assert_eq!(msi_args, vec!["/X{1234-5678}"]);
        assert_eq!(msi_stripped, vec!["/qn"]);

        assert!(parse_uninstall_command("   ").is_err());
    }

    #[test]
    fn test_validate_uninstall_subkey_blocks_traversal() {
        assert!(validate_uninstall_subkey("MyApp_is1").is_ok());
        assert!(validate_uninstall_subkey("{1234-5678}").is_ok());
        assert!(validate_uninstall_subkey("").is_err());
        assert!(validate_uninstall_subkey("..").is_err());
        assert!(validate_uninstall_subkey(r"Foo\Bar").is_err());
        assert!(validate_uninstall_subkey("Foo/Bar").is_err());
    }

    #[test]
    fn test_leftover_scanner_on_temp_dirs_respects_check_deletable() {
        let base = make_temp_dir("leftover_scan");
        let appdata = base.join("AppData_Roaming");
        let localappdata = base.join("AppData_Local");
        let programdata = base.join("ProgramData");
        fs::create_dir_all(&appdata).unwrap();
        fs::create_dir_all(&localappdata).unwrap();
        fs::create_dir_all(&programdata).unwrap();

        // 1. Cleanable leftover folder directly matching app name
        let cleanable_dir = appdata.join("AcmeWidget");
        fs::create_dir_all(&cleanable_dir).unwrap();
        fs::write(cleanable_dir.join("settings.json"), b"{\"theme\":\"dark\"}").unwrap();

        // 2. Publisher/App nested folder containing a protected .rvt master -> MUST be blocked by check_deletable!
        let protected_dir = localappdata.join("AcmeCorp").join("AcmeWidget");
        fs::create_dir_all(&protected_dir).unwrap();
        fs::write(protected_dir.join("building_master.rvt"), b"revit-data").unwrap();

        // 3. Unrelated folder that must NOT match
        let unrelated_dir = programdata.join("TotallyDifferentTool");
        fs::create_dir_all(&unrelated_dir).unwrap();
        fs::write(unrelated_dir.join("data.bin"), b"keep-me").unwrap();

        let roots = vec![
            ("%APPDATA%", appdata.clone()),
            ("%LOCALAPPDATA%", localappdata.clone()),
            ("%ProgramData%", programdata.clone()),
        ];

        let ctx = SafetyContext {
            data_dir: Some(base.join("atlas_data")),
            settings_dir: Some(base.join("atlas_data")),
            ..Default::default()
        };

        let results = scan_leftover_dirs_in_roots("AcmeWidget", Some("AcmeCorp"), &roots, &ctx);
        assert_eq!(
            results.len(),
            2,
            "Expected 2 matching leftovers, got {:?}",
            results
        );

        let cleanable = results
            .iter()
            .find(|r| r.root_label == "%APPDATA%")
            .expect("cleanable leftover in APPDATA");
        assert!(
            cleanable.deletable,
            "Expected APPDATA leftover to be deletable"
        );
        assert!(cleanable.block_reason.is_none());
        assert_eq!(cleanable.risk, "moderate");
        assert!(cleanable.size_bytes > 0);

        let blocked = results
            .iter()
            .find(|r| r.root_label == "%LOCALAPPDATA%")
            .expect("protected leftover in LOCALAPPDATA");
        assert!(
            !blocked.deletable,
            "Expected folder with .rvt to be blocked"
        );
        assert!(blocked.block_reason.is_some());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_format_reg_backup_escaping_and_types() {
        let key_path =
            r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\AcmeWidget";
        let values = vec![
            (
                "".to_string(),
                RegBackupValue::Sz("Default Value".to_string()),
            ),
            (
                "DisplayName".to_string(),
                RegBackupValue::Sz("Acme \"Pro\" Widget".to_string()),
            ),
            (
                "InstallLocation".to_string(),
                RegBackupValue::Sz(r"C:\Program Files\Acme\Widget".to_string()),
            ),
            (
                "EstimatedSize".to_string(),
                RegBackupValue::Dword(0x00001a2b),
            ),
            (
                "ExpandPath".to_string(),
                RegBackupValue::ExpandSz("%APPDATA%".to_string()),
            ),
            (
                "RawFlags".to_string(),
                RegBackupValue::Binary(vec![0x02, 0x00, 0xff]),
            ),
        ];

        let reg_text = format_reg_backup(key_path, &values);
        assert!(reg_text.starts_with("Windows Registry Editor Version 5.00\r\n\r\n"));
        assert!(reg_text.contains(&format!("[{}]\r\n", key_path)));
        assert!(reg_text.contains("@=\"Default Value\"\r\n"));
        assert!(reg_text.contains("\"DisplayName\"=\"Acme \\\"Pro\\\" Widget\"\r\n"));
        assert!(
            reg_text.contains("\"InstallLocation\"=\"C:\\\\Program Files\\\\Acme\\\\Widget\"\r\n")
        );
        assert!(reg_text.contains("\"EstimatedSize\"=dword:00001a2b\r\n"));
        assert!(reg_text.contains("\"ExpandPath\"=hex(2):"));
        assert!(reg_text.contains("\"RawFlags\"=hex:02,00,ff\r\n"));
    }

    #[test]
    fn parse_logon_scheduled_tasks_flags_protected_microsoft_tasks() {
        let csv = concat!(
            "\"HostName\",\"TaskName\",\"Status\",\"Scheduled Task State\",\"Schedule Type\",\"Task To Run\"\r\n",
            "\"PC\",\"\\Microsoft\\Windows\\Defender\\Scan\",\"Ready\",\"Enabled\",\"At logon only\",\"C:\\Windows\\System32\\MpCmdRun.exe\"\r\n",
            "\"PC\",\"\\ThirdParty\\Updater\",\"Ready\",\"Enabled\",\"At logon only\",\"C:\\Apps\\updater.exe\"\r\n",
            "\"PC\",\"\\ThirdParty\\DailyJob\",\"Ready\",\"Enabled\",\"Daily\",\"C:\\Apps\\daily.exe\"\r\n",
            "\"PC\",\"\\ThirdParty\\DisabledLogon\",\"Disabled\",\"Disabled\",\"At logon only\",\"C:\\Apps\\off.exe\"\r\n",
        );
        let items = parse_logon_scheduled_tasks_csv(csv, &HashMap::new());
        assert_eq!(items.len(), 3);
        let ms = items
            .iter()
            .find(|e| e.name.contains("Defender"))
            .expect("MS task");
        assert!(ms.protected);
        assert_eq!(ms.source, "scheduled_task");
        let third = items
            .iter()
            .find(|e| e.name.contains("Updater"))
            .expect("3p task");
        assert!(!third.protected);
        assert!(third.enabled);
        let off = items
            .iter()
            .find(|e| e.name.contains("DisabledLogon"))
            .expect("disabled task");
        assert!(!off.enabled);
    }

    #[test]
    fn startup_folder_listing_and_journal_path_roundtrip() {
        let dir = env::temp_dir().join(format!("atlas_startup_folder_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("desktop.ini"), "[LocalizedFileNames]").unwrap();
        fs::write(dir.join("MyApp.lnk"), "shortcut").unwrap();

        let entries =
            list_startup_folder_entries_in(&dir, StartupScope::StartupFolderUser, &HashMap::new());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "MyApp.lnk");
        assert_eq!(entries[0].source, "startup_folder");
        assert_eq!(entries[0].scope, "STARTUP_USER");

        assert_eq!(
            parse_startup_journal_path(r"STARTUP_USER\StartupFolder\MyApp.lnk"),
            Some((StartupScope::StartupFolderUser, "MyApp.lnk".to_string()))
        );
        assert_eq!(
            parse_startup_journal_path(r"SCHEDULED_TASK\Task\\ThirdParty\Updater"),
            Some((
                StartupScope::ScheduledTask,
                r"\ThirdParty\Updater".to_string()
            ))
        );

        // Protected OS task cannot be disabled
        let err = toggle_startup_entry(
            &dir,
            "SCHEDULED_TASK",
            r"\Microsoft\Windows\Defender\Scan",
            false,
        )
        .unwrap_err();
        assert!(err.contains("protected"));

        let _ = fs::remove_dir_all(&dir);
    }
}

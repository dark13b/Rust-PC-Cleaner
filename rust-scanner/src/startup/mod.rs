mod approved;
mod boot_events;
mod entries;
mod leftovers;
mod reg_backup;
#[cfg(test)]
mod tests;
mod uninstaller;

pub use approved::{
    current_windows_filetime, decode_startup_approved, encode_startup_approved,
    filetime_to_unix_secs,
};
pub use boot_events::{
    parse_boot_duration_xml, parse_startup_degradation_xml, query_boot_duration,
};
pub use entries::{
    get_startup_overview, is_protected_startup_item, list_startup_entries,
    list_startup_folder_entries_in, parse_logon_scheduled_tasks_csv,
    parse_logon_scheduled_tasks_xml, parse_startup_journal_path, startup_folder_path,
    toggle_startup_entry, undo_startup_toggle,
};
pub use leftovers::{
    scan_app_leftovers, scan_leftover_dirs_in_roots, scan_orphaned_uninstall_keys,
};
pub use reg_backup::{
    export_uninstall_key_reg_backup, format_reg_backup, remove_uninstall_key_with_backup,
};
pub use uninstaller::{
    launch_app_uninstall, parse_uninstall_command, validate_and_resolve_uninstall_exe,
    validate_uninstall_subkey,
};

use crate::platform::registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use serde::{Deserialize, Serialize};
pub(super) const CREATE_NO_WINDOW: u32 = 0x08000000;
pub(super) const WINDOWS_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
pub(super) const MAX_LEFTOVER_DIR_WALK: usize = 50_000;

const RUN_SUBKEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const RUN32_SUBKEY: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_APPROVED_RUN: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const STARTUP_APPROVED_RUN32: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32";
const STARTUP_APPROVED_FOLDER: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";
pub(super) const SCHTASKS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const UNINSTALL_SUBKEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL32_SUBKEY: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

pub(super) const GENERIC_STOPWORDS: &[&str] = &[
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
    "mozilla",
    "jetbrains",
    "python",
    "oracle",
    "autodesk",
    "vmware",
    "docker",
    "logitech",
    "corsair",
    "razer",
    "valve",
    "steam",
    "epicgames",
    "ubisoft",
    "blizzard",
    "rockstar",
    "electronicarts",
    "discord",
    "github",
    "cursor",
    "openai",
    "anthropic",
    "dropbox",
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

use super::{StartupApprovedState, WINDOWS_TO_UNIX_EPOCH_SECS};
use chrono::{DateTime, Utc};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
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

pub(super) fn unix_secs_to_rfc3339(secs: u64) -> Option<String> {
    DateTime::<Utc>::from_timestamp(secs as i64, 0)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

pub(super) fn classify_impact(impact_ms: Option<u64>) -> &'static str {
    match impact_ms {
        Some(ms) if ms >= 1000 => "high",
        Some(ms) if ms >= 300 => "medium",
        Some(_) => "low",
        None => "not_measured",
    }
}

pub(super) fn extract_exe_basename_lower(command: &str) -> Option<String> {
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

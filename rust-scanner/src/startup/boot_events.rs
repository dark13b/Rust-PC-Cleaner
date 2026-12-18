use super::{BootDurationInfo, CREATE_NO_WINDOW};
use crate::platform::resolve_system32_exe;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const WEVTUTIL_TIMEOUT: Duration = Duration::from_secs(10);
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
    let mut cmd = Command::new(resolve_system32_exe("wevtutil.exe"));
    cmd.args([
        "qe",
        "Microsoft-Windows-Diagnostics-Performance/Operational",
        query,
        &count_arg,
        "/rd:true",
        "/f:xml",
    ])
    .creation_flags(CREATE_NO_WINDOW);
    let out = crate::project_guard::run_command_with_timeout(&mut cmd, WEVTUTIL_TIMEOUT)
        .ok_or_else(|| "wevtutil timed out or unavailable".to_string())?;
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

pub(super) fn query_startup_impacts() -> HashMap<String, u64> {
    match run_wevtutil_query("/q:*[System[(EventID=101)]]", 40) {
        Ok(xml) => parse_startup_degradation_xml(&xml),
        Err(_) => HashMap::new(),
    }
}

//! Real-Time Uninstall Sentinel.
//!
//! Lightweight opt-in background watcher on HKLM/HKCU `Uninstall` keys using
//! `RegNotifyChangeKeyValue` (with pure `diff_uninstall_snapshots` fallback for tests).
//! When a newly removed app is detected, runs a read-only `startup::scan_app_leftovers`
//! scan and records an alert event for tray/API notification. Never auto-deletes anything.

use crate::journal::{new_item_id, now_rfc3339};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

const MAX_SENTINEL_ALERTS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallSnapshotEntry {
    pub hive: String,
    pub subkey: String,
    pub display_name: String,
    pub publisher: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallAlertEvent {
    pub event_id: String,
    pub detected_at: String,
    pub app_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    pub leftover_count: usize,
    pub leftover_bytes: u64,
    pub leftover_paths: Vec<String>,
    pub dismissed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UninstallSentinelStatus {
    pub enabled: bool,
    pub watching_keys: usize,
    pub tracked_apps_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<String>,
    pub events: Vec<UninstallAlertEvent>,
}

/// Pure testable diff returning entries present in `previous` that disappeared in `current`.
pub fn diff_uninstall_snapshots(
    previous: &HashMap<String, UninstallSnapshotEntry>,
    current: &HashMap<String, UninstallSnapshotEntry>,
) -> Vec<UninstallSnapshotEntry> {
    let mut removed: Vec<UninstallSnapshotEntry> = previous
        .iter()
        .filter(|(k, _)| !current.contains_key(*k))
        .map(|(_, v)| v.clone())
        .collect();
    removed.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    removed
}

/// Builds a read-only alert event for a removed application using `scan_app_leftovers`.
pub fn build_alert_for_removed_app(entry: &UninstallSnapshotEntry) -> UninstallAlertEvent {
    let data_dir = crate::paths::resolve_data_dir_path(false);
    let leftover = crate::startup::scan_app_leftovers(
        &data_dir,
        &entry.display_name,
        entry.publisher.as_deref(),
    );
    let leftover_paths: Vec<String> = leftover
        .files
        .iter()
        .map(|f| f.path.clone())
        .chain(leftover.registry_keys.iter().map(|r| r.full_path.clone()))
        .collect();
    let leftover_count = leftover_paths.len();
    UninstallAlertEvent {
        event_id: new_item_id(),
        detected_at: now_rfc3339(),
        app_name: entry.display_name.clone(),
        publisher: entry.publisher.clone(),
        leftover_count,
        leftover_bytes: leftover.total_deletable_bytes,
        leftover_paths,
        dismissed: false,
    }
}

#[cfg(target_os = "windows")]
fn capture_uninstall_snapshot() -> HashMap<String, UninstallSnapshotEntry> {
    use crate::platform::registry::{RegKey, KEY_READ};
    use crate::startup::UninstallHive;

    let mut out = HashMap::new();
    for hive in [
        UninstallHive::Hkcu,
        UninstallHive::Hklm,
        UninstallHive::Hklm32,
    ] {
        let Ok(root) =
            RegKey::predef(hive.hkey()).open_subkey_with_flags(hive.uninstall_subkey(), KEY_READ)
        else {
            continue;
        };
        for subkey in root.enum_keys().flatten() {
            let Ok(app_key) = root.open_subkey_with_flags(&subkey, KEY_READ) else {
                continue;
            };
            let display_name = app_key
                .get_value::<String>("DisplayName")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let Some(display_name) = display_name else {
                continue;
            };
            let publisher = app_key
                .get_value::<String>("Publisher")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let key_id = format!("{}:{}", hive.as_str(), subkey.to_ascii_lowercase());
            out.insert(
                key_id,
                UninstallSnapshotEntry {
                    hive: hive.as_str().to_string(),
                    subkey,
                    display_name,
                    publisher,
                },
            );
        }
    }
    out
}

#[derive(Default)]
struct SentinelInner {
    enabled: bool,
    tracked_apps_count: usize,
    last_checked_at: Option<String>,
    stop_flag: Option<Arc<AtomicBool>>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct SentinelMeta {
    watching_keys: usize,
    tracked_apps_count: usize,
    last_checked_at: Option<String>,
    last_snapshot: HashMap<String, UninstallSnapshotEntry>,
}

fn push_alert(alerts: &mut Vec<UninstallAlertEvent>, ev: UninstallAlertEvent) {
    if alerts.len() >= MAX_SENTINEL_ALERTS {
        alerts.remove(0);
    }
    alerts.push(ev);
}

#[cfg(target_os = "windows")]
fn run_watcher_loop(
    stop: Arc<AtomicBool>,
    alerts: Arc<Mutex<Vec<UninstallAlertEvent>>>,
    meta: Arc<Mutex<SentinelMeta>>,
) {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
        HKEY_LOCAL_MACHINE, KEY_NOTIFY, REG_NOTIFY_CHANGE_NAME,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects};

    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 258;
    const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
    const UNINSTALL32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

    let mut handles: Vec<(HKEY, *mut c_void)> = Vec::new();
    let targets = [
        (HKEY_CURRENT_USER, UNINSTALL),
        (HKEY_LOCAL_MACHINE, UNINSTALL),
        (HKEY_LOCAL_MACHINE, UNINSTALL32),
    ];

    unsafe {
        for (hive, subkey) in targets {
            let wide: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
            let mut hkey: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(hive, wide.as_ptr(), 0, KEY_NOTIFY, &mut hkey) == ERROR_SUCCESS {
                let evt = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
                if !evt.is_null() {
                    if RegNotifyChangeKeyValue(hkey, 1, REG_NOTIFY_CHANGE_NAME, evt, 1)
                        == ERROR_SUCCESS
                    {
                        handles.push((hkey, evt));
                    } else {
                        CloseHandle(evt);
                        RegCloseKey(hkey);
                    }
                } else {
                    RegCloseKey(hkey);
                }
            }
        }
    }

    let mut prev = capture_uninstall_snapshot();
    {
        let mut mg = meta.lock().unwrap_or_else(|e| e.into_inner());
        mg.watching_keys = handles.len();
        mg.tracked_apps_count = prev.len();
        mg.last_checked_at = Some(now_rfc3339());
        mg.last_snapshot = prev.clone();
    }

    while !stop.load(Ordering::Relaxed) {
        if handles.is_empty() {
            std::thread::sleep(std::time::Duration::from_secs(5));
        } else {
            let raw_events: Vec<*mut c_void> = handles.iter().map(|(_, e)| *e).collect();
            let rc = unsafe {
                WaitForMultipleObjects(raw_events.len() as u32, raw_events.as_ptr(), 0, 1500)
            };
            if rc == WAIT_TIMEOUT {
                continue;
            }
            if let Some(idx) = rc.checked_sub(WAIT_OBJECT_0).map(|v| v as usize) {
                if idx < raw_events.len() {
                    let (hkey, evt) = handles[idx];
                    unsafe {
                        let _ = RegNotifyChangeKeyValue(hkey, 1, REG_NOTIFY_CHANGE_NAME, evt, 1);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            }
        }

        if stop.load(Ordering::Relaxed) {
            break;
        }
        let curr = capture_uninstall_snapshot();
        let removed = diff_uninstall_snapshots(&prev, &curr);
        if !removed.is_empty() {
            let mut guard = alerts.lock().unwrap_or_else(|e| e.into_inner());
            for app in removed {
                push_alert(&mut guard, build_alert_for_removed_app(&app));
            }
        }
        {
            let mut mg = meta.lock().unwrap_or_else(|e| e.into_inner());
            mg.tracked_apps_count = curr.len();
            mg.last_checked_at = Some(now_rfc3339());
            mg.last_snapshot = curr.clone();
        }
        prev = curr;
    }

    unsafe {
        for (hkey, evt) in handles {
            CloseHandle(evt);
            RegCloseKey(hkey);
        }
    }
}

struct GlobalSentinel {
    inner: Mutex<SentinelInner>,
    alerts: Arc<Mutex<Vec<UninstallAlertEvent>>>,
    meta: Arc<Mutex<SentinelMeta>>,
}

fn global_sentinel() -> &'static GlobalSentinel {
    static INSTANCE: OnceLock<GlobalSentinel> = OnceLock::new();
    INSTANCE.get_or_init(|| GlobalSentinel {
        inner: Mutex::new(SentinelInner::default()),
        alerts: Arc::new(Mutex::new(Vec::new())),
        meta: Arc::new(Mutex::new(SentinelMeta::default())),
    })
}

/// Starts the opt-in background Uninstall Sentinel watcher (idempotent).
pub fn start_sentinel() -> UninstallSentinelStatus {
    let gs = global_sentinel();
    let mut inner = gs.inner.lock().unwrap_or_else(|e| e.into_inner());
    if inner.enabled {
        drop(inner);
        return sentinel_status();
    }

    #[cfg(target_os = "windows")]
    {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let alerts_bg = Arc::clone(&gs.alerts);
        let meta_bg = Arc::clone(&gs.meta);
        if let Ok(h) = std::thread::Builder::new()
            .name("atlas-uninstall-sentinel".to_string())
            .spawn(move || run_watcher_loop(stop_bg, alerts_bg, meta_bg))
        {
            inner.enabled = true;
            inner.stop_flag = Some(stop);
            inner.worker = Some(h);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        inner.enabled = false;
    }
    drop(inner);
    sentinel_status()
}

/// Stops the background Uninstall Sentinel watcher cleanly.
pub fn stop_sentinel() -> UninstallSentinelStatus {
    let gs = global_sentinel();
    let (worker, stop_flag) = {
        let mut inner = gs.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.enabled = false;
        (inner.worker.take(), inner.stop_flag.take())
    };
    if let Some(flag) = stop_flag {
        flag.store(true, Ordering::Relaxed);
    }
    if let Some(h) = worker {
        let _ = h.join();
    }
    if let Ok(mut mg) = gs.meta.lock() {
        mg.watching_keys = 0;
    }
    sentinel_status()
}

/// Runs an immediate read-only snapshot diff against the last known installed-apps set.
pub fn check_now() -> (usize, Vec<UninstallAlertEvent>) {
    let gs = global_sentinel();
    #[cfg(target_os = "windows")]
    let curr = capture_uninstall_snapshot();
    #[cfg(not(target_os = "windows"))]
    let curr: HashMap<String, UninstallSnapshotEntry> = HashMap::new();

    let removed = {
        let mut mg = gs.meta.lock().unwrap_or_else(|e| e.into_inner());
        let removed = if mg.last_snapshot.is_empty() {
            Vec::new()
        } else {
            diff_uninstall_snapshots(&mg.last_snapshot, &curr)
        };
        mg.tracked_apps_count = curr.len();
        mg.last_checked_at = Some(now_rfc3339());
        mg.last_snapshot = curr;
        removed
    };
    let new_events = removed.len();
    let mut alerts = gs.alerts.lock().unwrap_or_else(|e| e.into_inner());
    for app in removed {
        push_alert(&mut alerts, build_alert_for_removed_app(&app));
    }
    (new_events, alerts.clone())
}

/// Returns current sentinel status and buffered uninstall alert events.
pub fn sentinel_status() -> UninstallSentinelStatus {
    let gs = global_sentinel();
    let inner = gs.inner.lock().unwrap_or_else(|e| e.into_inner());
    let mg = gs.meta.lock().unwrap_or_else(|e| e.into_inner());
    let events = gs.alerts.lock().unwrap_or_else(|e| e.into_inner()).clone();
    UninstallSentinelStatus {
        enabled: inner.enabled,
        watching_keys: if inner.enabled { mg.watching_keys } else { 0 },
        tracked_apps_count: mg.tracked_apps_count.max(inner.tracked_apps_count),
        last_checked_at: mg
            .last_checked_at
            .clone()
            .or_else(|| inner.last_checked_at.clone()),
        events,
    }
}

/// Clears buffered uninstall alerts (does not touch any files or registry keys).
pub fn clear_sentinel_alerts() {
    let gs = global_sentinel();
    gs.alerts.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_detects_only_removed_uninstall_entries() {
        let mut prev = HashMap::new();
        prev.insert(
            "HKCU:app1".to_string(),
            UninstallSnapshotEntry {
                hive: "HKCU".to_string(),
                subkey: "App1".to_string(),
                display_name: "Old App".to_string(),
                publisher: Some("Acme".to_string()),
            },
        );
        prev.insert(
            "HKLM:app2".to_string(),
            UninstallSnapshotEntry {
                hive: "HKLM".to_string(),
                subkey: "App2".to_string(),
                display_name: "Kept App".to_string(),
                publisher: None,
            },
        );

        let mut curr = HashMap::new();
        curr.insert(
            "HKLM:app2".to_string(),
            prev.get("HKLM:app2").unwrap().clone(),
        );
        curr.insert(
            "HKCU:app3".to_string(),
            UninstallSnapshotEntry {
                hive: "HKCU".to_string(),
                subkey: "App3".to_string(),
                display_name: "New App".to_string(),
                publisher: None,
            },
        );

        let removed = diff_uninstall_snapshots(&prev, &curr);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].display_name, "Old App");
    }

    #[test]
    fn push_alert_enforces_ring_buffer_cap() {
        let mut buf = Vec::new();
        for i in 0..(MAX_SENTINEL_ALERTS + 5) {
            push_alert(
                &mut buf,
                UninstallAlertEvent {
                    event_id: format!("id-{i}"),
                    detected_at: "2026-01-01T00:00:00Z".to_string(),
                    app_name: format!("App {i}"),
                    publisher: None,
                    leftover_count: 0,
                    leftover_bytes: 0,
                    leftover_paths: Vec::new(),
                    dismissed: false,
                },
            );
        }
        assert_eq!(buf.len(), MAX_SENTINEL_ALERTS);
        assert_eq!(buf[0].event_id, "id-5");
    }
}

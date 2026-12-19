//! Phase 3 Worker 1 HTTP routes (`#103, #106, #107, #108, #109, #110, #111, #112, #130, #131,
//! #134, #135, #136, #137, #138, #140, #153`).

#[path = "../collectors/autoruns_audit.rs"]
mod autoruns_audit;
#[path = "../collectors/battery_health.rs"]
mod battery_health;
#[path = "../collectors/smart_nvme.rs"]
mod smart_nvme;

use super::AppState;
use crate::cleaners::{hygiene, perceptual, windows};
use crate::platform::resolve_system32_exe;
use crate::scanner::{
    archive_peek, cloud_audit, forensics, fs_meta, readonly_volume, reparse_topology,
};
use crate::snapshots;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(super) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/scanner/space-overhead", get(api_space_overhead))
        .route("/api/snapshots/list", get(api_snapshots_list))
        .route("/api/snapshots/compare", get(api_snapshots_compare))
        .route("/api/scanner/cloud-footprint", get(api_cloud_footprint))
        .route("/api/scanner/cloud-dehydrate", post(api_cloud_dehydrate))
        .route("/api/duplicates/near-scan", post(api_near_scan))
        .route("/api/scanner/reparse-topology", get(api_reparse_topology))
        .route("/api/scanner/external-volumes", get(api_external_volumes))
        .route("/api/scanner/external-analyze", post(api_external_analyze))
        .route("/api/scanner/archive-peek", post(api_archive_peek))
        .route("/api/scanner/forensics", get(api_forensics))
        .route("/api/windows/installer-audit", get(api_installer_audit))
        .route(
            "/api/cleaners/superseded-installers",
            get(api_superseded_installers),
        )
        .route("/api/system/autoruns-audit", get(api_autoruns_audit))
        .route("/api/hardware/smart", get(api_hardware_smart))
        .route("/api/startup/boot-timeline", get(api_boot_timeline))
        .route("/api/windows/component-store", post(api_component_store))
        .route("/api/hardware/battery", get(api_hardware_battery))
        .route("/api/system/appx-packages", get(api_appx_packages))
        .route("/api/preview/thumb", get(api_preview_thumb))
        .route("/api/preview/exif", post(api_preview_exif))
}

#[derive(Deserialize)]
struct DriveQuery {
    drive: Option<String>,
}

#[derive(Deserialize)]
struct CompareQuery {
    #[serde(default)]
    base: String,
    #[serde(default)]
    target: String,
}

#[derive(Deserialize)]
struct DehydrateReq {
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default = "default_true")]
    dry_run: bool,
    #[serde(default)]
    confirmed: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct NearScanReq {
    #[serde(default)]
    roots: Vec<String>,
}

#[derive(Deserialize)]
struct RootReq {
    root: String,
}

#[derive(Deserialize)]
struct PathReq {
    path: String,
}

#[derive(Deserialize)]
struct ComponentStoreReq {
    #[serde(default)]
    run_dism: bool,
}

#[derive(Deserialize)]
struct ThumbQuery {
    path: String,
}

#[derive(Deserialize)]
struct ExifReq {
    #[serde(default)]
    paths: Vec<String>,
}

async fn api_space_overhead(
    State(state): State<Arc<AppState>>,
    Query(q): Query<DriveQuery>,
) -> Json<fs_meta::SpaceOverheadReport> {
    let drive = q.drive.unwrap_or_else(|| "C:".to_string());
    let data_dir = state.data_dir.clone();
    let report = tokio::task::spawn_blocking(move || {
        let visible_bytes = crate::paths::safe_read_json(&data_dir.join("storage.json"))
            .and_then(|v| {
                v["drives"].as_array().and_then(|arr| {
                    let want = drive.trim().trim_end_matches('\\').to_ascii_lowercase();
                    arr.iter().find_map(|d| {
                        let drv = d["drive"]
                            .as_str()?
                            .trim_end_matches('\\')
                            .to_ascii_lowercase();
                        (drv == want).then(|| d["scanned_bytes"].as_u64()).flatten()
                    })
                })
            })
            .unwrap_or(0);
        fs_meta::analyze_space_overhead(&drive, visible_bytes)
    })
    .await
    .unwrap_or_else(|_| fs_meta::SpaceOverheadReport {
        drive: "C:".to_string(),
        visible_bytes: 0,
        vss_used_bytes: None,
        vss_allocated_bytes: None,
        vss_requires_elevation: false,
        system_volume_info_bytes: 0,
        sparse_saved_bytes: 0,
        ads_total_bytes: 0,
        top_ads_streams: Vec::new(),
    });
    Json(report)
}

async fn api_snapshots_list(State(state): State<Arc<AppState>>) -> Json<Value> {
    let snaps = snapshots::list_snapshots(&state.data_dir);
    Json(json!({ "snapshots": snaps }))
}

async fn api_snapshots_compare(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CompareQuery>,
) -> Json<snapshots::SnapshotCompareResponse> {
    let base = if q.base.trim().is_empty() {
        "last_scan"
    } else {
        q.base.trim()
    };
    let target = if q.target.trim().is_empty() {
        "latest"
    } else {
        q.target.trim()
    };
    Json(snapshots::compare_snapshots_by_id(
        &state.data_dir,
        base,
        target,
    ))
}

async fn api_cloud_footprint() -> Json<cloud_audit::CloudFootprintReport> {
    let report = tokio::task::spawn_blocking(cloud_audit::scan_cloud_footprint)
        .await
        .unwrap_or(cloud_audit::CloudFootprintReport {
            providers: Vec::new(),
        });
    Json(report)
}

async fn api_cloud_dehydrate(
    Json(req): Json<DehydrateReq>,
) -> Result<Json<cloud_audit::CloudDehydrateResult>, (StatusCode, Json<Value>)> {
    let mut validated_paths = Vec::with_capacity(req.paths.len());
    for raw in &req.paths {
        let p = super::validate_local_fs_path(raw)
            .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
        validated_paths.push(p);
    }
    let onedrive_roots: Vec<PathBuf> = cloud_audit::discover_cloud_roots()
        .into_iter()
        .filter(|(name, _)| name == "OneDrive")
        .map(|(_, p)| p)
        .collect();
    match cloud_audit::dehydrate_onedrive_paths(
        &validated_paths,
        req.dry_run,
        req.confirmed,
        &onedrive_roots,
    ) {
        Ok(res) => Ok(Json(res)),
        Err(e) => Err((StatusCode::BAD_REQUEST, Json(json!({ "error": e })))),
    }
}

async fn api_near_scan(
    Json(req): Json<NearScanReq>,
) -> Result<Json<perceptual::near_duplicates::NearDuplicateReport>, (StatusCode, Json<Value>)> {
    if !req.roots.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Custom roots are not permitted over HTTP" })),
        ));
    }
    let roots: Vec<PathBuf> = std::env::var("USERPROFILE")
        .ok()
        .map(|p| {
            let b = PathBuf::from(p);
            vec![b.join("Documents"), b.join("Downloads"), b.join("Music")]
        })
        .unwrap_or_default();
    let report = tokio::task::spawn_blocking(move || {
        perceptual::near_duplicates::scan_near_duplicates(&roots)
    })
    .await
    .unwrap_or(perceptual::near_duplicates::NearDuplicateReport {
        doc_groups: Vec::new(),
        audio_groups: Vec::new(),
    });
    Ok(Json(report))
}

async fn api_reparse_topology(
    Query(q): Query<DriveQuery>,
) -> Json<reparse_topology::ReparseTopologyReport> {
    let drive = q.drive.unwrap_or_else(|| "C:".to_string());
    let report =
        tokio::task::spawn_blocking(move || reparse_topology::scan_reparse_topology(&drive))
            .await
            .unwrap_or(reparse_topology::ReparseTopologyReport { links: Vec::new() });
    Json(report)
}

async fn api_external_volumes() -> Json<Value> {
    let volumes = tokio::task::spawn_blocking(readonly_volume::list_external_volumes)
        .await
        .unwrap_or_default();
    Json(json!({ "volumes": volumes }))
}

async fn api_external_analyze(
    Json(req): Json<RootReq>,
) -> Result<Json<readonly_volume::ExternalAnalyzeReport>, (StatusCode, Json<Value>)> {
    let res =
        tokio::task::spawn_blocking(move || readonly_volume::analyze_external_volume(&req.root))
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
    res.map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))
}

async fn api_archive_peek(
    Json(req): Json<PathReq>,
) -> Result<Json<archive_peek::ArchivePeekReport>, (StatusCode, Json<Value>)> {
    let clean = super::validate_local_fs_path(&req.path)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    let path = PathBuf::from(clean);
    let res = tokio::task::spawn_blocking(move || archive_peek::peek_archive(&path))
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    res.map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))
}

async fn api_forensics() -> Json<forensics::ForensicsReport> {
    let report = tokio::task::spawn_blocking(forensics::scan_default_forensics)
        .await
        .unwrap_or(forensics::ForensicsReport {
            runaway_logs: Vec::new(),
            magic_mismatches: Vec::new(),
        });
    Json(report)
}

async fn api_installer_audit() -> Json<windows::InstallerAuditReport> {
    let report = tokio::task::spawn_blocking(windows::audit_windows_installer_orphans)
        .await
        .unwrap_or(windows::InstallerAuditReport {
            installer_dir: r"C:\Windows\Installer".to_string(),
            read_only: true,
            referenced_count: 0,
            referenced_bytes: 0,
            orphaned_count: 0,
            orphaned_bytes: 0,
            orphans: Vec::new(),
        });
    Json(report)
}

async fn api_superseded_installers() -> Json<Value> {
    let groups = tokio::task::spawn_blocking(hygiene::scan_superseded_installers)
        .await
        .unwrap_or_default();
    Json(json!({ "groups": groups }))
}

async fn api_autoruns_audit() -> Json<autoruns_audit::AutorunsAuditReport> {
    let report = tokio::task::spawn_blocking(autoruns_audit::collect_autoruns_audit)
        .await
        .unwrap_or(autoruns_audit::AutorunsAuditReport {
            read_only: true,
            entries: Vec::new(),
        });
    Json(report)
}

async fn api_hardware_smart() -> Json<smart_nvme::SmartReport> {
    let report = tokio::task::spawn_blocking(smart_nvme::collect_smart_health)
        .await
        .unwrap_or(smart_nvme::SmartReport { drives: Vec::new() });
    Json(report)
}

async fn api_hardware_battery() -> Json<battery_health::BatteryHealthReport> {
    let report = tokio::task::spawn_blocking(battery_health::collect_battery_health)
        .await
        .unwrap_or(battery_health::BatteryHealthReport {
            has_battery: false,
            ac_only_desktop: true,
            ac_online: true,
            charge_pct: None,
            design_capacity_mwh: None,
            full_charge_capacity_mwh: None,
            health_pct: None,
            wear_pct: None,
            cycle_count: None,
            rate_mw: None,
        });
    Json(report)
}

async fn api_component_store(
    Json(req): Json<ComponentStoreReq>,
) -> Json<windows::ComponentStoreReport> {
    let report =
        tokio::task::spawn_blocking(move || windows::analyze_component_store(req.run_dism))
            .await
            .unwrap_or(windows::ComponentStoreReport {
                elevated: false,
                hiberfil_bytes: 0,
                pagefile_bytes: 0,
                swapfile_bytes: 0,
                winsxs_actual_bytes: None,
                winsxs_reclaimable_bytes: None,
                cleanup_recommended: None,
                dism_note: "Component store analyzer failed".to_string(),
                guided_commands: Vec::new(),
            });
    Json(report)
}

// ============================================================================
// #136: 30-boot Event 100 timeline & Event IDs 101–109 degraders
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct BootTimelinePoint {
    pub timestamp: String,
    pub total_ms: u64,
    pub main_path_ms: u64,
    pub post_boot_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct BootDegraderEntry {
    pub name: String,
    pub friendly_name: String,
    pub degradation_ms: u64,
    pub event_id: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct BootTimelineReport {
    pub boots: Vec<BootTimelinePoint>,
    pub degraders: Vec<BootDegraderEntry>,
}

fn xml_data_value(xml: &str, name: &str) -> Option<String> {
    for quote in ['\'', '"'] {
        let needle = format!("Name={quote}{name}{quote}>");
        if let Some(start) = xml.find(&needle) {
            let after = &xml[start + needle.len()..];
            if let Some(end) = after.find("</Data>") {
                return Some(after[..end].trim().to_string());
            }
        }
    }
    None
}

fn xml_attr(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let start = xml.find(&format!("<{tag}"))?;
    let header = &xml[start..start + xml[start..].find('>')?];
    for quote in ['\'', '"'] {
        let needle = format!("{attr}={quote}");
        if let Some(a) = header.find(&needle) {
            let rest = &header[a + needle.len()..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

pub(crate) fn parse_boot_timeline_xml(boots_xml: &str, degraders_xml: &str) -> BootTimelineReport {
    let mut boots = Vec::new();
    for chunk in boots_xml.split("</Event>") {
        if !chunk.contains("<Event") {
            continue;
        }
        let total_ms = xml_data_value(chunk, "BootTime")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        if total_ms == 0 {
            continue;
        }
        boots.push(BootTimelinePoint {
            timestamp: xml_attr(chunk, "TimeCreated", "SystemTime").unwrap_or_default(),
            total_ms,
            main_path_ms: xml_data_value(chunk, "MainPathBootTime")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            post_boot_ms: xml_data_value(chunk, "BootPostBootTime")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        });
        if boots.len() >= 30 {
            break;
        }
    }

    let mut degraders = Vec::new();
    for chunk in degraders_xml.split("</Event>") {
        if !chunk.contains("<Event") {
            continue;
        }
        let event_id = chunk
            .split("<EventID>")
            .nth(1)
            .and_then(|s| s.split("</EventID>").next())
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(101);
        if !(101..=109).contains(&event_id) {
            continue;
        }
        let name = xml_data_value(chunk, "Name")
            .or_else(|| xml_data_value(chunk, "FileName"))
            .unwrap_or_default();
        let friendly_name = xml_data_value(chunk, "FriendlyName").unwrap_or_else(|| name.clone());
        let degradation_ms = xml_data_value(chunk, "DegradationTime")
            .or_else(|| xml_data_value(chunk, "TotalTime"))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        if !name.is_empty() && degradation_ms > 0 {
            degraders.push(BootDegraderEntry {
                name,
                friendly_name,
                degradation_ms,
                event_id,
            });
        }
    }
    degraders.sort_by_key(|d| std::cmp::Reverse(d.degradation_ms));
    degraders.truncate(30);
    BootTimelineReport { boots, degraders }
}

fn run_wevtutil_xml(query: &str, count: usize) -> String {
    let mut cmd = Command::new(resolve_system32_exe("wevtutil.exe"));
    cmd.args([
        "qe",
        "Microsoft-Windows-Diagnostics-Performance/Operational",
        query,
        &format!("/c:{count}"),
        "/rd:true",
        "/f:xml",
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    crate::project_guard::run_command_with_timeout(&mut cmd, Duration::from_secs(10))
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

async fn api_boot_timeline() -> Json<BootTimelineReport> {
    let report = tokio::task::spawn_blocking(|| {
        let boots_xml = run_wevtutil_xml("/q:*[System[(EventID=100)]]", 30);
        let deg_xml = run_wevtutil_xml("/q:*[System[(EventID>=101 and EventID<=109)]]", 60);
        parse_boot_timeline_xml(&boots_xml, &deg_xml)
    })
    .await
    .unwrap_or(BootTimelineReport {
        boots: Vec::new(),
        degraders: Vec::new(),
    });
    Json(report)
}

// ============================================================================
// #140: Read-only AppX / Microsoft Store package inventory
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct AppxPackageInfo {
    pub name: String,
    pub package_full_name: String,
    pub publisher: String,
    pub version: String,
    pub install_location: String,
    pub size_bytes: u64,
    pub removal_preview_cmd: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct AppxPackagesReport {
    pub read_only: bool,
    pub packages: Vec<AppxPackageInfo>,
}

pub(crate) fn parse_appx_packages_json(raw: &str) -> Vec<AppxPackageInfo> {
    let Ok(val) = serde_json::from_str::<Value>(raw.trim()) else {
        return Vec::new();
    };
    let rows: Vec<&Value> = match &val {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(_) => vec![&val],
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for item in rows {
        if item["IsFramework"].as_bool().unwrap_or(false)
            || item["NonRemovable"].as_bool().unwrap_or(false)
        {
            continue;
        }
        let name = item["Name"].as_str().unwrap_or("").trim();
        let full = item["PackageFullName"].as_str().unwrap_or("").trim();
        if name.is_empty() || full.is_empty() || name.starts_with("Microsoft.Windows.") {
            continue;
        }
        out.push(AppxPackageInfo {
            name: name.to_string(),
            package_full_name: full.to_string(),
            publisher: item["Publisher"].as_str().unwrap_or("").trim().to_string(),
            version: item["Version"].as_str().unwrap_or("").trim().to_string(),
            install_location: item["InstallLocation"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string(),
            size_bytes: item["SizeBytes"].as_u64().unwrap_or(0),
            removal_preview_cmd: format!("Remove-AppxPackage -Package '{full}'"),
        });
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.size_bytes));
    out
}

async fn api_appx_packages() -> Json<AppxPackagesReport> {
    let report = tokio::task::spawn_blocking(|| {
        let script = "Get-AppxPackage | Select-Object Name,PackageFullName,Publisher,Version,InstallLocation,IsFramework,NonRemovable | ConvertTo-Json -Compress";
        let ps = resolve_system32_exe(r"WindowsPowerShell\v1.0\powershell.exe");
        let mut cmd = Command::new(ps);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let raw = crate::project_guard::run_command_with_timeout(&mut cmd, Duration::from_secs(15))
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        let mut packages = parse_appx_packages_json(&raw);
        for pkg in packages.iter_mut().take(60) {
            if pkg.size_bytes == 0 && !pkg.install_location.is_empty() {
                let p = Path::new(&pkg.install_location);
                if p.is_dir() {
                    let (sz, _, _) = crate::cleaners::dir_stats_bounded(p, 2_000);
                    pkg.size_bytes = sz;
                }
            }
        }
        packages.sort_by_key(|p| std::cmp::Reverse(p.size_bytes));
        AppxPackagesReport {
            read_only: true,
            packages,
        }
    })
    .await
    .unwrap_or(AppxPackagesReport {
        read_only: true,
        packages: Vec::new(),
    });
    Json(report)
}

// ============================================================================
// #153: Safe duplicate-allowlisted thumbnail & EXIF endpoints
// ============================================================================

async fn api_preview_thumb(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ThumbQuery>,
) -> Response {
    let clean = match super::validate_local_fs_path(&q.path) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    };
    if !perceptual::is_path_in_dup_allowlist(&state.data_dir, &clean, &[]) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Path is not in duplicate allowlist" })),
        )
            .into_response();
    }
    let path = PathBuf::from(clean);
    match tokio::task::spawn_blocking(move || perceptual::generate_png_thumbnail(&path)).await {
        Ok(Ok(png)) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "image/png"),
                (
                    header::CONTENT_SECURITY_POLICY,
                    "sandbox; default-src 'none'",
                ),
            ],
            png,
        )
            .into_response(),
        _ => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Thumbnail unavailable" })),
        )
            .into_response(),
    }
}

async fn api_preview_exif(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExifReq>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut items = Vec::new();
    for raw in req.paths.into_iter().take(20) {
        let clean = super::validate_local_fs_path(&raw)
            .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
        if !perceptual::is_path_in_dup_allowlist(&state.data_dir, &clean, &[]) {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "Path is not in duplicate allowlist" })),
            ));
        }
        if let Ok(item) = perceptual::extract_media_exif(Path::new(&clean)) {
            items.push(item);
        }
    }
    Ok(Json(json!({ "items": items })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;

    #[test]
    fn parses_boot_timeline_and_filters_appx() {
        let boots = r#"
<Event><System><EventID>100</EventID><TimeCreated SystemTime='2026-12-01T08:00:00Z'/></System><EventData><Data Name='BootTime'>18500</Data><Data Name='MainPathBootTime'>9200</Data><Data Name='BootPostBootTime'>9300</Data></EventData></Event>
"#;
        let degs = r#"
<Event><System><EventID>108</EventID></System><EventData><Data Name='Name'>drv.sys</Data><Data Name='FriendlyName'>Legacy Driver</Data><Data Name='TotalTime'>3200</Data></EventData></Event>
<Event><System><EventID>999</EventID></System><EventData><Data Name='Name'>ignore.exe</Data><Data Name='TotalTime'>9999</Data></EventData></Event>
"#;
        let bt = parse_boot_timeline_xml(boots, degs);
        assert_eq!(bt.boots.len(), 1);
        assert_eq!(bt.boots[0].total_ms, 18500);
        assert_eq!(bt.degraders.len(), 1);
        assert_eq!(bt.degraders[0].event_id, 108);

        let appx = r#"[
            {"Name":"Microsoft.VCLibs.140.00","PackageFullName":"fw","IsFramework":true,"NonRemovable":false},
            {"Name":"Microsoft.StorePurchaseApp","PackageFullName":"nr","IsFramework":false,"NonRemovable":true},
            {"Name":"Microsoft.Windows.ShellExperienceHost","PackageFullName":"core","IsFramework":false,"NonRemovable":false},
            {"Name":"Contoso.PhotoApp","PackageFullName":"Contoso.PhotoApp_1.0_x64__abc","Publisher":"CN=Contoso","Version":"1.0","InstallLocation":"","IsFramework":false,"NonRemovable":false,"SizeBytes":42000}
        ]"#;
        let filtered = parse_appx_packages_json(appx);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "Contoso.PhotoApp");
    }

    #[tokio::test]
    async fn preview_thumb_rejects_non_duplicate_paths_with_403() {
        let dir = std::env::temp_dir().join(format!("atlas_thumb_403_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new("127.0.0.1".to_string(), 0, dir.clone());
        let app = router().with_state(state);

        let req = axum::http::Request::builder()
            .uri("/api/preview/thumb?path=C%3A%5CSecret%5Cphoto.png")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn archive_peek_rejects_unc_and_near_scan_rejects_custom_roots() {
        let dir = std::env::temp_dir().join(format!("atlas_p3_sec_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new("127.0.0.1".to_string(), 0, dir.clone());
        let app = router().with_state(state);

        let unc_req = axum::http::Request::builder()
            .method("POST")
            .uri("/api/scanner/archive-peek")
            .header(header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(
                json!({ "path": r"\\attacker\share\a.zip" }).to_string(),
            ))
            .unwrap();
        let unc_resp = app.clone().oneshot(unc_req).await.unwrap();
        assert_eq!(unc_resp.status(), StatusCode::BAD_REQUEST);

        let roots_req = axum::http::Request::builder()
            .method("POST")
            .uri("/api/duplicates/near-scan")
            .header(header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(
                json!({ "roots": [r"\\attacker\share"] }).to_string(),
            ))
            .unwrap();
        let roots_resp = app.oneshot(roots_req).await.unwrap();
        assert_eq!(roots_resp.status(), StatusCode::BAD_REQUEST);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

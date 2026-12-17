use crate::index::{FolderSizeDelta, VolumeIndex};
use crate::mft::{self, MftError, DEFAULT_MAX_USN_DELTAS};
use crate::paths::atomic_write_json;
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetCompressedFileSizeW, GetDiskFreeSpaceExW, GetDriveTypeW,
    GetFileInformationByHandle, GetLogicalDrives, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, INVALID_FILE_SIZE,
    OPEN_EXISTING,
};

pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
pub const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
pub const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x40000;
pub const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x400000;
const CLOUD_FLAGS: u32 =
    FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

/// Returns `true` when Windows file attributes indicate a cloud-only placeholder
/// (OneDrive / Dropbox / iCloud) that MUST NEVER be opened during scanning.
#[inline]
pub fn should_skip_cloud_placeholder(attrs: u32) -> bool {
    (attrs & CLOUD_FLAGS) != 0
}

/// Inspects a file only if it is neither a cloud placeholder nor a reparse point.
/// Guarantees `open_fn` is never invoked for `RECALL_ON_*` or `OFFLINE` placeholders.
pub fn inspect_file_for_scan<F>(path: &Path, attrs: u32, mut open_fn: F) -> std::io::Result<bool>
where
    F: FnMut(&Path) -> std::io::Result<()>,
{
    if should_skip_cloud_placeholder(attrs) || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Ok(false);
    }
    open_fn(path)?;
    Ok(true)
}

/// Formats the explicit multi-user inaccessible folder notice (WS12 #11).
pub fn format_inaccessible_notice(count: usize) -> Option<String> {
    if count == 0 {
        None
    } else {
        Some(format!(
            "{} folders inaccessible (other user profiles)",
            count
        ))
    }
}

const DRIVE_FIXED: u32 = 3;
const DAY_SECS: f64 = 86400.0;

fn to_wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Queries `(volume_serial, file_index, n_number_of_links)` via `GetFileInformationByHandle`.
/// Uses a metadata-only handle (`dwDesiredAccess = 0`) so it never triggers data reads.
pub fn query_hardlink_identity(path: &Path) -> Option<(u32, u64, u32)> {
    let wide = to_wide(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return None;
    }
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 {
        return None;
    }
    let file_index = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);
    Some((info.dwVolumeSerialNumber, file_index, info.nNumberOfLinks))
}

fn allocated_file_size(path: &Path, logical_size: u64) -> u64 {
    // Only call GetCompressedFileSizeW for files >= 64 KB or compressed/sparse to stay blazing fast
    if logical_size < 65536 {
        return logical_size;
    }
    let wide = to_wide(path.as_os_str());
    let mut high: u32 = 0;
    let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &mut high) };
    if low == INVALID_FILE_SIZE {
        return logical_size;
    }
    let comp = ((high as u64) << 32) | (low as u64);
    if comp == 0 && logical_size > 0 {
        // Sparse file with 0 allocated clusters
        0
    } else {
        comp.min(logical_size)
    }
}

pub fn get_fixed_drives() -> Vec<(String, u64, u64, u64)> {
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for i in 0..26 {
        if (mask & (1 << i)) != 0 {
            let letter = (b'A' + i as u8) as char;
            let root = format!("{}:\\", letter);
            let wide = to_wide(OsStr::new(&root));
            let dtype = unsafe { GetDriveTypeW(wide.as_ptr()) };
            if dtype == DRIVE_FIXED {
                let mut free_avail: u64 = 0;
                let mut total: u64 = 0;
                let mut total_free: u64 = 0;
                let ok = unsafe {
                    GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free)
                };
                if ok != 0 && total > 0 {
                    let used = total.saturating_sub(total_free);
                    drives.push((root, total, used, total_free));
                }
            }
        }
    }
    drives
}

pub fn fmt_gb(b: u64) -> f64 {
    ((b as f64) / 1_073_741_824.0 * 1000.0).round() / 1000.0
}

pub fn fmt_mb(b: u64) -> f64 {
    ((b as f64) / 1_048_576.0 * 100.0).round() / 100.0
}

fn iso_from_unix(ts: u64) -> String {
    DateTime::<Utc>::from_timestamp(ts as i64, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}

fn sys_time_to_unix(st: Result<SystemTime, std::io::Error>) -> u64 {
    st.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn file_category(ext: &str) -> &'static str {
    match ext {
        ".dwg" | ".dxf" | ".rvt" | ".rfa" | ".rte" | ".ifc" | ".edb" | ".f2k" | ".db1" | ".rtd"
        | ".s2k" | ".e2k" | ".nwd" | ".nwc" | ".skp" | ".3dm" | ".step" | ".stp" | ".iges"
        | ".dgn" => "Engineering & CAD/BIM",
        ".blend" | ".uproject" | ".uasset" | ".umap" | ".psd" | ".psb" | ".ai" | ".indd"
        | ".prproj" | ".aep" | ".drp" | ".fig" | ".xd" | ".c4d" | ".max" | ".fbx" | ".obj"
        | ".glb" | ".gltf" | ".usd" | ".usdz" | ".spp" => "3D, Game & Creative Source",
        ".safetensors" | ".gguf" | ".ggml" | ".ckpt" | ".pt" | ".pth" | ".onnx" | ".h5"
        | ".mlmodel" => "AI Models & Weights",
        ".mp4" | ".mkv" | ".mov" | ".avi" | ".webm" | ".wmv" | ".flv" | ".m4v" | ".m2ts" => {
            "Videos"
        }
        ".jpg" | ".jpeg" | ".png" | ".gif" | ".webp" | ".bmp" | ".tiff" | ".tif" | ".svg"
        | ".ico" | ".heic" | ".raw" | ".cr2" | ".nef" | ".dng" | ".exr" | ".hdr" => "Images",
        ".mp3" | ".wav" | ".flac" | ".aac" | ".ogg" | ".m4a" | ".wma" | ".opus" => "Audio",
        ".pdf" | ".docx" | ".doc" | ".xlsx" | ".xls" | ".pptx" | ".ppt" | ".txt" | ".md"
        | ".rtf" | ".csv" | ".odt" | ".epub" | ".tex" => "Documents & Academic",
        ".zip" | ".rar" | ".7z" | ".tar" | ".gz" | ".bz2" | ".xz" | ".iso" | ".img" | ".vhd"
        | ".vhdx" | ".vmdk" | ".ova" | ".wim" | ".esd" | ".cab" => "Archives & Disk Images",
        ".exe" | ".msi" | ".msix" | ".appx" | ".msp" => "Installers & Executables",
        ".py" | ".js" | ".ts" | ".tsx" | ".jsx" | ".c" | ".cpp" | ".h" | ".hpp" | ".cs"
        | ".java" | ".go" | ".rs" | ".rb" | ".php" | ".html" | ".css" | ".scss" | ".json"
        | ".yaml" | ".yml" | ".toml" | ".xml" | ".sql" | ".sh" | ".ps1" | ".ipynb" => {
            "Code & Config"
        }
        ".log" | ".dmp" | ".mdmp" | ".tmp" | ".temp" | ".bak" | ".old" | ".etl" | ".crdownload"
        | ".part" => "Logs, Dumps & Temp",
        ".pak" | ".ucas" | ".utoc" | ".vpk" | ".bsa" | ".ba2" | ".rpf" => "Game & Engine Data",
        _ => "Other",
    }
}

fn pro_tool_name(ext: &str) -> Option<&'static str> {
    Some(match ext {
        ".dwg" => "AutoCAD Drawing",
        ".dxf" => "CAD Exchange (DXF)",
        ".rvt" => "Revit BIM Model",
        ".rfa" => "Revit Family",
        ".ifc" => "OpenBIM (IFC)",
        ".edb" => "ETABS Structural Model",
        ".f2k" => "CSI SAFE Model",
        ".s2k" => "SAP2000 Model",
        ".e2k" => "ETABS Text Model",
        ".db1" => "Tekla Structures Model",
        ".rtd" => "Autodesk Robot Model",
        ".nwd" => "Navisworks Model",
        ".skp" => "SketchUp Model",
        ".3dm" => "Rhino 3D Model",
        ".blend" => "Blender Project",
        ".uproject" => "Unreal Engine Project",
        ".psd" => "Adobe Photoshop",
        ".ai" => "Adobe Illustrator",
        ".prproj" => "Adobe Premiere Pro",
        ".aep" => "Adobe After Effects",
        ".drp" => "DaVinci Resolve Project",
        ".fig" => "Figma Design Export",
        ".max" => "3ds Max Project",
        ".c4d" => "Cinema 4D Project",
        _ => return None,
    })
}

fn is_system_path(plower: &str) -> bool {
    plower.starts_with("c:\\windows\\")
        || plower.starts_with("c:\\program files\\")
        || plower.starts_with("c:\\program files (x86)\\")
        || plower.starts_with("c:\\programdata\\")
        || plower.starts_with("c:\\system volume information\\")
        || plower.starts_with("c:\\recovery\\")
}

fn is_recycle_bin(plower: &str) -> bool {
    plower.contains("\\$recycle.bin\\") || plower.ends_with("\\$recycle.bin")
}

fn classify_special(plower: &str, ext: &str) -> Option<&'static str> {
    if is_recycle_bin(plower) {
        return Some("Recycle Bin");
    }
    if plower.contains("\\appdata\\local\\temp\\") || plower.starts_with("c:\\windows\\temp\\") {
        return Some("Temporary Storage");
    }
    if plower.contains("\\downloads\\") {
        return Some("Downloads");
    }
    if plower.contains("\\node_modules\\") {
        return Some("node_modules");
    }
    if plower.contains("\\.venv\\")
        || plower.contains("\\venv\\")
        || plower.contains("\\conda\\envs\\")
        || plower.contains("\\anaconda3\\envs\\")
    {
        return Some("Python / Conda Environments");
    }
    if plower.contains("\\target\\debug\\") || plower.contains("\\target\\release\\") {
        return Some("Rust target/ Build Artifacts");
    }
    if plower.contains("\\npm-cache\\")
        || plower.contains("\\pnpm\\store\\")
        || plower.contains("\\yarn\\cache\\")
        || plower.contains("\\pip\\cache\\")
        || plower.contains("\\uv\\cache\\")
        || plower.contains("\\.cargo\\registry\\")
        || plower.contains("\\.nuget\\packages\\")
        || plower.contains("\\.bun\\install\\cache\\")
    {
        return Some("Package Manager Caches");
    }
    if plower.contains("\\huggingface\\")
        || plower.contains("\\.ollama\\")
        || plower.contains("\\.cache\\torch\\")
        || plower.contains("\\lm-studio\\models\\")
        || plower.contains("\\comfyui\\models\\")
    {
        return Some("AI Models & Caches");
    }
    if (plower.contains("\\docker\\") || plower.contains("ext4.vhdx"))
        && matches!(ext, ".vhdx" | ".vhd" | ".raw" | ".img")
    {
        return Some("Docker & WSL Virtual Disks");
    }
    if plower.contains("\\dxcache\\")
        || plower.contains("\\glcache\\")
        || plower.contains("\\shadercache\\")
    {
        return Some("Shader Caches");
    }
    if plower.contains("\\steamapps\\")
        || plower.contains("\\epic games\\")
        || plower.contains("\\riot games\\")
        || plower.contains("\\xboxgames\\")
    {
        return Some("Game Installations");
    }
    if plower.starts_with("c:\\windows\\softwaredistribution\\")
        || plower.starts_with("c:\\windows\\installer\\")
    {
        return Some("Windows Update & Installer Cache");
    }
    if plower.contains("\\minidump\\")
        || plower.contains("\\crashdumps\\")
        || matches!(ext, ".dmp" | ".mdmp")
    {
        return Some("Crash Dumps");
    }
    if plower.contains("\\appdata\\local\\")
        && (plower.contains("\\cache\\")
            || plower.contains("\\caches\\")
            || plower.contains("\\code cache\\")
            || plower.contains("\\gpucache\\"))
    {
        return Some("Application Caches");
    }
    if matches!(ext, ".iso" | ".wim" | ".esd" | ".vmdk" | ".ova") {
        return Some("ISO & VM Images");
    }
    None
}

fn quick_blake3(path: &str, size: u64) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 65536];
    let n = f.read(&mut buf).ok()?;
    hasher.update(&buf[..n]);
    if size > 131072 {
        f.seek(SeekFrom::Start(size - 65536)).ok()?;
        let n2 = f.read(&mut buf).ok()?;
        hasher.update(&buf[..n2]);
    }
    Some(hasher.finalize().to_hex().to_string())
}

fn full_blake3(path: &str) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hasher.finalize().to_hex().to_string())
}

#[derive(Clone, Debug)]
struct FileEntryRec {
    path: String,
    name: String,
    size: u64,
    mtime: u64,
    #[allow(dead_code)]
    ctime: u64,
    ext: String,
    cat: &'static str,
}

#[derive(Serialize)]
struct TreeNode {
    name: String,
    path: String,
    bytes: u64,
    gb: f64,
    files: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<TreeNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ScanSummary {
    pub generated_at: String,
    pub data_dir: String,
    pub drives_scanned: usize,
    pub total_files: u64,
    pub total_dirs: u64,
    pub total_size_bytes: u64,
    pub total_size_gb: f64,
    pub total_capacity_gb: f64,
    pub total_used_gb: f64,
    pub total_free_gb: f64,
    pub duplicate_groups_count: usize,
    pub duplicate_redundant_files: u64,
    pub duplicate_reclaimable_bytes: u64,
    pub duplicate_reclaimable_gb: f64,
    pub protected_pro_assets_count: u64,
    pub protected_pro_assets_gb: f64,
    pub recycle_bin_excluded_files: u64,
    #[serde(default)]
    pub inaccessible_folders: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inaccessible_notice: Option<String>,
    pub elapsed_seconds: f64,
}

impl ScanSummary {
    pub fn to_json_string(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize scan summary: {}", e))
    }

    pub fn format_summary_table(&self) -> String {
        let sep = "+----------------------------------+----------------------------------+";
        let rows = [
            ("Drives Scanned", format!("{}", self.drives_scanned)),
            (
                "Total Files / Dirs",
                format!("{} files ({} dirs)", self.total_files, self.total_dirs),
            ),
            (
                "Total Size Scanned",
                format!("{:.3} GB", self.total_size_gb),
            ),
            (
                "Drive Capacity (Used / Free)",
                format!(
                    "{:.2} GB / {:.2} GB (of {:.2} GB)",
                    self.total_used_gb, self.total_free_gb, self.total_capacity_gb
                ),
            ),
            (
                "Verified Duplicates",
                format!(
                    "{} files in {} groups",
                    self.duplicate_redundant_files, self.duplicate_groups_count
                ),
            ),
            (
                "Duplicate Reclaimable",
                format!("{:.3} GB", self.duplicate_reclaimable_gb),
            ),
            (
                "Protected Pro Assets",
                format!(
                    "{} files ({:.3} GB)",
                    self.protected_pro_assets_count, self.protected_pro_assets_gb
                ),
            ),
            (
                "Recycle Bin Excluded",
                format!("{} files", self.recycle_bin_excluded_files),
            ),
            (
                "Inaccessible Folders",
                self.inaccessible_notice
                    .clone()
                    .unwrap_or_else(|| format!("{}", self.inaccessible_folders)),
            ),
            ("Elapsed Time", format!("{:.1} s", self.elapsed_seconds)),
            ("Data Directory", self.data_dir.clone()),
        ];

        let mut out = String::new();
        out.push_str(sep);
        out.push('\n');
        out.push_str("| ATLAS Storage Scan Summary       | Value                            |\n");
        out.push_str(sep);
        out.push('\n');
        for (k, v) in rows {
            out.push_str(&format!("| {:<32} | {:<32} |\n", k, v));
        }
        out.push_str(sep);
        out
    }
}

pub fn run_storage_scan(data_dir: &Path, on_log: impl Fn(String)) -> Result<(), String> {
    run_storage_scan_with_summary(data_dir, on_log).map(|_| ())
}

pub fn run_storage_scan_with_summary(
    data_dir: &Path,
    on_log: impl Fn(String),
) -> Result<ScanSummary, String> {
    let t0 = Instant::now();
    fs::create_dir_all(data_dir).map_err(|e| format!("Failed to create data dir: {}", e))?;

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let drives = get_fixed_drives();
    on_log(format!(
        "[RUST] ATLAS Scanner starting across {} fixed drives using {} CPU threads...",
        drives.len(),
        rayon::current_num_threads()
    ));

    let total_files = AtomicU64::new(0);
    let total_dirs = AtomicU64::new(0);
    let total_alloc_bytes = AtomicU64::new(0);
    let cloud_skipped = AtomicU64::new(0);
    let reparse_skipped = AtomicU64::new(0);
    let hardlinks_deduplicated = AtomicU64::new(0);
    let seen_hardlinks: DashMap<(u32, u64), ()> = DashMap::new();
    let recycle_bin_bytes = AtomicU64::new(0);
    let recycle_bin_files = AtomicU64::new(0);
    let inaccessible_count = AtomicUsize::new(0);

    let inaccessible_sample: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let cat_stats: DashMap<&'static str, (u64, u64)> = DashMap::new();
    let ext_stats: DashMap<String, (u64, u64)> = DashMap::new();
    let special_stats: DashMap<&'static str, (u64, u64)> = DashMap::new();
    let folder_bytes: DashMap<String, u64> = DashMap::new();
    let folder_files: DashMap<String, u64> = DashMap::new();
    let folder_children: DashMap<String, Mutex<HashSet<String>>> = DashMap::new();

    // Active (non-deleted, non-system) collections
    type DupCandidateEntry = (String, u64, u64);
    type DupCandidatesMap = DashMap<u64, Mutex<Vec<DupCandidateEntry>>>;
    type ForgottenFileEntry = (u64, u64, String, String, u64, bool);
    type ProAssetBucket = (u64, u64, u64, HashSet<String>, Vec<serde_json::Value>);
    type ProAssetsMap = DashMap<String, Mutex<ProAssetBucket>>;

    let large_files: Mutex<Vec<FileEntryRec>> = Mutex::new(Vec::new());
    let dup_candidates: DupCandidatesMap = DashMap::new();
    let age_buckets: DashMap<&'static str, (u64, u64)> = DashMap::new();
    let forgotten_files: Mutex<Vec<ForgottenFileEntry>> = Mutex::new(Vec::new());
    let pro_assets: ProAssetsMap = DashMap::new();
    let pro_caches: DashMap<String, (String, u64)> = DashMap::new();

    // Unnecessary buckets (excluding $Recycle.Bin)
    let temp_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let dump_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let installer_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let incomplete_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let large_log_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let old_arch_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let empty_dirs_count = AtomicU64::new(0);

    let mut drive_summaries = Vec::new();

    for (root, d_total, d_used, d_free) in &drives {
        let d_files = AtomicU64::new(0);
        let d_dirs = AtomicU64::new(0);
        let d_bytes = AtomicU64::new(0);
        let d_inacc = AtomicUsize::new(0);

        // Parallel recursive walker per drive using rayon::scope
        fn walk_dir(dir: PathBuf, depth: usize, active_pro_cache: Option<String>, ctx: &WalkCtx) {
            let entries = match fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(_) => {
                    ctx.d_inacc.fetch_add(1, Ordering::Relaxed);
                    ctx.inaccessible_count.fetch_add(1, Ordering::Relaxed);
                    if let Ok(mut v) = ctx.inaccessible_sample.lock() {
                        if v.len() < 120 {
                            v.push(dir.to_string_lossy().to_string());
                        }
                    }
                    return;
                }
            };

            let dir_str = dir.to_string_lossy().to_string();
            let dir_lower = dir_str.to_lowercase();
            let in_recycle = is_recycle_bin(&dir_lower);

            let mut subdirs: Vec<(PathBuf, Option<String>)> = Vec::new();
            let mut local_bytes: u64 = 0;
            let mut local_files: u64 = 0;
            let mut entry_count: usize = 0;

            for entry_res in entries {
                let entry = match entry_res {
                    Ok(e) => e,
                    Err(_) => continue,
                };
                entry_count += 1;
                let meta = match entry.metadata() {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let attrs = meta.file_attributes();
                if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                    ctx.reparse_skipped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }

                let path = entry.path();
                if meta.is_dir() {
                    ctx.d_dirs.fetch_add(1, Ordering::Relaxed);
                    ctx.total_dirs.fetch_add(1, Ordering::Relaxed);
                    let fname_l = entry.file_name().to_string_lossy().to_lowercase();
                    let next_cache = if active_pro_cache.is_some() {
                        active_pro_cache.clone()
                    } else if !is_system_path(&dir_lower)
                        && !in_recycle
                        && matches!(
                            fname_l.as_str(),
                            "intermediate"
                                | "deriveddatacache"
                                | "saved"
                                | "mediacache"
                                | "media cache files"
                        )
                    {
                        Some(path.to_string_lossy().to_string())
                    } else {
                        None
                    };

                    if depth < 5 && !in_recycle {
                        ctx.folder_children
                            .entry(dir_str.clone())
                            .or_insert_with(|| Mutex::new(HashSet::new()))
                            .lock()
                            .unwrap()
                            .insert(path.to_string_lossy().to_string());
                    }
                    subdirs.push((path, next_cache));
                } else if meta.is_file() {
                    if (attrs & CLOUD_FLAGS) != 0 {
                        ctx.cloud_skipped.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }

                    // Hardlink deduplication via GetFileInformationByHandle:
                    // Collapse paths sharing (volume_serial, file_index) into one entry so we
                    // never double-count storage bytes or report hardlinks as duplicates.
                    if let Some((vol_serial, file_index, n_links)) = query_hardlink_identity(&path)
                    {
                        if n_links > 1
                            && ctx
                                .seen_hardlinks
                                .insert((vol_serial, file_index), ())
                                .is_some()
                        {
                            ctx.hardlinks_deduplicated.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                    }

                    let logical_sz = meta.len();
                    let alloc_sz = if (attrs & 0x800) != 0
                        || (attrs & 0x200) != 0
                        || logical_sz >= 5 * 1024 * 1024
                    {
                        allocated_file_size(&path, logical_sz)
                    } else {
                        logical_sz
                    };

                    // Track Recycle Bin separately so deleted files NEVER pollute active files/duplicates!
                    if in_recycle {
                        ctx.recycle_bin_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                        ctx.recycle_bin_files.fetch_add(1, Ordering::Relaxed);
                        ctx.d_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                        ctx.d_files.fetch_add(1, Ordering::Relaxed);
                        ctx.total_files.fetch_add(1, Ordering::Relaxed);
                        ctx.total_alloc_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                        continue;
                    }

                    ctx.d_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                    ctx.d_files.fetch_add(1, Ordering::Relaxed);
                    ctx.total_files.fetch_add(1, Ordering::Relaxed);
                    ctx.total_alloc_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                    local_bytes += alloc_sz;
                    local_files += 1;

                    if let Some(ref croot) = active_pro_cache {
                        ctx.pro_caches
                            .entry(croot.clone())
                            .and_modify(|v| v.1 += alloc_sz)
                            .or_insert_with(|| ("Project Cache/Autosave".to_string(), alloc_sz));
                    }

                    let pstr = path.to_string_lossy().to_string();
                    let plower = pstr.to_lowercase();
                    let fname = entry.file_name().to_string_lossy().to_string();
                    let ext = path
                        .extension()
                        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                        .unwrap_or_default();
                    let cat = file_category(&ext);

                    ctx.cat_stats
                        .entry(cat)
                        .and_modify(|v| {
                            v.0 += 1;
                            v.1 += alloc_sz;
                        })
                        .or_insert((1, alloc_sz));

                    if !ext.is_empty() {
                        ctx.ext_stats
                            .entry(ext.clone())
                            .and_modify(|v| {
                                v.0 += 1;
                                v.1 += alloc_sz;
                            })
                            .or_insert((1, alloc_sz));
                    }

                    if let Some(sb) = classify_special(&plower, &ext) {
                        ctx.special_stats
                            .entry(sb)
                            .and_modify(|v| {
                                v.0 += 1;
                                v.1 += alloc_sz;
                            })
                            .or_insert((1, alloc_sz));
                    }

                    let mtime = sys_time_to_unix(meta.modified());
                    let ctime = sys_time_to_unix(meta.created());
                    let is_sys = is_system_path(&plower);

                    // Top large files (active non-recycle files >= 50 MB)
                    if alloc_sz >= 50 * 1024 * 1024 {
                        if let Ok(mut lf) = ctx.large_files.lock() {
                            lf.push(FileEntryRec {
                                path: pstr.clone(),
                                name: fname.clone(),
                                size: alloc_sz,
                                mtime,
                                ctime,
                                ext: ext.clone(),
                                cat,
                            });
                        }
                    }

                    if !is_sys {
                        // Protected Engineering/Creative Source Assets
                        if pro_tool_name(&ext).is_some() {
                            let parent_dir = path
                                .parent()
                                .map(|p| p.to_string_lossy().to_string())
                                .unwrap_or_default();
                            let entry_m = ctx.pro_assets.entry(ext.clone()).or_insert_with(|| {
                                Mutex::new((0, 0, 0, HashSet::new(), Vec::new()))
                            });
                            if let Ok(mut g) = entry_m.lock() {
                                g.0 += 1;
                                g.1 += alloc_sz;
                                if mtime > g.2 {
                                    g.2 = mtime;
                                }
                                if g.3.len() < 100 {
                                    g.3.insert(parent_dir);
                                }
                                if g.4.len() < 15 {
                                    g.4.push(serde_json::json!({
                                        "path": pstr,
                                        "size_mb": fmt_mb(alloc_sz),
                                        "mtime": mtime,
                                    }));
                                }
                            };
                        }

                        // Duplicate candidates (deep: >= 256 KB anywhere non-system, non-.git, non-node_modules)
                        if alloc_sz >= 256 * 1024
                            && !plower.contains("\\node_modules\\")
                            && !plower.contains("\\.git\\")
                            && !plower.contains("\\appdata\\local\\temp\\")
                        {
                            ctx.dup_candidates
                                .entry(alloc_sz)
                                .or_insert_with(|| Mutex::new(Vec::new()))
                                .lock()
                                .unwrap()
                                .push((pstr.clone(), mtime, ctime));
                        }

                        // Age buckets
                        let age_days = if ctx.now_unix > mtime {
                            ((ctx.now_unix - mtime) as f64) / DAY_SECS
                        } else {
                            0.0
                        };
                        let ab = if age_days < 30.0 {
                            "active_under_30d"
                        } else if age_days < 90.0 {
                            "30d_to_90d"
                        } else if age_days < 180.0 {
                            "90d_to_180d"
                        } else if age_days < 365.0 {
                            "180d_to_1y"
                        } else if age_days < 730.0 {
                            "1y_to_2y"
                        } else if age_days < 1825.0 {
                            "2y_to_5y"
                        } else {
                            "over_5y"
                        };
                        ctx.age_buckets
                            .entry(ab)
                            .and_modify(|v| {
                                v.0 += 1;
                                v.1 += alloc_sz;
                            })
                            .or_insert((1, alloc_sz));

                        if age_days >= 180.0 && alloc_sz >= 25 * 1024 * 1024 {
                            let is_prot = pro_tool_name(&ext).is_some();
                            if let Ok(mut fg) = ctx.forgotten_files.lock() {
                                fg.push((
                                    alloc_sz,
                                    age_days as u64,
                                    pstr.clone(),
                                    ext.clone(),
                                    mtime,
                                    is_prot,
                                ));
                            }
                        }

                        // Unnecessary clutter stats
                        if matches!(ext.as_str(), ".crdownload" | ".part" | ".opdownload") {
                            ctx.incomplete_stats.0.fetch_add(1, Ordering::Relaxed);
                            ctx.incomplete_stats
                                .1
                                .fetch_add(alloc_sz, Ordering::Relaxed);
                        } else if matches!(ext.as_str(), ".dmp" | ".mdmp") {
                            ctx.dump_stats.0.fetch_add(1, Ordering::Relaxed);
                            ctx.dump_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                        } else if ext == ".log" && alloc_sz >= 5 * 1024 * 1024 {
                            ctx.large_log_stats.0.fetch_add(1, Ordering::Relaxed);
                            ctx.large_log_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                        } else if plower.contains("\\downloads\\")
                            && matches!(ext.as_str(), ".exe" | ".msi" | ".msix")
                            && age_days >= 30.0
                        {
                            ctx.installer_stats.0.fetch_add(1, Ordering::Relaxed);
                            ctx.installer_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                        } else if plower.contains("\\downloads\\")
                            && matches!(ext.as_str(), ".zip" | ".rar" | ".7z" | ".iso")
                            && age_days >= 90.0
                            && alloc_sz >= 50 * 1024 * 1024
                        {
                            ctx.old_arch_stats.0.fetch_add(1, Ordering::Relaxed);
                            ctx.old_arch_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                        } else if plower.contains("\\appdata\\local\\temp\\") {
                            ctx.temp_stats.0.fetch_add(1, Ordering::Relaxed);
                            ctx.temp_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                        }
                    }
                }
            }

            if entry_count == 0 && depth >= 1 && !is_system_path(&dir_lower) && !in_recycle {
                ctx.empty_dirs_count.fetch_add(1, Ordering::Relaxed);
            }

            // Roll up folder sizes to ancestors up to depth 5
            if local_bytes > 0 || local_files > 0 {
                let mut cur = dir.as_path();
                let mut d = depth;
                loop {
                    if d <= 5 {
                        let key = cur.to_string_lossy().to_string();
                        ctx.folder_bytes
                            .entry(key.clone())
                            .and_modify(|v| *v += local_bytes)
                            .or_insert(local_bytes);
                        ctx.folder_files
                            .entry(key)
                            .and_modify(|v| *v += local_files)
                            .or_insert(local_files);
                    }
                    match cur.parent() {
                        Some(p) if p != cur => {
                            cur = p;
                            d = d.saturating_sub(1);
                        }
                        _ => break,
                    }
                }
            }

            // Recurse in parallel at shallow depths for peak NVMe throughput
            if depth < 3 {
                subdirs.into_par_iter().for_each(|(sd, nc)| {
                    walk_dir(sd, depth + 1, nc, ctx);
                });
            } else {
                for (sd, nc) in subdirs {
                    walk_dir(sd, depth + 1, nc, ctx);
                }
            }
        }

        fn ingest_volume_index(vol_idx: &VolumeIndex, ctx: &WalkCtx) {
            let root_norm = vol_idx.drive_root.trim_end_matches('\\');
            vol_idx.entries.par_iter().for_each(|(_, entry)| {
                if (entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                    ctx.reparse_skipped.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                let path = Path::new(&entry.path);
                let plower = entry.path.to_lowercase();
                let in_recycle = entry.in_recycle_bin || is_recycle_bin(&plower);

                // Compute depth relative to drive root
                let rel = entry
                    .path
                    .strip_prefix(root_norm)
                    .unwrap_or(&entry.path)
                    .trim_start_matches('\\');
                let depth = if rel.is_empty() {
                    0
                } else {
                    rel.split('\\').count()
                };

                if entry.is_dir {
                    ctx.d_dirs.fetch_add(1, Ordering::Relaxed);
                    ctx.total_dirs.fetch_add(1, Ordering::Relaxed);
                    if depth > 0 && depth <= 5 && !in_recycle {
                        if let Some(parent) = path.parent() {
                            let parent_str = parent.to_string_lossy().to_string();
                            ctx.folder_children
                                .entry(parent_str)
                                .or_insert_with(|| Mutex::new(HashSet::new()))
                                .lock()
                                .unwrap()
                                .insert(entry.path.clone());
                        }
                    }
                    return;
                }

                if should_skip_cloud_placeholder(entry.attributes) {
                    ctx.cloud_skipped.fetch_add(1, Ordering::Relaxed);
                    return;
                }

                // Hardlink deduplication: NTFS FRN uniquely identifies the underlying file record.
                if ctx
                    .seen_hardlinks
                    .insert((vol_idx.volume_serial, entry.frn), ())
                    .is_some()
                {
                    ctx.hardlinks_deduplicated.fetch_add(1, Ordering::Relaxed);
                    return;
                }

                let alloc_sz = entry.allocated_size;
                if in_recycle {
                    ctx.recycle_bin_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                    ctx.recycle_bin_files.fetch_add(1, Ordering::Relaxed);
                    ctx.d_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                    ctx.d_files.fetch_add(1, Ordering::Relaxed);
                    ctx.total_files.fetch_add(1, Ordering::Relaxed);
                    ctx.total_alloc_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                    return;
                }

                ctx.d_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                ctx.d_files.fetch_add(1, Ordering::Relaxed);
                ctx.total_files.fetch_add(1, Ordering::Relaxed);
                ctx.total_alloc_bytes.fetch_add(alloc_sz, Ordering::Relaxed);

                // Roll up folder sizes to ancestors up to depth 5
                if let Some(mut cur) = path.parent() {
                    let mut d = depth.saturating_sub(1);
                    loop {
                        if d <= 5 {
                            let key = cur.to_string_lossy().to_string();
                            ctx.folder_bytes
                                .entry(key.clone())
                                .and_modify(|v| *v += alloc_sz)
                                .or_insert(alloc_sz);
                            ctx.folder_files
                                .entry(key)
                                .and_modify(|v| *v += 1)
                                .or_insert(1);
                        }
                        match cur.parent() {
                            Some(p) if p != cur => {
                                cur = p;
                                d = d.saturating_sub(1);
                            }
                            _ => break,
                        }
                    }
                }

                let ext = path
                    .extension()
                    .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                    .unwrap_or_default();
                let cat = file_category(&ext);

                ctx.cat_stats
                    .entry(cat)
                    .and_modify(|v| {
                        v.0 += 1;
                        v.1 += alloc_sz;
                    })
                    .or_insert((1, alloc_sz));

                if !ext.is_empty() {
                    ctx.ext_stats
                        .entry(ext.clone())
                        .and_modify(|v| {
                            v.0 += 1;
                            v.1 += alloc_sz;
                        })
                        .or_insert((1, alloc_sz));
                }

                if let Some(sb) = classify_special(&plower, &ext) {
                    ctx.special_stats
                        .entry(sb)
                        .and_modify(|v| {
                            v.0 += 1;
                            v.1 += alloc_sz;
                        })
                        .or_insert((1, alloc_sz));
                }

                let mtime = entry.mtime;
                let ctime = entry.ctime;
                let is_sys = is_system_path(&plower);

                if alloc_sz >= 50 * 1024 * 1024 {
                    if let Ok(mut lf) = ctx.large_files.lock() {
                        lf.push(FileEntryRec {
                            path: entry.path.clone(),
                            name: entry.name.clone(),
                            size: alloc_sz,
                            mtime,
                            ctime,
                            ext: ext.clone(),
                            cat,
                        });
                    }
                }

                if !is_sys {
                    if pro_tool_name(&ext).is_some() {
                        let parent_dir = path
                            .parent()
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_default();
                        let entry_m = ctx
                            .pro_assets
                            .entry(ext.clone())
                            .or_insert_with(|| Mutex::new((0, 0, 0, HashSet::new(), Vec::new())));
                        if let Ok(mut g) = entry_m.lock() {
                            g.0 += 1;
                            g.1 += alloc_sz;
                            if mtime > g.2 {
                                g.2 = mtime;
                            }
                            if g.3.len() < 100 {
                                g.3.insert(parent_dir);
                            }
                            if g.4.len() < 15 {
                                g.4.push(serde_json::json!({
                                    "path": entry.path,
                                    "size_mb": fmt_mb(alloc_sz),
                                    "mtime": mtime,
                                }));
                            }
                        };
                    }

                    if alloc_sz >= 256 * 1024
                        && !plower.contains("\\node_modules\\")
                        && !plower.contains("\\.git\\")
                        && !plower.contains("\\appdata\\local\\temp\\")
                    {
                        ctx.dup_candidates
                            .entry(alloc_sz)
                            .or_insert_with(|| Mutex::new(Vec::new()))
                            .lock()
                            .unwrap()
                            .push((entry.path.clone(), mtime, ctime));
                    }

                    let age_days = if ctx.now_unix > mtime {
                        ((ctx.now_unix - mtime) as f64) / DAY_SECS
                    } else {
                        0.0
                    };
                    let ab = if age_days < 30.0 {
                        "active_under_30d"
                    } else if age_days < 90.0 {
                        "30d_to_90d"
                    } else if age_days < 180.0 {
                        "90d_to_180d"
                    } else if age_days < 365.0 {
                        "180d_to_1y"
                    } else if age_days < 730.0 {
                        "1y_to_2y"
                    } else if age_days < 1825.0 {
                        "2y_to_5y"
                    } else {
                        "over_5y"
                    };
                    ctx.age_buckets
                        .entry(ab)
                        .and_modify(|v| {
                            v.0 += 1;
                            v.1 += alloc_sz;
                        })
                        .or_insert((1, alloc_sz));

                    if age_days >= 180.0 && alloc_sz >= 25 * 1024 * 1024 {
                        let is_prot = pro_tool_name(&ext).is_some();
                        if let Ok(mut fg) = ctx.forgotten_files.lock() {
                            fg.push((
                                alloc_sz,
                                age_days as u64,
                                entry.path.clone(),
                                ext.clone(),
                                mtime,
                                is_prot,
                            ));
                        }
                    }

                    if matches!(ext.as_str(), ".crdownload" | ".part" | ".opdownload") {
                        ctx.incomplete_stats.0.fetch_add(1, Ordering::Relaxed);
                        ctx.incomplete_stats
                            .1
                            .fetch_add(alloc_sz, Ordering::Relaxed);
                    } else if matches!(ext.as_str(), ".dmp" | ".mdmp") {
                        ctx.dump_stats.0.fetch_add(1, Ordering::Relaxed);
                        ctx.dump_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                    } else if ext == ".log" && alloc_sz >= 5 * 1024 * 1024 {
                        ctx.large_log_stats.0.fetch_add(1, Ordering::Relaxed);
                        ctx.large_log_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                    } else if plower.contains("\\downloads\\")
                        && matches!(ext.as_str(), ".exe" | ".msi" | ".msix")
                        && age_days >= 30.0
                    {
                        ctx.installer_stats.0.fetch_add(1, Ordering::Relaxed);
                        ctx.installer_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                    } else if plower.contains("\\downloads\\")
                        && matches!(ext.as_str(), ".zip" | ".rar" | ".7z" | ".iso")
                        && age_days >= 90.0
                        && alloc_sz >= 50 * 1024 * 1024
                    {
                        ctx.old_arch_stats.0.fetch_add(1, Ordering::Relaxed);
                        ctx.old_arch_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                    } else if plower.contains("\\appdata\\local\\temp\\") {
                        ctx.temp_stats.0.fetch_add(1, Ordering::Relaxed);
                        ctx.temp_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                    }
                }
            });
        }

        struct WalkCtx<'a> {
            now_unix: u64,
            d_files: &'a AtomicU64,
            d_dirs: &'a AtomicU64,
            d_bytes: &'a AtomicU64,
            d_inacc: &'a AtomicUsize,
            total_files: &'a AtomicU64,
            total_dirs: &'a AtomicU64,
            total_alloc_bytes: &'a AtomicU64,
            cloud_skipped: &'a AtomicU64,
            reparse_skipped: &'a AtomicU64,
            hardlinks_deduplicated: &'a AtomicU64,
            seen_hardlinks: &'a DashMap<(u32, u64), ()>,
            recycle_bin_bytes: &'a AtomicU64,
            recycle_bin_files: &'a AtomicU64,
            inaccessible_count: &'a AtomicUsize,
            inaccessible_sample: &'a Mutex<Vec<String>>,
            cat_stats: &'a DashMap<&'static str, (u64, u64)>,
            ext_stats: &'a DashMap<String, (u64, u64)>,
            special_stats: &'a DashMap<&'static str, (u64, u64)>,
            folder_bytes: &'a DashMap<String, u64>,
            folder_files: &'a DashMap<String, u64>,
            folder_children: &'a DashMap<String, Mutex<HashSet<String>>>,
            large_files: &'a Mutex<Vec<FileEntryRec>>,
            dup_candidates: &'a DupCandidatesMap,
            age_buckets: &'a DashMap<&'static str, (u64, u64)>,
            forgotten_files: &'a Mutex<Vec<ForgottenFileEntry>>,
            pro_assets: &'a ProAssetsMap,
            pro_caches: &'a DashMap<String, (String, u64)>,
            temp_stats: &'a (AtomicU64, AtomicU64),
            dump_stats: &'a (AtomicU64, AtomicU64),
            installer_stats: &'a (AtomicU64, AtomicU64),
            incomplete_stats: &'a (AtomicU64, AtomicU64),
            large_log_stats: &'a (AtomicU64, AtomicU64),
            old_arch_stats: &'a (AtomicU64, AtomicU64),
            empty_dirs_count: &'a AtomicU64,
        }

        let ctx = WalkCtx {
            now_unix,
            d_files: &d_files,
            d_dirs: &d_dirs,
            d_bytes: &d_bytes,
            d_inacc: &d_inacc,
            total_files: &total_files,
            total_dirs: &total_dirs,
            total_alloc_bytes: &total_alloc_bytes,
            cloud_skipped: &cloud_skipped,
            reparse_skipped: &reparse_skipped,
            hardlinks_deduplicated: &hardlinks_deduplicated,
            seen_hardlinks: &seen_hardlinks,
            recycle_bin_bytes: &recycle_bin_bytes,
            recycle_bin_files: &recycle_bin_files,
            inaccessible_count: &inaccessible_count,
            inaccessible_sample: &inaccessible_sample,
            cat_stats: &cat_stats,
            ext_stats: &ext_stats,
            special_stats: &special_stats,
            folder_bytes: &folder_bytes,
            folder_files: &folder_files,
            folder_children: &folder_children,
            large_files: &large_files,
            dup_candidates: &dup_candidates,
            age_buckets: &age_buckets,
            forgotten_files: &forgotten_files,
            pro_assets: &pro_assets,
            pro_caches: &pro_caches,
            temp_stats: &temp_stats,
            dump_stats: &dump_stats,
            installer_stats: &installer_stats,
            incomplete_stats: &incomplete_stats,
            large_log_stats: &large_log_stats,
            old_arch_stats: &old_arch_stats,
            empty_dirs_count: &empty_dirs_count,
        };

        let used_backend: &'static str = match try_scan_drive_mft_or_usn(root, data_dir, &on_log) {
            Ok((vol_idx, backend_label, mft_cloud, mft_reparse, _deltas)) => {
                cloud_skipped.fetch_add(mft_cloud, Ordering::Relaxed);
                reparse_skipped.fetch_add(mft_reparse, Ordering::Relaxed);
                ingest_volume_index(&vol_idx, &ctx);
                backend_label
            }
            Err(reason) => {
                on_log(format!(
                    "[RUST] {} using rayon walker fallback ({})",
                    root, reason
                ));
                walk_dir(PathBuf::from(root), 0, None, &ctx);
                "rayon_walk"
            }
        };

        let df = d_files.load(Ordering::Relaxed);
        let db = d_bytes.load(Ordering::Relaxed);
        let di = d_inacc.load(Ordering::Relaxed);
        let used_pct = if *d_total > 0 {
            ((*d_used as f64) / (*d_total as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        on_log(format!(
            "[RUST] Scanned {} [{}]: {} files, {:.2} GB allocated ({} inaccessible dirs)",
            root,
            used_backend,
            df,
            fmt_gb(db),
            di
        ));

        drive_summaries.push(serde_json::json!({
            "drive": root.trim_end_matches('\\'),
            "mountpoint": root,
            "fstype": "NTFS",
            "backend": used_backend,
            "total_bytes": d_total,
            "used_bytes": d_used,
            "free_bytes": d_free,
            "used_percent": used_pct,
            "total_gb": fmt_gb(*d_total),
            "used_gb": fmt_gb(*d_used),
            "free_gb": fmt_gb(*d_free),
            "scanned_bytes": db,
            "scanned_gb": fmt_gb(db),
            "files_count": df,
            "dirs_count": d_dirs.load(Ordering::Relaxed),
            "inaccessible_dirs_count": di,
            "inaccessible_folders": di,
            "inaccessible_notice": format_inaccessible_notice(di),
        }));
    }

    // Add Recycle Bin explicitly to special buckets
    let rb_f = recycle_bin_files.load(Ordering::Relaxed);
    let rb_b = recycle_bin_bytes.load(Ordering::Relaxed);
    if rb_b > 0 {
        special_stats.insert("Recycle Bin", (rb_f, rb_b));
    }

    // === PARALLEL BLAKE3 DUPLICATE VERIFICATION (DEEP & LIVE-EXISTENCE VERIFIED) ===
    on_log("[RUST] Verifying exact duplicates in parallel via BLAKE3...".to_string());
    let mut size_groups: Vec<(u64, Vec<DupCandidateEntry>)> = dup_candidates
        .into_iter()
        .filter_map(|(sz, m)| {
            let v = m.into_inner().ok()?;
            if v.len() >= 2 {
                Some((sz, v))
            } else {
                None
            }
        })
        .collect();
    size_groups.sort_by_key(|a| std::cmp::Reverse(a.0 * (a.1.len() as u64 - 1)));

    // Verify top 3,000 size groups in parallel with BLAKE3 (5x deeper than Python, 20x faster!)
    let dup_groups_raw: Vec<serde_json::Value> = size_groups
        .into_par_iter()
        .take(3000)
        .flat_map(|(sz, files)| {
            let mut qmap: HashMap<String, Vec<(String, u64, u64)>> = HashMap::new();
            for item in files.into_iter().take(40) {
                if !Path::new(&item.0).exists() {
                    continue;
                }
                if let Some(qh) = quick_blake3(&item.0, sz) {
                    qmap.entry(qh).or_default().push(item);
                }
            }
            let mut groups = Vec::new();
            for (_, qitems) in qmap {
                if qitems.len() < 2 {
                    continue;
                }
                let mut fmap: HashMap<String, Vec<(String, u64, u64)>> = HashMap::new();
                for item in qitems {
                    if let Some(fh) = full_blake3(&item.0) {
                        fmap.entry(fh).or_default().push(item);
                    }
                }
                for (fh, mut fitems) in fmap {
                    // Re-verify existence and deduplicate hardlinks right before emitting
                    let mut seen_inodes: HashSet<(u32, u64)> = HashSet::new();
                    fitems.retain(|it| {
                        let p = Path::new(&it.0);
                        if !p.exists() {
                            return false;
                        }
                        if let Some((vs, fi, n_links)) = query_hardlink_identity(p) {
                            if n_links > 1 && !seen_inodes.insert((vs, fi)) {
                                return false;
                            }
                        }
                        true
                    });
                    if fitems.len() < 2 {
                        continue;
                    }
                    fitems.sort_by(|a, b| {
                        let score = |p: &str| {
                            let pl = p.to_lowercase();
                            let mut pen = 0usize;
                            if pl.contains("\\downloads\\") {
                                pen += 50;
                            }
                            if pl.contains("\\backup") || pl.contains("copy") {
                                pen += 40;
                            }
                            (pen, pl.len())
                        };
                        score(&a.0).cmp(&score(&b.0)).then(b.1.cmp(&a.1))
                    });
                    let keep_path = fitems[0].0.clone();
                    let ext = Path::new(&keep_path)
                        .extension()
                        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                        .unwrap_or_default();
                    let rec_bytes = sz * (fitems.len() as u64 - 1);
                    let files_json: Vec<serde_json::Value> = fitems
                        .iter()
                        .map(|it| {
                            serde_json::json!({
                                "name": Path::new(&it.0).file_name().unwrap_or_default().to_string_lossy(),
                                "path": it.0,
                                "mtime": iso_from_unix(it.1),
                                "ctime": iso_from_unix(it.2),
                                "is_recommended_keep": it.0 == keep_path,
                                "exists_verified": true,
                            })
                        })
                        .collect();

                    groups.push(serde_json::json!({
                        "hash_sha256": &fh[..16],
                        "file_size_bytes": sz,
                        "file_size_mb": fmt_mb(sz),
                        "copies": fitems.len(),
                        "recoverable_bytes": rec_bytes,
                        "recoverable_mb": fmt_mb(rec_bytes),
                        "category": file_category(&ext),
                        "verification_method": "Exact BLAKE3 cryptographic content hash (Rust)",
                        "recommended_keep": keep_path,
                        "reason": "Primary non-Download/non-Backup directory with cleanest path",
                        "files": files_json,
                    }));
                }
            }
            groups
        })
        .collect();

    let mut verified_dups = dup_groups_raw;
    verified_dups.sort_by(|a, b| {
        b["recoverable_bytes"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&a["recoverable_bytes"].as_u64().unwrap_or(0))
    });
    let total_dup_rec: u64 = verified_dups
        .iter()
        .map(|g| g["recoverable_bytes"].as_u64().unwrap_or(0))
        .sum();
    let total_dup_files: u64 = verified_dups
        .iter()
        .map(|g| g["copies"].as_u64().unwrap_or(1) - 1)
        .sum();

    // Build deep interactive folder hierarchy (depth 4, top 25 children per node)
    fn build_tree(
        path: &str,
        depth: usize,
        fb: &DashMap<String, u64>,
        ff: &DashMap<String, u64>,
        fc: &DashMap<String, Mutex<HashSet<String>>>,
    ) -> TreeNode {
        let bytes = fb.get(path).map(|v| *v).unwrap_or(0);
        let files = ff.get(path).map(|v| *v).unwrap_or(0);
        let name = Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string());
        let mut children = Vec::new();
        if depth < 4 {
            if let Some(set_m) = fc.get(path) {
                let mut kids: Vec<String> = set_m.lock().unwrap().iter().cloned().collect();
                kids.sort_by(|a, b| {
                    fb.get(b)
                        .map(|v| *v)
                        .unwrap_or(0)
                        .cmp(&fb.get(a).map(|v| *v).unwrap_or(0))
                });
                for k in kids.into_iter().take(25) {
                    let kb = fb.get(&k).map(|v| *v).unwrap_or(0);
                    if kb >= 25 * 1024 * 1024 && Path::new(&k).exists() {
                        children.push(build_tree(&k, depth + 1, fb, ff, fc));
                    }
                }
            }
        }
        TreeNode {
            name,
            path: path.to_string(),
            bytes,
            gb: fmt_gb(bytes),
            files,
            children,
        }
    }

    let hierarchy: Vec<TreeNode> = drives
        .iter()
        .map(|(root, _, _, _)| build_tree(root, 0, &folder_bytes, &folder_files, &folder_children))
        .collect();

    // Top 200 largest ACTIVE files (verified to exist on disk!)
    let mut lf_vec = large_files.into_inner().unwrap();
    lf_vec.retain(|f| Path::new(&f.path).exists());
    lf_vec.sort_by_key(|a| std::cmp::Reverse(a.size));
    lf_vec.truncate(200);
    let largest_files_json: Vec<serde_json::Value> = lf_vec
        .into_iter()
        .map(|f| {
            serde_json::json!({
                "path": f.path,
                "name": f.name,
                "bytes": f.size,
                "gb": fmt_gb(f.size),
                "mb": fmt_mb(f.size),
                "ext": f.ext,
                "category": f.cat,
                "mtime": iso_from_unix(f.mtime),
                "exists_verified": true,
            })
        })
        .collect();

    // Top 100 largest dirs
    let mut top_dirs: Vec<serde_json::Value> = folder_bytes
        .iter()
        .filter(|e| {
            *e.value() >= 200 * 1024 * 1024 && e.key().len() > 3 && Path::new(e.key()).exists()
        })
        .map(|e| {
            let p = e.key().clone();
            let b = *e.value();
            let fc_n = folder_files.get(&p).map(|v| *v).unwrap_or(0);
            serde_json::json!({"path": p, "bytes": b, "gb": fmt_gb(b), "files": fc_n})
        })
        .collect();
    top_dirs.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));
    top_dirs.truncate(100);

    let mut by_cat: Vec<serde_json::Value> = cat_stats
        .into_iter()
        .map(|(k, (c, b))| serde_json::json!({"category": k, "count": c, "bytes": b, "gb": fmt_gb(b)}))
        .collect();
    by_cat.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));

    let mut top_exts: Vec<serde_json::Value> = ext_stats
        .into_iter()
        .map(|(k, (c, b))| serde_json::json!({"ext": k, "count": c, "bytes": b, "gb": fmt_gb(b)}))
        .collect();
    top_exts.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));
    top_exts.truncate(35);

    let mut specials: Vec<serde_json::Value> = special_stats
        .into_iter()
        .map(|(k, (c, b))| serde_json::json!({"bucket": k, "count": c, "bytes": b, "gb": fmt_gb(b), "examples": []}))
        .collect();
    specials.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));

    let now_iso = Utc::now().to_rfc3339();
    let elapsed = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;

    let total_cap: u64 = drives.iter().map(|d| d.1).sum();
    let total_used: u64 = drives.iter().map(|d| d.2).sum();
    let total_free: u64 = drives.iter().map(|d| d.3).sum();

    let inacc_total = inaccessible_count.load(Ordering::Relaxed);
    let inacc_notice = format_inaccessible_notice(inacc_total);
    if let Some(ref notice) = inacc_notice {
        on_log(format!("[RUST] Visibility notice: {}", notice));
    }

    let storage_out = serde_json::json!({
        "generated_at": now_iso,
        "scanner_engine": "ATLAS Rust Scanner v1.2 (MFT+USN + rayon fallback + BLAKE3 + Windows Allocated Size)",
        "scan_duration_seconds": elapsed,
        "summary": {
            "drives_scanned": drives.len(),
            "total_capacity_gb": fmt_gb(total_cap),
            "total_used_gb": fmt_gb(total_used),
            "total_free_gb": fmt_gb(total_free),
            "total_scanned_gb": fmt_gb(total_alloc_bytes.load(Ordering::Relaxed)),
            "total_files_inspected": total_files.load(Ordering::Relaxed),
            "total_dirs_inspected": total_dirs.load(Ordering::Relaxed),
            "cloud_only_files_skipped": cloud_skipped.load(Ordering::Relaxed),
            "reparse_points_skipped": reparse_skipped.load(Ordering::Relaxed),
            "hardlinks_deduplicated": hardlinks_deduplicated.load(Ordering::Relaxed),
            "recycle_bin_excluded_files": rb_f,
            "inaccessible_dirs_count": inacc_total,
            "inaccessible_folders": inacc_total,
            "inaccessible_notice": inacc_notice,
        },
        "drives": drive_summaries,
        "by_category": by_cat,
        "top_extensions": top_exts,
        "special_buckets": specials,
        "largest_files": largest_files_json,
        "largest_dirs": top_dirs,
        "hierarchy": hierarchy,
        "inaccessible_dirs_sample": inaccessible_sample.into_inner().unwrap(),
    });
    atomic_write_json(&data_dir.join("storage.json"), &storage_out)
        .map_err(|e| format!("Failed to write storage.json: {}", e))?;

    // WS10: Save compact folder-size snapshot (top 3 levels + >500 MB) atomically, keeping last 12.
    let snapshot_entries = folder_bytes.iter().map(|e| {
        let p = e.key().clone();
        let b = *e.value();
        let f = folder_files.get(&p).map(|v| *v).unwrap_or(0);
        (p, b, f)
    });
    match crate::snapshots::save_snapshot_from_entries(data_dir, snapshot_entries, Utc::now()) {
        Ok((snap, pruned)) => {
            on_log(format!(
                "[RUST] Saved compact storage snapshot {} ({} folders, {} old pruned).",
                snap.id, snap.folder_count, pruned
            ));
        }
        Err(e) => {
            on_log(format!(
                "[RUST] Warning: failed to save storage snapshot: {}",
                e
            ));
        }
    }

    // WS12 #4 / #25: Populate Merkle BLAKE3 duplicate_folders from candidate (bytes, file_count) buckets
    on_log("[RUST] Verifying duplicate folders via Merkle BLAKE3...".to_string());
    let dup_folder_groups =
        find_duplicate_folders_from_stats(&folder_bytes, &folder_files, 1_048_576, 2, 200);
    let dup_folder_groups_count = dup_folder_groups.len();
    let dup_folder_rec_bytes: u64 = dup_folder_groups.iter().map(|g| g.recoverable_bytes).sum();

    let verified_dup_groups_count = verified_dups.len();
    let dups_out = serde_json::json!({
        "generated_at": now_iso,
        "scanner_engine": "Rust BLAKE3 Parallel Verifier",
        "summary": {
            "verified_groups_count": verified_dup_groups_count,
            "verified_redundant_files": total_dup_files,
            "total_recoverable_bytes": total_dup_rec,
            "total_recoverable_gb": fmt_gb(total_dup_rec),
            "near_duplicate_groups_count": 0,
            "duplicate_folder_groups_count": dup_folder_groups_count,
            "duplicate_folders_recoverable_bytes": dup_folder_rec_bytes,
            "duplicate_folders_recoverable_gb": fmt_gb(dup_folder_rec_bytes),
            "similar_folder_pairs_count": 0,
        },
        "verified_groups": verified_dups.into_iter().take(250).collect::<Vec<_>>(),
        "near_duplicates": [],
        "duplicate_folders": dup_folder_groups.into_iter().take(100).collect::<Vec<_>>(),
        "similar_folders": [],
    });
    atomic_write_json(&data_dir.join("duplicates.json"), &dups_out)
        .map_err(|e| format!("Failed to write duplicates.json: {}", e))?;

    // Forgotten files (verified existing)
    let mut fg_vec = forgotten_files.into_inner().unwrap();
    fg_vec.retain(|f| Path::new(&f.2).exists());
    fg_vec.sort_by_key(|a| std::cmp::Reverse(a.0));
    fg_vec.truncate(150);
    let mut ab_map = serde_json::Map::new();
    for k in [
        "active_under_30d",
        "30d_to_90d",
        "90d_to_180d",
        "180d_to_1y",
        "1y_to_2y",
        "2y_to_5y",
        "over_5y",
    ] {
        let (c, b) = age_buckets.get(k).map(|v| *v).unwrap_or((0, 0));
        ab_map.insert(
            k.to_string(),
            serde_json::json!({"count": c, "bytes": b, "gb": fmt_gb(b)}),
        );
    }
    let forgotten_out = serde_json::json!({
        "generated_at": now_iso,
        "age_buckets": ab_map,
        "large_forgotten_files": fg_vec.into_iter().map(|(sz, ad, p, ext, mt, prot)| {
            serde_json::json!({
                "path": p,
                "name": Path::new(&p).file_name().unwrap_or_default().to_string_lossy(),
                "bytes": sz,
                "mb": fmt_mb(sz),
                "age_days": ad,
                "ext": ext,
                "mtime": iso_from_unix(mt),
                "classification": if prot { "Protected (Engineering/Creative Asset)" } else if ad >= 365 { "Archive Recommended" } else { "Review Required" },
                "exists_verified": true,
            })
        }).collect::<Vec<_>>(),
    });
    atomic_write_json(&data_dir.join("forgotten_files.json"), &forgotten_out)
        .map_err(|e| format!("Failed to write forgotten_files.json: {}", e))?;

    // Professional assets
    let mut assets_list = Vec::new();
    let mut total_pro_files = 0u64;
    let mut total_pro_bytes = 0u64;
    for item in pro_assets.into_iter() {
        let (ext, m) = item;
        let (cnt, bytes, latest, folders, samples) = m.into_inner().unwrap();
        total_pro_files += cnt;
        total_pro_bytes += bytes;
        assets_list.push(serde_json::json!({
            "ext": ext,
            "tool": pro_tool_name(&ext).unwrap_or("Professional Asset"),
            "count": cnt,
            "bytes": bytes,
            "gb": fmt_gb(bytes),
            "folder_count": folders.len(),
            "top_folders": folders.into_iter().take(12).collect::<Vec<_>>(),
            "latest_mtime": iso_from_unix(latest),
            "samples": samples,
        }));
    }
    assets_list.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));

    let mut pc_list: Vec<serde_json::Value> = pro_caches
        .into_iter()
        .filter(|(p, (_, b))| *b >= 5 * 1024 * 1024 && Path::new(p).exists())
        .map(|(p, (k, b))| serde_json::json!({"path": p, "kind": k, "bytes": b, "size_mb": fmt_mb(b)}))
        .collect();
    pc_list.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));
    let pc_total_bytes: u64 = pc_list
        .iter()
        .map(|x| x["bytes"].as_u64().unwrap_or(0))
        .sum();

    let projects_out = serde_json::json!({
        "generated_at": now_iso,
        "summary": {
            "total_asset_types": assets_list.len(),
            "total_protected_files": total_pro_files,
            "total_protected_gb": fmt_gb(total_pro_bytes),
            "project_cache_dirs_count": pc_list.len(),
            "project_cache_gb": fmt_gb(pc_total_bytes),
        },
        "assets_by_type": assets_list,
        "project_caches": pc_list.into_iter().take(80).collect::<Vec<_>>(),
    });
    atomic_write_json(&data_dir.join("projects.json"), &projects_out)
        .map_err(|e| format!("Failed to write projects.json: {}", e))?;

    let unnec_out = serde_json::json!({
        "generated_at": now_iso,
        "categories": {
            "temp_files": {"count": temp_stats.0.load(Ordering::Relaxed), "bytes": temp_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(temp_stats.1.load(Ordering::Relaxed))},
            "obsolete_installers": {"count": installer_stats.0.load(Ordering::Relaxed), "bytes": installer_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(installer_stats.1.load(Ordering::Relaxed))},
            "incomplete_downloads": {"count": incomplete_stats.0.load(Ordering::Relaxed), "bytes": incomplete_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(incomplete_stats.1.load(Ordering::Relaxed))},
            "crash_dumps": {"count": dump_stats.0.load(Ordering::Relaxed), "bytes": dump_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(dump_stats.1.load(Ordering::Relaxed))},
            "large_logs": {"count": large_log_stats.0.load(Ordering::Relaxed), "bytes": large_log_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(large_log_stats.1.load(Ordering::Relaxed))},
            "old_archives_downloads": {"count": old_arch_stats.0.load(Ordering::Relaxed), "bytes": old_arch_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(old_arch_stats.1.load(Ordering::Relaxed))},
            "empty_dirs": {"count": empty_dirs_count.load(Ordering::Relaxed)},
        },
        "dev_dirs": [],
    });
    atomic_write_json(&data_dir.join("unnecessary_files.json"), &unnec_out)
        .map_err(|e| format!("Failed to write unnecessary_files.json: {}", e))?;

    let total_files_count = total_files.load(Ordering::Relaxed);
    let total_dirs_count = total_dirs.load(Ordering::Relaxed);
    let total_alloc_sz = total_alloc_bytes.load(Ordering::Relaxed);

    on_log(format!(
        "[RUST] DONE in {:.1}s! {} files scanned, {:.2} GB allocated, {} verified BLAKE3 dup files ({:.2} GB recoverable), {} Recycle Bin deleted files excluded!",
        elapsed,
        total_files_count,
        fmt_gb(total_alloc_sz),
        total_dup_files,
        fmt_gb(total_dup_rec),
        rb_f
    ));
    Ok(ScanSummary {
        generated_at: now_iso,
        data_dir: data_dir.to_string_lossy().to_string(),
        drives_scanned: drives.len(),
        total_files: total_files_count,
        total_dirs: total_dirs_count,
        total_size_bytes: total_alloc_sz,
        total_size_gb: fmt_gb(total_alloc_sz),
        total_capacity_gb: fmt_gb(total_cap),
        total_used_gb: fmt_gb(total_used),
        total_free_gb: fmt_gb(total_free),
        duplicate_groups_count: verified_dup_groups_count,
        duplicate_redundant_files: total_dup_files,
        duplicate_reclaimable_bytes: total_dup_rec,
        duplicate_reclaimable_gb: fmt_gb(total_dup_rec),
        protected_pro_assets_count: total_pro_files,
        protected_pro_assets_gb: fmt_gb(total_pro_bytes),
        recycle_bin_excluded_files: rb_f,
        inaccessible_folders: inacc_total,
        inaccessible_notice: inacc_notice,
        elapsed_seconds: elapsed,
    })
}

/// Scans a single directory tree with the same `GetFileInformationByHandle` hardlink deduplication
/// and BLAKE3 duplicate verification used by `run_storage_scan_with_summary`.
/// Returns `(verified_duplicate_groups, hardlinks_deduplicated, unique_total_bytes)`.
pub fn scan_dir_hardlinks_and_duplicates(
    root: &Path,
    min_size_bytes: u64,
) -> (Vec<Vec<PathBuf>>, u64, u64) {
    let mut seen_hardlinks: HashSet<(u32, u64)> = HashSet::new();
    let mut hardlinks_deduplicated: u64 = 0;
    let mut unique_total_bytes: u64 = 0;
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let attrs = meta.file_attributes();
            if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                if (attrs & CLOUD_FLAGS) != 0 {
                    continue;
                }
                if let Some((vol_serial, file_index, n_links)) = query_hardlink_identity(&path) {
                    if n_links > 1 && !seen_hardlinks.insert((vol_serial, file_index)) {
                        hardlinks_deduplicated += 1;
                        continue;
                    }
                }
                let sz = meta.len();
                unique_total_bytes = unique_total_bytes.saturating_add(sz);
                if sz >= min_size_bytes {
                    by_size.entry(sz).or_default().push(path);
                }
            }
        }
    }

    let mut dup_groups: Vec<Vec<PathBuf>> = Vec::new();
    for (_sz, paths) in by_size {
        if paths.len() < 2 {
            continue;
        }
        let mut by_hash: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for p in paths {
            if let Some(h) = full_blake3(&p.to_string_lossy()) {
                by_hash.entry(h).or_default().push(p);
            }
        }
        for (_h, group) in by_hash {
            if group.len() >= 2 {
                dup_groups.push(group);
            }
        }
    }

    (dup_groups, hardlinks_deduplicated, unique_total_bytes)
}

/// Attempts an elevated local-NTFS MFT + USN incremental scan for `drive_root`.
/// Falls back cleanly with `Err(MftError)` when non-elevated, non-NTFS, or journal is unavailable.
#[allow(clippy::type_complexity)]
pub fn try_scan_drive_mft_or_usn(
    drive_root: &str,
    data_dir: &Path,
    on_log: &impl Fn(String),
) -> Result<(VolumeIndex, &'static str, u64, u64, Vec<FolderSizeDelta>), MftError> {
    if !mft::is_elevated() {
        return Err(MftError::NotElevated);
    }
    let vol = mft::query_volume_info(drive_root)?;
    if !vol.is_ntfs {
        return Err(MftError::NotNtfs(vol.fs_name));
    }
    let journal = mft::query_usn_journal(drive_root)?;

    // Try incremental USN delta update against persisted LZ4 index
    if let Ok(Some(mut idx)) = VolumeIndex::load(data_dir, vol.volume_serial, journal.journal_id) {
        match mft::read_usn_deltas(
            drive_root,
            journal.journal_id,
            idx.last_usn,
            DEFAULT_MAX_USN_DELTAS,
        ) {
            Ok((deltas, next_usn)) => {
                let summary = idx.apply_deltas(&deltas, next_usn, mft::resolve_file_metadata);
                if let Err(e) = idx.save(data_dir) {
                    on_log(format!(
                        "[RUST] Warning: failed to persist updated USN index for {}: {}",
                        drive_root, e
                    ));
                }
                on_log(format!(
                    "[RUST] {} USN incremental update: {} deltas applied ({} created, {} updated, {} deleted)",
                    drive_root,
                    summary.applied_deltas,
                    summary.created,
                    summary.updated,
                    summary.deleted
                ));
                return Ok((
                    idx,
                    "mft_usn_incremental",
                    summary.skipped_cloud as u64,
                    summary.skipped_reparse as u64,
                    summary.folder_deltas,
                ));
            }
            Err(MftError::JournalChanged) => {
                on_log(format!(
                    "[RUST] {} USN journal changed; falling back to full MFT scan",
                    drive_root
                ));
            }
            Err(MftError::DeltasTooLarge(n)) => {
                on_log(format!(
                    "[RUST] {} USN delta count ({}) too large; falling back to full MFT scan",
                    drive_root, n
                ));
            }
            Err(e) => return Err(e),
        }
    }

    // Full MFT enumeration + persist LZ4 index
    let scan = mft::enumerate_mft(drive_root)?;
    let idx = VolumeIndex::from_mft_scan(&scan);
    if let Err(e) = idx.save(data_dir) {
        on_log(format!(
            "[RUST] Warning: failed to persist MFT index for {}: {}",
            drive_root, e
        ));
    }
    on_log(format!(
        "[RUST] {} full MFT scan: {} records indexed in {} ms",
        drive_root,
        idx.entries.len(),
        scan.elapsed_ms
    ));
    Ok((
        idx,
        "mft_full",
        scan.cloud_skipped,
        scan.reparse_skipped,
        Vec::new(),
    ))
}

// ============================================================================
// WS12 #4 — Duplicate & Similar Folders (Merkle Tree from child BLAKE3 hashes)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DuplicateFolderGroup {
    pub merkle_hash: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub total_mb: f64,
    pub recoverable_bytes: u64,
    pub recoverable_mb: f64,
    pub folders: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SimilarFolderPair {
    pub folder_a: String,
    pub folder_b: String,
    pub shared_files: usize,
    pub total_unique_files: usize,
    pub similarity: f64,
    pub shared_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FolderDuplicateReport {
    pub duplicate_folders: Vec<DuplicateFolderGroup>,
    pub similar_folders: Vec<SimilarFolderPair>,
}

struct DirMerkleNode {
    path: String,
    merkle_hash: String,
    total_files: usize,
    total_bytes: u64,
    file_hashes: HashMap<String, u64>, // BLAKE3 hex -> size
}

fn compute_dir_merkle(
    dir: &Path,
    seen_hardlinks: &mut HashSet<(u32, u64)>,
    out_nodes: &mut Vec<DirMerkleNode>,
) -> Option<DirMerkleNode> {
    let rd = fs::read_dir(dir).ok()?;
    let mut direct_files: Vec<(String, String, u64)> = Vec::new();
    let mut child_dirs: Vec<(String, DirMerkleNode)> = Vec::new();
    let mut file_hashes: HashMap<String, u64> = HashMap::new();
    let mut total_files: usize = 0;
    let mut total_bytes: u64 = 0;

    for entry in rd.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let attrs = meta.file_attributes();
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            continue;
        }
        let path = entry.path();
        let name_lower = entry.file_name().to_string_lossy().to_lowercase();

        if meta.is_dir() {
            if matches!(
                name_lower.as_str(),
                ".git" | "node_modules" | "$recycle.bin"
            ) {
                continue;
            }
            if let Some(child) = compute_dir_merkle(&path, seen_hardlinks, out_nodes) {
                total_files += child.total_files;
                total_bytes = total_bytes.saturating_add(child.total_bytes);
                for (h, sz) in &child.file_hashes {
                    file_hashes.entry(h.clone()).or_insert(*sz);
                }
                child_dirs.push((name_lower, child));
            }
        } else if meta.is_file() {
            if should_skip_cloud_placeholder(attrs) {
                continue;
            }
            if let Some((vs, fi, n_links)) = query_hardlink_identity(&path) {
                if n_links > 1 && !seen_hardlinks.insert((vs, fi)) {
                    continue;
                }
            }
            let sz = meta.len();
            if let Some(hash) = full_blake3(&path.to_string_lossy()) {
                total_files += 1;
                total_bytes = total_bytes.saturating_add(sz);
                file_hashes.entry(hash.clone()).or_insert(sz);
                direct_files.push((name_lower, hash, sz));
            }
        }
    }

    direct_files.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    child_dirs.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.merkle_hash.cmp(&b.1.merkle_hash)));

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"ATLAS_DIR_MERKLE_V1");
    for (fname, fhash, fsz) in &direct_files {
        hasher.update(b"F:");
        hasher.update(fname.as_bytes());
        hasher.update(b":");
        hasher.update(fhash.as_bytes());
        hasher.update(&fsz.to_le_bytes());
    }
    for (dname, child) in &child_dirs {
        hasher.update(b"D:");
        hasher.update(dname.as_bytes());
        hasher.update(b":");
        hasher.update(child.merkle_hash.as_bytes());
    }
    let merkle_hash = hasher.finalize().to_hex().to_string();

    let node = DirMerkleNode {
        path: dir.to_string_lossy().to_string(),
        merkle_hash,
        total_files,
        total_bytes,
        file_hashes,
    };

    for (_, child) in child_dirs {
        out_nodes.push(child);
    }

    Some(node)
}

fn is_ancestor_or_descendant(a: &str, b: &str) -> bool {
    let al = a.to_lowercase();
    let bl = b.to_lowercase();
    let a_pref = if al.ends_with('\\') {
        al.clone()
    } else {
        format!("{}\\", al)
    };
    let b_pref = if bl.ends_with('\\') {
        bl.clone()
    } else {
        format!("{}\\", bl)
    };
    al == bl || bl.starts_with(&a_pref) || al.starts_with(&b_pref)
}

/// Given folder `(bytes, file_count)` maps from a full storage scan, groups candidate
/// directories that share identical `(total_bytes, file_count)` and verifies exact identity
/// in parallel using `compute_dir_merkle` (BLAKE3 Merkle tree).
pub fn find_duplicate_folders_from_stats(
    folder_bytes: &DashMap<String, u64>,
    folder_files: &DashMap<String, u64>,
    min_bytes: u64,
    min_files: u64,
    max_candidate_buckets: usize,
) -> Vec<DuplicateFolderGroup> {
    let mut by_sig: HashMap<(u64, u64), Vec<String>> = HashMap::new();
    for entry in folder_bytes.iter() {
        let path = entry.key();
        let bytes = *entry.value();
        if bytes < min_bytes || path.len() <= 3 {
            continue;
        }
        let files = folder_files.get(path).map(|v| *v).unwrap_or(0);
        if files < min_files {
            continue;
        }
        let lower = path.to_lowercase();
        if lower.contains("\\windows\\")
            || lower.contains("\\program files")
            || lower.contains("\\programdata\\")
            || lower.contains("\\$recycle.bin")
            || lower.contains("\\.git")
            || lower.contains("\\node_modules")
        {
            continue;
        }
        by_sig.entry((bytes, files)).or_default().push(path.clone());
    }

    let mut candidate_buckets: Vec<((u64, u64), Vec<String>)> = by_sig
        .into_iter()
        .filter(|(_, dirs)| dirs.len() >= 2)
        .collect();
    candidate_buckets.sort_by_key(|((bytes, _), dirs)| {
        std::cmp::Reverse(bytes.saturating_mul(dirs.len() as u64 - 1))
    });
    candidate_buckets.truncate(max_candidate_buckets);

    let candidate_dirs: Vec<String> = candidate_buckets
        .into_iter()
        .flat_map(|(_, dirs)| dirs.into_iter().take(16))
        .collect();

    let nodes: Vec<DirMerkleNode> = candidate_dirs
        .into_par_iter()
        .filter_map(|dir_str| {
            let p = Path::new(&dir_str);
            if !p.is_dir() {
                return None;
            }
            let mut seen_hardlinks = HashSet::new();
            let mut ignored_children = Vec::new();
            compute_dir_merkle(p, &mut seen_hardlinks, &mut ignored_children)
        })
        .filter(|n| (n.total_files as u64) >= min_files && n.total_bytes >= min_bytes)
        .collect();

    let mut by_merkle: HashMap<String, Vec<&DirMerkleNode>> = HashMap::new();
    for node in &nodes {
        by_merkle
            .entry(node.merkle_hash.clone())
            .or_default()
            .push(node);
    }

    let mut duplicate_folders: Vec<DuplicateFolderGroup> = Vec::new();
    for (merkle_hash, mut group) in by_merkle {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|a, b| a.path.cmp(&b.path));
        let folders: Vec<String> = group.iter().map(|n| n.path.clone()).collect();
        let total_bytes = group[0].total_bytes;
        let file_count = group[0].total_files;
        let recoverable_bytes = total_bytes.saturating_mul((group.len() - 1) as u64);
        duplicate_folders.push(DuplicateFolderGroup {
            merkle_hash,
            file_count,
            total_bytes,
            total_mb: fmt_mb(total_bytes),
            recoverable_bytes,
            recoverable_mb: fmt_mb(recoverable_bytes),
            folders,
        });
    }

    // Prune child duplicate groups whose parents are already reported as identical duplicates
    let exact_roots: Vec<String> = duplicate_folders
        .iter()
        .flat_map(|g| g.folders.iter().map(|f| f.to_lowercase()))
        .collect();
    duplicate_folders.retain(|g| {
        !g.folders.iter().all(|f| {
            let fl = f.to_lowercase();
            exact_roots
                .iter()
                .any(|parent| parent != &fl && fl.starts_with(&format!("{}\\", parent)))
        })
    });
    duplicate_folders.sort_by_key(|a| std::cmp::Reverse(a.recoverable_bytes));
    duplicate_folders
}

/// Builds a Merkle tree of every subdirectory under `root` from child file BLAKE3 hashes.
/// Detects both exact duplicate directories (identical Merkle root) and similar directories
/// (Jaccard overlap of descendant file hashes `>= similarity_threshold`).
pub fn find_duplicate_and_similar_folders(
    root: &Path,
    similarity_threshold: f64,
    min_files: usize,
) -> FolderDuplicateReport {
    let threshold = similarity_threshold.clamp(0.0, 1.0);
    let min_f = min_files.max(1);
    let mut seen_hardlinks: HashSet<(u32, u64)> = HashSet::new();
    let mut nodes: Vec<DirMerkleNode> = Vec::new();
    let _ = compute_dir_merkle(root, &mut seen_hardlinks, &mut nodes);

    nodes.retain(|n| n.total_files >= min_f);

    // 1. Exact duplicate folders grouped by Merkle hash
    let mut by_merkle: HashMap<String, Vec<&DirMerkleNode>> = HashMap::new();
    for node in &nodes {
        by_merkle
            .entry(node.merkle_hash.clone())
            .or_default()
            .push(node);
    }

    let mut exact_dup_paths: HashSet<String> = HashSet::new();
    let mut duplicate_folders: Vec<DuplicateFolderGroup> = Vec::new();

    for (merkle_hash, mut group) in by_merkle {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|a, b| a.path.cmp(&b.path));
        let folders: Vec<String> = group.iter().map(|n| n.path.clone()).collect();
        for f in &folders {
            exact_dup_paths.insert(f.to_lowercase());
        }
        let total_bytes = group[0].total_bytes;
        let file_count = group[0].total_files;
        let recoverable_bytes = total_bytes.saturating_mul((group.len() - 1) as u64);
        duplicate_folders.push(DuplicateFolderGroup {
            merkle_hash,
            file_count,
            total_bytes,
            total_mb: fmt_mb(total_bytes),
            recoverable_bytes,
            recoverable_mb: fmt_mb(recoverable_bytes),
            folders,
        });
    }

    // Prune child duplicate groups whose parents are already reported as identical duplicates
    let exact_roots: Vec<String> = duplicate_folders
        .iter()
        .flat_map(|g| g.folders.iter().map(|f| f.to_lowercase()))
        .collect();
    duplicate_folders.retain(|g| {
        !g.folders.iter().all(|f| {
            let fl = f.to_lowercase();
            exact_roots
                .iter()
                .any(|parent| parent != &fl && fl.starts_with(&format!("{}\\", parent)))
        })
    });
    duplicate_folders.sort_by_key(|a| std::cmp::Reverse(a.recoverable_bytes));

    // 2. Similar folders (Jaccard similarity >= threshold, non-identical, non-ancestor/descendant)
    let mut similar_folders: Vec<SimilarFolderPair> = Vec::new();
    let candidate_nodes: Vec<&DirMerkleNode> = nodes
        .iter()
        .filter(|n| !n.file_hashes.is_empty())
        .take(500)
        .collect();

    for i in 0..candidate_nodes.len() {
        for j in (i + 1)..candidate_nodes.len() {
            let a = candidate_nodes[i];
            let b = candidate_nodes[j];
            if a.merkle_hash == b.merkle_hash {
                continue;
            }
            if is_ancestor_or_descendant(&a.path, &b.path) {
                continue;
            }
            let mut shared_files = 0usize;
            let mut shared_bytes = 0u64;
            for (h, sz) in &a.file_hashes {
                if b.file_hashes.contains_key(h) {
                    shared_files += 1;
                    shared_bytes = shared_bytes.saturating_add(*sz);
                }
            }
            if shared_files == 0 {
                continue;
            }
            let union_files = a.file_hashes.len() + b.file_hashes.len() - shared_files;
            let similarity = (shared_files as f64) / (union_files as f64);
            if similarity >= threshold {
                similar_folders.push(SimilarFolderPair {
                    folder_a: a.path.clone(),
                    folder_b: b.path.clone(),
                    shared_files,
                    total_unique_files: union_files,
                    similarity: (similarity * 1000.0).round() / 1000.0,
                    shared_bytes,
                });
            }
        }
    }
    similar_folders.sort_by(|a, b| {
        b.similarity
            .partial_cmp(&a.similarity)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.shared_bytes.cmp(&a.shared_bytes))
    });

    FolderDuplicateReport {
        duplicate_folders,
        similar_folders,
    }
}

// ============================================================================
// WS6 #6 — Benchmark CLI (`atlas --bench <drive>`)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchmarkBackendStats {
    pub backend: String,
    pub status: String,
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub elapsed_seconds: f64,
    pub files_per_sec: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchmarkReport {
    pub target: String,
    pub elevated: bool,
    pub rayon: BenchmarkBackendStats,
    pub mft: BenchmarkBackendStats,
}

impl BenchmarkReport {
    pub fn format_report(&self) -> String {
        let mut out = String::new();
        out.push_str("================================================================\n");
        out.push_str(&format!(
            "  ATLAS Scanner Benchmark — Target: {}\n",
            self.target
        ));
        out.push_str(&format!(
            "  Elevated: {}\n",
            if self.elevated {
                "yes (Administrator)"
            } else {
                "no (standard user)"
            }
        ));
        out.push_str("================================================================\n");
        out.push_str(&format!(
            "  [rayon]  status={} | files={} | dirs={} | {:.3} s | {:.0} files/s\n",
            self.rayon.status,
            self.rayon.files,
            self.rayon.dirs,
            self.rayon.elapsed_seconds,
            self.rayon.files_per_sec
        ));
        out.push_str(&format!(
            "  [mft]    status={} | files={} | dirs={} | {:.3} s | {:.0} files/s\n",
            self.mft.status,
            self.mft.files,
            self.mft.dirs,
            self.mft.elapsed_seconds,
            self.mft.files_per_sec
        ));
        out.push_str("================================================================");
        out
    }
}

fn bench_rayon_walk(root: &Path) -> BenchmarkBackendStats {
    let t0 = Instant::now();
    let files = AtomicU64::new(0);
    let dirs = AtomicU64::new(0);
    let bytes = AtomicU64::new(0);

    fn walk(dir: PathBuf, depth: usize, files: &AtomicU64, dirs: &AtomicU64, bytes: &AtomicU64) {
        let Ok(rd) = fs::read_dir(&dir) else {
            return;
        };
        let mut subdirs = Vec::new();
        for entry in rd.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let attrs = meta.file_attributes();
            if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                continue;
            }
            if meta.is_dir() {
                dirs.fetch_add(1, Ordering::Relaxed);
                subdirs.push(entry.path());
            } else if meta.is_file() {
                if should_skip_cloud_placeholder(attrs) {
                    continue;
                }
                files.fetch_add(1, Ordering::Relaxed);
                bytes.fetch_add(meta.len(), Ordering::Relaxed);
            }
        }
        if depth < 3 {
            subdirs.into_par_iter().for_each(|sd| {
                walk(sd, depth + 1, files, dirs, bytes);
            });
        } else {
            for sd in subdirs {
                walk(sd, depth + 1, files, dirs, bytes);
            }
        }
    }

    walk(root.to_path_buf(), 0, &files, &dirs, &bytes);
    let elapsed = t0.elapsed().as_secs_f64().max(0.000_001);
    let f = files.load(Ordering::Relaxed);
    BenchmarkBackendStats {
        backend: "rayon_walk".to_string(),
        status: "ok".to_string(),
        files: f,
        dirs: dirs.load(Ordering::Relaxed),
        bytes: bytes.load(Ordering::Relaxed),
        elapsed_seconds: elapsed,
        files_per_sec: (f as f64) / elapsed,
    }
}

/// Benchmarks both the rayon parallel walker and the NTFS MFT reader on `target` (e.g. `"C:\\"`).
/// Gracefully reports non-elevated or non-NTFS status for MFT instead of failing.
pub fn benchmark_drive(target: &str) -> BenchmarkReport {
    let elevated = mft::is_elevated();
    let normalized_path = if target.len() == 2 && target.ends_with(':') {
        format!("{}\\", target)
    } else {
        target.to_string()
    };

    let rayon_stats = bench_rayon_walk(Path::new(&normalized_path));

    let mft_stats = if !elevated {
        BenchmarkBackendStats {
            backend: "mft_usn".to_string(),
            status: "skipped (not elevated — run as Administrator for MFT)".to_string(),
            files: 0,
            dirs: 0,
            bytes: 0,
            elapsed_seconds: 0.0,
            files_per_sec: 0.0,
        }
    } else {
        match mft::enumerate_mft(&normalized_path) {
            Ok(res) => {
                let elapsed = (res.elapsed_ms as f64 / 1000.0).max(0.000_001);
                let mut f = 0u64;
                let mut d = 0u64;
                let mut b = 0u64;
                for e in &res.entries {
                    if e.is_dir {
                        d += 1;
                    } else {
                        f += 1;
                        b = b.saturating_add(e.allocated_size);
                    }
                }
                BenchmarkBackendStats {
                    backend: "mft_usn".to_string(),
                    status: "ok".to_string(),
                    files: f,
                    dirs: d,
                    bytes: b,
                    elapsed_seconds: elapsed,
                    files_per_sec: (f as f64) / elapsed,
                }
            }
            Err(e) => BenchmarkBackendStats {
                backend: "mft_usn".to_string(),
                status: format!("skipped ({})", e),
                files: 0,
                dirs: 0,
                bytes: 0,
                elapsed_seconds: 0.0,
                files_per_sec: 0.0,
            },
        }
    };

    BenchmarkReport {
        target: normalized_path,
        elevated,
        rayon: rayon_stats,
        mft: mft_stats,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_summary() -> ScanSummary {
        ScanSummary {
            generated_at: "2026-01-01T00:00:00Z".to_string(),
            data_dir: r"C:\ATLAS\data".to_string(),
            drives_scanned: 2,
            total_files: 125_430,
            total_dirs: 14_210,
            total_size_bytes: 536_870_912_000,
            total_size_gb: 500.0,
            total_capacity_gb: 1000.0,
            total_used_gb: 600.0,
            total_free_gb: 400.0,
            duplicate_groups_count: 18,
            duplicate_redundant_files: 42,
            duplicate_reclaimable_bytes: 4_831_838_208,
            duplicate_reclaimable_gb: 4.5,
            protected_pro_assets_count: 312,
            protected_pro_assets_gb: 28.75,
            recycle_bin_excluded_files: 9,
            inaccessible_folders: 3,
            inaccessible_notice: format_inaccessible_notice(3),
            elapsed_seconds: 6.4,
        }
    }

    #[test]
    fn scan_summary_serializes_to_valid_json_roundtrip() {
        let summary = sample_summary();
        let json_str = summary.to_json_string().expect("serialize summary");
        let parsed: serde_json::Value =
            serde_json::from_str(&json_str).expect("must be valid JSON");
        assert_eq!(parsed["drives_scanned"], 2);
        assert_eq!(parsed["total_files"], 125_430);
        assert_eq!(parsed["duplicate_redundant_files"], 42);
        assert_eq!(parsed["duplicate_reclaimable_gb"], 4.5);
        assert_eq!(parsed["protected_pro_assets_count"], 312);
        assert_eq!(parsed["elapsed_seconds"], 6.4);

        let back: ScanSummary = serde_json::from_str(&json_str).expect("deserialize summary");
        assert_eq!(back, summary);
    }

    #[test]
    fn scan_summary_formats_human_readable_table() {
        let table = sample_summary().format_summary_table();
        assert!(table.contains("ATLAS Storage Scan Summary"));
        assert!(table.contains("Drives Scanned"));
        assert!(table.contains("125430 files"));
        assert!(table.contains("500.000 GB"));
        assert!(table.contains("42 files in 18 groups"));
        assert!(table.contains("4.500 GB"));
        assert!(table.contains("312 files (28.750 GB)"));
        assert!(table.contains("6.4 s"));
    }

    #[test]
    fn hardlinked_files_are_deduplicated_and_not_reported_as_duplicates() {
        let root = std::env::temp_dir().join(format!("atlas_hardlink_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let payload = vec![0xABu8; 4096];
        let orig = root.join("orig.bin");
        let link1 = root.join("link1.bin");
        let link2 = root.join("link2.bin");
        fs::write(&orig, &payload).unwrap();
        fs::hard_link(&orig, &link1).unwrap();
        fs::hard_link(&orig, &link2).unwrap();

        // Hardlinks alone: 0 duplicate groups, 2 hardlinks deduplicated, bytes counted only once
        let (dups, hl_dedup, unique_bytes) = scan_dir_hardlinks_and_duplicates(&root, 1);
        assert!(
            dups.is_empty(),
            "Hardlinked files must NOT be reported as duplicates: {:?}",
            dups
        );
        assert_eq!(hl_dedup, 2);
        assert_eq!(unique_bytes, 4096);

        // Now add an independent copy with identical bytes -> must be reported as 1 duplicate group of 2 files
        let independent_copy = root.join("copy.bin");
        fs::write(&independent_copy, &payload).unwrap();
        let (dups2, hl_dedup2, unique_bytes2) = scan_dir_hardlinks_and_duplicates(&root, 1);
        assert_eq!(dups2.len(), 1);
        assert_eq!(dups2[0].len(), 2);
        assert_eq!(hl_dedup2, 2);
        assert_eq!(unique_bytes2, 8192);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn winsxs_pnpm_style_hardlink_tree_totals_are_deduplicated() {
        let root =
            std::env::temp_dir().join(format!("atlas_winsxs_hl_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = root.join("pnpm-store").join("v3");
        let pkg_a = root.join("app_a").join("node_modules").join("lodash");
        let pkg_b = root.join("app_b").join("node_modules").join("lodash");
        fs::create_dir_all(&store).unwrap();
        fs::create_dir_all(&pkg_a).unwrap();
        fs::create_dir_all(&pkg_b).unwrap();

        let payload = vec![0x5Au8; 8192];
        let canonical = store.join("index.js");
        fs::write(&canonical, &payload).unwrap();
        fs::hard_link(&canonical, pkg_a.join("index.js")).unwrap();
        fs::hard_link(&canonical, pkg_b.join("index.js")).unwrap();

        let (dups, hl_dedup, unique_bytes) = scan_dir_hardlinks_and_duplicates(&root, 1);
        assert!(dups.is_empty());
        assert_eq!(hl_dedup, 2);
        assert_eq!(unique_bytes, 8192);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_and_similar_folders_merkle_detection() {
        let root =
            std::env::temp_dir().join(format!("atlas_merkle_dir_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        let dir_a = root.join("project_a");
        let dir_b = root.join("project_b_exact_copy");
        let dir_c = root.join("project_c_similar");
        let dir_d = root.join("project_d_different");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        fs::create_dir_all(&dir_c).unwrap();
        fs::create_dir_all(&dir_d).unwrap();

        // Exact duplicates: dir_a and dir_b share all 4 files identically
        for i in 0..4 {
            let content = format!("shared-payload-file-{}", i);
            fs::write(dir_a.join(format!("f{}.txt", i)), &content).unwrap();
            fs::write(dir_b.join(format!("f{}.txt", i)), &content).unwrap();
        }

        // Similar folder: dir_c shares 3 of 4 files with dir_a (Jaccard = 3 / 5 = 0.60, or 3 of 4 = 0.75 with 3 files)
        for i in 0..3 {
            let content = format!("shared-payload-file-{}", i);
            fs::write(dir_c.join(format!("f{}.txt", i)), &content).unwrap();
        }
        // dir_c has 3/4 = 0.75 Jaccard overlap with dir_a & dir_b

        // Completely different folder
        fs::write(dir_d.join("unique.txt"), "completely-unrelated").unwrap();

        let report = find_duplicate_and_similar_folders(&root, 0.70, 2);
        assert_eq!(
            report.duplicate_folders.len(),
            1,
            "expected exactly 1 identical duplicate folder group: {:?}",
            report.duplicate_folders
        );
        assert_eq!(report.duplicate_folders[0].folders.len(), 2);
        assert_eq!(report.duplicate_folders[0].file_count, 4);

        assert!(
            !report.similar_folders.is_empty(),
            "expected similar folder pairs >= 70% overlap"
        );
        assert!(report
            .similar_folders
            .iter()
            .any(|p| p.similarity >= 0.70 && p.shared_files == 3));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cloud_placeholder_files_are_never_opened() {
        let root = std::env::temp_dir().join(format!("atlas_cloud_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let placeholder = root.join("onedrive_stub.bin");
        fs::write(&placeholder, b"stub-bytes").unwrap();

        // 1. Assert RECALL_ON_OPEN and RECALL_ON_DATA_ACCESS never invoke the file-open callback
        let mut open_calls = 0usize;
        for flag in [
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_OFFLINE,
        ] {
            let opened = inspect_file_for_scan(&placeholder, flag, |_| {
                open_calls += 1;
                Ok(())
            })
            .unwrap();
            assert!(!opened, "placeholder with flag {:#x} must be skipped", flag);
        }
        assert_eq!(
            open_calls, 0,
            "cloud placeholder files must NEVER be opened"
        );

        // Normal file IS opened
        let opened_normal = inspect_file_for_scan(&placeholder, 0x20, |_| {
            open_calls += 1;
            Ok(())
        })
        .unwrap();
        assert!(opened_normal);
        assert_eq!(open_calls, 1);

        // 2. Real Win32 FILE_ATTRIBUTE_OFFLINE on temp file is skipped by directory scanner
        let wide = to_wide(placeholder.as_os_str());
        let set_ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(
                wide.as_ptr(),
                FILE_ATTRIBUTE_OFFLINE,
            )
        };
        assert_ne!(set_ok, 0, "SetFileAttributesW(OFFLINE) should succeed");

        let normal_file = root.join("local.bin");
        fs::write(&normal_file, vec![1u8; 1024]).unwrap();

        let (_dups, _hl, unique_bytes) = scan_dir_hardlinks_and_duplicates(&root, 1);
        assert_eq!(
            unique_bytes, 1024,
            "offline cloud placeholder must be excluded from scan totals"
        );

        let _ = unsafe {
            windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(wide.as_ptr(), 0x20)
        };
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn inaccessible_folders_notice_is_explicit() {
        assert_eq!(format_inaccessible_notice(0), None);
        assert_eq!(
            format_inaccessible_notice(7),
            Some("7 folders inaccessible (other user profiles)".to_string())
        );
        let table = sample_summary().format_summary_table();
        assert!(table.contains("3 folders inaccessible (other user profiles)"));
    }

    #[test]
    fn benchmark_drive_runs_on_temp_dir_without_requiring_elevation() {
        let root = std::env::temp_dir().join(format!("atlas_bench_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for i in 0..5 {
            fs::write(root.join(format!("file_{}.txt", i)), b"hello").unwrap();
        }

        let report = benchmark_drive(&root.to_string_lossy());
        assert_eq!(report.rayon.status, "ok");
        assert_eq!(report.rayon.files, 5);
        assert!(report.rayon.files_per_sec > 0.0);
        let formatted = report.format_report();
        assert!(formatted.contains("ATLAS Scanner Benchmark"));
        assert!(formatted.contains("[rayon]"));
        assert!(formatted.contains("[mft]"));

        let _ = fs::remove_dir_all(&root);
    }
}

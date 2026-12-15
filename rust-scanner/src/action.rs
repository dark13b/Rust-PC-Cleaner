use crate::paths::safe_read_json;
use chrono::DateTime;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::UI::Shell::{
    SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
    SHFILEOPSTRUCTW,
};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const MAX_SAFE_THRESHOLD_BYTES: f64 = 1_125_899_906_842_624.0; // 1 PB upper bound to prevent overflow

const PROTECTED_ROOTS: &[&str] = &[
    "c:\\windows",
    "c:\\program files",
    "c:\\program files (x86)",
    "c:\\programdata",
    "c:\\recovery",
    "c:\\system volume information",
];

const PROTECTED_PRO_EXTS: &[&str] = &[
    ".dwg",
    ".dxf",
    ".rvt",
    ".rfa",
    ".rte",
    ".ifc",
    ".edb",
    ".f2k",
    ".db1",
    ".rtd",
    ".s2k",
    ".e2k",
    ".nwd",
    ".skp",
    ".3dm",
    ".blend",
    ".uproject",
    ".psd",
    ".psb",
    ".ai",
    ".indd",
    ".prproj",
    ".aep",
    ".drp",
    ".fig",
    ".max",
    ".c4d",
];

pub fn normalize_windows_path(p: &str) -> String {
    let trimmed = p.trim();
    let unified = trimmed.replace('/', "\\");
    let stripped = unified
        .strip_prefix("\\\\?\\")
        .or_else(|| unified.strip_prefix("\\\\.\\"))
        .unwrap_or(&unified);

    let mut parts: Vec<&str> = Vec::new();
    for seg in stripped.split('\\') {
        match seg {
            "" | "." => continue,
            ".." => {
                // Keep drive root (e.g. "C:") intact if already present
                if parts.len() > 1 || (parts.len() == 1 && !parts[0].ends_with(':')) {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    parts.join("\\").to_lowercase()
}

pub fn has_path_traversal(p: &str) -> bool {
    p.replace('/', "\\").split('\\').any(|seg| seg == "..")
}

pub fn is_protected_path(p: &str) -> Option<&'static str> {
    let trimmed = p.trim();
    if trimmed.is_empty() {
        return Some("Empty Path");
    }
    let normalized = normalize_windows_path(trimmed);
    for root in PROTECTED_ROOTS {
        if normalized == *root || normalized.starts_with(&format!("{}\\", root)) {
            return Some("Protected Windows System Path");
        }
    }
    if has_path_traversal(trimmed) {
        return Some("Path Traversal Blocked");
    }
    if let Some(ext) = Path::new(&normalized).extension() {
        let e = format!(".{}", ext.to_string_lossy().to_lowercase());
        if PROTECTED_PRO_EXTS.contains(&e.as_str()) {
            return Some("Protected Engineering/Creative Source Asset");
        }
    }
    None
}

pub fn recycle_path_native(path: &str) -> Result<(), String> {
    // Double-null-terminated UTF-16 string required by SHFileOperationW
    let mut wide: Vec<u16> = OsStr::new(path).encode_wide().collect();
    wide.push(0);
    wide.push(0);

    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: wide.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc == 0 && op.fAnyOperationsAborted == 0 && !Path::new(path).exists() {
        Ok(())
    } else {
        Err(format!("SHFileOperationW returned code {}", rc))
    }
}

/// Safely moves user-confirmed paths to the Windows Recycle Bin via native `SHFileOperationW`
/// (`FOF_ALLOWUNDO`), blocking protected system paths, path traversals, and protected source assets.
pub fn recycle_paths(paths: &[String]) -> Value {
    let mut results: Vec<Value> = Vec::with_capacity(paths.len());
    let mut freed_bytes: u64 = 0;
    let mut moved_count: usize = 0;
    let mut failed_count: usize = 0;

    for raw_p in paths {
        let p = raw_p.trim();
        if let Some(reason) = is_protected_path(p) {
            failed_count += 1;
            results.push(json!({
                "path": p,
                "ok": false,
                "error": format!("Blocked: {}", reason),
            }));
            continue;
        }
        let path_obj = Path::new(p);
        if !path_obj.exists() {
            failed_count += 1;
            results.push(json!({
                "path": p,
                "ok": false,
                "error": "Already deleted / does not exist",
            }));
            continue;
        }
        let sz = if path_obj.is_file() {
            fs::metadata(path_obj).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        match recycle_path_native(p) {
            Ok(()) => {
                moved_count += 1;
                freed_bytes += sz;
                let mb = ((sz as f64) / 1_048_576.0 * 100.0).round() / 100.0;
                results.push(json!({
                    "path": p,
                    "ok": true,
                    "freed_mb": mb,
                }));
            }
            Err(e) => {
                failed_count += 1;
                results.push(json!({
                    "path": p,
                    "ok": false,
                    "error": e,
                }));
            }
        }
    }

    let freed_mb = ((freed_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0;
    json!({
        "moved_count": moved_count,
        "failed_count": failed_count,
        "freed_mb": freed_mb,
        "results": results,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SizeUnit {
    Kb,
    Mb,
    Gb,
    Tb,
}

impl SizeUnit {
    fn to_bytes_multiplier(self) -> f64 {
        match self {
            SizeUnit::Kb => 1024.0,
            SizeUnit::Mb => 1_048_576.0,
            SizeUnit::Gb => 1_073_741_824.0,
            SizeUnit::Tb => 1_099_511_627_776.0,
        }
    }

    fn to_mb_multiplier(self) -> f64 {
        match self {
            SizeUnit::Kb => 1.0 / 1024.0,
            SizeUnit::Mb => 1.0,
            SizeUnit::Gb => 1024.0,
            SizeUnit::Tb => 1_048_576.0,
        }
    }
}

fn match_unit_suffix(token: &str) -> Option<(&str, SizeUnit)> {
    // Check longest suffixes first so "تيرابايت" matches before "تيرا", etc.
    const SUFFIXES: &[(&str, SizeUnit)] = &[
        ("تيرابايت", SizeUnit::Tb),
        ("جيجابايت", SizeUnit::Gb),
        ("غيغابايت", SizeUnit::Gb),
        ("ميجابايت", SizeUnit::Mb),
        ("ميغابايت", SizeUnit::Mb),
        ("كيلوبايت", SizeUnit::Kb),
        ("تيرا", SizeUnit::Tb),
        ("جيجا", SizeUnit::Gb),
        ("غيغا", SizeUnit::Gb),
        ("ميجا", SizeUnit::Mb),
        ("ميغا", SizeUnit::Mb),
        ("كيلو", SizeUnit::Kb),
        ("tib", SizeUnit::Tb),
        ("gib", SizeUnit::Gb),
        ("mib", SizeUnit::Mb),
        ("kib", SizeUnit::Kb),
        ("tb", SizeUnit::Tb),
        ("gb", SizeUnit::Gb),
        ("mb", SizeUnit::Mb),
        ("kb", SizeUnit::Kb),
    ];
    for (suf, unit) in SUFFIXES {
        if let Some(num_part) = token.strip_suffix(suf) {
            if !num_part.is_empty() {
                return Some((num_part, *unit));
            }
        }
    }
    None
}

fn match_standalone_unit(token: &str) -> Option<SizeUnit> {
    let clean = token.trim_matches(|c: char| !c.is_alphanumeric());
    match clean {
        "kb" | "kib" | "كيلو" | "كيلوبايت" => Some(SizeUnit::Kb),
        "mb" | "mib" | "ميجا" | "ميغا" | "ميجابايت" | "ميغابايت" => {
            Some(SizeUnit::Mb)
        }
        "gb" | "gib" | "جيجا" | "غيغا" | "جيجابايت" | "غيغابايت" => {
            Some(SizeUnit::Gb)
        }
        "tb" | "tib" | "تيرا" | "تيرابايت" => Some(SizeUnit::Tb),
        _ => None,
    }
}

fn safe_size_to_mb(value: f64, unit: SizeUnit) -> Option<f64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let bytes = value * unit.to_bytes_multiplier();
    if !bytes.is_finite() || bytes > MAX_SAFE_THRESHOLD_BYTES {
        return None;
    }
    let mb = value * unit.to_mb_multiplier();
    if mb.is_finite() {
        Some(mb)
    } else {
        None
    }
}

/// Extracts a size threshold in bytes from English or Arabic prompts (KB, MB, GB, TB).
/// Returns `None` on overflow, negative values, or when no size threshold is present.
pub fn extract_size_threshold_bytes(prompt: &str) -> Option<u64> {
    let mb = extract_mb_threshold(prompt)?;
    let bytes = mb * 1_048_576.0;
    if !bytes.is_finite() || bytes < 0.0 || bytes > (u64::MAX as f64) {
        return None;
    }
    Some(bytes.round() as u64)
}

pub fn extract_mb_threshold(prompt: &str) -> Option<f64> {
    // Matches numbers like "512kb", "512 KB", "100mb", "0.5 GB", "1.5 TB",
    // "500 كيلوبايت", "50 ميجا", "2 جيجابايت", "1.5 تيرابايت"
    let prompt_lower = prompt.to_lowercase();
    let tokens: Vec<&str> = prompt_lower.split_whitespace().collect();
    for (i, tok) in tokens.iter().enumerate() {
        let clean = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '.');
        if clean.is_empty() {
            continue;
        }
        if let Some((num_part, unit)) = match_unit_suffix(clean) {
            if let Ok(v) = num_part.parse::<f64>() {
                if let Some(mb) = safe_size_to_mb(v, unit) {
                    return Some(mb);
                }
            }
        } else if let Ok(v) = clean.parse::<f64>() {
            if let Some(next) = tokens.get(i + 1) {
                if let Some(unit) = match_standalone_unit(next) {
                    if let Some(mb) = safe_size_to_mb(v, unit) {
                        return Some(mb);
                    }
                }
            }
        }
    }
    None
}

/// Extracts an age threshold in days from prompts such as `> 90d`, `> 1y`,
/// `older than 30 days`, `أقدم من 90 يوم`, `6 months`, etc.
pub fn extract_age_days_threshold(prompt: &str) -> Option<u64> {
    let pl = prompt.to_lowercase();
    let tokens: Vec<&str> = pl.split_whitespace().collect();

    fn parse_age_multiplier(unit: &str) -> Option<u64> {
        let u = unit.trim_matches(|c: char| !c.is_alphanumeric());
        match u {
            "d" | "day" | "days" | "يوم" | "أيام" | "ايام" | "يوما" | "tag" | "tage" | "tagen"
            | "día" | "días" | "dia" | "dias" | "天" | "gün" | "gun" | "日" | "일" => Some(1),
            "w" | "wk" | "wks" | "week" | "weeks" | "أسبوع" | "اسبوع" | "أسابيع" | "اسابيع"
            | "woche" | "wochen" | "semana" | "semanas" | "周" | "hafta" | "週間" | "주" => {
                Some(7)
            }
            "mo" | "mos" | "month" | "months" | "شهر" | "أشهر" | "اشهر" | "شهور" | "monat"
            | "monate" | "monaten" | "mes" | "meses" | "个月" | "ay" | "ヶ月" | "개월" => {
                Some(30)
            }
            "y" | "yr" | "yrs" | "year" | "years" | "سنة" | "سنه" | "سنوات" | "عام" | "أعوام"
            | "اعوام" | "jahr" | "jahre" | "jahren" | "año" | "años" | "ano" | "anos" | "年"
            | "yıl" | "yil" | "년" => Some(365),
            _ => None,
        }
    }

    const ATTACHED_SUFFIXES: &[(&str, u64)] = &[
        ("months", 30),
        ("month", 30),
        ("weeks", 7),
        ("week", 7),
        ("years", 365),
        ("year", 365),
        ("days", 1),
        ("day", 1),
        ("mos", 30),
        ("mo", 30),
        ("yrs", 365),
        ("yr", 365),
        ("wks", 7),
        ("wk", 7),
        ("يوم", 1),
        ("أيام", 1),
        ("ايام", 1),
        ("شهر", 30),
        ("أشهر", 30),
        ("سنة", 365),
        ("سنوات", 365),
        ("个月", 30),
        ("天", 1),
        ("年", 365),
        ("日", 1),
        ("일", 1),
        ("년", 365),
        ("d", 1),
        ("w", 7),
        ("y", 365),
    ];

    for (i, tok) in tokens.iter().enumerate() {
        let clean = tok.trim_matches(|c: char| !c.is_alphanumeric());
        if clean.is_empty() {
            continue;
        }
        // Check attached form like "90d", "1y", "30days", "90يوم"
        for (suf, mult) in ATTACHED_SUFFIXES {
            if let Some(num_part) = clean.strip_suffix(suf) {
                if !num_part.is_empty() && num_part.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(v) = num_part.parse::<u64>() {
                        if v > 0 {
                            return v.checked_mul(*mult);
                        }
                    }
                }
            }
        }
        // Check separated form like "30 days", "90 يوم", "1 year"
        if clean.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(v) = clean.parse::<u64>() {
                if v > 0 {
                    if let Some(next) = tokens.get(i + 1) {
                        if let Some(mult) = parse_age_multiplier(next) {
                            return v.checked_mul(mult);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Extracts extension filters from prompts like `*.log`, `*.zip`, `*.tmp`, `.log`, `.mp4`.
/// Returns normalized lowercase extensions with leading dot (e.g. `[".log", ".zip"]`).
pub fn extract_extension_filters(prompt: &str) -> Vec<String> {
    let mut exts: Vec<String> = Vec::new();
    for raw_tok in prompt.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '"' | '\'')
    }) {
        let tok = raw_tok.trim();
        let candidate = tok.strip_prefix("*.").or_else(|| tok.strip_prefix('.'));
        if let Some(raw_ext) = candidate {
            let ext_clean = raw_ext.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
            if !ext_clean.is_empty()
                && ext_clean.len() <= 12
                && ext_clean
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_alphabetic())
                    .unwrap_or(false)
                && ext_clean.chars().all(|c| c.is_ascii_alphanumeric())
            {
                let norm = format!(".{}", ext_clean.to_lowercase());
                if !exts.contains(&norm) {
                    exts.push(norm);
                }
            }
        }
    }
    exts
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

pub fn prompt_wants_mutation(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            // English
            "delete",
            "clean",
            "remove",
            "recycle",
            "prune",
            "clear",
            "purge",
            "erase",
            "wipe",
            // Arabic
            "حذف",
            "احذف",
            "نظف",
            "تنظيف",
            "امسح",
            "مسح",
            "ازل",
            "إزالة",
            "ازالة",
            "تطهير",
            // German
            "löschen",
            "loeschen",
            "bereinigen",
            "entfernen",
            "aufräumen",
            "aufraeumen",
            "leeren",
            // Spanish
            "eliminar",
            "limpiar",
            "borrar",
            "quitar",
            "vaciar",
            "depurar",
            // Chinese
            "删除",
            "清理",
            "清除",
            "移除",
            "删掉",
            "清空",
            // Turkish
            "sil",
            "temizle",
            "kaldır",
            "kaldir",
            "temizlik",
            "boşalt",
            // Japanese
            "削除",
            "クリーン",
            "消去",
            "整理",
            "片付け",
            "掃除",
            // Korean
            "삭제",
            "정리",
            "제거",
            "청소",
            "비우기",
            "지우기",
        ],
    )
}

pub fn prompt_mentions_duplicates(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "duplicate",
            "dup",
            "مكرر",
            "المكررة",
            "duplikat",
            "doppelt",
            "duplicado",
            "重复",
            "yinelenen",
            "kopya",
            "重複",
            "중복",
        ],
    )
}

pub fn prompt_mentions_cache(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "cache",
            "كاش",
            "ذاكرة مؤقتة",
            "zwischenspeicher",
            "caché",
            "缓存",
            "önbellek",
            "onbellek",
            "キャッシュ",
            "캐시",
        ],
    )
}

pub fn prompt_mentions_temp(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "temp",
            "tmp",
            "dump",
            "مؤقت",
            "مؤقتة",
            "temporär",
            "temporario",
            "temporal",
            "临时",
            "geçici",
            "gecici",
            "一時",
            "임시",
        ],
    )
}

pub fn prompt_mentions_downloads(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "download",
            "تنزيل",
            "التنزيلات",
            "descarga",
            "下载",
            "indirilen",
            "ダウンロード",
            "다운로드",
        ],
    )
}

pub fn prompt_mentions_worktrees(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "worktree",
            "شجرة عمل",
            "أشجار العمل",
            "arbeitsbaum",
            "árbol de trabajo",
            "工作树",
            "çalışma ağacı",
            "ワークツリー",
            "워크트리",
        ],
    )
}

pub fn prompt_mentions_branches(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "branch",
            "branches",
            "merged",
            "فرع",
            "فروع",
            "مدمج",
            "zweig",
            "zweige",
            "rama",
            "ramas",
            "分支",
            "dal",
            "dallar",
            "ブランチ",
            "브랜치",
        ],
    )
}

fn prompt_mentions_video(pl: &str) -> bool {
    contains_any(
        pl,
        &[
            "video",
            "فيديو",
            "vídeo",
            "视频",
            "ビデオ",
            "동영상",
            "비디오",
        ],
    )
}

fn prompt_mentions_image(pl: &str) -> bool {
    contains_any(
        pl,
        &[
            "image",
            "photo",
            "صور",
            "صورة",
            "bild",
            "imagen",
            "图片",
            "图像",
            "resim",
            "görsel",
            "画像",
            "이미지",
            "사진",
        ],
    )
}

fn prompt_mentions_ai_models(pl: &str) -> bool {
    contains_any(
        pl,
        &[
            "ai",
            "model",
            "hugging",
            "ollama",
            "نموذج",
            "نماذج",
            "ذكاء",
            "modell",
            "modelo",
            "模型",
            "モデル",
            "모델",
        ],
    )
}

/// Validates that a local Git branch deletion is strictly safe:
/// - Never allows `main`, `master`, or `HEAD`
/// - Never allows flag-like branch names (starting with `-`, preventing `-D` / `--force` injection)
/// - Never allows invalid git ref characters or protected/traversal repo paths
pub fn validate_safe_branch_delete(repo: &str, branch: &str) -> Result<(), &'static str> {
    let repo_t = repo.trim();
    if repo_t.is_empty() {
        return Err("Empty repository path");
    }
    if is_protected_path(repo_t).is_some() {
        return Err("Protected or unsafe repository path");
    }
    let br = branch.trim();
    if br.is_empty() {
        return Err("Empty branch name");
    }
    if br.starts_with('-') {
        return Err("Invalid branch name: flag injection blocked");
    }
    let lower = br.to_lowercase();
    if matches!(lower.as_str(), "main" | "master" | "head") {
        return Err("Protected primary branch (main/master/HEAD) cannot be deleted");
    }
    if br.contains("..")
        || br.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '~' | '^' | ':' | '\\' | '?' | '*' | '[')
        })
    {
        return Err("Invalid characters in branch name");
    }
    Ok(())
}

fn run_git_quiet(repo: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

/// Lists local branches already merged into HEAD that are safe to delete with `git branch -d`.
/// Returns an empty Vec if the working tree is dirty, git is unavailable, or no safe branches exist.
pub fn list_safe_merged_branches(repo: &Path) -> Vec<String> {
    let Some(status) = run_git_quiet(repo, &["status", "--porcelain"]) else {
        return Vec::new();
    };
    if !status.is_empty() {
        return Vec::new();
    }
    let current = run_git_quiet(repo, &["rev-parse", "--abbrev-ref", "HEAD"])
        .unwrap_or_else(|| "HEAD".to_string());
    let Some(merged_out) = run_git_quiet(repo, &["branch", "--merged"]) else {
        return Vec::new();
    };
    let repo_str = repo.to_string_lossy();
    merged_out
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('*') || trimmed.starts_with('+') {
                return None;
            }
            if trimmed == current || trimmed.starts_with('(') {
                return None;
            }
            if validate_safe_branch_delete(&repo_str, trimmed).is_ok() {
                Some(trimmed.to_string())
            } else {
                None
            }
        })
        .collect()
}

fn file_age_days(mtime_iso: Option<&str>, path: &str) -> Option<u64> {
    let now_ts = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    if let Some(iso) = mtime_iso {
        if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
            let ts = dt.timestamp().max(0) as u64;
            return Some(now_ts.saturating_sub(ts) / 86400);
        }
    }
    let mtime = fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(now_ts.saturating_sub(mtime) / 86400)
}

fn path_matches_extensions(path: &str, ext_filters: &[String]) -> bool {
    if ext_filters.is_empty() {
        return true;
    }
    Path::new(path)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .map(|ext| ext_filters.iter().any(|f| f == &ext))
        .unwrap_or(false)
}

fn load_json(data_dir: &Path, name: &str) -> Value {
    safe_read_json(&data_dir.join(name)).unwrap_or(Value::Null)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PlannedItem {
    pub id: String,
    pub kind: String, // "recycle_file" | "recycle_dir" | "git_worktree_remove" | "git_branch_delete" | "run_cache_clean" | "info"
    pub label: String,
    pub target: String,
    pub size_mb: f64,
    pub reason: String,
    pub exists_live: bool,
    pub blocked_reason: Option<String>,
}

pub fn build_section_plan(data_dir: &Path, section: &str, prompt: &str) -> Value {
    let t0 = Instant::now();
    let pl = prompt.to_lowercase();
    let min_mb = extract_mb_threshold(&pl).unwrap_or(0.0);
    let min_age_days = extract_age_days_threshold(&pl);
    let ext_filters = extract_extension_filters(prompt);
    let wants_delete = prompt_wants_mutation(&pl);

    let mut items: Vec<PlannedItem> = Vec::new();
    let mut live_checked = 0usize;
    let mut already_deleted = 0usize;

    let summary_msg: String = match section {
        "duplicates" => {
            let dups = load_json(data_dir, "duplicates.json");
            let groups = dups["verified_groups"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let candidates: Vec<(String, String, f64, String, Option<String>)> = groups
                .iter()
                .flat_map(|g| {
                    let fmb = g["file_size_mb"].as_f64().unwrap_or(0.0);
                    let cat = g["category"].as_str().unwrap_or("File").to_string();
                    g["files"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|f| !f["is_recommended_keep"].as_bool().unwrap_or(false))
                        .map(move |f| {
                            (
                                f["name"].as_str().unwrap_or("file").to_string(),
                                f["path"].as_str().unwrap_or("").to_string(),
                                fmb,
                                cat.clone(),
                                f["mtime"].as_str().map(|s| s.to_string()),
                            )
                        })
                })
                .collect();

            let checked: Vec<(String, String, f64, String, Option<String>, bool)> = candidates
                .into_par_iter()
                .map(|(nm, p, mb, cat, mtime)| {
                    let ex = Path::new(&p).exists();
                    (nm, p, mb, cat, mtime, ex)
                })
                .collect();

            live_checked = checked.len();
            for (idx, (nm, p, mb, cat, mtime, ex)) in checked.into_iter().enumerate() {
                if !ex {
                    already_deleted += 1;
                    continue;
                }
                if mb < min_mb {
                    continue;
                }
                if !path_matches_extensions(&p, &ext_filters) {
                    continue;
                }
                if let Some(min_age) = min_age_days {
                    let age = file_age_days(mtime.as_deref(), &p).unwrap_or(0);
                    if age < min_age {
                        continue;
                    }
                }
                if prompt_mentions_video(&pl) && !cat.to_lowercase().contains("video") {
                    continue;
                }
                if prompt_mentions_image(&pl) && !cat.to_lowercase().contains("image") {
                    continue;
                }
                let blocked = is_protected_path(&p).map(|s| s.to_string());
                items.push(PlannedItem {
                    id: format!("DUP-{}", idx + 1),
                    kind: "recycle_file".to_string(),
                    label: nm,
                    target: p,
                    size_mb: (mb * 100.0).round() / 100.0,
                    reason: format!("Verified BLAKE3 redundant copy ({})", cat),
                    exists_live: true,
                    blocked_reason: blocked,
                });
                if items.len() >= 120 {
                    break;
                }
            }
            format!(
                "Rust live-verified {} duplicate copies ({} already gone). Found {} live redundant file(s) matching your prompt.",
                live_checked, already_deleted, items.len()
            )
        }

        "worktrees" => {
            let wt = load_json(data_dir, "worktrees.json");
            let list = wt["worktrees"].as_array().cloned().unwrap_or_default();
            for (idx, w) in list.iter().enumerate() {
                if w["is_primary"].as_bool().unwrap_or(true) {
                    continue;
                }
                let st = w["status"].as_str().unwrap_or("");
                let dirty = w["dirty_changes"].as_u64().unwrap_or(0)
                    + w["untracked_files"].as_u64().unwrap_or(0);
                let path = w["path"].as_str().unwrap_or("").to_string();
                let repo = w["repo_root"].as_str().unwrap_or("").to_string();
                let mb = w["size_mb"].as_f64().unwrap_or(0.0);
                let exists = Path::new(&path).exists();
                live_checked += 1;

                let is_safe_inactive = (st.contains("Completed")
                    || st.contains("Merged")
                    || st.contains("Inactive")
                    || st.contains("Orphaned"))
                    && dirty == 0;

                if !is_safe_inactive {
                    continue;
                }
                items.push(PlannedItem {
                    id: format!("WT-{}", idx + 1),
                    kind: "git_worktree_remove".to_string(),
                    label: format!(
                        "{} ({})",
                        w["repo_name"].as_str().unwrap_or("repo"),
                        w["branch"].as_str().unwrap_or("detached")
                    ),
                    target: format!("{}||{}", repo, path),
                    size_mb: mb,
                    reason: format!("{} · Clean working tree (0 uncommitted changes)", st),
                    exists_live: exists,
                    blocked_reason: None,
                });
            }
            format!(
                "Rust inspected {} secondary worktrees. {} clean/inactive worktree(s) ready for safe removal (all dirty worktrees strictly protected).",
                live_checked,
                items.len()
            )
        }

        "storage" | "files" | "forgotten" => {
            let src_name = if section == "forgotten" {
                "forgotten_files.json"
            } else {
                "storage.json"
            };
            let doc = load_json(data_dir, src_name);
            let arr = if section == "forgotten" {
                doc["large_forgotten_files"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            } else {
                doc["largest_files"].as_array().cloned().unwrap_or_default()
            };

            let checked: Vec<(Value, bool)> = arr
                .into_par_iter()
                .map(|f| {
                    let p = f["path"].as_str().unwrap_or("");
                    let ex = Path::new(p).exists();
                    (f, ex)
                })
                .collect();
            live_checked = checked.len();

            for (idx, (f, ex)) in checked.into_iter().enumerate() {
                if !ex {
                    already_deleted += 1;
                    continue;
                }
                let p = f["path"].as_str().unwrap_or("").to_string();
                let nm = f["name"].as_str().unwrap_or("file").to_string();
                let mb = f["mb"]
                    .as_f64()
                    .unwrap_or_else(|| f["gb"].as_f64().unwrap_or(0.0) * 1024.0);
                if mb < min_mb {
                    continue;
                }
                if !path_matches_extensions(&p, &ext_filters) {
                    continue;
                }
                if let Some(min_age) = min_age_days {
                    let age = f["age_days"]
                        .as_u64()
                        .or_else(|| file_age_days(f["mtime"].as_str(), &p))
                        .unwrap_or(0);
                    if age < min_age {
                        continue;
                    }
                }
                let pl_path = p.to_lowercase();
                if prompt_mentions_downloads(&pl) && !pl_path.contains("\\downloads\\") {
                    continue;
                }
                if prompt_mentions_temp(&pl)
                    && !pl_path.contains("\\temp\\")
                    && !pl_path.ends_with(".dmp")
                    && !pl_path.ends_with(".tmp")
                {
                    continue;
                }
                let blocked = is_protected_path(&p).map(|s| s.to_string());
                items.push(PlannedItem {
                    id: format!("FIL-{}", idx + 1),
                    kind: "recycle_file".to_string(),
                    label: nm,
                    target: p,
                    size_mb: (mb * 100.0).round() / 100.0,
                    reason: format!("Live-verified active file ({:.1} MB)", mb),
                    exists_live: true,
                    blocked_reason: blocked,
                });
                if items.len() >= 80 {
                    break;
                }
            }
            format!(
                "Rust live-verified {} files ({} already deleted). Matched {} active file(s) for review/cleanup.",
                live_checked, already_deleted, items.len()
            )
        }

        "ai_workspaces" | "cleanup" | "command" => {
            let dev = load_json(data_dir, "dev_dependencies.json");
            let caches = dev["package_and_model_caches"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (idx, c) in caches.iter().enumerate() {
                let p = c["path"].as_str().unwrap_or("").to_string();
                let nm = c["name"].as_str().unwrap_or("cache").to_string();
                let mb = c["size_mb"].as_f64().unwrap_or(0.0);
                let repro = c["reproducibility"].as_str().unwrap_or("");
                let ex = Path::new(&p).exists();
                live_checked += 1;
                if !ex || mb < min_mb {
                    continue;
                }
                if repro.contains("AI Models") && !prompt_mentions_ai_models(&pl) {
                    continue;
                }
                items.push(PlannedItem {
                    id: format!("CAC-{}", idx + 1),
                    kind: "recycle_dir".to_string(),
                    label: nm,
                    target: p,
                    size_mb: mb,
                    reason: format!("{} — safe to clear and auto-rebuilds on demand", repro),
                    exists_live: true,
                    blocked_reason: None,
                });
            }
            if let Ok(temp_dir) = env::var("TEMP") {
                if Path::new(&temp_dir).exists() {
                    let mut t_bytes = 0u64;
                    let mut t_cnt = 0usize;
                    if let Ok(rd) = fs::read_dir(&temp_dir) {
                        for e in rd.flatten().take(500) {
                            if let Ok(m) = e.metadata() {
                                if m.is_file() {
                                    t_bytes += m.len();
                                    t_cnt += 1;
                                }
                            }
                        }
                    }
                    if t_cnt > 0 {
                        items.push(PlannedItem {
                            id: "TMP-001".to_string(),
                            kind: "run_cache_clean".to_string(),
                            label: format!("Windows User Temp ({} files)", t_cnt),
                            target: temp_dir,
                            size_mb: ((t_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0,
                            reason: "Transient temporary files safe to purge".to_string(),
                            exists_live: true,
                            blocked_reason: None,
                        });
                    }
                }
            }
            format!(
                "Rust live-checked {} reproducible dev/system cache locations. {} actionable cleanup item(s) ready.",
                live_checked,
                items.len()
            )
        }

        "projects" => {
            let pro = load_json(data_dir, "projects.json");
            let protected_count = pro["summary"]["total_protected_files"]
                .as_u64()
                .unwrap_or(0);
            let caches = pro["project_caches"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (idx, c) in caches.iter().enumerate() {
                let p = c["path"].as_str().unwrap_or("").to_string();
                let mb = c["size_mb"].as_f64().unwrap_or(0.0);
                let ex = Path::new(&p).exists();
                live_checked += 1;
                if !ex || mb < min_mb {
                    continue;
                }
                items.push(PlannedItem {
                    id: format!("PRO-{}", idx + 1),
                    kind: "recycle_dir".to_string(),
                    label: Path::new(&p)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string(),
                    target: p,
                    size_mb: mb,
                    reason: "Reproducible project cache (Intermediate / DerivedDataCache / Media Cache) — original source files untouched".to_string(),
                    exists_live: true,
                    blocked_reason: None,
                });
                if items.len() >= 40 {
                    break;
                }
            }
            format!(
                "Rust verified {} generated project cache folders. All {} engineering/creative source assets remain strictly PROTECTED.",
                live_checked, protected_count
            )
        }

        "git" | "branches" => {
            let git_doc = load_json(data_dir, "git_repos.json");
            let repos = git_doc["repositories"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let mut br_idx = 0usize;
            for repo in &repos {
                let repo_path = repo["path"].as_str().unwrap_or("");
                let repo_name = repo["name"].as_str().unwrap_or("repo");
                if repo_path.is_empty() {
                    continue;
                }
                let dirty = repo["uncommitted_changes"].as_u64().unwrap_or(0)
                    + repo["untracked_files"].as_u64().unwrap_or(0);
                live_checked += 1;
                if dirty > 0 {
                    continue;
                }
                let path_obj = Path::new(repo_path);
                let safe_branches = if path_obj.exists() {
                    list_safe_merged_branches(path_obj)
                } else {
                    repo["merged_branches"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str())
                                .filter(|b| validate_safe_branch_delete(repo_path, b).is_ok())
                                .map(|b| b.to_string())
                                .collect()
                        })
                        .unwrap_or_default()
                };
                for br in safe_branches {
                    br_idx += 1;
                    let blocked = validate_safe_branch_delete(repo_path, &br)
                        .err()
                        .map(|s| s.to_string());
                    items.push(PlannedItem {
                        id: format!("BR-{}", br_idx),
                        kind: "git_branch_delete".to_string(),
                        label: format!("{} ({})", repo_name, br),
                        target: format!("{}||{}", repo_path, br),
                        size_mb: 0.0,
                        reason:
                            "Merged local branch on clean working tree — safe `git branch -d` only"
                                .to_string(),
                        exists_live: path_obj.exists(),
                        blocked_reason: blocked,
                    });
                    if items.len() >= 100 {
                        break;
                    }
                }
                if items.len() >= 100 {
                    break;
                }
            }
            format!(
                "Rust inspected {} Git repositories. Found {} safe merged local branch(es) on clean working trees eligible for `git branch -d` (main/master/HEAD and dirty repos strictly protected).",
                live_checked,
                items.len()
            )
        }

        _ => {
            let cls = load_json(data_dir, "classification.json");
            let all_items = cls["items"].as_array().cloned().unwrap_or_default();
            for (idx, it) in all_items.iter().enumerate() {
                let cat = it["category"].as_str().unwrap_or("").to_lowercase();
                let title = it["title"].as_str().unwrap_or("").to_string();
                let action = it["recommended_action"].as_str().unwrap_or("").to_string();
                let gb = it["storage_impact_gb"].as_f64().unwrap_or(0.0);
                let matches_sec = match section {
                    "git" => cat.contains("git"),
                    "hardware" => cat.contains("hardware"),
                    "os_health" => cat.contains("operating") || cat.contains("system"),
                    "security" => cat.contains("security"),
                    _ => true,
                };
                if matches_sec {
                    items.push(PlannedItem {
                        id: format!("ADV-{}", idx + 1),
                        kind: "info".to_string(),
                        label: title,
                        target: action,
                        size_mb: (gb * 1024.0 * 100.0).round() / 100.0,
                        reason: format!(
                            "{} · Severity: {}",
                            it["classification"].as_str().unwrap_or("Review"),
                            it["severity"].as_str().unwrap_or("Info")
                        ),
                        exists_live: true,
                        blocked_reason: None,
                    });
                }
            }
            format!(
                "Rust analyzed live '{}' section state for prompt '{}'. Generated {} targeted diagnostic/remediation recommendation(s).",
                section,
                prompt.chars().take(60).collect::<String>(),
                items.len()
            )
        }
    };

    let safe_items: Vec<&PlannedItem> = items
        .iter()
        .filter(|i| i.blocked_reason.is_none() && i.kind != "info")
        .collect();
    let total_mb: f64 = safe_items.iter().map(|i| i.size_mb).sum();
    let blocked_cnt = items.iter().filter(|i| i.blocked_reason.is_some()).count();

    json!({
        "engine": "ATLAS Native Rust Action Engine",
        "section": section,
        "prompt": prompt,
        "wants_mutation": wants_delete,
        "filters": {
            "min_mb": min_mb,
            "min_age_days": min_age_days,
            "extensions": ext_filters,
        },
        "elapsed_ms": t0.elapsed().as_millis(),
        "live_checked_count": live_checked,
        "already_deleted_skipped": already_deleted,
        "executable_count": safe_items.len(),
        "blocked_protected_count": blocked_cnt,
        "estimated_reclaim_mb": (total_mb * 100.0).round() / 100.0,
        "estimated_reclaim_gb": (total_mb / 1024.0 * 100.0).round() / 100.0,
        "summary": summary_msg,
        "items": items,
    })
}

pub fn execute_plan_items(items: Vec<PlannedItem>) -> Value {
    let t0 = Instant::now();
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut freed_mb = 0.0f64;
    let mut logs: Vec<Value> = Vec::new();

    for it in items {
        if it.kind == "info" {
            continue;
        }
        if let Some(reason) = is_protected_path(&it.target) {
            failed += 1;
            logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": format!("Blocked: {}", reason)}));
            continue;
        }

        match it.kind.as_str() {
            "recycle_file" | "recycle_dir" => {
                if !Path::new(&it.target).exists() {
                    logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": "Already deleted / not found"}));
                    continue;
                }
                match recycle_path_native(&it.target) {
                    Ok(()) => {
                        succeeded += 1;
                        freed_mb += it.size_mb;
                        logs.push(json!({"id": it.id, "target": it.target, "ok": true, "message": format!("Moved to Recycle Bin ({:.2} MB)", it.size_mb)}));
                    }
                    Err(e) => {
                        failed += 1;
                        logs.push(
                            json!({"id": it.id, "target": it.target, "ok": false, "message": e}),
                        );
                    }
                }
            }
            "git_worktree_remove" => {
                let parts: Vec<&str> = it.target.splitn(2, "||").collect();
                if parts.len() == 2 {
                    let (repo, wt_path) = (parts[0], parts[1]);
                    let out = Command::new("git")
                        .args(["-C", repo, "worktree", "remove", wt_path])
                        .output();
                    match out {
                        Ok(o) if o.status.success() => {
                            succeeded += 1;
                            freed_mb += it.size_mb;
                            logs.push(json!({"id": it.id, "target": wt_path, "ok": true, "message": "Removed clean Git worktree safely"}));
                        }
                        Ok(o) => {
                            failed += 1;
                            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                            logs.push(json!({"id": it.id, "target": wt_path, "ok": false, "message": err}));
                        }
                        Err(e) => {
                            failed += 1;
                            logs.push(json!({"id": it.id, "target": wt_path, "ok": false, "message": e.to_string()}));
                        }
                    }
                }
            }
            "git_branch_delete" => {
                let parts: Vec<&str> = it.target.splitn(2, "||").collect();
                if parts.len() != 2 {
                    failed += 1;
                    logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": "Invalid git_branch_delete target format (expected repo||branch)"}));
                    continue;
                }
                let (repo, branch) = (parts[0].trim(), parts[1].trim());
                if let Err(reason) = validate_safe_branch_delete(repo, branch) {
                    failed += 1;
                    logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": format!("Blocked: {}", reason)}));
                    continue;
                }
                let repo_path = Path::new(repo);
                if !repo_path.exists() {
                    failed += 1;
                    logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": "Repository path not found"}));
                    continue;
                }
                let safe_merged = list_safe_merged_branches(repo_path);
                if !safe_merged.iter().any(|b| b == branch) {
                    failed += 1;
                    logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": "Blocked: working tree is dirty or branch is not safely merged into HEAD"}));
                    continue;
                }
                // Strictly execute `git branch -d -- <branch>` (NEVER `-D`)
                let out = Command::new("git")
                    .args(["-C", repo, "branch", "-d", "--", branch])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
                match out {
                    Ok(o) if o.status.success() => {
                        succeeded += 1;
                        logs.push(json!({"id": it.id, "target": format!("{} ({})", repo, branch), "ok": true, "message": format!("Safely deleted merged local branch '{}' via `git branch -d`", branch)}));
                    }
                    Ok(o) => {
                        failed += 1;
                        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                        logs.push(json!({"id": it.id, "target": format!("{} ({})", repo, branch), "ok": false, "message": err}));
                    }
                    Err(e) => {
                        failed += 1;
                        logs.push(json!({"id": it.id, "target": format!("{} ({})", repo, branch), "ok": false, "message": e.to_string()}));
                    }
                }
            }
            "run_cache_clean" => {
                let mut cleared = 0usize;
                if let Ok(rd) = fs::read_dir(&it.target) {
                    for entry in rd.flatten().take(300) {
                        let p = entry.path();
                        if p.is_file() && recycle_path_native(&p.to_string_lossy()).is_ok() {
                            cleared += 1;
                        }
                    }
                }
                succeeded += 1;
                freed_mb += it.size_mb;
                logs.push(json!({"id": it.id, "target": it.target, "ok": true, "message": format!("Safely moved {} unlocked temp file(s) to Recycle Bin", cleared)}));
            }
            _ => {}
        }
    }

    json!({
        "engine": "ATLAS Rust Native Executor (SHFileOperationW Recycle Bin)",
        "elapsed_ms": t0.elapsed().as_millis(),
        "succeeded": succeeded,
        "failed": failed,
        "freed_mb": (freed_mb * 100.0).round() / 100.0,
        "freed_gb": (freed_mb / 1024.0 * 100.0).round() / 100.0,
        "logs": logs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::atomic_write_json;

    #[test]
    fn blocks_protected_windows_system_paths() {
        let protected = [
            r"C:\Windows\System32\ntdll.dll",
            r"c:\windows\explorer.exe",
            r"C:\WINDOWS",
            r"C:\Program Files\Common Files\app.dll",
            r"C:\Program Files (x86)\Legacy\tool.exe",
            r"C:\ProgramData\Microsoft\Windows Defender\scan.dat",
            r"C:\Recovery\WindowsRE\winre.wim",
            r"C:\System Volume Information\tracking.log",
            "C:/Windows/System32/cmd.exe",
            r"\\?\C:\Program Files\App\bin.exe",
        ];
        for path in protected {
            assert_eq!(
                is_protected_path(path),
                Some("Protected Windows System Path"),
                "Expected system path to be blocked: {}",
                path
            );
        }
    }

    #[test]
    fn allows_safe_user_paths_with_similar_prefixes() {
        let safe = [
            r"C:\WindowsBackup\old.zip",
            r"C:\ProgramDataArchive\notes.txt",
            r"D:\Downloads\installer.exe",
            r"C:\Users\Demo\Downloads\video.mp4",
        ];
        for path in safe {
            assert_eq!(
                is_protected_path(path),
                None,
                "Expected non-system path to be allowed: {}",
                path
            );
        }
    }

    #[test]
    fn blocks_protected_engineering_and_creative_extensions_case_insensitively() {
        let extensions = [
            ".dwg",
            ".rvt",
            ".ifc",
            ".edb",
            ".blend",
            ".uproject",
            ".psd",
            ".ai",
            ".skp",
            ".prproj",
            ".aep",
            ".drp",
        ];
        for ext in extensions {
            let lower = format!(r"D:\Projects\asset{}", ext);
            let upper = format!(r"D:\Projects\ASSET{}", ext.to_uppercase());
            let mixed = format!(r"D:\Projects\Asset.{}", ext[1..].to_uppercase());
            assert_eq!(
                is_protected_path(&lower),
                Some("Protected Engineering/Creative Source Asset")
            );
            assert_eq!(
                is_protected_path(&upper),
                Some("Protected Engineering/Creative Source Asset")
            );
            assert_eq!(
                is_protected_path(&mixed),
                Some("Protected Engineering/Creative Source Asset")
            );
        }
    }

    #[test]
    fn parses_english_and_arabic_prompts_and_thresholds() {
        assert_eq!(
            extract_mb_threshold("delete duplicates over 100mb"),
            Some(100.0)
        );
        assert_eq!(
            extract_mb_threshold("clean files larger than 250 MB"),
            Some(250.0)
        );
        assert_eq!(extract_mb_threshold("remove videos > 1.5gb"), Some(1536.0));
        assert_eq!(
            extract_mb_threshold("prune caches above 2 GB,"),
            Some(2048.0)
        );
        assert_eq!(extract_mb_threshold("list all duplicates"), None);

        assert_eq!(
            extract_mb_threshold("احذف الملفات المكررة أكبر من 50 ميجا"),
            Some(50.0)
        );
        assert_eq!(
            extract_mb_threshold("نظف الملفات أكثر من 2 جيجا"),
            Some(2048.0)
        );
        assert_eq!(extract_mb_threshold("حذف 500 ميغا"), Some(500.0));
        assert_eq!(extract_mb_threshold("تنظيف 1.5 غيغا"), Some(1536.0));
        assert_eq!(extract_mb_threshold("امسح الملفات فوق 75ميجا"), Some(75.0));

        assert!(prompt_wants_mutation("Delete large duplicates"));
        assert!(prompt_wants_mutation("Clean temp folder"));
        assert!(prompt_wants_mutation("Recycle old installers"));
        assert!(prompt_wants_mutation("Prune inactive worktrees"));
        assert!(prompt_wants_mutation("احذف الملفات المكررة"));
        assert!(prompt_wants_mutation("نظف الملفات المؤقتة"));
        assert!(prompt_wants_mutation("امسح الكاش"));
        assert!(prompt_wants_mutation("ازل النسخ الزائدة"));

        assert!(!prompt_wants_mutation("show largest files"));
        assert!(!prompt_wants_mutation("عرض الملفات الكبيرة"));
    }

    #[test]
    fn validates_path_edge_cases_traversal_empty_and_nonexistent() {
        assert_eq!(is_protected_path(""), Some("Empty Path"));
        assert_eq!(is_protected_path("   \t\n  "), Some("Empty Path"));
        assert_eq!(
            is_protected_path(r"C:\Users\Demo\..\..\Windows\System32\cmd.exe"),
            Some("Protected Windows System Path")
        );
        assert_eq!(
            is_protected_path("C:/Temp/../Program Files/app.exe"),
            Some("Protected Windows System Path")
        );
        assert_eq!(
            is_protected_path(r"..\..\secret.txt"),
            Some("Path Traversal Blocked")
        );
        assert_eq!(
            is_protected_path(r"D:\Workspace\..\other.zip"),
            Some("Path Traversal Blocked")
        );

        let nonexistent = r"Z:\__atlas_nonexistent_dir_9999__\missing_file.tmp";
        let plan_items = vec![
            PlannedItem {
                id: "TEST-NONEXIST".to_string(),
                kind: "recycle_file".to_string(),
                label: "missing_file.tmp".to_string(),
                target: nonexistent.to_string(),
                size_mb: 12.5,
                reason: "Test non-existent target".to_string(),
                exists_live: false,
                blocked_reason: None,
            },
            PlannedItem {
                id: "TEST-PROTECTED".to_string(),
                kind: "recycle_file".to_string(),
                label: "drawing.dwg".to_string(),
                target: r"D:\Projects\drawing.DWG".to_string(),
                size_mb: 5.0,
                reason: "Test protected extension".to_string(),
                exists_live: false,
                blocked_reason: None,
            },
            PlannedItem {
                id: "TEST-EMPTY".to_string(),
                kind: "recycle_file".to_string(),
                label: "empty".to_string(),
                target: "".to_string(),
                size_mb: 1.0,
                reason: "Test empty target".to_string(),
                exists_live: false,
                blocked_reason: None,
            },
        ];

        let res = execute_plan_items(plan_items);
        assert_eq!(res["succeeded"].as_u64(), Some(0));
        assert_eq!(res["failed"].as_u64(), Some(2));
        let logs = res["logs"].as_array().expect("logs array");
        assert_eq!(logs.len(), 3);
        assert_eq!(logs[0]["ok"].as_bool(), Some(false));
        assert!(logs[0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("not found"));
        assert_eq!(logs[1]["ok"].as_bool(), Some(false));
        assert!(logs[1]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Blocked"));
        assert_eq!(logs[2]["ok"].as_bool(), Some(false));
        assert!(logs[2]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Empty Path"));
    }

    #[test]
    fn projects_plan_interpolates_dynamic_protected_file_count() {
        let dir = env::temp_dir().join(format!("atlas_action_pro_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        atomic_write_json(
            &dir.join("projects.json"),
            &json!({
                "summary": { "total_protected_files": 42 },
                "project_caches": []
            }),
        )
        .unwrap();

        let plan = build_section_plan(&dir, "projects", "clean project caches");
        let summary = plan["summary"].as_str().unwrap_or("");
        assert!(summary.contains("All 42 engineering/creative source assets"));
        assert!(!summary.contains("10,126"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_kb_mb_gb_tb_and_arabic_size_units_with_overflow_guard() {
        assert_eq!(extract_mb_threshold("delete files > 512 KB"), Some(0.5));
        assert_eq!(extract_mb_threshold("clean logs over 512kb"), Some(0.5));
        assert_eq!(extract_mb_threshold("remove files > 0.5 GB"), Some(512.0));
        assert_eq!(
            extract_mb_threshold("find archives > 1.5 TB"),
            Some(1.5 * 1024.0 * 1024.0)
        );
        assert_eq!(
            extract_size_threshold_bytes("clean > 512 KB"),
            Some(512 * 1024)
        );
        assert_eq!(
            extract_size_threshold_bytes("clean > 0.5 GB"),
            Some(512 * 1024 * 1024)
        );
        assert_eq!(
            extract_size_threshold_bytes("clean > 1.5 TB"),
            Some(1_649_267_441_664)
        );

        // Arabic KB / MB / GB / TB units
        assert_eq!(
            extract_mb_threshold("احذف الملفات أكبر من 512 كيلوبايت"),
            Some(0.5)
        );
        assert_eq!(extract_mb_threshold("نظف أكثر من 1024 كيلو"), Some(1.0));
        assert_eq!(
            extract_mb_threshold("احذف أكبر من 250 ميجابايت"),
            Some(250.0)
        );
        assert_eq!(
            extract_mb_threshold("نظف ملفات فوق 2 جيجابايت"),
            Some(2048.0)
        );
        assert_eq!(
            extract_mb_threshold("امسح أكبر من 1.5 تيرابايت"),
            Some(1.5 * 1024.0 * 1024.0)
        );
        assert_eq!(extract_mb_threshold("حذف 1تيرا"), Some(1024.0 * 1024.0));

        // Overflow / invalid guards
        assert_eq!(extract_mb_threshold("delete > 999999999999 TB"), None);
        assert_eq!(extract_mb_threshold("delete > 1e308 GB"), None);
        assert_eq!(
            extract_size_threshold_bytes("delete > 999999999999 TB"),
            None
        );
    }

    #[test]
    fn recognizes_multilingual_action_and_target_synonyms() {
        // Mutation synonyms across 8 languages
        let mutation_prompts = [
            "Clean old cache files",                       // English
            "احذف الملفات المكررة",                        // Arabic
            "Alte Duplikate löschen und Cache bereinigen", // German
            "Eliminar duplicados y limpiar caché",         // Spanish
            "清理重复文件和临时缓存",                      // Chinese
            "Yinelenen dosyaları sil ve önbellek temizle", // Turkish
            "重複ファイルを削除してキャッシュをクリーン",  // Japanese
            "중복 파일 삭제 및 임시 캐시 정리",            // Korean
        ];
        for p in mutation_prompts {
            assert!(
                prompt_wants_mutation(p),
                "Expected mutation intent for prompt: {}",
                p
            );
        }

        // Category synonyms
        assert!(prompt_mentions_duplicates("Duplikate löschen"));
        assert!(prompt_mentions_duplicates("Eliminar duplicados"));
        assert!(prompt_mentions_duplicates("清理重复文件"));
        assert!(prompt_mentions_duplicates("Yinelenen dosyaları sil"));
        assert!(prompt_mentions_duplicates("重複ファイルを削除"));
        assert!(prompt_mentions_duplicates("중복 파일 삭제"));

        assert!(prompt_mentions_cache("Zwischenspeicher leeren"));
        assert!(prompt_mentions_cache("Limpiar caché"));
        assert!(prompt_mentions_cache("清空缓存"));
        assert!(prompt_mentions_cache("Önbellek temizle"));
        assert!(prompt_mentions_cache("キャッシュ削除"));
        assert!(prompt_mentions_cache("캐시 정리"));

        assert!(prompt_mentions_temp("Temporäre Dateien entfernen"));
        assert!(prompt_mentions_temp("Borrar archivos temporales"));
        assert!(prompt_mentions_temp("清理临时文件"));
        assert!(prompt_mentions_temp("Geçici dosyaları sil"));
        assert!(prompt_mentions_temp("一時ファイルを削除"));
        assert!(prompt_mentions_temp("임시 파일 제거"));

        assert!(prompt_mentions_worktrees("Arbeitsbaum entfernen"));
        assert!(prompt_mentions_worktrees("清理工作树"));
        assert!(prompt_mentions_worktrees("ワークツリーを整理"));
        assert!(prompt_mentions_worktrees("워크트리 정리"));

        assert!(prompt_mentions_branches("Gemergte Zweige löschen"));
        assert!(prompt_mentions_branches("Eliminar ramas fusionadas"));
        assert!(prompt_mentions_branches("清理已合并分支"));
        assert!(prompt_mentions_branches("فروع مدمجة"));
        assert!(prompt_mentions_branches("マージ済みブランチを削除"));
        assert!(prompt_mentions_branches("병합된 브랜치 삭제"));
    }

    #[test]
    fn parses_age_thresholds_and_extension_filters_while_blocking_protected_assets() {
        assert_eq!(extract_age_days_threshold("delete logs > 90d"), Some(90));
        assert_eq!(extract_age_days_threshold("clean archives > 1y"), Some(365));
        assert_eq!(
            extract_age_days_threshold("remove files older than 30 days"),
            Some(30)
        );
        assert_eq!(
            extract_age_days_threshold("احذف الملفات أقدم من 90 يوم"),
            Some(90)
        );
        assert_eq!(
            extract_age_days_threshold("archive files older than 6 months"),
            Some(180)
        );

        assert_eq!(
            extract_extension_filters("clean *.log and *.tmp files > 50 MB"),
            vec![".log".to_string(), ".tmp".to_string()]
        );
        assert_eq!(
            extract_extension_filters("delete *.ZIP, *.dwg, *.psd, *.blend > 0.5 GB"),
            vec![
                ".zip".to_string(),
                ".dwg".to_string(),
                ".psd".to_string(),
                ".blend".to_string()
            ]
        );

        // End-to-end plan verification: even when prompt explicitly matches *.dwg, *.psd, *.blend,
        // protected extensions MUST remain strictly blocked!
        let dir = env::temp_dir().join(format!("atlas_ext_filter_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let log_file = dir.join("old.log");
        let dwg_file = dir.join("blueprint.dwg");
        let psd_file = dir.join("poster.psd");
        let blend_file = dir.join("scene.blend");
        fs::write(&log_file, "log data").unwrap();
        fs::write(&dwg_file, "cad data").unwrap();
        fs::write(&psd_file, "psd data").unwrap();
        fs::write(&blend_file, "blend data").unwrap();

        atomic_write_json(
            &dir.join("forgotten_files.json"),
            &json!({
                "large_forgotten_files": [
                    {
                        "path": log_file.to_string_lossy(),
                        "name": "old.log",
                        "mb": 120.0,
                        "age_days": 120
                    },
                    {
                        "path": dwg_file.to_string_lossy(),
                        "name": "blueprint.dwg",
                        "mb": 200.0,
                        "age_days": 400
                    },
                    {
                        "path": psd_file.to_string_lossy(),
                        "name": "poster.psd",
                        "mb": 150.0,
                        "age_days": 200
                    },
                    {
                        "path": blend_file.to_string_lossy(),
                        "name": "scene.blend",
                        "mb": 180.0,
                        "age_days": 250
                    }
                ]
            }),
        )
        .unwrap();

        let plan = build_section_plan(
            &dir,
            "forgotten",
            "delete *.log *.dwg *.psd *.blend older than 90 days > 100 MB",
        );
        assert_eq!(plan["executable_count"].as_u64(), Some(1));
        assert_eq!(plan["blocked_protected_count"].as_u64(), Some(3));
        let items = plan["items"].as_array().expect("items array");
        assert_eq!(items.len(), 4);
        for item in items {
            let label = item["label"].as_str().unwrap_or("");
            if label == "old.log" {
                assert!(item["blocked_reason"].is_null());
            } else {
                assert_eq!(
                    item["blocked_reason"].as_str(),
                    Some("Protected Engineering/Creative Source Asset"),
                    "Protected asset {} MUST be blocked even when explicitly matched",
                    label
                );
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validates_safe_merged_branch_deletion_rules() {
        let repo = r"D:\Projects\my-repo";
        assert!(validate_safe_branch_delete(repo, "feat/old-merged").is_ok());
        assert!(validate_safe_branch_delete(repo, "fix/issue-42").is_ok());

        // Primary branches strictly blocked
        assert!(validate_safe_branch_delete(repo, "main").is_err());
        assert!(validate_safe_branch_delete(repo, "MAIN").is_err());
        assert!(validate_safe_branch_delete(repo, "master").is_err());
        assert!(validate_safe_branch_delete(repo, "HEAD").is_err());

        // Flag injection (including -D / --force) strictly blocked
        assert!(validate_safe_branch_delete(repo, "-D").is_err());
        assert!(validate_safe_branch_delete(repo, "--force").is_err());
        assert!(validate_safe_branch_delete(repo, "-D feat/test").is_err());

        // Invalid ref characters & protected repo paths blocked
        assert!(validate_safe_branch_delete(repo, "feat..bad").is_err());
        assert!(validate_safe_branch_delete(repo, "").is_err());
        assert!(validate_safe_branch_delete(r"C:\Windows\System32", "feat/x").is_err());

        // Execution rejects main/master/-D without invoking force delete
        let res = execute_plan_items(vec![
            PlannedItem {
                id: "BR-MAIN".to_string(),
                kind: "git_branch_delete".to_string(),
                label: "repo (main)".to_string(),
                target: format!("{}||main", repo),
                size_mb: 0.0,
                reason: "test".to_string(),
                exists_live: true,
                blocked_reason: None,
            },
            PlannedItem {
                id: "BR-FORCE".to_string(),
                kind: "git_branch_delete".to_string(),
                label: "repo (-D)".to_string(),
                target: format!("{}||-D", repo),
                size_mb: 0.0,
                reason: "test".to_string(),
                exists_live: true,
                blocked_reason: None,
            },
        ]);
        assert_eq!(res["succeeded"].as_u64(), Some(0));
        assert_eq!(res["failed"].as_u64(), Some(2));
    }
}

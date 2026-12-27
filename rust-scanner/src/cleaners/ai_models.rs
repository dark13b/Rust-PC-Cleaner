use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, dir_stats_bounded, metadata_age_and_last_used,
    now_unix_secs, unix_secs_to_rfc3339, CleanerItem, CleanerOptions, CleanerScanReport,
};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub const DEFAULT_AI_MODEL_MIN_AGE_DAYS: u64 = 30;
pub const HF_INCOMPLETE_MIN_AGE_SECS: u64 = 86_400; // 24 hours
pub const OLLAMA_ORPHAN_MIN_AGE_SECS: u64 = 86_400; // 24 hours (protects active `ollama pull` — SYS-12)
const MAX_MODEL_WALK_ENTRIES: usize = 50_000;
const HASH_CHUNK_SIZE: usize = 256 * 1024;

/// Explicit root overrides for deterministic temp-dir testing (never touches real user profile in tests).
#[derive(Clone, Debug, Default)]
pub struct AiModelRoots {
    pub ollama_models: Option<PathBuf>,
    pub huggingface_hub: Option<PathBuf>,
    pub lm_studio_models: Vec<PathBuf>,
    pub comfyui_models: Option<PathBuf>,
    pub torch_hub: Option<PathBuf>,
    pub whisper_cache: Option<PathBuf>,
}

impl AiModelRoots {
    /// Resolves default AI model cache locations from environment variables and `%USERPROFILE%`.
    /// Strictly respects `OLLAMA_MODELS`, `HF_HOME`, `TORCH_HOME`, `COMFYUI_MODELS` and NEVER
    /// touches `~/.ollama/` config files (WS12 #1).
    pub fn from_env() -> Self {
        let home = env::var("USERPROFILE").ok().map(PathBuf::from);

        let ollama_models = env::var("OLLAMA_MODELS")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(".ollama").join("models")));

        let huggingface_hub = env::var("HF_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| {
                let p = PathBuf::from(v);
                let hub = p.join("hub");
                if hub.is_dir() {
                    hub
                } else {
                    p
                }
            })
            .or_else(|| {
                home.as_ref()
                    .map(|h| h.join(".cache").join("huggingface").join("hub"))
            });

        let mut lm_studio_models = Vec::new();
        if let Some(ref h) = home {
            for rel in [r".cache\lm-studio\models", r".lmstudio\models"] {
                let p = h.join(rel);
                if p.is_dir() {
                    lm_studio_models.push(p);
                }
            }
        }

        let comfyui_models = env::var("COMFYUI_MODELS")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join("ComfyUI").join("models")));

        let torch_hub = env::var("TORCH_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| {
                let p = PathBuf::from(v);
                let hub = p.join("hub");
                if hub.is_dir() {
                    hub
                } else {
                    p
                }
            })
            .or_else(|| {
                home.as_ref()
                    .map(|h| h.join(".cache").join("torch").join("hub"))
            });

        let whisper_cache = home.as_ref().map(|h| h.join(".cache").join("whisper"));

        Self {
            ollama_models,
            huggingface_hub,
            lm_studio_models,
            comfyui_models,
            torch_hub,
            whisper_cache,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_model_item(
    items: &mut Vec<CleanerItem>,
    id_prefix: &str,
    next_id: &mut usize,
    subcategory: &str,
    model_name: String,
    path: &Path,
    size_bytes: u64,
    age_days: Option<u64>,
    last_used: Option<String>,
    is_dir: bool,
    reason: String,
) {
    items.push(CleanerItem {
        id: format!("{}-{}", id_prefix, *next_id),
        cleaner: "ai_models".to_string(),
        subcategory: subcategory.to_string(),
        label: model_name.clone(),
        path: path.to_string_lossy().to_string(),
        size_bytes,
        size_mb: bytes_to_mb(size_bytes),
        age_days,
        last_used,
        // WS8 item 2: ALWAYS "advanced", NEVER preselected
        risk: "advanced".to_string(),
        preselected: false,
        action_kind: if is_dir {
            "recycle_dir".to_string()
        } else {
            "recycle_file".to_string()
        },
        command_preview: None,
        requires_admin: false,
        info_only: false,
        reason,
        blocked_reason: None,
        model_name: Some(model_name),
        is_dir,
    });
    *next_id += 1;
}

/// Scans Ollama models directory ONLY (`manifests/` & `blobs/`). Never touches `~/.ollama/` config.
fn scan_ollama_dir(
    models_root: &Path,
    min_age_days: u64,
    now_secs: u64,
    items: &mut Vec<CleanerItem>,
    next_id: &mut usize,
) {
    if !models_root.is_dir() {
        return;
    }

    // Prefer enumerating blobs inside `<models_root>/blobs` (where the actual multi-GB weights live)
    // and label with manifest names when available, or list blob files directly.
    let blobs_dir = models_root.join("blobs");
    if blobs_dir.is_dir() {
        if let Ok(rd) = fs::read_dir(&blobs_dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                    continue;
                }
                let (_mtime, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
                if age_days.unwrap_or(0) < min_age_days {
                    continue;
                }
                let fname = entry.file_name().to_string_lossy().to_string();
                let sz = meta.len();
                // Raw Ollama blobs under `blobs/` must be removed via `ollama rm <model>` rather
                // than direct file deletion so `manifests/` are never left dangling (SYS-12).
                items.push(CleanerItem {
                    id: format!("AI-OLLAMA-{}", *next_id),
                    cleaner: "ai_models".to_string(),
                    subcategory: "ollama".to_string(),
                    label: format!("ollama:{}", fname),
                    path: p.to_string_lossy().to_string(),
                    size_bytes: sz,
                    size_mb: bytes_to_mb(sz),
                    age_days,
                    last_used,
                    risk: "advanced".to_string(),
                    preselected: false,
                    action_kind: "info".to_string(),
                    command_preview: Some("ollama list".to_string()),
                    requires_admin: false,
                    info_only: true,
                    reason: "Ollama cached model blob — remove via `ollama rm <model>` so manifests stay intact (config in ~/.ollama/ untouched)".to_string(),
                    blocked_reason: Some("Use `ollama rm <model>` instead of deleting raw blobs to avoid dangling manifests".to_string()),
                    model_name: Some(format!("ollama:{}", fname)),
                    is_dir: false,
                });
                *next_id += 1;
            }
        }
        return;
    }

    // Fallback: direct model files/subdirs inside custom OLLAMA_MODELS directory
    if let Ok(rd) = fs::read_dir(models_root) {
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                continue;
            }
            let fname = entry.file_name().to_string_lossy().to_string();
            // Never touch key/config files even if OLLAMA_MODELS was misconfigured to ~/.ollama
            if fname.starts_with("id_") || fname.ends_with(".json") || fname.ends_with(".toml") {
                continue;
            }
            if meta.is_dir() {
                let (sz, newest_mt, _) = dir_stats_bounded(&p, MAX_MODEL_WALK_ENTRIES);
                let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
                if age_days.unwrap_or(0) < min_age_days {
                    continue;
                }
                push_model_item(
                    items,
                    "AI-OLLAMA",
                    next_id,
                    "ollama",
                    fname,
                    &p,
                    sz,
                    age_days,
                    newest_mt.and_then(unix_secs_to_rfc3339),
                    true,
                    "Ollama cached model directory (advanced — review before removing)".to_string(),
                );
            } else {
                let (_mtime, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
                if age_days.unwrap_or(0) < min_age_days {
                    continue;
                }
                push_model_item(
                    items,
                    "AI-OLLAMA",
                    next_id,
                    "ollama",
                    fname,
                    &p,
                    meta.len(),
                    age_days,
                    last_used,
                    false,
                    "Ollama cached model file (advanced — review before removing)".to_string(),
                );
            }
        }
    }
}

/// Scans Hugging Face hub cache (`models--<org>--<repo>`).
fn scan_hf_hub(
    hub_dir: &Path,
    min_age_days: u64,
    now_secs: u64,
    items: &mut Vec<CleanerItem>,
    next_id: &mut usize,
) {
    let Ok(rd) = fs::read_dir(hub_dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
            continue;
        }
        let fname = entry.file_name().to_string_lossy().to_string();
        if !fname.starts_with("models--")
            && !fname.starts_with("datasets--")
            && !fname.starts_with("spaces--")
        {
            continue;
        }
        let model_name = fname
            .strip_prefix("models--")
            .or_else(|| fname.strip_prefix("datasets--"))
            .or_else(|| fname.strip_prefix("spaces--"))
            .unwrap_or(&fname)
            .replace("--", "/");
        let (sz, newest_mt, _) = dir_stats_bounded(&p, MAX_MODEL_WALK_ENTRIES);
        let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
        if age_days.unwrap_or(0) < min_age_days {
            continue;
        }
        push_model_item(
            items,
            "AI-HF",
            next_id,
            "huggingface",
            model_name,
            &p,
            sz,
            age_days,
            newest_mt.and_then(unix_secs_to_rfc3339),
            true,
            "Hugging Face cached model repository (re-downloadable, advanced tier)".to_string(),
        );
    }
}

/// Scans individual model files inside `ComfyUI/models/<category>/...` so entire category
/// folders (`checkpoints/`, `loras/`, etc.) are never flagged as one `recycle_dir` item (SYS-12).
fn scan_comfyui_model_files(
    root: &Path,
    min_age_days: u64,
    now_secs: u64,
    items: &mut Vec<CleanerItem>,
    next_id: &mut usize,
) {
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut seen = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > 3 || seen > MAX_MODEL_WALK_ENTRIES {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen > MAX_MODEL_WALK_ENTRIES {
                break;
            }
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                continue;
            }
            if meta.is_dir() {
                stack.push((p, depth + 1));
                continue;
            }
            let (_mtime, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
            if age_days.unwrap_or(0) < min_age_days {
                continue;
            }
            let rel_label = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            push_model_item(
                items,
                "AI-COMFY",
                next_id,
                "comfyui",
                format!("ComfyUI/{}", rel_label),
                &p,
                meta.len(),
                age_days,
                last_used,
                false,
                "ComfyUI cached model weight file (advanced — never preselected)".to_string(),
            );
        }
    }
}

/// Scans flat/nested model files or top-level model folders (LM Studio, Torch Hub, Whisper).
#[allow(clippy::too_many_arguments)]
fn scan_generic_model_dir(
    root: &Path,
    subcategory: &str,
    id_prefix: &str,
    label_prefix: &str,
    min_age_days: u64,
    now_secs: u64,
    items: &mut Vec<CleanerItem>,
    next_id: &mut usize,
) {
    let Ok(rd) = fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
            continue;
        }
        let fname = entry.file_name().to_string_lossy().to_string();
        if meta.is_dir() {
            let (sz, newest_mt, file_count) = dir_stats_bounded(&p, MAX_MODEL_WALK_ENTRIES);
            if file_count == 0 {
                continue;
            }
            let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
            if age_days.unwrap_or(0) < min_age_days {
                continue;
            }
            push_model_item(
                items,
                id_prefix,
                next_id,
                subcategory,
                format!("{}/{}", label_prefix, fname),
                &p,
                sz,
                age_days,
                newest_mt.and_then(unix_secs_to_rfc3339),
                true,
                format!(
                    "{} cached model folder (advanced — never preselected)",
                    label_prefix
                ),
            );
        } else {
            let (_mtime, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
            if age_days.unwrap_or(0) < min_age_days {
                continue;
            }
            push_model_item(
                items,
                id_prefix,
                next_id,
                subcategory,
                format!("{}/{}", label_prefix, fname),
                &p,
                meta.len(),
                age_days,
                last_used,
                false,
                format!(
                    "{} cached model weights (advanced — never preselected)",
                    label_prefix
                ),
            );
        }
    }
}

/// Scans AI model caches with explicit `AiModelRoots` (used by tests and `scan_ai_models`).
pub fn scan_ai_models_with_roots(roots: &AiModelRoots, min_age_days: u64) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    if let Some(ref p) = roots.ollama_models {
        if p.is_dir() {
            scanned_roots.push(p.to_string_lossy().to_string());
            scan_ollama_dir(p, min_age_days, now_secs, &mut items, &mut next_id);
        }
    }

    if let Some(ref p) = roots.huggingface_hub {
        if p.is_dir() {
            scanned_roots.push(p.to_string_lossy().to_string());
            scan_hf_hub(p, min_age_days, now_secs, &mut items, &mut next_id);
        }
    }

    for p in &roots.lm_studio_models {
        if p.is_dir() {
            scanned_roots.push(p.to_string_lossy().to_string());
            scan_generic_model_dir(
                p,
                "lm_studio",
                "AI-LMS",
                "LM Studio",
                min_age_days,
                now_secs,
                &mut items,
                &mut next_id,
            );
        }
    }

    if let Some(ref p) = roots.comfyui_models {
        if p.is_dir() {
            scanned_roots.push(p.to_string_lossy().to_string());
            // Scan individual model weight files inside ComfyUI category folders (checkpoints/,
            // loras/, vae/, etc.) instead of flagging entire category directories (SYS-12).
            scan_comfyui_model_files(p, min_age_days, now_secs, &mut items, &mut next_id);
        }
    }

    if let Some(ref p) = roots.torch_hub {
        if p.is_dir() {
            scanned_roots.push(p.to_string_lossy().to_string());
            scan_generic_model_dir(
                p,
                "torch_hub",
                "AI-TORCH",
                "Torch Hub",
                min_age_days,
                now_secs,
                &mut items,
                &mut next_id,
            );
        }
    }

    if let Some(ref p) = roots.whisper_cache {
        if p.is_dir() {
            scanned_roots.push(p.to_string_lossy().to_string());
            scan_generic_model_dir(
                p,
                "whisper",
                "AI-WHISPER",
                "Whisper",
                min_age_days,
                now_secs,
                &mut items,
                &mut next_id,
            );
        }
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items
        .iter()
        .filter(|i| !i.info_only)
        .map(|i| i.size_bytes)
        .sum();

    CleanerScanReport {
        cleaner: "ai_models".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            "All AI model caches are classified as 'advanced' and are NEVER preselected."
                .to_string(),
            "~/.ollama/ config & keys are strictly protected (WS12 #1); only model weights are listed."
                .to_string(),
        ],
    }
}

/// Top-level Issue #45 scan report (cross-runtime duplicate GGUF/safetensors weights via BLAKE3,
/// unreferenced Ollama blobs, and stale Hugging Face `.incomplete` partial downloads).
pub fn scan_ai_model_hygiene_report(opts: &CleanerOptions) -> CleanerScanReport {
    scan_ai_model_hygiene_report_with_options(opts, None, true)
}

/// Data-dir-aware variant that reuses `HashCache` and optionally defers expensive full-file
/// duplicate weight hashing on ordinary `"all"` cleaner scans (A10, B06).
pub fn scan_ai_model_hygiene_report_with_options(
    opts: &CleanerOptions,
    data_dir: Option<&Path>,
    verify_duplicates: bool,
) -> CleanerScanReport {
    let roots = AiModelRoots::from_env();
    let min_age_days = opts.min_age_days.unwrap_or(0);
    let mut next_id = 1usize;
    let mut items = scan_ai_model_hygiene_with_options(
        &roots,
        now_unix_secs(),
        min_age_days,
        data_dir,
        verify_duplicates,
        &mut next_id,
    );
    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items
        .iter()
        .filter(|i| !i.info_only)
        .map(|i| i.size_bytes)
        .sum();
    let mut notes = vec![
        "Cross-runtime duplicate GGUF/safetensors weights enforce keep-at-least-one (primary copy is never flagged)."
            .to_string(),
        "Ollama orphaned blobs are detected by cross-checking manifests/ against blobs/."
            .to_string(),
    ];
    if !verify_duplicates {
        notes.push(
            "Deep full-file AI weight duplicate hashing is deferred during quick 'all' scans; run the 'ai_hygiene' cleaner explicitly for full BLAKE3 weight deduplication."
                .to_string(),
        );
    }
    CleanerScanReport {
        cleaner: "ai_hygiene".to_string(),
        min_age_days,
        scanned_roots: Vec::new(),
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes,
    }
}

/// Fast 64 KiB head + 64 KiB tail fingerprint to skip full-file hashing on distinct same-size weights (B06).
fn quick_blake3_head_tail(path: &Path, size: u64) -> Option<String> {
    use std::io::{Seek, SeekFrom};
    let mut file = File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 65_536];
    let n = file.read(&mut buf).ok()?;
    hasher.update(&buf[..n]);
    if size > 131_072 {
        file.seek(SeekFrom::Start(size - 65_536)).ok()?;
        let n2 = file.read(&mut buf).ok()?;
        hasher.update(&buf[..n2]);
    }
    Some(hasher.finalize().to_hex().to_string())
}

/// Streams a file in 256 KiB chunks to compute its BLAKE3 hex digest with O(1) RAM.
pub fn hash_file_blake3(path: &Path) -> Option<String> {
    hash_file_blake3_cached(path, None)
}

fn hash_file_blake3_cached(
    path: &Path,
    hash_cache: Option<&std::sync::RwLock<crate::scanner::hash_cache::HashCache>>,
) -> Option<String> {
    let cache_key = hash_cache.and_then(|_| crate::scanner::hash_cache::file_cache_key(path));
    if let (Some(cache), Some(key)) = (hash_cache, cache_key) {
        if let Some(digest) = cache.read().ok().and_then(|c| c.get(&key)) {
            return Some(blake3::Hash::from_bytes(digest).to_hex().to_string());
        }
    }
    let mut file = File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; HASH_CHUNK_SIZE];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    if let (Some(cache), Some(key)) = (hash_cache, cache_key) {
        if let Ok(mut c) = cache.write() {
            c.insert(key, *digest.as_bytes());
        }
    }
    Some(digest.to_hex().to_string())
}

fn collect_digests_from_json(val: &serde_json::Value, out: &mut HashSet<String>) {
    match val {
        serde_json::Value::Object(map) => {
            if let Some(d) = map.get("digest").and_then(|v| v.as_str()) {
                if let Some(hex) = d.strip_prefix("sha256:") {
                    out.insert(format!("sha256-{}", hex.to_lowercase()));
                }
            }
            for v in map.values() {
                collect_digests_from_json(v, out);
            }
        }
        serde_json::Value::Array(arr) => {
            for v in arr {
                collect_digests_from_json(v, out);
            }
        }
        _ => {}
    }
}

/// Walks `<ollama_models>/manifests/` and returns every referenced blob filename (`sha256-<hex>`).
/// Fail-closed (SYS-12): returns `None` if `manifests/` is missing, unreadable, truncated, or if
/// ANY manifest file fails to read or parse (prevents flagging live blobs as orphans).
pub fn collect_ollama_referenced_blobs(manifests_dir: &Path) -> Option<HashSet<String>> {
    if !manifests_dir.is_dir() {
        return None;
    }
    let mut referenced = HashSet::new();
    let mut stack = vec![manifests_dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = stack.pop() {
        let rd = fs::read_dir(&dir).ok()?;
        for entry in rd {
            let entry = entry.ok()?;
            seen += 1;
            if seen > MAX_MODEL_WALK_ENTRIES {
                return None;
            }
            let p = entry.path();
            let meta = fs::symlink_metadata(&p).ok()?;
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                continue;
            }
            if meta.is_dir() {
                stack.push(p);
            } else {
                let raw = fs::read_to_string(&p).ok()?;
                let val = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
                collect_digests_from_json(&val, &mut referenced);
            }
        }
    }
    Some(referenced)
}

/// Issue #45: Detects cross-runtime duplicate `.gguf`/`.safetensors` weights via BLAKE3,
/// unreferenced Ollama blobs, and stale Hugging Face `.incomplete` downloads (> 24h).
pub fn scan_ai_model_hygiene(roots: &AiModelRoots) -> Vec<CleanerItem> {
    let mut next_id = 1usize;
    scan_ai_model_hygiene_with_options(roots, now_unix_secs(), 0, None, true, &mut next_id)
}

fn scan_ai_model_hygiene_with_options(
    roots: &AiModelRoots,
    now_secs: u64,
    min_age_days: u64,
    data_dir: Option<&Path>,
    verify_duplicates: bool,
    next_id: &mut usize,
) -> Vec<CleanerItem> {
    let mut items = Vec::new();
    let min_age_secs = min_age_days.saturating_mul(86_400);
    let ollama_min_secs = OLLAMA_ORPHAN_MIN_AGE_SECS.max(min_age_secs);
    let hf_min_secs = HF_INCOMPLETE_MIN_AGE_SECS.max(min_age_secs);

    // 1. Ollama orphaned blobs (blobs/ entries not referenced by any file in manifests/)
    if let Some(ref ollama_root) = roots.ollama_models {
        let manifests_dir = ollama_root.join("manifests");
        let blobs_dir = ollama_root.join("blobs");
        if blobs_dir.is_dir() {
            if let Some(referenced) = collect_ollama_referenced_blobs(&manifests_dir) {
                if let Ok(rd) = fs::read_dir(&blobs_dir) {
                    for entry in rd.flatten() {
                        let p = entry.path();
                        let Ok(meta) = fs::symlink_metadata(&p) else {
                            continue;
                        };
                        if meta.is_dir()
                            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
                        {
                            continue;
                        }
                        let fname = entry.file_name().to_string_lossy().to_string();
                        let fname_lower = fname.to_lowercase();
                        if !fname_lower.starts_with("sha256-") {
                            continue;
                        }
                        if !referenced.contains(&fname_lower) {
                            let (mt_opt, age_days, last_used) =
                                metadata_age_and_last_used(&meta, now_secs);
                            // Require >= max(24h, min_age_days) unmodified before flagging (SYS-12, A10).
                            let elapsed_secs =
                                mt_opt.map(|m| now_secs.saturating_sub(m)).unwrap_or(0);
                            if elapsed_secs < ollama_min_secs {
                                continue;
                            }
                            push_model_item(
                                &mut items,
                                "AI-ORPHAN",
                                next_id,
                                "ollama_orphaned_blob",
                                format!("ollama-orphan:{}", fname),
                                &p,
                                meta.len(),
                                age_days,
                                last_used,
                                false,
                                "Orphaned Ollama blob (> 24h unmodified, not referenced by any manifest under manifests/)"
                                    .to_string(),
                            );
                        }
                    }
                }
            }
        }
    }

    // 2. Stale Hugging Face .incomplete partial downloads (> max(24h, min_age_days) unmodified)
    if let Some(ref hf_root) = roots.huggingface_hub {
        if hf_root.is_dir() {
            let mut stack = vec![hf_root.clone()];
            let mut seen = 0usize;
            while let Some(dir) = stack.pop() {
                let Ok(rd) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in rd.flatten() {
                    seen += 1;
                    if seen > MAX_MODEL_WALK_ENTRIES {
                        break;
                    }
                    let p = entry.path();
                    let Ok(meta) = fs::symlink_metadata(&p) else {
                        continue;
                    };
                    if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                        continue;
                    }
                    if meta.is_dir() {
                        stack.push(p);
                        continue;
                    }
                    let fname = entry.file_name().to_string_lossy().to_string();
                    if fname.to_lowercase().ends_with(".incomplete") {
                        let (mt_opt, age_days, last_used) =
                            metadata_age_and_last_used(&meta, now_secs);
                        let elapsed_secs = mt_opt.map(|m| now_secs.saturating_sub(m)).unwrap_or(0);
                        if elapsed_secs >= hf_min_secs {
                            push_model_item(
                                &mut items,
                                "AI-HFINC",
                                next_id,
                                "hf_incomplete_download",
                                fname,
                                &p,
                                meta.len(),
                                age_days,
                                last_used,
                                false,
                                "Abandoned Hugging Face .incomplete partial download (> 24h unmodified)"
                                    .to_string(),
                            );
                        }
                    }
                }
            }
        }
    }

    if !verify_duplicates {
        return items;
    }

    // 3. Cross-runtime duplicate GGUF / safetensors weights via BLAKE3 (keep-at-least-one)
    let mut weight_roots: Vec<(&str, PathBuf)> = Vec::new();
    if let Some(ref p) = roots.ollama_models {
        let blobs = p.join("blobs");
        weight_roots.push(("ollama", if blobs.is_dir() { blobs } else { p.clone() }));
    }
    if let Some(ref p) = roots.huggingface_hub {
        weight_roots.push(("huggingface", p.clone()));
    }
    for p in &roots.lm_studio_models {
        weight_roots.push(("lm_studio", p.clone()));
    }
    if let Some(ref p) = roots.comfyui_models {
        weight_roots.push(("comfyui", p.clone()));
    }

    struct WeightCandidate<'a> {
        runtime: &'a str,
        path: PathBuf,
        size: u64,
        age_days: Option<u64>,
        last_used: Option<String>,
    }

    let mut by_size: HashMap<u64, Vec<WeightCandidate<'_>>> = HashMap::new();
    for (runtime, root) in weight_roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root];
        let mut seen = 0usize;
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                seen += 1;
                if seen > MAX_MODEL_WALK_ENTRIES {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                    continue;
                }
                if meta.is_dir() {
                    stack.push(p);
                    continue;
                }
                let sz = meta.len();
                if sz == 0 {
                    continue;
                }
                let fname_lower = entry.file_name().to_string_lossy().to_lowercase();
                let is_weight = fname_lower.ends_with(".gguf")
                    || fname_lower.ends_with(".safetensors")
                    || (runtime == "ollama" && fname_lower.starts_with("sha256-"));
                if !is_weight {
                    continue;
                }
                let (_mt, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
                by_size.entry(sz).or_default().push(WeightCandidate {
                    runtime,
                    path: p,
                    size: sz,
                    age_days,
                    last_used,
                });
            }
        }
    }

    let hash_cache = data_dir
        .map(|d| std::sync::RwLock::new(crate::scanner::hash_cache::HashCache::load(d)));

    // Pre-filter by fast 64 KiB head+tail fingerprint, then full-hash matching pairs in parallel
    // using the persistent HashCache (B06).
    let mut quick_groups: Vec<Vec<WeightCandidate<'_>>> = Vec::new();
    for (sz, candidates) in by_size {
        if candidates.len() < 2 {
            continue;
        }
        let mut by_quick: HashMap<String, Vec<WeightCandidate<'_>>> = HashMap::new();
        for cand in candidates {
            if let Some(qh) = quick_blake3_head_tail(&cand.path, sz) {
                by_quick.entry(qh).or_default().push(cand);
            }
        }
        for (_, qg) in by_quick {
            if qg.len() >= 2 {
                quick_groups.push(qg);
            }
        }
    }

    use rayon::prelude::*;
    let hashed_pairs: Vec<(String, WeightCandidate<'_>)> = quick_groups
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .into_par_iter()
        .filter_map(|cand| {
            let digest = hash_file_blake3_cached(&cand.path, hash_cache.as_ref())?;
            Some((digest, cand))
        })
        .collect();

    if let (Some(d), Some(cache)) = (data_dir, hash_cache) {
        if let Ok(mut c) = cache.into_inner() {
            let _ = c.save(d);
        }
    }

    let mut by_hash: HashMap<String, Vec<WeightCandidate<'_>>> = HashMap::new();
    for (digest, cand) in hashed_pairs {
        by_hash.entry(digest).or_default().push(cand);
    }

    for (digest, mut group) in by_hash {
        if group.len() < 2 {
            continue;
        }
        // Deterministic ordering: keep index 0 unconditionally (keep-at-least-one invariant)
        group.sort_by(|a, b| a.path.cmp(&b.path));
        let kept_path = group[0].path.to_string_lossy().to_string();
        let kept_runtime = group[0].runtime;
        let short_hash = &digest[..digest.len().min(12)];

        for cand in group.into_iter().skip(1) {
            if min_age_days > 0 && cand.age_days.unwrap_or(0) < min_age_days {
                continue;
            }
            let fname = cand
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "model-weight".to_string());
            // Cross-runtime duplicates are advisory/info-only: deleting a weight inside one
            // runtime (e.g. Ollama or HuggingFace) breaks that runtime's manifests/symlinks (SYS-12).
            let cross_runtime = cand.runtime != kept_runtime;
            items.push(CleanerItem {
                id: format!("AI-DUP-{}", *next_id),
                cleaner: "ai_models".to_string(),
                subcategory: "duplicate_model_weight".to_string(),
                label: format!("{} ({})", fname, cand.runtime),
                path: cand.path.to_string_lossy().to_string(),
                size_bytes: cand.size,
                size_mb: bytes_to_mb(cand.size),
                age_days: cand.age_days,
                last_used: cand.last_used,
                risk: "advanced".to_string(),
                preselected: false,
                action_kind: if cross_runtime {
                    "info".to_string()
                } else {
                    "recycle_file".to_string()
                },
                command_preview: None,
                requires_admin: false,
                info_only: cross_runtime,
                reason: format!(
                    "Duplicate weight (BLAKE3 {}...) — primary copy kept in {} at '{}'",
                    short_hash, kept_runtime, kept_path
                ),
                blocked_reason: if cross_runtime {
                    Some(
                        "Cross-runtime duplicate: remove via that runtime's model manager or deduplicate via hardlink to avoid breaking manifests/symlinks"
                            .to_string(),
                    )
                } else {
                    None
                },
                model_name: Some(format!("{} ({})", fname, cand.runtime)),
                is_dir: false,
            });
            *next_id += 1;
        }
    }

    items
}

/// Top-level AI model cache scan honoring `OLLAMA_MODELS`, `HF_HOME`, `TORCH_HOME`, `COMFYUI_MODELS`.
pub fn scan_ai_models(opts: &CleanerOptions) -> CleanerScanReport {
    let min_age_days = opts.min_age_days.unwrap_or(DEFAULT_AI_MODEL_MIN_AGE_DAYS);
    let roots = AiModelRoots::from_env();
    scan_ai_models_with_roots(&roots, min_age_days)
}

// ============================================================================
// Issue #114: Local AI Model Hub (read-only cross-runtime inventory)
// ============================================================================

const HUB_MIN_DUP_BYTES: u64 = 1_048_576;
const HUB_HASH_CHUNK: u64 = 1_048_576;
const HUB_WEIGHT_EXTS: &[&str] = &["gguf", "safetensors", "ckpt", "pt", "pth", "onnx"];
/// Reparse point | offline | recall-on-open | recall-on-data-access (cloud placeholders).
const HUB_SKIP_ATTRS: u32 = 0x400 | 0x1000 | 0x4_0000 | 0x40_0000;

#[derive(Clone, Debug, serde::Serialize)]
pub struct HubModel {
    pub id: String,
    pub runtime: String,
    pub category: String,
    pub name: String,
    pub quantization: String,
    pub path: String,
    pub size_bytes: u64,
    pub last_used: Option<String>,
    pub duplicate_group: Option<String>,
    pub risk: String,
    pub manifest_managed: bool,
    pub remove_command: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct AiHubReport {
    pub total_bytes: u64,
    pub duplicate_waste_bytes: u64,
    pub models: Vec<HubModel>,
}

/// Extracts a quantization tag from a model/file name (`"unknown"` when none is recognised).
pub fn parse_quantization(name: &str) -> &'static str {
    let up = name.to_ascii_uppercase().replace('-', "_");
    // `BF16` must precede `F16`, which it contains.
    for (needle, label) in [
        ("Q4_K_M", "Q4_K_M"),
        ("Q5_K_M", "Q5_K_M"),
        ("Q8_0", "Q8_0"),
        ("BF16", "BF16"),
        ("FP16", "FP16"),
        ("F16", "FP16"),
        ("FP8", "FP8"),
        ("INT4", "INT4"),
    ] {
        if up.contains(needle) {
            return label;
        }
    }
    "unknown"
}

/// Jan model roots (`~/jan/models`, `%APPDATA%\Jan\data\models`) that exist.
pub fn jan_model_roots(home: Option<&Path>, appdata: Option<&Path>) -> Vec<PathBuf> {
    [
        home.map(|h| h.join("jan").join("models")),
        appdata.map(|a| a.join("Jan").join("data").join("models")),
    ]
    .into_iter()
    .flatten()
    .filter(|p| p.is_dir())
    .collect()
}

/// BLAKE3 over `size + first 1 MiB + last 1 MiB` (O(1) read per multi-GB weight file).
fn head_tail_blake3(path: &Path, size: u64) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&size.to_le_bytes());
    let mut buf = Vec::new();
    f.by_ref().take(HUB_HASH_CHUNK).read_to_end(&mut buf).ok()?;
    hasher.update(&buf);
    if size > HUB_HASH_CHUNK {
        f.seek(SeekFrom::Start(
            size.saturating_sub(HUB_HASH_CHUNK).max(HUB_HASH_CHUNK),
        ))
        .ok()?;
        buf.clear();
        f.take(HUB_HASH_CHUNK).read_to_end(&mut buf).ok()?;
        hasher.update(&buf);
    }
    Some(hasher.finalize().to_hex().to_string())
}

struct HubEntry {
    model: HubModel,
    /// Standalone weight file eligible for cross-runtime duplicate hashing.
    weights: Option<(PathBuf, u64)>,
}

fn hub_entry(
    runtime: &str,
    category: &str,
    name: String,
    path: &Path,
    size: u64,
    last_used: Option<String>,
    weights: Option<(PathBuf, u64)>,
) -> HubEntry {
    HubEntry {
        model: HubModel {
            id: String::new(),
            runtime: runtime.to_string(),
            category: category.to_string(),
            quantization: parse_quantization(&name).to_string(),
            name,
            path: path.to_string_lossy().to_string(),
            size_bytes: size,
            last_used,
            duplicate_group: None,
            risk: "advanced".to_string(),
            manifest_managed: false,
            remove_command: None,
        },
        weights,
    }
}

/// Ollama models enumerated from `manifests/` (name:tag, layer sizes, weights blob). Only the
/// models root is read; `~/.ollama` config/keys are never opened.
fn hub_ollama(root: &Path, out: &mut Vec<HubEntry>) {
    let manifests = root.join("manifests");
    let mut stack = vec![manifests.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_attributes() & HUB_SKIP_ATTRS != 0 {
                continue;
            }
            if meta.is_dir() {
                stack.push(p);
                continue;
            }
            let Some(val) = fs::read_to_string(&p)
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            else {
                continue;
            };
            let layers = val["layers"].as_array().cloned().unwrap_or_default();
            let size: u64 = layers.iter().filter_map(|l| l["size"].as_u64()).sum();
            let weights = layers
                .iter()
                .find(|l| {
                    l["mediaType"]
                        .as_str()
                        .is_some_and(|m| m.ends_with(".model"))
                })
                .and_then(|l| {
                    let hex = l["digest"].as_str()?.strip_prefix("sha256:")?;
                    Some((
                        root.join("blobs").join(format!("sha256-{hex}")),
                        l["size"].as_u64()?,
                    ))
                });
            // `<host>/<namespace>/<model>/<tag>` -> `model:tag` (`namespace/model:tag` if not library).
            let rel: Vec<String> = p
                .strip_prefix(&manifests)
                .unwrap_or(&p)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect();
            if rel.len() < 3 {
                continue;
            }
            let (tag, model_parts) = (&rel[rel.len() - 1], &rel[1..rel.len() - 1]);
            let model = if model_parts.first().is_some_and(|n| n == "library") {
                model_parts[1..].join("/")
            } else {
                model_parts.join("/")
            };
            let name = format!("{model}:{tag}");
            let (_, _, last_used) = metadata_age_and_last_used(&meta, now_unix_secs());
            let weights_path = weights
                .as_ref()
                .map(|(w, _)| w.clone())
                .unwrap_or_else(|| p.clone());
            let mut e = hub_entry(
                "ollama",
                "llm",
                name.clone(),
                &weights_path,
                size,
                last_used,
                weights,
            );
            e.model.manifest_managed = true;
            e.model.remove_command = Some(format!("ollama rm {name}"));
            out.push(e);
        }
    }
}

/// Hugging Face hub: one entry per `models--org--repo` directory (blobs counted once).
fn hub_huggingface(root: &Path, out: &mut Vec<HubEntry>) {
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let p = entry.path();
        let fname = entry.file_name().to_string_lossy().to_string();
        let Some(repo) = fname.strip_prefix("models--") else {
            continue;
        };
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if !meta.is_dir() || meta.file_attributes() & HUB_SKIP_ATTRS != 0 {
            continue;
        }
        let (size, newest, _) = dir_stats_bounded(&p, MAX_MODEL_WALK_ENTRIES);
        out.push(hub_entry(
            "huggingface",
            "llm",
            repo.replace("--", "/"),
            &p,
            size,
            newest.and_then(unix_secs_to_rfc3339),
            None,
        ));
    }
}

/// Standalone weight files (`.gguf`, `.safetensors`, ...) under `root`, at most 6 levels deep.
fn hub_weight_files(root: &Path, runtime: &str, category: &str, out: &mut Vec<HubEntry>) {
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut seen = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            seen += 1;
            if seen > MAX_MODEL_WALK_ENTRIES {
                return;
            }
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_attributes() & HUB_SKIP_ATTRS != 0 {
                continue;
            }
            if meta.is_dir() {
                if depth < 6 {
                    stack.push((p, depth + 1));
                }
                continue;
            }
            let is_weight = p.extension().is_some_and(|e| {
                HUB_WEIGHT_EXTS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str())
            });
            if !is_weight {
                continue;
            }
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            let (_, _, last_used) = metadata_age_and_last_used(&meta, now_unix_secs());
            out.push(hub_entry(
                runtime,
                category,
                rel,
                &p,
                meta.len(),
                last_used,
                Some((p.clone(), meta.len())),
            ));
        }
    }
}

/// Read-only inventory across Ollama, LM Studio, Jan, Hugging Face and ComfyUI. Cross-runtime
/// duplicates are `(size >= 1 MiB, head+tail BLAKE3)` matches spanning >= 2 runtimes.
pub fn scan_ai_hub(roots: &AiModelRoots, jan: &[PathBuf]) -> AiHubReport {
    let mut entries = Vec::new();
    if let Some(p) = roots.ollama_models.as_ref().filter(|p| p.is_dir()) {
        hub_ollama(p, &mut entries);
    }
    if let Some(p) = roots.huggingface_hub.as_ref().filter(|p| p.is_dir()) {
        hub_huggingface(p, &mut entries);
    }
    for p in roots.lm_studio_models.iter().filter(|p| p.is_dir()) {
        hub_weight_files(p, "lm_studio", "llm", &mut entries);
    }
    for p in jan.iter().filter(|p| p.is_dir()) {
        hub_weight_files(p, "jan", "llm", &mut entries);
    }
    if let Some(root) = roots.comfyui_models.as_ref() {
        for (sub, category) in [
            ("checkpoints", "checkpoint"),
            ("loras", "lora"),
            ("controlnet", "controlnet"),
            ("vae", "vae"),
        ] {
            let dir = root.join(sub);
            if dir.is_dir() {
                hub_weight_files(&dir, "comfyui", category, &mut entries);
            }
        }
    }

    // Hash only candidates that share a file size with another weight (cheap pre-filter).
    let mut by_size: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        if let Some((_, sz)) = e
            .weights
            .as_ref()
            .filter(|(_, sz)| *sz >= HUB_MIN_DUP_BYTES)
        {
            by_size.entry(*sz).or_default().push(i);
        }
    }
    let mut groups: HashMap<(u64, String), Vec<usize>> = HashMap::new();
    for (sz, idxs) in by_size.into_iter().filter(|(_, v)| v.len() > 1) {
        for i in idxs {
            let (path, _) = entries[i].weights.as_ref().unwrap();
            let clean =
                fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & HUB_SKIP_ATTRS == 0);
            if let Some(h) = clean.then(|| head_tail_blake3(path, sz)).flatten() {
                groups.entry((sz, h)).or_default().push(i);
            }
        }
    }
    let mut waste = 0u64;
    for ((sz, hash), idxs) in groups {
        let runtimes: HashSet<&str> = idxs
            .iter()
            .map(|&i| entries[i].model.runtime.as_str())
            .collect();
        if runtimes.len() < 2 {
            continue;
        }
        waste += sz * (idxs.len() as u64 - 1);
        for i in idxs {
            entries[i].model.duplicate_group = Some(hash[..12].to_string());
        }
    }

    entries.sort_by_key(|e| std::cmp::Reverse(e.model.size_bytes));
    let models: Vec<HubModel> = entries
        .into_iter()
        .enumerate()
        .map(|(i, mut e)| {
            e.model.id = format!("hub-{}-{}", e.model.runtime, i + 1);
            e.model
        })
        .collect();
    AiHubReport {
        total_bytes: models.iter().map(|m| m.size_bytes).sum(),
        duplicate_waste_bytes: waste,
        models,
    }
}

#[cfg(test)]
mod hub_tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("atlas_p4hub_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn files(p: &Path) -> Vec<(PathBuf, u64)> {
        let mut v = Vec::new();
        let mut st = vec![p.to_path_buf()];
        while let Some(d) = st.pop() {
            for e in fs::read_dir(d).unwrap().flatten() {
                let m = e.metadata().unwrap();
                if m.is_dir() {
                    st.push(e.path())
                } else {
                    v.push((e.path(), m.len()))
                }
            }
        }
        v.sort();
        v
    }

    #[test]
    fn quantization_parser_covers_all_tags() {
        for (n, q) in [
            ("llama3:8b-instruct-q4_K_M", "Q4_K_M"),
            ("mistral-7b.Q5_K_M.gguf", "Q5_K_M"),
            ("model-q8_0.gguf", "Q8_0"),
            ("flux-bf16.safetensors", "BF16"),
            ("sdxl-fp16.safetensors", "FP16"),
            ("unet-f16.gguf", "FP16"),
            ("flux-fp8.safetensors", "FP8"),
            ("awq-int4.bin", "INT4"),
            ("plain.gguf", "unknown"),
        ] {
            assert_eq!(parse_quantization(n), q, "{n}");
        }
    }

    #[test]
    fn hub_inventories_runtimes_detects_cross_runtime_duplicates_and_never_touches_config() {
        let base = tmp("hub");
        let weights = vec![9u8; 2 * 1_048_576 + 17];
        // Ollama manifest-backed model + a config/key file that must stay untouched.
        let ollama = base.join(".ollama").join("models");
        let hex = "ab".repeat(32);
        fs::create_dir_all(ollama.join("blobs")).unwrap();
        fs::write(ollama.join("blobs").join(format!("sha256-{hex}")), &weights).unwrap();
        let mdir = ollama
            .join("manifests")
            .join("registry.ollama.ai")
            .join("library")
            .join("llama3");
        fs::create_dir_all(&mdir).unwrap();
        fs::write(
            mdir.join("8b-q4_K_M"),
            format!(
                r#"{{"layers":[{{"mediaType":"application/vnd.ollama.image.model","digest":"sha256:{hex}","size":{}}},{{"mediaType":"application/vnd.ollama.image.params","digest":"sha256:{}","size":10}}]}}"#,
                weights.len(),
                "cd".repeat(32)
            ),
        )
        .unwrap();
        fs::write(base.join(".ollama").join("id_ed25519"), b"PRIVATE KEY").unwrap();
        // LM Studio + ComfyUI copy of the same weights, plus a distinct Jan model.
        let lms = base.join(".lmstudio").join("models");
        fs::create_dir_all(lms.join("org")).unwrap();
        fs::write(lms.join("org").join("llama3-q4_k_m.gguf"), &weights).unwrap();
        let comfy = base.join("ComfyUI").join("models");
        fs::create_dir_all(comfy.join("loras")).unwrap();
        fs::write(
            comfy.join("loras").join("style-fp16.safetensors"),
            vec![1u8; 2_000_000],
        )
        .unwrap();
        fs::create_dir_all(comfy.join("custom_nodes")).unwrap();
        fs::write(
            comfy.join("custom_nodes").join("x.safetensors"),
            vec![1u8; 10],
        )
        .unwrap();
        let jan = base.join("jan").join("models");
        fs::create_dir_all(&jan).unwrap();
        fs::write(jan.join("tiny.gguf"), vec![3u8; 3_000_000]).unwrap();
        let hf = base
            .join("hf")
            .join("hub")
            .join("models--org--repo")
            .join("blobs");
        fs::create_dir_all(&hf).unwrap();
        fs::write(hf.join("abc"), vec![5u8; 4096]).unwrap();

        let roots = AiModelRoots {
            ollama_models: Some(ollama.clone()),
            huggingface_hub: Some(base.join("hf").join("hub")),
            lm_studio_models: vec![lms],
            comfyui_models: Some(comfy),
            ..Default::default()
        };
        let before = files(&base);
        let rep = scan_ai_hub(&roots, &jan_model_roots(Some(&base), None));

        let by = |rt: &str| {
            rep.models
                .iter()
                .filter(|m| m.runtime == rt)
                .collect::<Vec<_>>()
        };
        let o = by("ollama");
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].name, "llama3:8b-q4_K_M");
        assert_eq!(o[0].quantization, "Q4_K_M");
        assert!(o[0].manifest_managed);
        assert_eq!(
            o[0].remove_command.as_deref(),
            Some("ollama rm llama3:8b-q4_K_M")
        );
        assert!(o[0].duplicate_group.is_some());
        assert_eq!(by("lm_studio")[0].duplicate_group, o[0].duplicate_group);
        assert_eq!(rep.duplicate_waste_bytes, weights.len() as u64);
        assert_eq!(
            by("comfyui").len(),
            1,
            "only checkpoints/loras/controlnet/vae are scanned"
        );
        assert_eq!(by("comfyui")[0].category, "lora");
        assert_eq!(by("jan").len(), 1);
        assert_eq!(by("huggingface")[0].name, "org/repo");
        assert!(rep.models.iter().all(|m| m.risk == "advanced"));
        assert!(rep
            .models
            .iter()
            .filter(|m| m.runtime != "ollama")
            .all(|m| !m.manifest_managed && m.remove_command.is_none()));
        assert_eq!(
            before,
            files(&base),
            "read-only: nothing created, modified or removed"
        );
        assert_eq!(
            fs::read(base.join(".ollama").join("id_ed25519")).unwrap(),
            b"PRIVATE KEY"
        );

        // Same bytes inside ONE runtime are not a cross-runtime duplicate.
        fs::write(
            base.join("jan").join("models").join("copy.gguf"),
            vec![3u8; 3_000_000],
        )
        .unwrap();
        let rep = scan_ai_hub(
            &AiModelRoots::default(),
            &jan_model_roots(Some(&base), None),
        );
        assert_eq!(rep.models.len(), 2);
        assert_eq!(rep.duplicate_waste_bytes, 0);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn ai_hygiene_respects_min_age_and_defers_deep_hash_when_disabled() {
        let base = std::env::temp_dir().join(format!(
            "atlas_a10_b06_ai_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let lms = base.join("lmstudio");
        fs::create_dir_all(&lms).unwrap();
        let payload = vec![0x5Au8; 200_000];
        fs::write(lms.join("a.gguf"), &payload).unwrap();
        fs::write(lms.join("b.gguf"), &payload).unwrap();

        let roots = AiModelRoots {
            lm_studio_models: vec![lms],
            ..Default::default()
        };

        // B06: verify_duplicates=false skips expensive full-file weight hashing on ordinary scans.
        let mut nid = 1;
        let fast = scan_ai_model_hygiene_with_options(
            &roots,
            now_unix_secs(),
            0,
            Some(&base),
            false,
            &mut nid,
        );
        assert!(fast.is_empty());

        // B06 + HashCache: verify_duplicates=true finds the duplicate and populates hash_cache.bin.
        let mut nid2 = 1;
        let full = scan_ai_model_hygiene_with_options(
            &roots,
            now_unix_secs(),
            0,
            Some(&base),
            true,
            &mut nid2,
        );
        assert_eq!(full.len(), 1);
        assert!(crate::scanner::hash_cache::HashCache::cache_path(&base).is_file());

        // A10: min_age_days=30 filters out brand-new duplicate weights.
        let mut nid3 = 1;
        let aged = scan_ai_model_hygiene_with_options(
            &roots,
            now_unix_secs(),
            30,
            Some(&base),
            true,
            &mut nid3,
        );
        assert!(aged.is_empty());
        let _ = fs::remove_dir_all(&base);
    }
}

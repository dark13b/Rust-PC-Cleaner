use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, dir_stats_bounded, metadata_age_and_last_used,
    now_unix_secs, unix_secs_to_rfc3339, CleanerItem, CleanerOptions, CleanerScanReport,
};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, File};
use std::io::Read;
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
    let roots = AiModelRoots::from_env();
    let mut items = scan_ai_model_hygiene(&roots);
    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items
        .iter()
        .filter(|i| !i.info_only)
        .map(|i| i.size_bytes)
        .sum();
    CleanerScanReport {
        cleaner: "ai_hygiene".to_string(),
        min_age_days: opts.min_age_days.unwrap_or(0),
        scanned_roots: Vec::new(),
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            "Cross-runtime duplicate GGUF/safetensors weights enforce keep-at-least-one (primary copy is never flagged)."
                .to_string(),
            "Ollama orphaned blobs are detected by cross-checking manifests/ against blobs/."
                .to_string(),
        ],
    }
}

/// Streams a file in 256 KiB chunks to compute its BLAKE3 hex digest with O(1) RAM.
pub fn hash_file_blake3(path: &Path) -> Option<String> {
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
    Some(hasher.finalize().to_hex().to_string())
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
    scan_ai_model_hygiene_with_now(roots, now_unix_secs(), &mut next_id)
}

fn scan_ai_model_hygiene_with_now(
    roots: &AiModelRoots,
    now_secs: u64,
    next_id: &mut usize,
) -> Vec<CleanerItem> {
    let mut items = Vec::new();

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
                            // Require >= 24h unmodified before flagging an Ollama blob as orphaned
                            // so blobs currently being downloaded by `ollama pull` are never flagged (SYS-12).
                            let elapsed_secs =
                                mt_opt.map(|m| now_secs.saturating_sub(m)).unwrap_or(0);
                            if elapsed_secs < OLLAMA_ORPHAN_MIN_AGE_SECS {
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

    // 2. Stale Hugging Face .incomplete partial downloads (> 24h unmodified)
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
                        if elapsed_secs >= HF_INCOMPLETE_MIN_AGE_SECS {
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

    let mut by_hash: HashMap<String, Vec<WeightCandidate<'_>>> = HashMap::new();
    for (_sz, candidates) in by_size {
        if candidates.len() < 2 {
            continue;
        }
        for cand in candidates {
            if let Some(digest) = hash_file_blake3(&cand.path) {
                by_hash.entry(digest).or_default().push(cand);
            }
        }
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

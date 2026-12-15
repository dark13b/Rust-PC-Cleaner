use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, dir_stats_bounded, metadata_age_and_last_used,
    now_unix_secs, unix_secs_to_rfc3339, CleanerItem, CleanerOptions, CleanerScanReport,
};
use std::env;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub const DEFAULT_AI_MODEL_MIN_AGE_DAYS: u64 = 30;
const MAX_MODEL_WALK_ENTRIES: usize = 50_000;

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
                push_model_item(
                    items,
                    "AI-OLLAMA",
                    next_id,
                    "ollama",
                    format!("ollama:{}", fname),
                    &p,
                    sz,
                    age_days,
                    last_used,
                    false,
                    "Ollama cached model blob (config in ~/.ollama/ untouched)".to_string(),
                );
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

/// Scans flat/nested model files or top-level model folders (LM Studio, ComfyUI, Torch Hub, Whisper).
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
            scan_generic_model_dir(
                p,
                "comfyui",
                "AI-COMFY",
                "ComfyUI",
                min_age_days,
                now_secs,
                &mut items,
                &mut next_id,
            );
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
    let total_cleanable_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();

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

/// Top-level AI model cache scan honoring `OLLAMA_MODELS`, `HF_HOME`, `TORCH_HOME`, `COMFYUI_MODELS`.
pub fn scan_ai_models(opts: &CleanerOptions) -> CleanerScanReport {
    let min_age_days = opts.min_age_days.unwrap_or(DEFAULT_AI_MODEL_MIN_AGE_DAYS);
    let roots = AiModelRoots::from_env();
    scan_ai_models_with_roots(&roots, min_age_days)
}

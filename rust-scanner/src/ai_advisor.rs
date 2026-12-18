//! Optional Bring-Your-Own LLM API Advisor (#61):
//! - Strictly opt-in and disabled by default (`enabled: false`). Zero outbound network calls
//!   ever occur unless explicitly enabled and confirmed by the user.
//! - Supports local Ollama, OpenAI-compatible APIs, Google Gemini, and Anthropic Claude.
//! - Encrypts API keys at rest with Windows DPAPI (`CryptProtectData`) on Windows; never
//!   writes plaintext keys to `settings.json`, logs, or HTTP responses.
//! - Read-only advisory mode only: builds an exact metadata payload preview (names, sizes,
//!   extensions, ages — never file contents) and outputs read-only dry-run suggestions.

use crate::paths::{atomic_write_json, safe_read_json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const AI_CONFIG_FILENAME: &str = "ai_config.json";
const AI_KEY_FILENAME: &str = "ai_key.dpapi";
const MAX_PREVIEW_ENTRIES: usize = 80;

const READONLY_SYSTEM_PROMPT: &str = "You are ATLAS Storage Advisor (strictly read-only). \
Explain what the listed folders/files are and suggest a safe, dry-run cleanup or organization plan. \
Never assume files will be auto-deleted; mark uncertain items as 'review' and warn about source code, \
databases, credentials, or personal documents.";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LlmProvider {
    Ollama,
    OpenaiCompatible,
    Gemini,
    Claude,
}

impl LlmProvider {
    pub fn default_endpoint(&self) -> &'static str {
        match self {
            Self::Ollama => "http://127.0.0.1:11434/api/chat",
            Self::OpenaiCompatible => "https://api.openai.com/v1/chat/completions",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta/models",
            Self::Claude => "https://api.anthropic.com/v1/messages",
        }
    }

    pub fn default_model(&self) -> &'static str {
        match self {
            Self::Ollama => "llama3.2",
            Self::OpenaiCompatible => "gpt-4o-mini",
            Self::Gemini => "gemini-2.0-flash",
            Self::Claude => "claude-3-5-haiku-latest",
        }
    }

    pub fn requires_api_key(&self) -> bool {
        !matches!(self, Self::Ollama)
    }
}

/// Persisted non-secret BYO-LLM configuration. API keys are NEVER stored in this struct.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiConfig {
    #[serde(default)]
    pub enabled: bool,
    pub provider: LlmProvider,
    pub endpoint: String,
    pub model: String,
    #[serde(default)]
    pub has_api_key: bool,
    #[serde(default)]
    pub key_hint: Option<String>,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: LlmProvider::Ollama,
            endpoint: LlmProvider::Ollama.default_endpoint().to_string(),
            model: LlmProvider::Ollama.default_model().to_string(),
            has_api_key: false,
            key_hint: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct AiConfigUpdate {
    pub enabled: bool,
    pub provider: LlmProvider,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Optional new API key; if `Some("")`, clears the stored key. If `None`, keeps existing key.
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MetadataPreviewItem {
    pub name: String,
    pub kind: String,
    pub size_bytes: u64,
    pub extension: Option<String>,
    pub age_days: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MetadataPreview {
    pub target_count: usize,
    pub item_count: usize,
    pub contains_file_contents: bool,
    pub items: Vec<MetadataPreviewItem>,
    pub prompt_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAnalyzeResponse {
    pub read_only: bool,
    pub provider: LlmProvider,
    pub model: String,
    pub advisory: String,
    pub metadata_item_count: usize,
}

/// Validates that an LLM endpoint URL uses `https://` (or `http://` strictly for exact loopback
/// hosts `127.0.0.1`, `localhost`, `[::1]`), with no userinfo (`@`), whitespace, or control chars.
pub fn validate_endpoint_url(url: &str, provider: LlmProvider) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Ok(provider.default_endpoint().to_string());
    }
    if trimmed
        .chars()
        .any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return Err("Endpoint URL must not contain whitespace or control characters".to_string());
    }

    let lower = trimmed.to_ascii_lowercase();
    let (is_https, rest) = if let Some(r) = lower.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = lower.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(
            "Endpoint must use https:// (or http:// only for local loopback endpoints)".to_string(),
        );
    };

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return Err("Endpoint URL has an invalid or disallowed authority".to_string());
    }

    if is_https {
        return Ok(trimmed.to_string());
    }

    // Plaintext HTTP is restricted strictly to exact loopback hosts (optional valid :port).
    let (host, port_opt) = if let Some(after_v6) = authority.strip_prefix("[::1]") {
        if after_v6.is_empty() {
            ("[::1]", None)
        } else if let Some(p) = after_v6.strip_prefix(':') {
            ("[::1]", Some(p))
        } else {
            return Err("Invalid IPv6 loopback authority".to_string());
        }
    } else if let Some((h, p)) = authority.split_once(':') {
        (h, Some(p))
    } else {
        (authority, None)
    };

    let is_loopback_host = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
    if !is_loopback_host {
        return Err(
            "Plaintext http:// is only allowed for exact loopback hosts (127.0.0.1, localhost, [::1])"
                .to_string(),
        );
    }
    if let Some(port_str) = port_opt {
        let valid_port = !port_str.is_empty()
            && port_str.bytes().all(|b| b.is_ascii_digit())
            && port_str.parse::<u16>().map(|p| p > 0).unwrap_or(false);
        if !valid_port {
            return Err("Endpoint URL has an invalid port number".to_string());
        }
    }

    Ok(trimmed.to_string())
}

fn mask_key_hint(key: &str) -> Option<String> {
    let trimmed = key.trim();
    if trimmed.len() < 4 {
        return None;
    }
    let suffix = &trimmed[trimmed.len() - 4..];
    Some(format!("...{}", suffix))
}

fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join(AI_CONFIG_FILENAME)
}

fn key_path(data_dir: &Path) -> PathBuf {
    data_dir.join(AI_KEY_FILENAME)
}

// ============================================================================
// Secure API Key Storage (Windows DPAPI / Unix 0600 file)
// ============================================================================

#[cfg(target_os = "windows")]
fn protect_secret(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plaintext.len() as u32,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err("Windows DPAPI CryptProtectData failed".to_string());
    }
    let encrypted =
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as *mut core::ffi::c_void);
    }
    Ok(encrypted)
}

#[cfg(target_os = "windows")]
fn unprotect_secret(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: ciphertext.len() as u32,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err("Windows DPAPI CryptUnprotectData failed".to_string());
    }
    let plain =
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as *mut core::ffi::c_void);
    }
    Ok(plain)
}

#[cfg(not(target_os = "windows"))]
fn protect_secret(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    Ok(plaintext.to_vec())
}

#[cfg(not(target_os = "windows"))]
fn unprotect_secret(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    Ok(ciphertext.to_vec())
}

pub fn store_api_key(data_dir: &Path, api_key: &str) -> Result<(), String> {
    let trimmed = api_key.trim();
    let path = key_path(data_dir);
    if trimmed.is_empty() {
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        return Ok(());
    }
    if trimmed.chars().any(|c| c.is_ascii_control()) {
        return Err("API key must not contain newline or control characters".to_string());
    }
    fs::create_dir_all(data_dir).map_err(|e| format!("Failed to create data dir: {}", e))?;
    let protected = protect_secret(trimmed.as_bytes())?;
    fs::write(&path, &protected)
        .map_err(|e| format!("Failed to write protected API key: {}", e))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn load_api_key(data_dir: &Path) -> Result<Option<String>, String> {
    let path = key_path(data_dir);
    if !path.exists() {
        if let Ok(env_key) = std::env::var("ATLAS_LLM_API_KEY") {
            let trimmed = env_key.trim().to_string();
            if !trimmed.is_empty() {
                return Ok(Some(trimmed));
            }
        }
        return Ok(None);
    }
    let bytes = fs::read(&path).map_err(|e| format!("Failed to read protected API key: {}", e))?;
    let plain = unprotect_secret(&bytes)?;
    let key =
        String::from_utf8(plain).map_err(|_| "Decrypted API key is not valid UTF-8".to_string())?;
    Ok(Some(key))
}

pub fn load_ai_config(data_dir: &Path) -> AiConfig {
    let Some(val) = safe_read_json(&config_path(data_dir)) else {
        return AiConfig::default();
    };
    let mut cfg: AiConfig = serde_json::from_value(val).unwrap_or_default();
    cfg.has_api_key = key_path(data_dir).exists() || std::env::var("ATLAS_LLM_API_KEY").is_ok();
    cfg
}

pub fn save_ai_config(data_dir: &Path, update: &AiConfigUpdate) -> Result<AiConfig, String> {
    let endpoint =
        validate_endpoint_url(update.endpoint.as_deref().unwrap_or(""), update.provider)?;
    let model = update
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| update.provider.default_model())
        .to_string();

    let existing = load_ai_config(data_dir);
    let mut key_hint = existing.key_hint;

    if let Some(ref raw_key) = update.api_key {
        store_api_key(data_dir, raw_key)?;
        key_hint = mask_key_hint(raw_key);
    }

    let has_api_key = key_path(data_dir).exists() || std::env::var("ATLAS_LLM_API_KEY").is_ok();
    let cfg = AiConfig {
        enabled: update.enabled,
        provider: update.provider,
        endpoint,
        model,
        has_api_key,
        key_hint: if has_api_key { key_hint } else { None },
    };

    let val = serde_json::to_value(&cfg).map_err(|e| format!("Serialize AI config: {}", e))?;
    atomic_write_json(&config_path(data_dir), &val)
        .map_err(|e| format!("Write ai_config.json: {}", e))?;
    Ok(cfg)
}

// ============================================================================
// Privacy-First Metadata Preview (Never Reads File Contents)
// ============================================================================

fn is_sensitive_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".env"
        || lower.starts_with(".env.")
        || lower.contains("id_rsa")
        || lower.contains("id_ed25519")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".kdbx")
}

/// Builds an exact, user-inspectable metadata-only payload for the selected paths.
/// Never reads file contents; redacts sensitive secret filenames.
pub fn build_metadata_preview(targets: &[String], question: Option<&str>) -> MetadataPreview {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut items = Vec::new();

    for raw in targets {
        if items.len() >= MAX_PREVIEW_ENTRIES {
            break;
        }
        let p = Path::new(raw);
        let Ok(meta) = fs::symlink_metadata(p) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(raw)
            .to_string();
        if is_sensitive_filename(&name) {
            continue;
        }

        let age_days = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|d| now_secs.saturating_sub(d.as_secs()) / 86_400);

        if meta.is_file() {
            items.push(MetadataPreviewItem {
                name,
                kind: "file".to_string(),
                size_bytes: meta.len(),
                extension: p
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_lowercase),
                age_days,
            });
        } else if meta.is_dir() {
            let (dir_bytes, child_count) = crate::platform::dir_size_no_follow(p, 4);
            items.push(MetadataPreviewItem {
                name: format!("{}/ ({} files)", name, child_count),
                kind: "dir".to_string(),
                size_bytes: dir_bytes,
                extension: None,
                age_days,
            });
        }
    }

    let user_q = question.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(
        "Explain these items and propose a safe read-only cleanup or organization plan.",
    );

    let mut prompt = format!(
        "User request: {}\n\nSelected metadata (no file contents):\n",
        user_q
    );
    for it in &items {
        let mb = (it.size_bytes as f64) / 1_048_576.0;
        let age = it
            .age_days
            .map(|d| format!("{}d old", d))
            .unwrap_or_else(|| "age unknown".to_string());
        prompt.push_str(&format!(
            "- [{}] {} ({:.2} MB, {})\n",
            it.kind, it.name, mb, age
        ));
    }

    MetadataPreview {
        target_count: targets.len(),
        item_count: items.len(),
        contains_file_contents: false,
        items,
        prompt_text: prompt,
    }
}

pub type ProviderRequestParts = (String, Value, Option<(String, String)>);

/// Formats the provider-specific request URL, JSON body, and auth header name/value.
pub fn build_provider_request(
    cfg: &AiConfig,
    api_key: Option<&str>,
    preview: &MetadataPreview,
) -> Result<ProviderRequestParts, String> {
    match cfg.provider {
        LlmProvider::Ollama => {
            let body = json!({
                "model": cfg.model,
                "stream": false,
                "messages": [
                    { "role": "system", "content": READONLY_SYSTEM_PROMPT },
                    { "role": "user", "content": preview.prompt_text }
                ]
            });
            Ok((cfg.endpoint.clone(), body, None))
        }
        LlmProvider::OpenaiCompatible => {
            let key = api_key
                .ok_or_else(|| "API key required for OpenAI-compatible provider".to_string())?;
            let body = json!({
                "model": cfg.model,
                "temperature": 0.2,
                "messages": [
                    { "role": "system", "content": READONLY_SYSTEM_PROMPT },
                    { "role": "user", "content": preview.prompt_text }
                ]
            });
            Ok((
                cfg.endpoint.clone(),
                body,
                Some(("Authorization".to_string(), format!("Bearer {}", key))),
            ))
        }
        LlmProvider::Gemini => {
            let key = api_key.ok_or_else(|| "API key required for Gemini provider".to_string())?;
            let base = cfg.endpoint.trim_end_matches('/');
            let url = if base.contains(":generateContent") {
                base.to_string()
            } else {
                format!("{}/{}:generateContent", base, cfg.model)
            };
            let body = json!({
                "system_instruction": { "parts": [{ "text": READONLY_SYSTEM_PROMPT }] },
                "contents": [{ "role": "user", "parts": [{ "text": preview.prompt_text }] }]
            });
            Ok((
                url,
                body,
                Some(("x-goog-api-key".to_string(), key.to_string())),
            ))
        }
        LlmProvider::Claude => {
            let key = api_key.ok_or_else(|| "API key required for Claude provider".to_string())?;
            let body = json!({
                "model": cfg.model,
                "max_tokens": 1024,
                "system": READONLY_SYSTEM_PROMPT,
                "messages": [
                    { "role": "user", "content": preview.prompt_text }
                ]
            });
            Ok((
                cfg.endpoint.clone(),
                body,
                Some(("x-api-key".to_string(), key.to_string())),
            ))
        }
    }
}

/// Extracts the assistant text from Ollama, OpenAI-compatible, Gemini, or Claude JSON responses.
pub fn extract_provider_reply(provider: LlmProvider, resp: &Value) -> Result<String, String> {
    let text = match provider {
        LlmProvider::Ollama => resp.pointer("/message/content").and_then(Value::as_str),
        LlmProvider::OpenaiCompatible => resp
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str),
        LlmProvider::Gemini => resp
            .pointer("/candidates/0/content/parts/0/text")
            .and_then(Value::as_str),
        LlmProvider::Claude => resp.pointer("/content/0/text").and_then(Value::as_str),
    };
    text.map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "LLM provider returned an empty or unrecognized response".to_string())
}

/// A preview binds the exact outbound body and destination to the selected
/// inputs. No credentials or filenames are kept in the server's ticket cache.
pub(crate) struct PreviewConsent {
    digest: blake3::Hash,
    issued: std::time::Instant,
}

impl PreviewConsent {
    pub(crate) fn expired(&self) -> bool {
        self.issued.elapsed() >= std::time::Duration::from_secs(900)
    }

    fn matches(&self, current: &Self) -> bool {
        !self.expired() && self.digest == current.digest
    }
}

fn bind_preview(
    cfg: &AiConfig,
    targets: &[String],
    preview: &MetadataPreview,
) -> Result<(Value, PreviewConsent), String> {
    // Only the ignored auth header depends on a credential. Never load one on preview.
    let (url, body, _) = build_provider_request(cfg, Some(""), preview)?;
    let bytes = serde_json::to_vec(&(cfg.provider, &cfg.model, &url, &body, targets, preview))
        .map_err(|e| e.to_string())?;
    let consent = PreviewConsent {
        digest: blake3::hash(&bytes),
        issued: std::time::Instant::now(),
    };
    Ok((
        json!({"provider":cfg.provider,"model":cfg.model,"destination":url,"body":body}),
        consent,
    ))
}

pub(crate) fn prepare_review(
    data_dir: &Path,
    targets: &[String],
    question: Option<&str>,
) -> Result<(Value, PreviewConsent), String> {
    let cfg = load_ai_config(data_dir);
    let preview = build_metadata_preview(targets, question);
    let (request, consent) = bind_preview(&cfg, targets, &preview)?;
    let mut response = serde_json::to_value(preview).map_err(|e| e.to_string())?;
    response["outbound"] = request;
    Ok((response, consent))
}

#[cfg(test)]
mod approval_tests {
    use super::*;

    #[test]
    fn approval_tracks_destination_body_selection_and_deadline() {
        let mut cfg = AiConfig::default();
        let mut p = build_metadata_preview(&[], Some("one"));
        let (view, mut first) = bind_preview(&cfg, &[], &p).unwrap();
        assert!(first.matches(&bind_preview(&cfg, &[], &p).unwrap().1));
        assert!(view.get("headers").is_none());
        assert!(!first.matches(&bind_preview(&cfg, &["other".into()], &p).unwrap().1));
        cfg.model.push('2');
        assert!(!first.matches(&bind_preview(&cfg, &[], &p).unwrap().1));
        cfg = AiConfig::default();
        cfg.endpoint.push('/');
        assert!(!first.matches(&bind_preview(&cfg, &[], &p).unwrap().1));
        cfg = AiConfig::default();
        p.prompt_text.push('!');
        assert!(!first.matches(&bind_preview(&cfg, &[], &p).unwrap().1));
        first.issued -= std::time::Duration::from_secs(900);
        assert!(!first.matches(&first));
    }
}

/// Executes a strictly opt-in, user-confirmed read-only advisory request.
/// Refuses immediately with zero network activity if `enabled == false` or `confirmed_preview == false`.
pub(crate) fn analyze_with_llm(
    data_dir: &Path,
    targets: &[String],
    question: Option<&str>,
    confirmed_preview: bool,
    consent: Option<PreviewConsent>,
) -> Result<AiAnalyzeResponse, String> {
    let cfg = load_ai_config(data_dir);
    if !cfg.enabled {
        return Err(
            "BYO-LLM assistant is disabled (strictly opt-in). Enable it in Settings first."
                .to_string(),
        );
    }
    if !confirmed_preview {
        return Err(
            "Metadata payload preview must be explicitly confirmed (`confirmed_preview: true`) before sending."
                .to_string(),
        );
    }

    let preview = build_metadata_preview(targets, question);
    if preview.item_count == 0 {
        return Err("No readable non-sensitive items found in selection".to_string());
    }

    let (_, current) = bind_preview(&cfg, targets, &preview)?;
    if !consent.is_some_and(|c| c.matches(&current)) {
        return Err("Review the current payload and destination again".into());
    }
    let api_key = if cfg.provider.requires_api_key() {
        load_api_key(data_dir)?
    } else {
        None
    };

    let (url, body, auth_header) = build_provider_request(&cfg, api_key.as_deref(), &preview)?;
    let raw_json = send_json_post_via_stdin(&url, &body, auth_header, cfg.provider)?;
    let parsed: Value = serde_json::from_str(&raw_json)
        .map_err(|e| format!("Failed to parse provider JSON response: {}", e))?;
    let advisory = extract_provider_reply(cfg.provider, &parsed)?;

    Ok(AiAnalyzeResponse {
        read_only: true,
        provider: cfg.provider,
        model: cfg.model,
        advisory,
        metadata_item_count: preview.item_count,
    })
}

/// Sends an HTTPS/HTTP JSON POST without ever placing API keys in CLI arguments or temp files.
/// Payload + auth header are streamed exclusively via stdin to the OS HTTP client.
fn send_json_post_via_stdin(
    url: &str,
    body: &Value,
    auth_header: Option<(String, String)>,
    provider: LlmProvider,
) -> Result<String, String> {
    if url
        .chars()
        .any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return Err("Refusing to send request to URL containing control characters".to_string());
    }
    if let Some((ref k, ref v)) = auth_header {
        if k.chars().any(|c| c.is_ascii_control()) || v.chars().any(|c| c.is_ascii_control()) {
            return Err("Refusing to send header containing control characters".to_string());
        }
    }
    let envelope = json!({
        "url": url,
        "auth_name": auth_header.as_ref().map(|(k, _)| k.as_str()),
        "auth_value": auth_header.as_ref().map(|(_, v)| v.as_str()),
        "anthropic_version": if matches!(provider, LlmProvider::Claude) { Some("2023-06-01") } else { None },
        "body": serde_json::to_string(body).map_err(|e| format!("Serialize body: {}", e))?,
    });
    let stdin_bytes =
        serde_json::to_vec(&envelope).map_err(|e| format!("Serialize request: {}", e))?;

    #[cfg(target_os = "windows")]
    {
        use std::io::Write;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let ps = r#"
$ErrorActionPreference = 'Stop'
$req = [Console]::In.ReadToEnd() | ConvertFrom-Json
$headers = @{ 'Content-Type' = 'application/json' }
if ($req.auth_name -and $req.auth_value) { $headers[$req.auth_name] = $req.auth_value }
if ($req.anthropic_version) { $headers['anthropic-version'] = $req.anthropic_version }
$resp = Invoke-WebRequest -UseBasicParsing -Method Post -Uri $req.url -Headers $headers -Body $req.body -TimeoutSec 30
[Console]::Out.Write($resp.Content)
"#;
        let mut child = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", ps])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed to launch HTTP client: {}", e))?;

        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&stdin_bytes);
        }
        let output = child
            .wait_with_output()
            .map_err(|e| format!("HTTP request failed: {}", e))?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(format!("LLM request failed: {}", err.trim()));
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }

    #[cfg(not(target_os = "windows"))]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let mut curl_cfg = format!(
            "url = \"{}\"\nrequest = \"POST\"\nheader = \"Content-Type: application/json\"\nmax-time = 30\n",
            url.replace('"', "\\\"")
        );
        if let Some((k, v)) = auth_header {
            curl_cfg.push_str(&format!(
                "header = \"{}: {}\"\n",
                k.replace('"', ""),
                v.replace('"', "\\\"")
            ));
        }
        if matches!(provider, LlmProvider::Claude) {
            curl_cfg.push_str("header = \"anthropic-version: 2023-06-01\"\n");
        }
        let body_str = serde_json::to_string(body).map_err(|e| e.to_string())?;
        curl_cfg.push_str(&format!(
            "data-raw = \"{}\"\n",
            body_str.replace('\\', "\\\\").replace('"', "\\\"")
        ));
        let _ = stdin_bytes;

        let mut child = Command::new("curl")
            .args(["-sS", "--fail-with-body", "-K", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to launch curl: {}", e))?;

        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(curl_cfg.as_bytes());
        }
        let output = child
            .wait_with_output()
            .map_err(|e| format!("curl request failed: {}", e))?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(format!("LLM request failed: {}", err.trim()));
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_temp(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "atlas_ai_test_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn disabled_by_default_and_blocks_network_without_opt_in() {
        let dir = make_temp("disabled");
        let cfg = load_ai_config(&dir);
        assert!(!cfg.enabled);
        let err = analyze_with_llm(&dir, &[], None, true, None).unwrap_err();
        assert!(err.contains("disabled"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dpapi_secret_storage_never_writes_plaintext_to_config() {
        let dir = make_temp("dpapi");
        let saved = save_ai_config(
            &dir,
            &AiConfigUpdate {
                enabled: true,
                provider: LlmProvider::OpenaiCompatible,
                endpoint: None,
                model: Some("gpt-4o-mini".to_string()),
                api_key: Some("sk-test-super-secret-9876".to_string()),
            },
        )
        .unwrap();
        assert!(saved.has_api_key);
        assert_eq!(saved.key_hint.as_deref(), Some("...9876"));

        let config_raw = fs::read_to_string(config_path(&dir)).unwrap();
        assert!(!config_raw.contains("sk-test-super-secret-9876"));

        let loaded_key = load_api_key(&dir).unwrap();
        assert_eq!(loaded_key.as_deref(), Some("sk-test-super-secret-9876"));

        // Must refuse if preview is not confirmed
        let err = analyze_with_llm(&dir, &[], None, false, None).unwrap_err();
        assert!(err.contains("confirmed_preview"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn metadata_preview_excludes_sensitive_files_and_contents() {
        let dir = make_temp("preview");
        let normal = dir.join("old_build.log");
        let env_file = dir.join(".env");
        fs::write(&normal, b"SUPER_SECRET_CONTENT_NEVER_READ").unwrap();
        fs::write(&env_file, b"API_KEY=12345").unwrap();

        let preview = build_metadata_preview(
            &[
                normal.to_string_lossy().to_string(),
                env_file.to_string_lossy().to_string(),
            ],
            Some("Can I clean this?"),
        );
        assert!(!preview.contains_file_contents);
        assert_eq!(preview.item_count, 1);
        assert!(!preview.prompt_text.contains("SUPER_SECRET_CONTENT"));
        assert!(!preview.prompt_text.contains(".env"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn provider_request_and_reply_parsing_all_four_providers() {
        let preview = MetadataPreview {
            target_count: 1,
            item_count: 1,
            contains_file_contents: false,
            items: vec![],
            prompt_text: "test".to_string(),
        };

        for (provider, sample_resp) in [
            (
                LlmProvider::Ollama,
                json!({"message": {"content": "Ollama advice"}}),
            ),
            (
                LlmProvider::OpenaiCompatible,
                json!({"choices": [{"message": {"content": "OpenAI advice"}}]}),
            ),
            (
                LlmProvider::Gemini,
                json!({"candidates": [{"content": {"parts": [{"text": "Gemini advice"}]}}]}),
            ),
            (
                LlmProvider::Claude,
                json!({"content": [{"text": "Claude advice"}]}),
            ),
        ] {
            let cfg = AiConfig {
                enabled: true,
                provider,
                endpoint: provider.default_endpoint().to_string(),
                model: provider.default_model().to_string(),
                has_api_key: true,
                key_hint: Some("...1234".to_string()),
            };
            let (url, _body, auth) =
                build_provider_request(&cfg, Some("key-1234"), &preview).unwrap();
            assert!(!url.is_empty());
            assert_eq!(auth.is_some(), provider.requires_api_key());
            let reply = extract_provider_reply(provider, &sample_resp).unwrap();
            assert!(reply.contains("advice"));
        }
    }

    #[test]
    fn endpoint_url_and_api_key_reject_bypasses_and_control_chars() {
        // Valid endpoints
        assert!(
            validate_endpoint_url("http://127.0.0.1:11434/api/chat", LlmProvider::Ollama).is_ok()
        );
        assert!(
            validate_endpoint_url("http://localhost:11434/api/chat", LlmProvider::Ollama).is_ok()
        );
        assert!(validate_endpoint_url("http://[::1]:11434/api/chat", LlmProvider::Ollama).is_ok());
        assert!(validate_endpoint_url(
            "https://api.openai.com/v1/chat/completions",
            LlmProvider::OpenaiCompatible
        )
        .is_ok());

        // Bypass & injection attempts must be rejected
        assert!(
            validate_endpoint_url("http://localhost.evil.com/api", LlmProvider::Ollama).is_err()
        );
        assert!(
            validate_endpoint_url("http://localhost@evil.com/api", LlmProvider::Ollama).is_err()
        );
        assert!(
            validate_endpoint_url("http://127.0.0.1.evil.com/api", LlmProvider::Ollama).is_err()
        );
        assert!(
            validate_endpoint_url("http://127.0.0.1:@evil.com/api", LlmProvider::Ollama).is_err()
        );
        assert!(validate_endpoint_url(
            "https://user@api.openai.com/v1",
            LlmProvider::OpenaiCompatible
        )
        .is_err());
        assert!(validate_endpoint_url(
            "https://api.openai.com/v1\nheader = evil",
            LlmProvider::OpenaiCompatible
        )
        .is_err());

        let dir = make_temp("badkey");
        assert!(store_api_key(&dir, "sk-valid\ninjected-line").is_err());
        assert!(store_api_key(&dir, "sk-valid\r\nX-Evil: 1").is_err());
        assert!(store_api_key(&dir, "sk-valid\0null").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}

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

/// Validates an LLM model identifier so it cannot inject path segments, query strings,
/// fragments, or control characters into provider endpoints (e.g. Gemini URL interpolation).
pub fn validate_model_name(model: &str) -> Result<String, String> {
    let trimmed = model.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("Model name must be between 1 and 128 characters".to_string());
    }
    if trimmed.contains("..") {
        return Err("Model name must not contain path traversal sequences ('..')".to_string());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err(
            "Model name may only contain ASCII letters, digits, '.', '_', ':', and '-'".to_string(),
        );
    }
    Ok(trimmed.to_string())
}

fn parse_authority_host_port(authority: &str) -> Result<(&str, Option<&str>), String> {
    if authority.starts_with('[') {
        let Some(end_bracket) = authority.find(']') else {
            return Err("Endpoint URL has an unclosed IPv6 host bracket".to_string());
        };
        let host = &authority[..=end_bracket];
        let after = &authority[end_bracket + 1..];
        if after.is_empty() {
            Ok((host, None))
        } else if let Some(port) = after.strip_prefix(':') {
            Ok((host, Some(port)))
        } else {
            Err("Endpoint URL has an invalid IPv6 authority".to_string())
        }
    } else if let Some((h, p)) = authority.split_once(':') {
        if h.is_empty() || p.contains(':') {
            return Err("Endpoint URL has an invalid host:port authority".to_string());
        }
        Ok((h, Some(p)))
    } else {
        Ok((authority, None))
    }
}

fn is_disallowed_remote_ip(host: &str) -> bool {
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if unbracketed == "metadata.google.internal" {
        return true;
    }
    // Reject single-integer / hex IP obfuscations (e.g. 2852039166 or 0xa9fea9fe).
    if !unbracketed.contains('.')
        && !unbracketed.contains(':')
        && (unbracketed.bytes().all(|b| b.is_ascii_digit())
            || unbracketed
                .strip_prefix("0x")
                .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())))
    {
        return true;
    }
    let Ok(ip) = unbracketed.parse::<std::net::IpAddr>() else {
        return false;
    };
    let is_bad_v4 = |v4: std::net::Ipv4Addr| {
        v4.is_private()
            || v4.is_link_local()
            || v4.is_unspecified()
            || v4.is_broadcast()
            || v4.is_multicast()
            || v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64 // CGNAT 100.64.0.0/10
    };
    match ip {
        std::net::IpAddr::V4(v4) => is_bad_v4(v4),
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_bad_v4(mapped);
            }
            let seg0 = v6.segments()[0];
            v6.is_unspecified()
                || v6.is_multicast()
                || (seg0 & 0xfe00) == 0xfc00 // unique-local fc00::/7
                || (seg0 & 0xffc0) == 0xfe80 // link-local fe80::/10
        }
    }
}

/// Validates that an LLM endpoint URL uses `https://` (or `http://` strictly for exact loopback
/// hosts `127.0.0.1`, `localhost`, `[::1]`), with no userinfo (`@`), whitespace, or control chars.
/// Enforces official API hosts for Claude and Gemini and blocks private/link-local HTTPS targets.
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

    let (host, port_opt) = parse_authority_host_port(authority)?;
    if let Some(port_str) = port_opt {
        let valid_port = !port_str.is_empty()
            && port_str.bytes().all(|b| b.is_ascii_digit())
            && port_str.parse::<u16>().map(|p| p > 0).unwrap_or(false);
        if !valid_port {
            return Err("Endpoint URL has an invalid port number".to_string());
        }
    }

    if is_https {
        match provider {
            LlmProvider::Claude if host != "api.anthropic.com" => {
                return Err(
                    "Claude endpoints must use the official host 'api.anthropic.com'".to_string(),
                );
            }
            LlmProvider::Gemini if host != "generativelanguage.googleapis.com" => {
                return Err(
                    "Gemini endpoints must use the official host 'generativelanguage.googleapis.com'"
                        .to_string(),
                );
            }
            _ => {}
        }
        if is_disallowed_remote_ip(host) {
            return Err(
                "Endpoint URL must not target private, link-local, or metadata IP addresses"
                    .to_string(),
            );
        }
        return Ok(trimmed.to_string());
    }

    // Plaintext HTTP is never allowed for official hosted providers (Claude/Gemini).
    if matches!(provider, LlmProvider::Claude | LlmProvider::Gemini) {
        return Err("Hosted providers (Claude/Gemini) require https:// endpoints".to_string());
    }

    // Plaintext HTTP is restricted strictly to exact loopback hosts (optional valid :port).
    let is_loopback_host = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
    if !is_loopback_host {
        return Err(
            "Plaintext http:// is only allowed for exact loopback hosts (127.0.0.1, localhost, [::1])"
                .to_string(),
        );
    }

    Ok(trimmed.to_string())
}

fn mask_key_hint(key: &str) -> Option<String> {
    let trimmed = key.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() < 4 {
        return None;
    }
    let suffix: String = chars[chars.len() - 4..].iter().collect();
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
const DPAPI_APP_ENTROPY: &[u8] = b"ATLAS-BYO-LLM-KEY-V1";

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
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: DPAPI_APP_ENTROPY.len() as u32,
        pbData: DPAPI_APP_ENTROPY.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            std::ptr::null(),
            &entropy_blob,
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
fn unprotect_secret_with_entropy(
    ciphertext: &[u8],
    entropy: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: ciphertext.len() as u32,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let entropy_blob = entropy.map(|e| CRYPT_INTEGER_BLOB {
        cbData: e.len() as u32,
        pbData: e.as_ptr() as *mut u8,
    });
    let entropy_ptr = entropy_blob
        .as_ref()
        .map(|b| b as *const CRYPT_INTEGER_BLOB)
        .unwrap_or(std::ptr::null());
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            entropy_ptr,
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

#[cfg(target_os = "windows")]
fn unprotect_secret(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    // Prefer app-scoped entropy, falling back to null entropy only for legacy blobs.
    unprotect_secret_with_entropy(ciphertext, Some(DPAPI_APP_ENTROPY))
        .or_else(|_| unprotect_secret_with_entropy(ciphertext, None))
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

    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("Failed to open protected API key file: {}", e))?;
        f.write_all(&protected)
            .map_err(|e| format!("Failed to write protected API key: {}", e))?;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        fs::write(&path, &protected)
            .map_err(|e| format!("Failed to write protected API key: {}", e))?;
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
    let model = match update
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(m) => validate_model_name(m)?,
        None => update.provider.default_model().to_string(),
    };

    let existing = load_ai_config(data_dir);
    let mut key_hint = existing.key_hint;

    if let Some(ref raw_key) = update.api_key {
        store_api_key(data_dir, raw_key)?;
        key_hint = mask_key_hint(raw_key);
    } else if existing.endpoint != endpoint || existing.provider != update.provider {
        // Security (SYS-10): never silently forward a previously stored API key to a
        // newly changed endpoint or provider; require re-entry when redirecting.
        store_api_key(data_dir, "")?;
        key_hint = None;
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
    let validated_endpoint = validate_endpoint_url(&cfg.endpoint, cfg.provider)?;
    let validated_model = validate_model_name(&cfg.model)?;
    match cfg.provider {
        LlmProvider::Ollama => {
            let body = json!({
                "model": validated_model,
                "stream": false,
                "messages": [
                    { "role": "system", "content": READONLY_SYSTEM_PROMPT },
                    { "role": "user", "content": preview.prompt_text }
                ]
            });
            Ok((validated_endpoint, body, None))
        }
        LlmProvider::OpenaiCompatible => {
            let key = api_key
                .ok_or_else(|| "API key required for OpenAI-compatible provider".to_string())?;
            let body = json!({
                "model": validated_model,
                "temperature": 0.2,
                "messages": [
                    { "role": "system", "content": READONLY_SYSTEM_PROMPT },
                    { "role": "user", "content": preview.prompt_text }
                ]
            });
            Ok((
                validated_endpoint,
                body,
                Some(("Authorization".to_string(), format!("Bearer {}", key))),
            ))
        }
        LlmProvider::Gemini => {
            let key = api_key.ok_or_else(|| "API key required for Gemini provider".to_string())?;
            let base = validated_endpoint.trim_end_matches('/');
            let url = if base.contains(":generateContent") {
                base.to_string()
            } else {
                format!("{}/{}:generateContent", base, validated_model)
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
                "model": validated_model,
                "max_tokens": 1024,
                "system": READONLY_SYSTEM_PROMPT,
                "messages": [
                    { "role": "user", "content": preview.prompt_text }
                ]
            });
            Ok((
                validated_endpoint,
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
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        use std::time::Duration;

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
        let ps_exe =
            crate::platform::resolve_system32_exe(r"WindowsPowerShell\v1.0\powershell.exe");
        let mut cmd = Command::new(ps_exe);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", ps])
            .creation_flags(CREATE_NO_WINDOW);
        let output = crate::platform::run_command_with_stdin_timeout(
            &mut cmd,
            &stdin_bytes,
            Duration::from_secs(35),
        )?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(format!("LLM request failed: {}", err.trim()));
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }

    #[cfg(not(target_os = "windows"))]
    {
        use std::process::Command;
        use std::time::Duration;

        let escape_curl = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let mut curl_cfg = format!(
            "url = \"{}\"\nrequest = \"POST\"\nheader = \"Content-Type: application/json\"\nmax-time = 30\n",
            escape_curl(url)
        );
        if let Some((k, v)) = auth_header {
            curl_cfg.push_str(&format!(
                "header = \"{}: {}\"\n",
                k.replace(['"', '\\'], ""),
                escape_curl(&v)
            ));
        }
        if matches!(provider, LlmProvider::Claude) {
            curl_cfg.push_str("header = \"anthropic-version: 2023-06-01\"\n");
        }
        let body_str = serde_json::to_string(body).map_err(|e| e.to_string())?;
        curl_cfg.push_str(&format!("data-raw = \"{}\"\n", escape_curl(&body_str)));
        let _ = stdin_bytes;

        let mut cmd = Command::new("curl");
        cmd.args(["-sS", "--fail-with-body", "-K", "-"]);
        let output = crate::platform::run_command_with_stdin_timeout(
            &mut cmd,
            curl_cfg.as_bytes(),
            Duration::from_secs(35),
        )?;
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

    #[test]
    fn sys10_endpoint_change_wipes_key_validates_model_hosts_and_utf8_mask() {
        // Non-ASCII key must never panic in mask_key_hint
        assert_eq!(mask_key_hint("🔑αβγδ"), Some("...αβγδ".to_string()));
        assert_eq!(mask_key_hint("🔑αβ"), None);

        // Model name validation rejects path/query/fragment injection
        assert!(validate_model_name("gemini-2.0-flash").is_ok());
        assert!(validate_model_name("llama3.2:latest").is_ok());
        assert!(validate_model_name("../../evil?x=1").is_err());
        assert!(validate_model_name("model/with/slash").is_err());
        assert!(validate_model_name("model#frag").is_err());
        assert!(validate_model_name("model with space").is_err());

        // Official host pinning for Claude/Gemini and private/metadata IP blocking
        assert!(validate_endpoint_url(
            "https://api.anthropic.com/v1/messages",
            LlmProvider::Claude
        )
        .is_ok());
        assert!(
            validate_endpoint_url("https://evil.example/v1/messages", LlmProvider::Claude).is_err()
        );
        assert!(validate_endpoint_url(
            "https://generativelanguage.googleapis.com/v1beta/models",
            LlmProvider::Gemini
        )
        .is_ok());
        assert!(
            validate_endpoint_url("https://evil.example/v1beta/models", LlmProvider::Gemini)
                .is_err()
        );
        assert!(validate_endpoint_url(
            "https://169.254.169.254/latest/meta-data",
            LlmProvider::OpenaiCompatible
        )
        .is_err());
        assert!(validate_endpoint_url(
            "https://10.0.0.1/v1/chat/completions",
            LlmProvider::OpenaiCompatible
        )
        .is_err());

        // Redirecting endpoint without re-entering api_key wipes the stored key
        let dir = make_temp("wipe_on_redirect");
        let saved = save_ai_config(
            &dir,
            &AiConfigUpdate {
                enabled: true,
                provider: LlmProvider::OpenaiCompatible,
                endpoint: Some("https://api.openai.com/v1/chat/completions".to_string()),
                model: Some("gpt-4o-mini".to_string()),
                api_key: Some("sk-secret-key-4321".to_string()),
            },
        )
        .unwrap();
        assert!(saved.has_api_key);

        let redirected = save_ai_config(
            &dir,
            &AiConfigUpdate {
                enabled: true,
                provider: LlmProvider::OpenaiCompatible,
                endpoint: Some(
                    "https://api.other-provider.example/v1/chat/completions".to_string(),
                ),
                model: Some("gpt-4o-mini".to_string()),
                api_key: None,
            },
        )
        .unwrap();
        assert!(!key_path(&dir).exists());
        assert_eq!(redirected.key_hint, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn space_story_builds_deterministic_plain_language_breakdown() {
        let storage = json!({
            "summary": {
                "total_capacity_bytes": 1_000_000_000_000u64,
                "total_used_bytes": 500_000_000_000u64,
                "categories": [
                    { "id": "apps", "label": "Apps & Games", "bytes": 200_000_000_000u64 },
                    { "id": "media", "label": "Photos & Videos", "bytes": 150_000_000_000u64 },
                    { "id": "dev", "label": "Dev Caches", "bytes": 50_000_000_000u64 }
                ]
            }
        });
        let dups = json!({ "summary": { "reclaimable_bytes": 10_000_000_000u64 } });
        let story = build_space_story(Some(&storage), Some(&dups));
        assert!(story.headline.contains("50%"));
        assert!(!story.summary_sentences.is_empty());
        assert_eq!(story.reclaimable_bytes, 10_000_000_000u64);
        assert!(story.slices.iter().any(|s| s.id == "apps"
            && s.target_page == "applications"
            && (s.pct_of_used - 40.0).abs() < 0.1));
        assert!(story
            .slices
            .iter()
            .any(|s| s.id == "dev" && s.target_page == "cleaners"));

        // Real ATLAS storage.json & duplicates.json schema fallbacks
        let real_storage = json!({
            "summary": { "total_capacity_gb": 500.0, "total_used_gb": 250.0 },
            "category_breakdown": {
                "Videos": { "bytes": 100_000_000_000u64 },
                "Developer": 40_000_000_000u64
            }
        });
        let real_dups = json!({ "summary": { "total_wasted_bytes": 5_000_000_000u64 } });
        let real_story = build_space_story(Some(&real_storage), Some(&real_dups));
        assert!(real_story.total_capacity_bytes > 500_000_000_000);
        assert!(real_story.total_used_bytes > 250_000_000_000);
        assert_eq!(real_story.reclaimable_bytes, 5_000_000_000u64);
        assert!(real_story.slices.iter().all(|s| matches!(
            s.target_page.as_str(),
            "applications" | "storage" | "cleaners" | "duplicates"
        )));
    }

    #[test]
    fn local_ollama_query_rejects_unconfirmed_and_non_loopback() {
        assert!(query_local_ollama_only(
            "http://127.0.0.1:11434/api/chat",
            "llama3.2",
            "hi",
            false
        )
        .is_err());
        assert!(query_local_ollama_only(
            "https://api.openai.com/v1/chat/completions",
            "gpt-4o",
            "hi",
            true
        )
        .is_err());
        assert!(query_local_ollama_only(
            "http://192.168.1.5:11434/api/chat",
            "llama3.2",
            "hi",
            true
        )
        .is_err());
    }
}

// ============================================================================
// Phase 5: Deterministic Plain-Language "Space Story" + Local-Only Ollama Auditor
// ============================================================================

pub const LOCAL_OLLAMA_BASE: &str = "http://127.0.0.1:11434";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpaceStorySlice {
    pub id: String,
    pub label: String,
    pub bytes: u64,
    pub pct_of_used: f64,
    pub plain_explanation: String,
    pub target_page: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpaceStory {
    pub headline: String,
    pub summary_sentences: Vec<String>,
    pub total_used_bytes: u64,
    pub total_capacity_bytes: u64,
    pub reclaimable_bytes: u64,
    pub slices: Vec<SpaceStorySlice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaLocalStatus {
    pub available: bool,
    pub endpoint: String,
    pub models: Vec<String>,
    pub local_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaLocalAuditOutcome {
    pub ok: bool,
    pub local_only: bool,
    pub model: String,
    pub prompt_preview: String,
    pub advisory: String,
}

fn format_gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
}

fn explanation_for_slice(id: &str) -> (&'static str, &'static str) {
    let lower = id.to_ascii_lowercase();
    if lower.contains("app") || lower.contains("game") || lower.contains("program") {
        ("Installed software, runtimes, and games.", "applications")
    } else if lower.contains("media")
        || lower.contains("video")
        || lower.contains("photo")
        || lower.contains("image")
        || lower.contains("audio")
    {
        ("Photos, videos, and large media libraries.", "storage")
    } else if lower.contains("dev")
        || lower.contains("project")
        || lower.contains("build")
        || lower.contains("code")
    {
        ("Source builds, package caches, and toolchains.", "cleaners")
    } else if lower.contains("dup") {
        (
            "Exact duplicate files that can be deduplicated or recycled.",
            "duplicates",
        )
    } else if lower.contains("temp") || lower.contains("cache") {
        (
            "Temporary files and browser/app caches safe to review.",
            "cleaners",
        )
    } else {
        (
            "General files and folders stored on your drives.",
            "storage",
        )
    }
}

fn gb_to_bytes(gb: f64) -> u64 {
    (gb.max(0.0) * 1_073_741_824.0).round() as u64
}

/// Builds a deterministic, zero-network plain-language "Space Story" from scan JSON datasets.
pub fn build_space_story(
    storage_json: Option<&Value>,
    duplicates_json: Option<&Value>,
) -> SpaceStory {
    let summary = storage_json
        .and_then(|v| v.get("summary"))
        .unwrap_or(&Value::Null);

    let mut total_capacity_bytes = summary
        .get("total_capacity_bytes")
        .or_else(|| summary.get("total_bytes"))
        .and_then(Value::as_u64)
        .or_else(|| {
            summary
                .get("total_capacity_gb")
                .and_then(Value::as_f64)
                .map(gb_to_bytes)
        })
        .unwrap_or(0);
    let mut total_used_bytes = summary
        .get("total_used_bytes")
        .or_else(|| summary.get("used_bytes"))
        .and_then(Value::as_u64)
        .or_else(|| {
            summary
                .get("total_used_gb")
                .and_then(Value::as_f64)
                .map(gb_to_bytes)
        })
        .unwrap_or(0);

    if (total_capacity_bytes == 0 || total_used_bytes == 0)
        && storage_json
            .and_then(|v| v.get("drives"))
            .and_then(Value::as_array)
            .is_some()
    {
        if let Some(drives) = storage_json
            .and_then(|v| v.get("drives"))
            .and_then(Value::as_array)
        {
            let mut cap_sum = 0u64;
            let mut used_sum = 0u64;
            for d in drives {
                let c = d
                    .get("total_bytes")
                    .and_then(Value::as_u64)
                    .or_else(|| d.get("total_gb").and_then(Value::as_f64).map(gb_to_bytes))
                    .unwrap_or(0);
                let u = d
                    .get("used_bytes")
                    .and_then(Value::as_u64)
                    .or_else(|| d.get("used_gb").and_then(Value::as_f64).map(gb_to_bytes))
                    .unwrap_or(0);
                cap_sum = cap_sum.saturating_add(c);
                used_sum = used_sum.saturating_add(u);
            }
            if total_capacity_bytes == 0 {
                total_capacity_bytes = cap_sum;
            }
            if total_used_bytes == 0 {
                total_used_bytes = used_sum;
            }
        }
    }

    let dup_summary = duplicates_json
        .and_then(|v| v.get("summary"))
        .unwrap_or(&Value::Null);
    let reclaimable_bytes = dup_summary
        .get("reclaimable_bytes")
        .or_else(|| dup_summary.get("total_wasted_bytes"))
        .and_then(Value::as_u64)
        .or_else(|| {
            dup_summary
                .get("total_recoverable_gb")
                .and_then(Value::as_f64)
                .map(gb_to_bytes)
        })
        .unwrap_or_else(|| {
            summary
                .get("reclaimable_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0)
        });

    let mut slices = Vec::new();
    let push_slice = |slices: &mut Vec<SpaceStorySlice>, id: String, label: String, bytes: u64| {
        if bytes == 0 {
            return;
        }
        let pct_of_used = if total_used_bytes > 0 {
            ((bytes as f64 / total_used_bytes as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        let (plain_explanation, target_page) = explanation_for_slice(&id);
        slices.push(SpaceStorySlice {
            id,
            label,
            bytes,
            pct_of_used,
            plain_explanation: plain_explanation.to_string(),
            target_page: target_page.to_string(),
        });
    };

    if let Some(cats) = summary.get("categories").and_then(Value::as_array) {
        for c in cats.iter().take(6) {
            let id = c
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("other")
                .to_string();
            let label = c
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let bytes = c.get("bytes").and_then(Value::as_u64).unwrap_or(0);
            push_slice(&mut slices, id, label, bytes);
        }
    } else if let Some(breakdown) = storage_json.and_then(|v| v.get("category_breakdown")) {
        if let Some(map) = breakdown.as_object() {
            let mut entries: Vec<(String, u64)> = map
                .iter()
                .map(|(k, v)| {
                    let b = v
                        .as_u64()
                        .or_else(|| v.get("bytes").and_then(Value::as_u64))
                        .or_else(|| v.get("size_bytes").and_then(Value::as_u64))
                        .or_else(|| v.get("size_gb").and_then(Value::as_f64).map(gb_to_bytes))
                        .unwrap_or(0);
                    (k.clone(), b)
                })
                .collect();
            entries.sort_by_key(|(_, b)| std::cmp::Reverse(*b));
            for (k, b) in entries.into_iter().take(6) {
                push_slice(&mut slices, k.to_ascii_lowercase(), k, b);
            }
        } else if let Some(arr) = breakdown.as_array() {
            for c in arr.iter().take(6) {
                let label = c
                    .get("category")
                    .or_else(|| c.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("Other")
                    .to_string();
                let bytes = c
                    .get("bytes")
                    .or_else(|| c.get("size_bytes"))
                    .and_then(Value::as_u64)
                    .or_else(|| c.get("size_gb").and_then(Value::as_f64).map(gb_to_bytes))
                    .unwrap_or(0);
                push_slice(&mut slices, label.to_ascii_lowercase(), label, bytes);
            }
        }
    } else if let Some(dirs) = storage_json
        .and_then(|v| v.get("largest_dirs"))
        .and_then(Value::as_array)
    {
        for d in dirs.iter().take(5) {
            let path = d.get("path").and_then(Value::as_str).unwrap_or("Folder");
            let label = Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(path)
                .to_string();
            let bytes = d
                .get("size_bytes")
                .and_then(Value::as_u64)
                .or_else(|| d.get("size_gb").and_then(Value::as_f64).map(gb_to_bytes))
                .unwrap_or(0);
            push_slice(&mut slices, label.to_ascii_lowercase(), label, bytes);
        }
    }

    if reclaimable_bytes > 0 && !slices.iter().any(|s| s.id == "duplicates") {
        let pct_of_used = if total_used_bytes > 0 {
            ((reclaimable_bytes as f64 / total_used_bytes as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        slices.push(SpaceStorySlice {
            id: "duplicates".to_string(),
            label: "Duplicate Files".to_string(),
            bytes: reclaimable_bytes,
            pct_of_used,
            plain_explanation: "Exact duplicate files that can be hardlinked or recycled safely."
                .to_string(),
            target_page: "duplicates".to_string(),
        });
    }

    let used_pct = if total_capacity_bytes > 0 {
        ((total_used_bytes as f64 / total_capacity_bytes as f64) * 100.0).round() as u64
    } else {
        0
    };

    let headline = if total_capacity_bytes == 0 {
        "Run a quick scan to generate your plain-language Space Story.".to_string()
    } else {
        format!(
            "Your drives are {used_pct}% full ({} of {} used).",
            format_gb(total_used_bytes),
            format_gb(total_capacity_bytes)
        )
    };

    let mut summary_sentences = Vec::new();
    if let Some(top) = slices.iter().max_by_key(|s| s.bytes) {
        summary_sentences.push(format!(
            "Largest category: {} at {} ({:.1}% of used space).",
            top.label,
            format_gb(top.bytes),
            top.pct_of_used
        ));
    }
    if reclaimable_bytes > 0 {
        summary_sentences.push(format!(
            "Estimated safely reclaimable from duplicates/caches: {} (dry-run preview first).",
            format_gb(reclaimable_bytes)
        ));
    } else if total_capacity_bytes > 0 {
        summary_sentences
            .push("No immediate duplicate bloat detected in the latest snapshot.".to_string());
    }

    SpaceStory {
        headline,
        summary_sentences,
        total_used_bytes,
        total_capacity_bytes,
        reclaimable_bytes,
        slices,
    }
}

/// Probes strictly localhost `127.0.0.1:11434/api/tags` with a short timeout (zero cloud calls).
pub fn probe_local_ollama_status() -> OllamaLocalStatus {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;

    let addr: SocketAddr = "127.0.0.1:11434".parse().expect("valid loopback addr");
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return OllamaLocalStatus {
            available: false,
            endpoint: LOCAL_OLLAMA_BASE.to_string(),
            models: Vec::new(),
            local_only: true,
        };
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));
    let req = "GET /api/tags HTTP/1.1\r\nHost: 127.0.0.1:11434\r\nConnection: close\r\n\r\n";
    if stream.write_all(req.as_bytes()).is_err() {
        return OllamaLocalStatus {
            available: false,
            endpoint: LOCAL_OLLAMA_BASE.to_string(),
            models: Vec::new(),
            local_only: true,
        };
    }
    let mut raw = Vec::new();
    let _ = stream.take(128 * 1024).read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let models = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("models")?.as_array().cloned())
        .map(|arr| {
            arr.into_iter()
                .filter_map(|m| m.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    OllamaLocalStatus {
        available: text.starts_with("HTTP/1.1 200") || text.starts_with("HTTP/1.0 200"),
        endpoint: LOCAL_OLLAMA_BASE.to_string(),
        models,
        local_only: true,
    }
}

/// Strictly loopback-only (`http://127.0.0.1:11434/api/chat`) opt-in Ollama auditor.
/// Rejects ANY non-loopback endpoint and requires `confirmed == true`.
pub fn query_local_ollama_only(
    endpoint: &str,
    model: &str,
    prompt_text: &str,
    confirmed: bool,
) -> Result<OllamaLocalAuditOutcome, String> {
    if !confirmed {
        return Err(
            "Explicit confirmation (confirmed: true) required before querying local Ollama"
                .to_string(),
        );
    }
    let trimmed = endpoint.trim();
    if trimmed != "http://127.0.0.1:11434/api/chat" {
        return Err(
            "Local Ollama Auditor strictly allows http://127.0.0.1:11434/api/chat (loopback only, zero cloud calls)"
                .to_string(),
        );
    }
    let valid_model = validate_model_name(model)?;
    let body = json!({
        "model": valid_model,
        "stream": false,
        "messages": [
            { "role": "system", "content": READONLY_SYSTEM_PROMPT },
            { "role": "user", "content": prompt_text }
        ]
    });
    let raw = send_json_post_via_stdin(trimmed, &body, None, LlmProvider::Ollama)?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed to parse local Ollama response: {e}"))?;
    let advisory = extract_provider_reply(LlmProvider::Ollama, &parsed)?;
    Ok(OllamaLocalAuditOutcome {
        ok: true,
        local_only: true,
        model: valid_model,
        prompt_preview: prompt_text.to_string(),
        advisory,
    })
}

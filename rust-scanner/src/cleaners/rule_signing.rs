//! Ed25519 rule-pack signature verification and trusted-publisher store (#94).
//!
//! Detached signature files (`<pack>.toml.sig`) may contain either:
//! - Key/value header lines:
//!   `pubkey=<64-hex Ed25519 verifying key>`
//!   `sig=<128-hex or 88-char base64 Ed25519 signature>`
//! - Or a raw 128-hex / 88-char base64 Ed25519 signature (verified against the
//!   pinned official ATLAS public key).

use crate::paths::{atomic_write_json, safe_read_json};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const TRUSTED_PUBLISHERS_FILENAME: &str = "trusted_publishers.json";

/// Pinned official ATLAS rule-pack Ed25519 public key (32 bytes, hex).
/// Replace with the release signing public key when publishing signed official packs.
pub const OFFICIAL_ATLAS_RULE_PUBKEY_HEX: &str =
    "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignatureStatus {
    VerifiedOfficial,
    VerifiedTrusted,
    UntrustedKey,
    Tampered,
    Unsigned,
}

impl SignatureStatus {
    pub fn is_verified(&self) -> bool {
        matches!(self, Self::VerifiedOfficial | Self::VerifiedTrusted)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::VerifiedOfficial => "verified_official",
            Self::VerifiedTrusted => "verified_trusted",
            Self::UntrustedKey => "untrusted_key",
            Self::Tampered => "tampered",
            Self::Unsigned => "unsigned",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPublisher {
    pub pubkey_hex: String,
    pub label: String,
    pub added_at: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TrustStore {
    #[serde(default)]
    pub publishers: Vec<TrustedPublisher>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackVerification {
    pub status: SignatureStatus,
    pub publisher_pubkey_hex: Option<String>,
    pub fingerprint_blake3: String,
}

pub fn trust_store_path(data_dir: &Path) -> PathBuf {
    data_dir.join(TRUSTED_PUBLISHERS_FILENAME)
}

pub fn load_trust_store(data_dir: &Path) -> TrustStore {
    safe_read_json(&trust_store_path(data_dir))
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub fn save_trust_store(data_dir: &Path, store: &TrustStore) -> Result<(), String> {
    let val = serde_json::to_value(store).map_err(|e| e.to_string())?;
    atomic_write_json(&trust_store_path(data_dir), &val)
        .map_err(|e| format!("Failed to persist {TRUSTED_PUBLISHERS_FILENAME}: {e}"))
}

pub fn trust_publisher(
    data_dir: &Path,
    pubkey_hex: &str,
    label: &str,
) -> Result<Vec<TrustedPublisher>, String> {
    let clean_hex = validate_pubkey_hex(pubkey_hex)?;
    let mut store = load_trust_store(data_dir);
    let clean_label = label.trim().chars().take(120).collect::<String>();
    if let Some(existing) = store
        .publishers
        .iter_mut()
        .find(|p| p.pubkey_hex.eq_ignore_ascii_case(&clean_hex))
    {
        if !clean_label.is_empty() {
            existing.label = clean_label;
        }
    } else {
        store.publishers.push(TrustedPublisher {
            pubkey_hex: clean_hex,
            label: if clean_label.is_empty() {
                "Trusted publisher".to_string()
            } else {
                clean_label
            },
            added_at: chrono::Utc::now().to_rfc3339(),
        });
    }
    save_trust_store(data_dir, &store)?;
    Ok(store.publishers)
}

pub fn revoke_publisher(
    data_dir: &Path,
    pubkey_hex: &str,
) -> Result<Vec<TrustedPublisher>, String> {
    let clean_hex = validate_pubkey_hex(pubkey_hex)?;
    let mut store = load_trust_store(data_dir);
    store
        .publishers
        .retain(|p| !p.pubkey_hex.eq_ignore_ascii_case(&clean_hex));
    save_trust_store(data_dir, &store)?;
    Ok(store.publishers)
}

pub fn validate_pubkey_hex(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    let bytes = decode_hex(&s).ok_or_else(|| "Public key must be valid hex".to_string())?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "Ed25519 public key must be exactly 32 bytes (64 hex chars)".to_string())?;
    VerifyingKey::from_bytes(&arr).map_err(|e| format!("Invalid Ed25519 public key: {e}"))?;
    Ok(s)
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let s = hex.trim();
    if s.is_empty() || !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for chunk in s.as_bytes().as_chunks::<2>().0 {
        let pair = std::str::from_utf8(chunk).ok()?;
        out.push(u8::from_str_radix(pair, 16).ok()?);
    }
    Some(out)
}

fn decode_base64_std(input: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() || !clean.len().is_multiple_of(4) {
        return None;
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.as_chunks::<4>().0 {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Some(out)
}

fn decode_signature_bytes(raw: &str) -> Option<[u8; 64]> {
    let trimmed = raw.trim();
    let bytes = if trimmed.len() == 128 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        decode_hex(trimmed)?
    } else {
        decode_base64_std(trimmed)?
    };
    bytes.try_into().ok()
}

fn parse_sig_file(sig_text: &str, official_pubkey_hex: &str) -> Option<(String, [u8; 64])> {
    let mut pubkey_hex: Option<String> = None;
    let mut sig_raw: Option<String> = None;
    for line in sig_text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim().to_ascii_lowercase().as_str() {
                "pubkey" | "publisher" | "key" => pubkey_hex = Some(v.trim().to_ascii_lowercase()),
                "sig" | "signature" => sig_raw = Some(v.trim().to_string()),
                _ => {}
            }
        } else if sig_raw.is_none() {
            sig_raw = Some(line.to_string());
        }
    }
    let pk = pubkey_hex.unwrap_or_else(|| official_pubkey_hex.to_ascii_lowercase());
    let sig_bytes = decode_signature_bytes(sig_raw.as_deref()?)?;
    Some((pk, sig_bytes))
}

/// Verifies `pack_bytes` against optional detached `.sig` text using `official_pubkey_hex`
/// and the user's `TrustStore`.
pub fn verify_pack_signature(
    pack_bytes: &[u8],
    sig_text: Option<&str>,
    official_pubkey_hex: &str,
    trust_store: &TrustStore,
) -> PackVerification {
    let fingerprint_blake3 = blake3::hash(pack_bytes).to_hex().to_string();
    let Some(sig_src) = sig_text.map(str::trim).filter(|s| !s.is_empty()) else {
        return PackVerification {
            status: SignatureStatus::Unsigned,
            publisher_pubkey_hex: None,
            fingerprint_blake3,
        };
    };

    let Some((pubkey_hex, sig_bytes)) = parse_sig_file(sig_src, official_pubkey_hex) else {
        return PackVerification {
            status: SignatureStatus::Tampered,
            publisher_pubkey_hex: None,
            fingerprint_blake3,
        };
    };

    let Some(pk_vec) = decode_hex(&pubkey_hex) else {
        return PackVerification {
            status: SignatureStatus::Tampered,
            publisher_pubkey_hex: Some(pubkey_hex),
            fingerprint_blake3,
        };
    };
    let Ok(pk_arr): Result<[u8; 32], _> = pk_vec.try_into() else {
        return PackVerification {
            status: SignatureStatus::Tampered,
            publisher_pubkey_hex: Some(pubkey_hex),
            fingerprint_blake3,
        };
    };
    let Ok(verifying_key) = VerifyingKey::from_bytes(&pk_arr) else {
        return PackVerification {
            status: SignatureStatus::Tampered,
            publisher_pubkey_hex: Some(pubkey_hex),
            fingerprint_blake3,
        };
    };

    let signature = Signature::from_bytes(&sig_bytes);
    if verifying_key.verify_strict(pack_bytes, &signature).is_err() {
        return PackVerification {
            status: SignatureStatus::Tampered,
            publisher_pubkey_hex: Some(pubkey_hex),
            fingerprint_blake3,
        };
    }

    let status = if pubkey_hex.eq_ignore_ascii_case(official_pubkey_hex) {
        SignatureStatus::VerifiedOfficial
    } else if trust_store
        .publishers
        .iter()
        .any(|p| p.pubkey_hex.eq_ignore_ascii_case(&pubkey_hex))
    {
        SignatureStatus::VerifiedTrusted
    } else {
        SignatureStatus::UntrustedKey
    };

    PackVerification {
        status,
        publisher_pubkey_hex: Some(pubkey_hex),
        fingerprint_blake3,
    }
}

/// Reads `<pack_path>.sig` if present and verifies `pack_bytes`.
pub fn verify_pack_file_signature(
    pack_path: &Path,
    pack_bytes: &[u8],
    data_dir: &Path,
) -> PackVerification {
    let sig_path = PathBuf::from(format!("{}.sig", pack_path.display()));
    let sig_text = fs::read_to_string(&sig_path).ok();
    let store = load_trust_store(data_dir);
    verify_pack_signature(
        pack_bytes,
        sig_text.as_deref(),
        OFFICIAL_ATLAS_RULE_PUBKEY_HEX,
        &store,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn hex_encode(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn sign_detached(seed: [u8; 32], payload: &[u8]) -> (String, String) {
        let sk = SigningKey::from_bytes(&seed);
        let pk_hex = hex_encode(sk.verifying_key().as_bytes());
        let sig = sk.sign(payload);
        let sig_txt = format!("pubkey={pk_hex}\nsig={}\n", hex_encode(&sig.to_bytes()));
        (pk_hex, sig_txt)
    }

    #[test]
    fn verifies_official_trusted_untrusted_tampered_and_unsigned() {
        let payload = b"[pack]\nname = \"demo\"\ncategory = \"demo\"\n";
        let (official_pk, official_sig) = sign_detached([1u8; 32], payload);
        let (comm_pk, comm_sig) = sign_detached([2u8; 32], payload);
        let empty_store = TrustStore::default();

        // 1. Official signature
        let v_off = verify_pack_signature(payload, Some(&official_sig), &official_pk, &empty_store);
        assert_eq!(v_off.status, SignatureStatus::VerifiedOfficial);
        assert!(v_off.status.is_verified());

        // 2. Untrusted community key
        let v_unk = verify_pack_signature(payload, Some(&comm_sig), &official_pk, &empty_store);
        assert_eq!(v_unk.status, SignatureStatus::UntrustedKey);
        assert!(!v_unk.status.is_verified());

        // 3. User-trusted community key
        let store = TrustStore {
            publishers: vec![TrustedPublisher {
                pubkey_hex: comm_pk.clone(),
                label: "Community Dev".to_string(),
                added_at: "2026-12-01T00:00:00Z".to_string(),
            }],
        };
        let v_trusted = verify_pack_signature(payload, Some(&comm_sig), &official_pk, &store);
        assert_eq!(v_trusted.status, SignatureStatus::VerifiedTrusted);
        assert!(v_trusted.status.is_verified());

        // 4. 1-byte tampered pack
        let mut tampered = payload.to_vec();
        tampered[0] ^= 0x01;
        let v_tampered =
            verify_pack_signature(&tampered, Some(&official_sig), &official_pk, &store);
        assert_eq!(v_tampered.status, SignatureStatus::Tampered);
        assert!(!v_tampered.status.is_verified());

        // 5. Unsigned pack
        let v_unsigned = verify_pack_signature(payload, None, &official_pk, &store);
        assert_eq!(v_unsigned.status, SignatureStatus::Unsigned);
        assert!(!v_unsigned.status.is_verified());
    }

    #[test]
    fn trust_store_roundtrip_persists_and_revokes() {
        let dir = std::env::temp_dir().join(format!(
            "atlas_trust_store_test_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pk_hex = hex_encode(sk.verifying_key().as_bytes());

        let added = trust_publisher(&dir, &pk_hex, "Test Org").unwrap();
        assert_eq!(added.len(), 1);
        assert_eq!(load_trust_store(&dir).publishers[0].pubkey_hex, pk_hex);

        let revoked = revoke_publisher(&dir, &pk_hex).unwrap();
        assert!(revoked.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}

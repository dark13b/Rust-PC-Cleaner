//! Persistent LZ4 + BLAKE3-verified BLAKE3 hash cache (`<data_dir>/hash_cache.bin`, #104).
//! Format: `ATHC` (4B) | version `u32` LE (1) | raw_len `u32` LE | LZ4(entries) | BLAKE3 (32B).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"ATHC";
const QUICK_MAGIC: &[u8; 4] = b"ATHQ";
const VERSION: u32 = 1;
const HEADER_LEN: usize = 12;
const FOOTER_LEN: usize = 32;
const ENTRY_LEN: usize = 4 + 8 + 8 + 16 + 32;
const MAX_CACHE_BYTES: usize = 128 * 1024 * 1024;
pub const CACHE_FILENAME: &str = "hash_cache.bin";
pub const QUICK_CACHE_FILENAME: &str = "quick_hash_cache.bin";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HashCacheKey {
    pub vol_serial: u32,
    pub file_index: u64,
    pub size: u64,
    pub mtime_ns: u128,
}

impl HashCacheKey {
    /// Constructs a 64-bit `HashCacheKey` only when `vol_serial != 0`, `file_id_128 != 0`,
    /// and the upper 64 bits of `file_id_128` are zero (64-bit NTFS FRN). Returns `None`
    /// for 128-bit ReFS IDs with non-zero upper bits so two distinct 128-bit IDs can never
    /// alias in the 64-bit persistent cache.
    #[inline]
    pub fn from_id128(
        vol_serial: u32,
        file_id_128: u128,
        size: u64,
        mtime_ns: u128,
    ) -> Option<Self> {
        if vol_serial == 0 || (file_id_128 >> 64) != 0 {
            return None;
        }
        let low = file_id_128 as u64;
        if low == 0 {
            return None;
        }
        Some(Self {
            vol_serial,
            file_index: low,
            size,
            mtime_ns,
        })
    }
}

pub struct HashCache {
    entries: HashMap<HashCacheKey, [u8; 32]>,
    dirty: bool,
    magic: [u8; 4],
}

impl Default for HashCache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            dirty: false,
            magic: *MAGIC,
        }
    }
}

impl HashCache {
    pub fn cache_path(data_dir: &Path) -> PathBuf {
        data_dir.join(CACHE_FILENAME)
    }

    pub fn load(data_dir: &Path) -> Self {
        Self::load_from_file_with_magic(&Self::cache_path(data_dir), MAGIC)
            .unwrap_or_else(|| Self::with_magic(*MAGIC))
    }

    pub fn load_quick(data_dir: &Path) -> Self {
        Self::load_from_file_with_magic(&data_dir.join(QUICK_CACHE_FILENAME), QUICK_MAGIC)
            .unwrap_or_else(|| Self::with_magic(*QUICK_MAGIC))
    }

    fn with_magic(magic: [u8; 4]) -> Self {
        Self {
            entries: HashMap::new(),
            dirty: false,
            magic,
        }
    }

    pub fn load_from_file(path: &Path) -> Option<Self> {
        Self::load_from_file_with_magic(path, MAGIC)
    }

    pub fn load_from_file_with_magic(path: &Path, expected_magic: &[u8; 4]) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        if meta.len() > MAX_CACHE_BYTES as u64 {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        Self::decode_with_magic(&bytes, expected_magic).ok()
    }

    pub fn save(&mut self, data_dir: &Path) -> io::Result<()> {
        self.magic = *MAGIC;
        self.save_named(data_dir, CACHE_FILENAME)
    }

    pub fn save_quick(&mut self, data_dir: &Path) -> io::Result<()> {
        self.magic = *QUICK_MAGIC;
        self.save_named(data_dir, QUICK_CACHE_FILENAME)
    }

    fn save_named(&mut self, data_dir: &Path, filename: &str) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        fs::create_dir_all(data_dir)?;
        let encoded = self.encode_with_magic(&self.magic)?;
        let target = data_dir.join(filename);
        let tmp = data_dir.join(format!("{filename}.{}.tmp", std::process::id()));
        fs::write(&tmp, encoded)?;
        let replace_res = crate::paths::atomic_replace_file(&tmp, &target).or_else(|_| {
            if target.exists() {
                let _ = fs::remove_file(&target);
            }
            fs::rename(&tmp, &target)
        });
        if let Err(e) = replace_res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        self.dirty = false;
        Ok(())
    }

    pub fn insert_batch(&mut self, items: impl IntoIterator<Item = (HashCacheKey, [u8; 32])>) {
        for (key, digest) in items {
            self.insert(key, digest);
        }
    }

    pub fn get(&self, key: &HashCacheKey) -> Option<[u8; 32]> {
        self.entries.get(key).copied()
    }

    pub fn insert(&mut self, key: HashCacheKey, digest: [u8; 32]) {
        if self.entries.insert(key, digest) != Some(digest) {
            self.dirty = true;
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn encode(&self) -> io::Result<Vec<u8>> {
        self.encode_with_magic(&self.magic)
    }

    pub fn encode_with_magic(&self, magic: &[u8; 4]) -> io::Result<Vec<u8>> {
        let count = u32::try_from(self.entries.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "cache too large"))?;
        let mut raw = Vec::with_capacity(4 + self.entries.len() * ENTRY_LEN);
        raw.extend_from_slice(&count.to_le_bytes());
        for (k, digest) in &self.entries {
            raw.extend_from_slice(&k.vol_serial.to_le_bytes());
            raw.extend_from_slice(&k.file_index.to_le_bytes());
            raw.extend_from_slice(&k.size.to_le_bytes());
            raw.extend_from_slice(&k.mtime_ns.to_le_bytes());
            raw.extend_from_slice(digest);
        }
        let raw_len = u32::try_from(raw.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "raw cache too large"))?;
        let compressed = lz4_flex::compress_prepend_size(&raw);
        let mut out = Vec::with_capacity(HEADER_LEN + compressed.len() + FOOTER_LEN);
        out.extend_from_slice(magic);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&raw_len.to_le_bytes());
        out.extend_from_slice(&compressed);
        let digest = blake3::hash(&out);
        out.extend_from_slice(digest.as_bytes());
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        Self::decode_with_magic(bytes, MAGIC)
    }

    pub fn decode_with_magic(bytes: &[u8], expected_magic: &[u8; 4]) -> io::Result<Self> {
        let invalid = |msg| io::Error::new(io::ErrorKind::InvalidData, msg);
        if bytes.len() < HEADER_LEN + FOOTER_LEN {
            return Err(invalid("hash cache truncated"));
        }
        if &bytes[..4] != expected_magic {
            return Err(invalid("bad hash cache magic"));
        }
        let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        if version != VERSION {
            return Err(invalid("unsupported hash cache version"));
        }
        let raw_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        if raw_len > MAX_CACHE_BYTES {
            return Err(invalid("hash cache payload too large"));
        }
        let body_end = bytes.len() - FOOTER_LEN;
        let expected_hash = &bytes[body_end..];
        let actual_hash = blake3::hash(&bytes[..body_end]);
        if actual_hash.as_bytes() != expected_hash {
            return Err(invalid("hash cache integrity check failed"));
        }
        let raw = lz4_flex::decompress_size_prepended(&bytes[HEADER_LEN..body_end])
            .map_err(|_| invalid("hash cache lz4 decode failed"))?;
        if raw.len() != raw_len || raw.len() < 4 {
            return Err(invalid("hash cache length mismatch"));
        }
        let count = u32::from_le_bytes(raw[..4].try_into().unwrap()) as usize;
        let expected_raw = 4usize
            .checked_add(
                count
                    .checked_mul(ENTRY_LEN)
                    .ok_or_else(|| invalid("count overflow"))?,
            )
            .ok_or_else(|| invalid("raw overflow"))?;
        if raw.len() != expected_raw {
            return Err(invalid("hash cache entry count mismatch"));
        }
        let mut entries = HashMap::with_capacity(count);
        let mut off = 4;
        for _ in 0..count {
            let vol_serial = u32::from_le_bytes(raw[off..off + 4].try_into().unwrap());
            let file_index = u64::from_le_bytes(raw[off + 4..off + 12].try_into().unwrap());
            let size = u64::from_le_bytes(raw[off + 12..off + 20].try_into().unwrap());
            let mtime_ns = u128::from_le_bytes(raw[off + 20..off + 36].try_into().unwrap());
            let mut digest = [0u8; 32];
            digest.copy_from_slice(&raw[off + 36..off + 68]);
            entries.insert(
                HashCacheKey {
                    vol_serial,
                    file_index,
                    size,
                    mtime_ns,
                },
                digest,
            );
            off += ENTRY_LEN;
        }
        Ok(Self {
            entries,
            dirty: false,
            magic: *expected_magic,
        })
    }
}

/// Computes `HashCacheKey` from file identity & metadata without opening file contents.
pub fn file_cache_key(path: &Path) -> Option<HashCacheKey> {
    let (vol_serial, file_index, _) = super::fs_meta::query_hardlink_identity(path)?;
    let meta = fs::symlink_metadata(super::fs_meta::win32_long_path(path)).ok()?;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(HashCacheKey {
        vol_serial,
        file_index,
        size: meta.len(),
        mtime_ns,
    })
}

/// Looks up a cached BLAKE3 hex digest or hashes the file and stores it.
pub fn cached_full_blake3(
    cache: &mut HashCache,
    path: &Path,
    hash_fn: impl FnOnce(&Path) -> Option<[u8; 32]>,
) -> Option<[u8; 32]> {
    let key = file_cache_key(path)?;
    if let Some(hit) = cache.get(&key) {
        return Some(hit);
    }
    let digest = hash_fn(path)?;
    cache.insert(key, digest);
    Some(digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn round_trip_corruption_rejection_and_invalidation() {
        let dir = std::env::temp_dir().join(format!("atlas_hash_cache_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let key = HashCacheKey {
            vol_serial: 42,
            file_index: 99,
            size: 1234,
            mtime_ns: 1_700_000_000_000_000_123,
        };
        let digest = *blake3::hash(b"hello atlas").as_bytes();
        let mut cache = HashCache::default();
        cache.insert(key, digest);
        cache.save(&dir).unwrap();

        let bin_path = HashCache::cache_path(&dir);
        let raw = fs::read(&bin_path).unwrap();
        assert_eq!(&raw[..4], b"ATHC");

        let loaded = HashCache::load(&dir);
        assert_eq!(loaded.get(&key), Some(digest));

        // 1-byte/mtime/file_index change misses cache immediately.
        assert_eq!(
            loaded.get(&HashCacheKey {
                size: key.size + 1,
                ..key
            }),
            None
        );
        assert_eq!(
            loaded.get(&HashCacheKey {
                mtime_ns: key.mtime_ns + 1,
                ..key
            }),
            None
        );
        assert_eq!(
            loaded.get(&HashCacheKey {
                file_index: key.file_index + 1,
                ..key
            }),
            None
        );

        // Tampered byte must fail integrity check.
        let mut tampered = raw.clone();
        let mid = tampered.len() / 2;
        tampered[mid] ^= 0xFF;
        assert!(HashCache::decode(&tampered).is_err());

        // Repeat lookup on real file is >=5x faster than re-hashing a 4 MiB payload.
        let big = dir.join("big.bin");
        let payload = vec![0xABu8; 4 * 1024 * 1024];
        fs::write(&big, &payload).unwrap();

        let mut c2 = HashCache::default();
        let t_cold = Instant::now();
        let h1 = cached_full_blake3(&mut c2, &big, |p| {
            let b = fs::read(p).ok()?;
            Some(*blake3::hash(&b).as_bytes())
        })
        .unwrap();
        let cold_ns = t_cold.elapsed().as_nanos().max(1);

        let t_warm = Instant::now();
        let h2 = cached_full_blake3(&mut c2, &big, |_| panic!("must hit cache")).unwrap();
        let warm_ns = t_warm.elapsed().as_nanos().max(1);
        assert_eq!(h1, h2);
        assert!(
            cold_ns >= warm_ns.saturating_mul(5),
            "expected >=5x speedup, got cold={cold_ns}ns warm={warm_ns}ns"
        );

        // Mutating 1 byte of the file invalidates cache automatically.
        let mut modified = payload;
        modified[0] ^= 1;
        fs::write(&big, &modified).unwrap();
        let h3 = cached_full_blake3(&mut c2, &big, |p| {
            let b = fs::read(p).ok()?;
            Some(*blake3::hash(&b).as_bytes())
        })
        .unwrap();
        assert_ne!(h1, h3);

        let _ = fs::remove_dir_all(&dir);
    }
}
